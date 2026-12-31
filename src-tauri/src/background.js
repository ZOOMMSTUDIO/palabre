// Une vidéo qui joue avec le son continue quand on change d'onglet : le site ne sait pas qu'on est parti.
// Sans rien qui joue, le site est prévenu comme d'habitude et peut se reposer.
(() => {
  const known = new WeakSet(), media = [];
  addEventListener("playing", ({ target }) => {
    if (!(target instanceof HTMLMediaElement) || known.has(target)) return;
    known.add(target);
    media.push(new WeakRef(target));
  }, true);
  const heard = () => media.some((one) => {
    const it = one.deref();
    return it && !it.paused && !it.ended && !it.muted && it.volume > 0;
  });
  const read = (name) => Object.getOwnPropertyDescriptor(Document.prototype, name).get;
  const hidden = read("hidden"), state = read("visibilityState");
  let held = false;
  const change = (name, get) => Object.defineProperty(document, name, { configurable: true, enumerable: true, get });
  change("hidden", () => !held && hidden.call(document));
  change("visibilityState", () => (held ? "visible" : state.call(document)));
  // Sur la fenêtre et en premier : avant tout ce que le site écoute
  addEventListener("visibilitychange", (event) => {
    const gone = hidden.call(document);
    if (!held && !(gone && heard())) return;
    held = gone;
    event.stopImmediatePropagation();
  }, true);
})();
