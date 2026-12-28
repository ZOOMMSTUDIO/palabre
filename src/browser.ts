// L'interface du navigateur : onglets, barre d'adresse, accueil et favoris.
// Les pages elles-mêmes sont gérées par l'appli (src-tauri/src/tabs.rs), et posées par-dessus « #view-page ».
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Tab = { id: number; url: string; title: string; icon: string; loading: boolean; back: boolean; forward: boolean; blocked: number };
type State = { tabs: Tab[]; active: number; full: boolean };
type Site = { url: string; title: string; icon: string };

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const browse = (name: string, data: object = {}) =>
  invoke("browse", { action: { do: name, ...data } }).catch((error) => console.error(name, error));

let state: State = { tabs: [], active: 0, full: false };
let settings = false;
const current = () => state.tabs.find((tab) => tab.id === state.active);

function load<T>(key: string, fallback: T): T {
  try {
    return (JSON.parse(localStorage.getItem(key)!) as T) ?? fallback;
  } catch {
    return fallback;
  }
}

// Moteur de recherche
const engine = $<HTMLSelectElement>("#engine");
engine.value = localStorage.getItem("engine") ?? "brave";
if (!engine.value) engine.value = "brave";
const searchBox = $<HTMLFormElement>("#search").elements.namedItem("text") as HTMLInputElement;
function showEngine() {
  searchBox.placeholder = `Chercher avec ${engine.selectedOptions[0].text}, ou taper une adresse`;
  searchBox.setAttribute("aria-label", searchBox.placeholder);
}
showEngine();
engine.addEventListener("change", () => {
  localStorage.setItem("engine", engine.value);
  showEngine();
});
function go(text: string) {
  if (!text.trim()) return;
  settings = false;
  void browse("go", { text, engine: engine.value });
}

// Quelle page montrer, et où poser le site
let shownView = "";
let shownLayout = "";
function showView() {
  const tab = current();
  const view = settings ? "settings" : tab?.url ? "page" : "home";
  if (view !== shownView) {
    const before = shownView;
    shownView = view;
    for (const name of ["home", "settings", "page"]) {
      const section = $(`#view-${name}`);
      section.classList.toggle("active", name === view);
      section.inert = name !== view;
      const button = document.querySelector(`[data-view=${name}]`);
      if (name === view) button?.setAttribute("aria-current", "page");
      else button?.removeAttribute("aria-current");
    }
    $("#dock").hidden = view === "page";
    $("#bar").hidden = !tab?.url;
    if (view === "home" && before) typeIn(searchBox);
  }
  $("#bar").hidden = !tab?.url;
  $("#open-settings").setAttribute("aria-pressed", String(settings));
  place();
}
function place() {
  const layout = { top: $("#main").getBoundingClientRect().top, side: 6, bottom: 6, visible: shownView === "page" };
  const key = JSON.stringify(layout);
  if (key === shownLayout) return;
  shownLayout = key;
  void browse("layout", { layout });
}
new ResizeObserver(place).observe($("#main"));

/** Le clavier est peut-être dans un site : il faut le reprendre avant d'écrire ici. */
async function typeIn(input: HTMLInputElement) {
  await invoke("focus_ui").catch(() => {});
  input.focus();
  input.select();
}

// Onglets
const strip = $("#tabs");
const drawn = new Map<number, HTMLElement>();
function label(tab: Tab) {
  return tab.url ? tab.title || tab.url : "Nouvel onglet";
}
function makeTab(id: number) {
  const box = document.createElement("div");
  box.className = "tab";
  box.setAttribute("role", "tab");
  box.tabIndex = 0;
  const icon = document.createElement("span");
  icon.className = "icon";
  const title = document.createElement("span");
  title.className = "title";
  const close = document.createElement("button");
  close.type = "button";
  close.className = "close-tab";
  close.innerHTML = '<svg viewBox="0 0 12 12"><path d="M3.500 3.500l5 5M8.500 3.500l-5 5" /></svg>';
  close.addEventListener("click", (event) => {
    event.stopPropagation();
    void browse("close", { id });
  });
  box.append(icon, title, close);
  const open = () => {
    settings = false;
    void browse("show", { id });
  };
  box.addEventListener("click", open);
  box.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && event.target === box) open();
  });
  // Clic avec la molette : fermer
  box.addEventListener("mousedown", (event) => event.button === 1 && event.preventDefault());
  box.addEventListener("auxclick", (event) => event.button === 1 && void browse("close", { id }));
  return box;
}
/** L'icône du site, ou sa première lettre. */
function paint(place: HTMLElement, { icon, title, url }: Site) {
  if (place.dataset.icon === icon && (icon || place.dataset.title === title)) return;
  place.dataset.icon = icon;
  place.dataset.title = title;
  if (icon) {
    const image = document.createElement("img");
    image.alt = "";
    image.src = icon;
    place.replaceChildren(image);
  } else place.textContent = url ? ([...site(url)][0] ?? "").toUpperCase() : "";
}
function showTabs() {
  for (const [id, box] of drawn) {
    if (state.tabs.some((tab) => tab.id === id)) continue;
    box.remove();
    drawn.delete(id);
  }
  state.tabs.forEach((tab, index) => {
    let box = drawn.get(tab.id);
    if (!box) {
      box = makeTab(tab.id);
      drawn.set(tab.id, box);
    }
    if (strip.children[index] !== box) strip.insertBefore(box, strip.children[index] ?? null);
    const text = label(tab);
    box.title = text;
    box.querySelector(".title")!.textContent = text;
    box.querySelector(".close-tab")!.setAttribute("aria-label", `Fermer ${text}`);
    box.classList.toggle("loading", tab.loading);
    const active = tab.id === state.active;
    if (active && box.getAttribute("aria-selected") !== "true") requestAnimationFrame(() => box.scrollIntoView({ block: "nearest", inline: "nearest" }));
    box.setAttribute("aria-selected", String(active));
    paint(box.querySelector(".icon")!, tab);
  });
}

// Bouclier : allumé partout, sauf sur les sites où on l'a coupé
let shieldOn = localStorage.getItem("shield") !== "off";
const allowed = new Set(load<string[]>("shield-allowed", []));
const sendShield = () => browse("shield", { on: shieldOn, allowed: [...allowed] });
for (const choice of document.querySelectorAll<HTMLInputElement>("#shield-choice input")) {
  choice.checked = (choice.value === "on") === shieldOn;
  choice.addEventListener("change", () => {
    shieldOn = choice.value === "on";
    localStorage.setItem("shield", choice.value);
    void sendShield();
    showBar();
  });
}
$("#shield").addEventListener("click", async () => {
  const tab = current();
  if (!tab?.url) return;
  if (!shieldOn) return openSettings(true);
  const name = site(tab.url);
  if (!allowed.delete(name)) allowed.add(name);
  localStorage.setItem("shield-allowed", JSON.stringify([...allowed]));
  await sendShield();
  await browse("reload");
});
function showShield(tab: Tab) {
  const on = shieldOn && !allowed.has(site(tab.url));
  const button = $("#shield");
  button.setAttribute("aria-pressed", String(on));
  button.title = !shieldOn
    ? "Le bloqueur est désactivé : ouvrir les paramètres"
    : on
      ? `${tab.blocked} pubs et pisteurs bloqués. Cliquer pour couper le bloqueur sur ce site`
      : "Bloqueur coupé sur ce site. Cliquer pour le remettre";
  button.setAttribute("aria-label", button.title);
  $("#blocked").textContent = on && tab.blocked ? (tab.blocked > 999 ? "999+" : String(tab.blocked)) : "";
}

// Barre d'adresse
const address = $<HTMLFormElement>("#address");
const addressBox = address.elements.namedItem("text") as HTMLInputElement;
function site(url: string) {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return url;
  }
}
function showBar() {
  const tab = current();
  if (!tab?.url) return;
  $<HTMLButtonElement>("#back").disabled = !tab.back;
  $<HTMLButtonElement>("#forward").disabled = !tab.forward;
  const reload = $("#reload");
  reload.classList.toggle("loading", tab.loading);
  reload.title = tab.loading ? "Arrêter" : "Recharger (Ctrl+R)";
  reload.setAttribute("aria-label", tab.loading ? "Arrêter" : "Recharger");
  if (document.activeElement !== addressBox) addressBox.value = tab.url;
  // Le nom du site ressort : c'est lui qui dit chez qui on est vraiment
  const name = document.createElement("b");
  let rest = "";
  try {
    const url = new URL(tab.url);
    name.textContent = url.host || tab.url;
    rest = url.host ? url.pathname + url.search : "";
  } catch {
    name.textContent = tab.url;
  }
  $("#shown").replaceChildren(name, rest === "/" ? "" : rest);
  showShield(tab);
  $("#unsafe").hidden = !tab.url.startsWith("http:");
  const kept = favorites.some(({ url }) => url === tab.url);
  const star = $("#star");
  star.setAttribute("aria-pressed", String(kept));
  star.title = kept ? "Enlever des favoris (Ctrl+D)" : "Ajouter aux favoris (Ctrl+D)";
  star.setAttribute("aria-label", kept ? "Enlever des favoris" : "Ajouter aux favoris");
}
address.addEventListener("submit", (event) => {
  event.preventDefault();
  const text = addressBox.value;
  addressBox.blur();
  go(text);
});
addressBox.addEventListener("focus", () => setTimeout(() => addressBox.select()));
addressBox.addEventListener("blur", showBar);
addressBox.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  addressBox.blur();
  void browse("show", { id: state.active });
});
$("#search").addEventListener("submit", (event) => {
  event.preventDefault();
  go(searchBox.value);
  searchBox.value = "";
});
$("#back").addEventListener("click", () => browse("back"));
$("#forward").addEventListener("click", () => browse("forward"));
const reload = () => browse(current()?.loading ? "stop" : "reload");
$("#reload").addEventListener("click", reload);
$("#new-tab").addEventListener("click", newTab);
$("#go-home").addEventListener("click", home);
$("#bar-fullscreen").addEventListener("click", () => $("#fullscreen").click());
$("#open-settings").addEventListener("click", () => openSettings(!settings));
$("#bar-update").addEventListener("click", () => openSettings(true));
$("[data-view=home]").addEventListener("click", () => (current()?.url && settings ? openSettings(false) : home()));
$("[data-view=settings]").addEventListener("click", () => openSettings(true));
function openSettings(next: boolean) {
  settings = next;
  showView();
}
function newTab() {
  settings = false;
  void browse("new");
}
function home() {
  settings = false;
  if (current()?.url) void browse("home");
  else showView();
}

// Favoris
const favorites = load<Site[]>("favorites", []);
const smallIcon = (icon: string) => (icon.length < 24_000 ? icon : "");
function keepFavorites() {
  localStorage.setItem("favorites", JSON.stringify(favorites));
  showFavorites();
  showBar();
}
function toggleFavorite() {
  const tab = current();
  if (!tab?.url) return;
  const at = favorites.findIndex(({ url }) => url === tab.url);
  if (at >= 0) favorites.splice(at, 1);
  else favorites.push({ url: tab.url, title: tab.title, icon: smallIcon(tab.icon) });
  keepFavorites();
}
$("#star").addEventListener("click", toggleFavorite);
function showFavorites() {
  $("#no-favorites").hidden = favorites.length > 0;
  $("#favorites").replaceChildren(
    ...favorites.map((favorite) => {
      const box = document.createElement("div");
      box.className = "favorite";
      const open = document.createElement("button");
      open.type = "button";
      open.title = favorite.title || favorite.url;
      const icon = document.createElement("span");
      icon.className = "icon";
      paint(icon, favorite);
      const name = document.createElement("span");
      name.className = "title";
      name.textContent = favorite.title || site(favorite.url);
      open.append(icon, name);
      open.addEventListener("click", () => go(favorite.url));
      const drop = document.createElement("button");
      drop.type = "button";
      drop.className = "close-tab";
      drop.title = "Enlever";
      drop.setAttribute("aria-label", `Enlever ${name.textContent} des favoris`);
      drop.innerHTML = '<svg viewBox="0 0 12 12"><path d="M3.500 3.500l5 5M8.500 3.500l-5 5" /></svg>';
      drop.addEventListener("click", () => {
        favorites.splice(favorites.indexOf(favorite), 1);
        keepFavorites();
      });
      box.append(open, drop);
      return box;
    }),
  );
}
showFavorites();

// Raccourcis : les mêmes depuis une page (envoyés par l'appli) et depuis l'interface
function shortcut(key: string, shift: boolean) {
  const { tabs, active } = state;
  const at = tabs.findIndex((tab) => tab.id === active);
  if (key === "t") shift ? void browse("reopen") : newTab();
  else if (key === "w") void browse("close", { id: active });
  else if (key === "l") void typeIn(current()?.url && !settings ? addressBox : searchBox);
  else if (key === "d") toggleFavorite();
  else if (key === "F11") $("#fullscreen").click();
  else if (key === "Tab") void browse("show", { id: tabs[(at + (shift ? tabs.length - 1 : 1)) % tabs.length].id });
  else if (/^[1-9]$/.test(key)) {
    const tab = key === "9" ? tabs.at(-1) : tabs[Number(key) - 1];
    if (tab) void browse("show", { id: tab.id });
  } else return false;
  if (key !== "l" && key !== "d" && key !== "F11") settings = false;
  return true;
}
window.addEventListener("keydown", (event) => {
  // Recharger l'interface à la place du site n'aurait aucun sens
  const again = event.key === "F5" || (event.ctrlKey && event.key.toLowerCase() === "r");
  if (again) {
    event.preventDefault();
    if (current()?.url) void reload();
  } else if (event.key === "F11" || (event.ctrlKey && !event.altKey)) {
    const key = event.code.startsWith("Digit") ? event.code.slice(5) : event.key.length === 1 ? event.key.toLowerCase() : event.key;
    if (shortcut(key, event.shiftKey)) event.preventDefault();
  } else if (event.key === "Escape" && settings) openSettings(false);
});

// Les onglets ouverts sont gardés pour la prochaine fois
let saving = 0;
function keepSession() {
  clearTimeout(saving);
  saving = window.setTimeout(() => {
    const open = state.tabs.filter(({ url }) => /^https?:/.test(url));
    localStorage.setItem("session", JSON.stringify(open.map(({ url, title, icon }) => ({ url, title, icon: smallIcon(icon) }))));
  }, 400);
}

let ready = false;
await listen<State>("tabs", ({ payload }) => {
  state = payload;
  showTabs();
  showView();
  showBar();
  if (ready) keepSession();
});
await listen<{ key: string; shift: boolean }>("shortcut", ({ payload }) => shortcut(payload.key, payload.shift));
await listen<{ ready: boolean; updated: number }>("shield", ({ payload }) => {
  $("#shield-status").textContent = payload.ready
    ? `Listes à jour du ${new Date(payload.updated * 1000).toLocaleDateString("fr-FR", { day: "numeric", month: "long" })}.`
    : "Les listes se téléchargent : le blocage commence juste après.";
});
await sendShield();
await browse("state");
const before = load<Site[]>("session", []);
await browse("restore", { tabs: before });
ready = true;
searchBox.focus();
