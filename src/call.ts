// Les appels : sonner, répondre, parler, raccrocher.
// Le son va d'un Palabre à l'autre en restant chiffré ; il passe par le port déjà ouvert du serveur.
import { invoke } from "@tauri-apps/api/core";
import { UserAttentionType, getCurrentWindow } from "@tauri-apps/api/window";
import { notify } from "./notify";
import { changed, loudness, openMic, route } from "./voice";

type Person = { id: number; name: string; avatar: string | null };
export type CallEvent = { id: number; state: "ring" | "answered" | "active" | "signal" | "ended"; user?: number; pass?: string; sdp?: string };
type Call = {
  id: number;
  who: Person;
  caller: boolean;
  /** Accepté ici, ou lancé d'ici. */
  mine: boolean;
  since: number;
  mic?: MediaStream;
  web?: RTCPeerConnection;
  ready?: Promise<void>;
  timer?: number;
  watch?: number;
  /** Laissez-passer pour le son, et prise locale où l'envoyer. */
  pass?: string;
  door?: RTCIceCandidateInit;
};

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const bar = $("#call-bar");
const ring = $("#ring");
const mute = $<HTMLButtonElement>("#mute");
const sound = $<HTMLAudioElement>("#call-sound");
const RING_FOR = 40_000;
/** Au-dessus de ce niveau (de 0 à 1), quelqu'un parle. */
const LOUD = 0.012;

export function calls(
  ask: <T = null>(op: string, data?: object) => Promise<T>,
  friend: (id: number) => Person | undefined,
  paint: (face: HTMLElement, who: Person) => void,
  update: () => void,
  me: () => Person | undefined,
) {
  let call: Call | null = null;
  let hide = 0;

  // Sonnerie fabriquée ici : deux notes douces, pas de fichier à charger
  let bell: { context: AudioContext; timer: number } | null = null;
  function startBell(incoming: boolean) {
    stopBell();
    const context = new AudioContext();
    void route(context as unknown as { setSinkId?: (id: string) => Promise<void> });
    const play = () =>
      (incoming ? [659, 880, 659, 880] : [440]).forEach((pitch, index) => {
        const at = context.currentTime + 0.05 + index * 0.17;
        const note = context.createOscillator();
        const gain = context.createGain();
        note.frequency.value = pitch;
        gain.gain.setValueAtTime(0, at);
        gain.gain.linearRampToValueAtTime((incoming ? 0.16 : 0.06) * loudness(), at + 0.02);
        gain.gain.exponentialRampToValueAtTime(0.0001, at + (incoming ? 0.3 : 0.7));
        note.connect(gain).connect(context.destination);
        note.start(at);
        note.stop(at + 0.75);
      });
    play();
    bell = { context, timer: window.setInterval(play, incoming ? 2000 : 3000) };
  }
  function stopBell() {
    if (!bell) return;
    clearInterval(bell.timer);
    void bell.context.close();
    bell = null;
  }

  function show(text: string) {
    if (!call) return;
    clearTimeout(hide);
    $("#call-name").textContent = call.who.name;
    paint($("#call-face"), call.who);
    if (me()) paint($("#call-me"), me()!);
    $("#call-state").textContent = text;
    bar.classList.add("visible");
    bar.classList.remove("over");
    bar.inert = false;
  }
  function showRing(visible: boolean) {
    ring.classList.toggle("visible", visible);
    ring.inert = !visible;
  }
  function setMute(on: boolean) {
    call?.mic?.getAudioTracks().forEach((track) => (track.enabled = !on));
    mute.setAttribute("aria-pressed", String(on));
    mute.title = on ? "Réactiver le micro" : "Couper le micro";
    mute.setAttribute("aria-label", mute.title);
  }

  /** Tout arrêter de ce côté. Le message reste affiché un instant. */
  function finish(text: string) {
    if (!call) return;
    const old = call;
    const shown = old.mine;
    if (shown) show(text);
    call = null;
    clearInterval(old.timer);
    clearTimeout(old.timer);
    clearInterval(old.watch);
    heard.me = heard.friend = 0;
    glow(false, false);
    stopBell();
    showRing(false);
    old.mic?.getTracks().forEach((track) => track.stop());
    old.web?.close();
    sound.srcObject = null;
    void invoke("voice_close");
    if (shown) {
      bar.classList.add("over");
      bar.inert = true;
      hide = window.setTimeout(() => bar.classList.remove("visible"), 2500);
    }
    update();
  }
  // Contour blanc autour de la photo de la personne qui parle
  const heard = { me: 0, friend: 0 };
  async function listenFor(mine: Call) {
    let sent = 0, received = 0;
    (await mine.web!.getStats()).forEach((stat) => {
      if (stat.type === "media-source") sent = stat.audioLevel ?? 0;
      if (stat.type === "inbound-rtp") received = stat.audioLevel ?? 0;
    });
    if (call !== mine) return;
    const now = performance.now();
    // Le contour tient un instant, pour ne pas clignoter entre deux mots
    if (sent > LOUD && mute.getAttribute("aria-pressed") !== "true") heard.me = now;
    if (received > LOUD) heard.friend = now;
    glow(now - heard.me < 350, now - heard.friend < 350);
  }
  function glow(mineOn: boolean, friendOn: boolean) {
    $("#call-me").classList.toggle("speaking", mineOn);
    $("#call-face").classList.toggle("speaking", friendOn);
  }

  function hangUp(text = "Appel terminé") {
    if (!call) return;
    ask("call_end", { call: call.id }).catch(() => {});
    finish(text);
  }

  async function start(who: Person) {
    if (call) return;
    const mic = await openMic();
    try {
      if (call) throw "Tu es déjà en appel.";
      const id = await ask<number>("call_start", { user: who.id });
      call = { id, who, caller: true, mine: true, since: 0, mic };
    } catch (error) {
      mic.getTracks().forEach((track) => track.stop());
      throw error;
    }
    setMute(false);
    show("Ça sonne…");
    startBell(false);
    call.timer = window.setTimeout(() => hangUp("Pas de réponse"), RING_FOR);
    update();
  }

  async function accept() {
    const mine = call;
    if (!mine || mine.mine) return;
    stopBell();
    clearTimeout(mine.timer);
    try {
      const mic = await openMic();
      if (call !== mine) return mic.getTracks().forEach((track) => track.stop());
      mine.mic = mic;
      mine.mine = true;
      setMute(false);
      await ask("call_accept", { call: mine.id });
      if (call !== mine) return;
      showRing(false);
      if (!mine.since) show("Connexion…");
    } catch (error) {
      if (call !== mine) return;
      mine.mine = true;
      hangUp(String(error));
    }
  }

  /** La description échangée ne contient aucune adresse : le son passe seulement par notre prise locale. */
  const clean = (sdp: string) =>
    sdp
      .split("\r\n")
      .filter((line) => !line.startsWith("a=candidate"))
      .map((line) => line.replace(/^c=IN .*/, "c=IN IP4 0.0.0.0").replace(/^m=audio \d+/, "m=audio 9"))
      .join("\r\n");
  async function connect(mine: Call, pass: string) {
    const web = new RTCPeerConnection({ bundlePolicy: "max-bundle" });
    mine.web = web;
    web.ontrack = ({ streams }) => {
      sound.srcObject = streams[0];
      sound.volume = loudness();
      void route(sound);
      sound.play().catch(console.warn);
    };
    web.onconnectionstatechange = () => {
      if (call !== mine) return;
      if (web.connectionState === "failed") hangUp("L'appel a été coupé");
      if (web.connectionState === "disconnected") $("#call-state").textContent = "Reconnexion…";
      if (web.connectionState !== "connected") return;
      mine.since ||= Date.now();
      clearInterval(mine.timer);
      const tick = () => {
        const seconds = Math.floor((Date.now() - mine.since) / 1000);
        const two = (value: number) => String(value).padStart(2, "0");
        const hours = Math.floor(seconds / 3600);
        show(`${hours ? `${hours}:` : ""}${two(Math.floor(seconds / 60) % 60)}:${two(seconds % 60)}`);
      };
      tick();
      mine.timer = window.setInterval(tick, 1000);
      mine.watch ??= window.setInterval(() => void listenFor(mine).catch(() => {}), 100);
    };
    mine.mic!.getTracks().forEach((track) => web.addTrack(track, mine.mic!));
    if (mine.caller) {
      await describe(mine, pass, await web.createOffer());
    } else mine.pass = pass;
  }
  /** Prépare notre côté et ouvre la prise locale, sur l'adresse que le moteur web utilise. */
  async function describe(mine: Call, pass: string, description: RTCSessionDescriptionInit) {
    const web = mine.web!;
    const found = new Promise<string>((done, fail) => {
      let other = "";
      web.onicecandidate = ({ candidate }) => {
        if (candidate?.address && candidate.protocol === "udp" && !candidate.address.endsWith(".local")) {
          if (candidate.address.includes(".")) done(candidate.address);
          else other ||= candidate.address;
        }
        if (!candidate?.candidate) other ? done(other) : fail("aucune adresse sur ce PC");
      };
    });
    await web.setLocalDescription(description);
    const here = await found;
    const port = await invoke<number>("voice_open", { pass, here });
    mine.door = { candidate: `candidate:1 1 udp 2130706431 ${here} ${port} typ host`, sdpMid: "0", sdpMLineIndex: 0 };
    await ask("call_signal", { call: mine.id, sdp: clean(web.localDescription!.sdp) });
  }
  async function signal(mine: Call, sdp: string) {
    const web = mine.web!;
    await web.setRemoteDescription({ type: mine.caller ? "answer" : "offer", sdp: clean(sdp) });
    if (!mine.caller) await describe(mine, mine.pass!, await web.createAnswer());
    await web.addIceCandidate(mine.door);
  }
  /** Les étapes se suivent dans l'ordre, même si les messages arrivent vite. */
  function then(mine: Call, work: () => Promise<void>) {
    mine.ready = (mine.ready ?? Promise.resolve()).then(work).catch((error) => {
      if (call !== mine) return;
      console.warn("Appel :", error);
      hangUp("L'appel n'a pas pu se connecter");
    });
  }

  function event({ id, state, user, pass, sdp }: CallEvent) {
    if (state === "ring") {
      const who = friend(user!);
      if (call || !who) return;
      call = { id, who, caller: false, mine: false, since: 0 };
      $("#ring-name").textContent = who.name;
      paint($("#ring-face"), who);
      showRing(true);
      startBell(true);
      call.timer = window.setTimeout(() => finish(""), RING_FOR + 5000);
      if (!document.hasFocus()) void getCurrentWindow().requestUserAttention(UserAttentionType.Critical);
      notify(who.id, who.name, "t'appelle", true);
      return update();
    }
    const mine = call;
    if (!mine || mine.id !== id) return;
    if (state === "ended") finish(mine.since || !mine.caller ? "Appel terminé" : "Appel refusé");
    else if (state === "answered" && !mine.mine) finish("");
    else if (state === "active" && mine.mine) {
      stopBell();
      clearTimeout(mine.timer);
      show("Connexion…");
      mine.timer = window.setTimeout(() => hangUp("L'appel n'a pas pu se connecter"), 20_000);
      then(mine, () => connect(mine, pass!));
    } else if (state === "signal" && mine.mine) then(mine, () => signal(mine, sdp!));
  }

  $("#ring-yes").addEventListener("click", accept);
  $("#ring-no").addEventListener("click", () => hangUp());
  $("#hang-up").addEventListener("click", () => hangUp());
  mute.addEventListener("click", () => setMute(mute.getAttribute("aria-pressed") !== "true"));
  $("#call-settings").addEventListener("click", () => $("[data-view=settings]").click());

  // Choix changés dans Paramètres pendant un appel
  changed.addEventListener("volume", () => (sound.volume = loudness()));
  changed.addEventListener("speaker", () => void route(sound));
  changed.addEventListener("mic", async () => {
    const mine = call;
    if (!mine?.mic) return;
    try {
      const mic = await openMic();
      if (call !== mine) return mic.getTracks().forEach((track) => track.stop());
      mine.mic.getTracks().forEach((track) => track.stop());
      mine.mic = mic;
      setMute(mute.getAttribute("aria-pressed") === "true");
      await mine.web?.getSenders()[0]?.replaceTrack(mic.getAudioTracks()[0]);
    } catch (error) {
      $("#voice-note").textContent = String(error);
    }
  });

  return { start, event, busy: () => call !== null, cut: () => finish("Serveur injoignable") };
}
