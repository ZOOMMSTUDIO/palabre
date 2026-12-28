// Retire les pubs des réponses de YouTube avant que son lecteur ne les lise.
(() => {
  if (!/(^|\.)(youtube|youtube-nocookie|youtubekids)\.com$/.test(location.hostname)) return;
  const ads = ["adPlacements", "adSlots", "playerAds", "adBreakHeartbeatParams"];
  const clean = (data) => {
    try {
      if (!data || typeof data !== "object") return data;
      for (const part of [data, data.playerResponse, data.response?.playerResponse, ...(Array.isArray(data) ? data : [])]) {
        if (part && typeof part === "object") {
          for (const name of ads) if (name in part) delete part[name];
          if (part.playerResponse && part !== data) for (const name of ads) delete part.playerResponse[name];
        }
      }
      // Les pubs glissées entre deux Shorts
      for (const list of [data, data.reelWatchSequenceResponse]) {
        if (Array.isArray(list?.entries)) {
          list.entries = list.entries.filter((entry) => !entry?.command?.reelWatchEndpoint?.adClientParams?.isAd);
        }
      }
    } catch {}
    return data;
  };

  const parse = JSON.parse;
  JSON.parse = new Proxy(parse, { apply: (target, self, args) => clean(Reflect.apply(target, self, args)) });
  const json = Response.prototype.json;
  Response.prototype.json = new Proxy(json, { apply: (target, self, args) => Reflect.apply(target, self, args).then(clean) });

  // La première vidéo est écrite directement dans la page
  let first;
  try {
    Object.defineProperty(window, "ytInitialPlayerResponse", {
      configurable: true,
      get: () => first,
      set: (value) => void (first = clean(value)),
    });
  } catch {}

  // Si une pub passe quand même : on la saute
  const skip = () => {
    const player = document.querySelector(".html5-video-player.ad-showing");
    if (!player) return;
    const video = player.querySelector("video");
    if (video && Number.isFinite(video.duration) && video.currentTime < video.duration - 0.2) video.currentTime = video.duration;
    player.querySelector(".ytp-skip-ad-button, .ytp-ad-skip-button-modern, .ytp-ad-skip-button")?.click();
  };
  addEventListener("timeupdate", skip, true);
  addEventListener("loadedmetadata", skip, true);

  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer, ytd-promoted-sparkles-web-renderer, ytd-display-ad-renderer,
    ytd-companion-slot-renderer, ytd-player-legacy-desktop-watch-ads-renderer, #masthead-ad, #player-ads, .ytp-ad-overlay-container,
    ytd-rich-item-renderer:has(ytd-ad-slot-renderer) { display: none !important; }`);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
})();
