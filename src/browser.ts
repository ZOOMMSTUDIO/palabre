// L'interface du navigateur : onglets, barre d'adresse, accueil et favoris.
// Les pages elles-mêmes sont gérées par l'appli (src-tauri/src/tabs.rs), et posées par-dessus « #view-page ».
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { suggestions, type Sources } from "./suggest";

type Tab = { id: number; url: string; title: string; icon: string; loading: boolean; private: boolean; sound: "" | "on" | "off"; back: boolean; forward: boolean; blocked: number };
type State = { tabs: Tab[]; active: number; full: boolean; mini: number | null };
type Site = { url: string; title: string; icon: string };

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const browse = (name: string, data: object = {}) =>
  invoke("browse", { action: { do: name, ...data } }).catch((error) => console.error(name, error));

let state: State = { tabs: [], active: 0, full: false, mini: null };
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

/** Un interrupteur à deux choix, gardé d'un lancement à l'autre. */
function choice(id: string, key: string, first: boolean, changed: (on: boolean) => void) {
  const on = (localStorage.getItem(key) ?? (first ? "on" : "off")) === "on";
  for (const input of document.querySelectorAll<HTMLInputElement>(`#${id} input`)) {
    input.checked = (input.value === "on") === on;
    input.addEventListener("change", () => {
      localStorage.setItem(key, input.value);
      changed(input.value === "on");
    });
  }
  changed(on);
}

// Idées de recherche : ce qui est tapé part chez le moteur, donc seulement si la personne le veut
let ideasOn = false;
choice("ideas-choice", "ideas", false, (on) => (ideasOn = on));
function showIdeas() {
  const name = engine.selectedOptions[0].text;
  $("#ideas-note").textContent =
    engine.value === "qwant"
      ? "Qwant ne les propose pas ici."
      : `Si c'est activé, ce que tu tapes est envoyé à ${name} au fur et à mesure. Les adresses restent sur ton PC.`;
}
showIdeas();
engine.addEventListener("change", showIdeas);

// Mots de passe : gardés et remplis par le moteur web, sur ce PC
choice("passwords-choice", "passwords", true, (on) => void browse("passwords", { on }));
const forget = $("#forget");
let sure = 0;
forget.addEventListener("click", () => {
  if (!sure) {
    forget.textContent = "Tout effacer, vraiment ?";
    forget.classList.add("danger");
    sure = window.setTimeout(calm, 4000);
    return;
  }
  calm();
  void browse("forgetPasswords");
});
function calm() {
  clearTimeout(sure);
  sure = 0;
  forget.textContent = "Effacer les mots de passe";
  forget.classList.remove("danger");
}
void listen<boolean>("forgotten", ({ payload }) => {
  $("#passwords-note").textContent = payload ? "Tous les mots de passe gardés par Palabre sont effacés." : "Impossible de les effacer. Réessaie.";
});

// Navigateur par défaut : c'est Windows qui demande, et la personne qui choisit
$("#default").addEventListener("click", () => browse("default", { ask: true }));
void listen<boolean>("default", ({ payload }) => {
  $("#default-note").textContent = payload
    ? "C'est fait : les liens de tes autres applis s'ouvrent dans Palabre."
    : "Windows va s'ouvrir : clique sur « Définir par défaut », en haut de la page.";
  $("#default").hidden = payload;
});
window.addEventListener("focus", () => settings && void browse("default", { ask: false }));
// Un lien cliqué dans une autre appli
void listen("outside", () => (settings = false));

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
  // La vidéo est dans le mini-lecteur : ici, on dit où elle est
  $("#away").hidden = !tab || state.mini !== tab.id;
  document.documentElement.classList.toggle("private", !!tab?.private);
  $("#private-note").hidden = !tab?.private;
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
  return tab.url ? tab.title || tab.url : tab.private ? "Onglet privé" : "Nouvel onglet";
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
  // Le son : un clic met la vidéo en pause, un autre la relance
  const sound = document.createElement("button");
  sound.type = "button";
  sound.className = "sound";
  sound.innerHTML = '<svg viewBox="0 0 16 16"><path d="M2.500 6.200v3.600h2.300L8 12.500v-9L4.800 6.200z" /><path class="wave" d="M10.200 5.800a3 3 0 0 1 0 4.400M12 4a5.500 5.500 0 0 1 0 8" /><path class="cross" d="M10.300 6.200l3.600 3.600M13.900 6.200l-3.600 3.600" /></svg>';
  sound.addEventListener("click", (event) => {
    event.stopPropagation();
    void browse("sound", { id });
  });
  box.append(icon, title, sound, close);
  const open = () => {
    settings = false;
    void browse("show", { id });
  };
  box.addEventListener("click", () => {
    if (!dragged) open();
  });
  box.addEventListener("pointerdown", (event) => grab(event, id, box));
  box.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && event.target === box) open();
  });
  // Clic avec la molette : fermer
  box.addEventListener("mousedown", (event) => event.button === 1 && event.preventDefault());
  box.addEventListener("auxclick", (event) => event.button === 1 && void browse("close", { id }));
  return box;
}
/** Attraper un onglet : il suit la souris, les autres s'écartent, puis il se pose avec un petit rebond. */
let dragged = false;
function grab(down: PointerEvent, id: number, box: HTMLElement) {
  dragged = false;
  if (down.button !== 0 || (down.target as Element).closest(".close-tab, .sound")) return;
  const boxes = state.tabs.map((tab) => drawn.get(tab.id)!);
  const places = boxes.map((one) => ({ left: one.offsetLeft - boxes[0].offsetLeft, width: one.offsetWidth }));
  const from = boxes.indexOf(box);
  const step = places[from].width + 5;
  const scroll = strip.scrollLeft;
  let to = from;
  const move = (event: PointerEvent) => {
    const far = event.clientX - down.clientX;
    if (!dragged) {
      if (Math.abs(far) < 6) return;
      dragged = true;
      box.setPointerCapture(down.pointerId);
      strip.classList.add("moving");
      box.classList.add("held");
    }
    const last = places[places.length - 1];
    const x = Math.max(-places[from].left, Math.min(far + strip.scrollLeft - scroll, last.left + last.width - places[from].left - places[from].width));
    box.style.transform = `translateX(${x}px)`;
    const middle = places[from].left + x + places[from].width / 2;
    to = places.filter(({ left, width }, index) => index !== from && left + width / 2 < middle).length;
    boxes.forEach((one, index) => {
      if (one === box) return;
      const shift = index > from && index <= to ? -step : index < from && index >= to ? step : 0;
      one.style.transform = shift ? `translateX(${shift}px)` : "";
    });
  };
  const drop = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", drop);
    window.removeEventListener("pointercancel", drop);
    if (!dragged) return;
    const before = box.getBoundingClientRect().left;
    strip.classList.remove("moving");
    boxes.forEach((one) => (one.style.transform = ""));
    // Un onglet a pu s'ouvrir ou se fermer pendant ce temps
    const at = state.tabs.findIndex((tab) => tab.id === id);
    if (at >= 0) {
      state.tabs.splice(to, 0, ...state.tabs.splice(at, 1));
      showTabs();
      void browse("move", { id, to });
    }
    const gap = before - box.getBoundingClientRect().left;
    const landing = box.animate([{ transform: `translateX(${gap}px)` }, { transform: "none" }], { duration: 380, easing: "cubic-bezier(0.22, 1.4, 0.36, 1)" });
    landing.onfinish = () => box.classList.remove("held");
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", drop);
  window.addEventListener("pointercancel", drop);
}

/** Entre deux vidéos le son s'arrête un instant : le bouton attend un peu avant de partir. */
const quiet = new Map<number, number>();
function showSound(box: HTMLElement, { id, sound }: Tab) {
  const button = box.querySelector<HTMLElement>(".sound")!;
  if (sound) {
    clearTimeout(quiet.get(id));
    quiet.delete(id);
    box.dataset.sound = sound;
    button.title = sound === "on" ? "Mettre en pause" : "Reprendre";
    button.setAttribute("aria-label", `${button.title} : ${box.title}`);
  } else if (box.dataset.sound && !quiet.has(id)) {
    quiet.set(id, window.setTimeout(() => {
      quiet.delete(id);
      delete box.dataset.sound;
    }, 1500));
  }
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
    box.classList.toggle("private", tab.private);
    showSound(box, tab);
    const active = tab.id === state.active;
    if (active && box.getAttribute("aria-selected") !== "true") requestAnimationFrame(() => box.scrollIntoView({ block: "nearest", inline: "nearest" }));
    box.setAttribute("aria-selected", String(active));
    paint(box.querySelector(".icon")!, tab);
  });
}

// Bouclier : allumé partout, sauf sur les sites où on l'a coupé
let shieldOn = localStorage.getItem("shield") !== "off";
const allowed = new Set(load<string[]>("shield-allowed", []));
let cookiesOn = true;
const sendShield = () => browse("shield", { on: shieldOn, cookies: cookiesOn, allowed: [...allowed] });
for (const choice of document.querySelectorAll<HTMLInputElement>("#shield-choice input")) {
  choice.checked = (choice.value === "on") === shieldOn;
  choice.addEventListener("change", () => {
    shieldOn = choice.value === "on";
    localStorage.setItem("shield", choice.value);
    void sendShield();
    showBar();
  });
}
choice("cookies-choice", "cookies", true, (on) => {
  cookiesOn = on;
  void sendShield();
});
$("#shield").addEventListener("click", async () => {
  const tab = current();
  if (!tab?.url) return;
  if (!shieldOn && !cookiesOn) return openSettings(true);
  const name = site(tab.url);
  if (!allowed.delete(name)) allowed.add(name);
  localStorage.setItem("shield-allowed", JSON.stringify([...allowed]));
  await sendShield();
  await browse("reload");
});
function showShield(tab: Tab) {
  const on = (shieldOn || cookiesOn) && !allowed.has(site(tab.url));
  const button = $("#shield");
  button.setAttribute("aria-pressed", String(on));
  button.title = !shieldOn && !cookiesOn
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
  const mini = $("#mini");
  const out = state.mini === tab.id;
  mini.hidden = !out && drawn.get(tab.id)?.dataset.sound === undefined;
  mini.setAttribute("aria-pressed", String(out));
  mini.title = out ? "Ramener la vidéo ici" : "Mettre la vidéo dans le mini-lecteur";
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
// Avant les autres touches de la barre : Échap ferme d'abord les propositions
const sources: Sources = {
  tabs: () => state.tabs.filter(({ id, url }) => url && id !== state.active),
  favorites: () => favorites,
  ideas: () => (ideasOn && engine.value !== "qwant" && !current()?.private ? engine.value : ""),
  choose(choice) {
    searchBox.value = "";
    settings = false;
    if (choice.kind === "tab") void browse("show", { id: choice.id });
    else go(choice.kind === "idea" ? choice.title : choice.url);
  },
};
suggestions(addressBox, address, sources);
suggestions(searchBox, $("#search"), sources);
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
$("#new-tab").addEventListener("click", () => newTab());
$("#new-private").addEventListener("click", () => newTab(true));
$("#mini").addEventListener("click", () => browse("mini"));
$("#bring-back").addEventListener("click", () => browse("show", { id: state.active }));
void listen("noVideo", () => {
  const button = $("#mini");
  button.title = "Pas de vidéo à sortir sur cette page";
  button.animate([{ transform: "none" }, { transform: "translateX(-4px)" }, { transform: "translateX(4px)" }, { transform: "translateX(-2px)" }, { transform: "none" }], 320);
});
$("#go-home").addEventListener("click", home);
$("#open-settings").addEventListener("click", () => openSettings(!settings));
$("#bar-update").addEventListener("click", () => openSettings(true));
$("[data-view=home]").addEventListener("click", () => (current()?.url && settings ? openSettings(false) : home()));
$("[data-view=settings]").addEventListener("click", () => openSettings(true));
function openSettings(next: boolean) {
  settings = next;
  if (next) void browse("default", { ask: false });
  showView();
}
function newTab(hidden = false) {
  settings = false;
  void browse("new", { private: hidden });
}
function home() {
  settings = false;
  if (current()?.url) void browse("home");
  else showView();
}

// Recherche dans la page : la loupe se déroule en champ
const finder = $<HTMLFormElement>("#find");
const findBox = finder.elements.namedItem("text") as HTMLInputElement;
let findTab = 0;
let findTimer = 0;
function openFind() {
  if (!current()?.url || settings) return;
  if (!findTab) {
    findTab = state.active;
    finder.classList.add("open");
    $("#find-open").setAttribute("aria-expanded", "true");
    startFind();
  }
  void typeIn(findBox);
}
function closeFind(back = true) {
  if (!findTab) return;
  clearTimeout(findTimer);
  findTab = 0;
  finder.classList.remove("open", "none");
  $("#find-open").setAttribute("aria-expanded", "false");
  $("#found").textContent = "";
  findBox.blur();
  void browse("findStop");
  // Le clavier revient à la page
  if (back) void browse("show", { id: state.active });
}
function startFind() {
  clearTimeout(findTimer);
  finder.classList.remove("none");
  if (findBox.value) void browse("find", { text: findBox.value });
  else {
    $("#found").textContent = "";
    void browse("findStop");
  }
}
const findNext = (back: boolean) => (findTab ? void (findBox.value && browse("findNext", { back })) : openFind());
$("#find-open").addEventListener("click", () => (findTab ? closeFind() : openFind()));
$("#find-back").addEventListener("click", () => findNext(true));
$("#find-next").addEventListener("click", () => findNext(false));
findBox.addEventListener("input", () => {
  clearTimeout(findTimer);
  findTimer = window.setTimeout(startFind, 150);
});
finder.addEventListener("submit", (event) => event.preventDefault());
findBox.addEventListener("keydown", (event) => {
  if (event.key === "Enter") findNext(event.shiftKey);
  else if (event.key === "Escape") closeFind();
});
void listen<{ at: number; count: number }>("found", ({ payload: { at, count } }) => {
  if (!findTab || !findBox.value) return;
  finder.classList.toggle("none", count < 1);
  $("#found").textContent = count > 0 ? `${Math.max(at, 1)}/${count}` : "0";
});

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
  else {
    favorites.push({ url: tab.url, title: tab.title, icon: smallIcon(tab.icon) });
    // On montre où il est arrivé
    favoritePage = pageCount() - 1;
  }
  keepFavorites();
}
$("#star").addEventListener("click", toggleFavorite);
const PER_PAGE = 5;
const pages = $("#pages");
const dots = $("#dots");
let favoritePage = 0;
const pageCount = () => Math.max(1, Math.ceil(favorites.length / PER_PAGE));
function showFavorites() {
  $("#no-favorites").hidden = favorites.length > 0;
  const boxes = favorites.map((favorite) => {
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
  });
  const count = pageCount();
  pages.replaceChildren(
    ...Array.from({ length: count }, (_, page) => {
      const box = document.createElement("div");
      box.className = "page-of-favorites";
      box.append(...boxes.slice(page * PER_PAGE, (page + 1) * PER_PAGE));
      return box;
    }),
  );
  dots.hidden = count < 2;
  const pill = document.createElement("span");
  pill.className = "pill";
  dots.replaceChildren(
    pill,
    ...Array.from({ length: count }, (_, page) => {
      const dot = document.createElement("button");
      dot.type = "button";
      dot.setAttribute("aria-label", `Favoris, page ${page + 1}`);
      dot.addEventListener("click", () => showFavoritePage(page));
      return dot;
    }),
  );
  showFavoritePage(favoritePage);
}
/** Glisse jusqu'à une page. Sur la pastille, l'avant part d'abord et l'arrière rattrape. */
function showFavoritePage(next: number) {
  const page = Math.max(0, Math.min(next, pageCount() - 1));
  dots.classList.toggle("backward", page < favoritePage);
  favoritePage = page;
  pages.style.transform = `translateX(${-100 * page}%)`;
  dots.style.setProperty("--page", String(page));
  dots.style.setProperty("--after", String(pageCount() - 1 - page));
  [...pages.children].forEach((box, index) => ((box as HTMLElement).inert = index !== page));
  dots.querySelectorAll("button").forEach((dot, index) => dot.setAttribute("aria-current", String(index === page)));
}
// Glisser à la souris, ou tourner la molette
const favoritesBox = $("#favorites");
let swiped = false;
favoritesBox.addEventListener("pointerdown", (down) => {
  swiped = false;
  if (down.button !== 0 || pageCount() < 2) return;
  const width = favoritesBox.clientWidth;
  let far = 0;
  const move = (event: PointerEvent) => {
    far = event.clientX - down.clientX;
    if (!swiped) {
      if (Math.abs(far) < 6) return;
      swiped = true;
      favoritesBox.setPointerCapture(down.pointerId);
      pages.classList.add("held");
    }
    // Au bord, ça résiste
    const edge = (favoritePage === 0 && far > 0) || (favoritePage === pageCount() - 1 && far < 0);
    pages.style.transform = `translateX(calc(${-100 * favoritePage}% + ${edge ? far / 4 : far}px))`;
  };
  const drop = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", drop);
    window.removeEventListener("pointercancel", drop);
    if (!swiped) return;
    setTimeout(() => (swiped = false));
    pages.classList.remove("held");
    showFavoritePage(favoritePage + (far < -width / 6 ? 1 : far > width / 6 ? -1 : 0));
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", drop);
  window.addEventListener("pointercancel", drop);
});
favoritesBox.addEventListener(
  "click",
  (event) => {
    if (swiped) event.stopPropagation();
  },
  true,
);
let wheeled = 0;
favoritesBox.addEventListener(
  "wheel",
  (event) => {
    const far = event.deltaX || event.deltaY;
    if (Math.abs(far) < 8 || pageCount() < 2 || performance.now() - wheeled < 350) return;
    wheeled = performance.now();
    showFavoritePage(favoritePage + Math.sign(far));
  },
  { passive: true },
);
showFavorites();

// Téléchargements : l'anneau du bouton avance, le détail est dans la petite fenêtre
const downloadsButton = $("#downloads");
function openDownloads(focus: boolean) {
  downloadsButton.hidden = false;
  const { right, bottom } = downloadsButton.getBoundingClientRect();
  void browse("downloads", { right, top: bottom + 8, focus });
}
downloadsButton.addEventListener("click", () => openDownloads(true));
type Download = { received: number; total: number; state: string };
await listen<Download[]>("downloads", ({ payload }) => {
  const running = payload.filter(({ state }) => state === "running" || state === "paused");
  downloadsButton.hidden = !payload.length;
  downloadsButton.classList.toggle("busy", running.length > 0);
  const total = running.reduce((sum, { total }) => sum + Math.max(total, 0), 0);
  const received = running.reduce((sum, { received }) => sum + received, 0);
  downloadsButton.style.setProperty("--part", String(total ? Math.min(received / total, 1) : 0.25));
});
await listen("download", () => {
  downloadsButton.hidden = false;
  downloadsButton.animate([{ transform: "none" }, { transform: "scale(1.35)", offset: 0.35 }, { transform: "none" }], { duration: 520, easing: "cubic-bezier(0.22, 1.4, 0.36, 1)" });
  if (!state.full) openDownloads(false);
});

// Raccourcis : les mêmes depuis une page (envoyés par l'appli) et depuis l'interface
function shortcut(key: string, shift: boolean) {
  const { tabs, active } = state;
  const at = tabs.findIndex((tab) => tab.id === active);
  if (key === "t") shift ? void browse("reopen") : newTab();
  else if (key === "n" && shift) newTab(true);
  else if (key === "w") void browse("close", { id: active });
  else if (key === "l") void typeIn(current()?.url && !settings ? addressBox : searchBox);
  else if (key === "d") toggleFavorite();
  else if (key === "j") openDownloads(true);
  else if (key === "f") openFind();
  else if (key === "g" || key === "F3") findNext(shift);
  else if (key === "F11") $("#bar-fullscreen").click();
  else if (key === "Tab") void browse("show", { id: tabs[(at + (shift ? tabs.length - 1 : 1)) % tabs.length].id });
  else if (/^[1-9]$/.test(key)) {
    const tab = key === "9" ? tabs.at(-1) : tabs[Number(key) - 1];
    if (tab) void browse("show", { id: tab.id });
  } else return false;
  if (!["l", "d", "j", "f", "g", "F3", "F11"].includes(key)) settings = false;
  return true;
}
window.addEventListener("keydown", (event) => {
  // Recharger l'interface à la place du site n'aurait aucun sens
  const again = event.key === "F5" || (event.ctrlKey && event.key.toLowerCase() === "r");
  if (again) {
    event.preventDefault();
    if (current()?.url) void reload();
  } else if (event.key === "F11" || event.key === "F3" || (event.ctrlKey && !event.altKey)) {
    const key = event.code.startsWith("Digit") ? event.code.slice(5) : event.key.length === 1 ? event.key.toLowerCase() : event.key;
    if (shortcut(key, event.shiftKey)) event.preventDefault();
  } else if (event.key === "Escape" && settings) openSettings(false);
});

// Les onglets ouverts sont gardés pour la prochaine fois
let saving = 0;
function keepSession() {
  clearTimeout(saving);
  saving = window.setTimeout(() => {
    const open = state.tabs.filter(({ url, private: hidden }) => !hidden && /^https?:/.test(url));
    localStorage.setItem("session", JSON.stringify(open.map(({ url, title, icon }) => ({ url, title, icon: smallIcon(icon) }))));
  }, 400);
}

let ready = false;
await listen<State>("tabs", ({ payload }) => {
  state = payload;
  if (findTab && (findTab !== state.active || !current()?.url)) closeFind(false);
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
