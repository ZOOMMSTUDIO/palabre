// La petite fenêtre au-dessus des sites. L'appli dit quoi montrer (src-tauri/src/panel.rs), on le dessine à sa taille.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Item = { id: number; name: string; label: string; keys: string; kind: "command" | "check" | "separator" | "submenu"; on: boolean; checked: boolean; items: Item[] };
type Download = { id: number; name: string; received: number; total: number; state: "running" | "paused" | "done" | "failed" | "cancelled" | "gone" };

const MARGIN = 16;
const box = document.querySelector<HTMLElement>("#box")!;
const ask = <T = void>(name: string, data: object = {}) => invoke<T>("panel", { action: { do: name, ...data } });
const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
let turn = 0;
let showing: "" | "menu" | "downloads" | "suggest" = "";
let leaving = 0;

const paths: Record<string, string> = {
  back: "M14.500 6l-6 6 6 6",
  forward: "M9.500 6l6 6-6 6",
  reload: "M18.500 12a6.500 6.500 0 1 1-2-4.700M18.500 4v4h-4",
  save: "M12 5v9M8 10.500l4 4 4-4M5.500 18.500h13",
  print: "M8 9V5h8v4M8 16H5.500V9h13v7H16M8 13.500h8V19H8z",
  copy: "M9 9h9.500v9.500H9zM15 9V5.500H5.500V15H9",
  cut: "M7 5l8.500 10.500M17 5L8.500 15.500M9 17.500a2 2 0 1 1-4 0 2 2 0 0 1 4 0zM19 17.500a2 2 0 1 1-4 0 2 2 0 0 1 4 0z",
  paste: "M9 6H6.500v13h11V6H15M9 4.500h6v3H9z",
  tab: "M13 5h6v6M19 5l-8 8M17 14.500V19H5V7h4.500",
  code: "M8.500 7.500L4 12l4.500 4.500M15.500 7.500L20 12l-4.500 4.500",
  folder: "M4.500 18.500v-12H10l2 2.500h7.500v9.500z",
  trash: "M5.500 7.500h13M9.500 7.500V5h5v2.500M7.500 7.500l.8 11.500h7.400l.8-11.500M10.500 11v5M13.500 11v5",
  pause: "M9 6.500v11M15 6.500v11",
  play: "M8.500 6l9 6-9 6z",
  stop: "M7.500 7.500l9 9M16.500 7.500l-9 9",
  broom: "M5 7h14M5 12h9M5 17h5M15.500 15.500l4 4M19.500 15.500l-4 4",
  check: "M6 12.500l4 4 8-9",
  search: "M16 11a5 5 0 1 1-10 0 5 5 0 0 1 10 0zM14.800 14.800L19 19",
  star: "M12 4.500l2.300 4.800 5.200.7-3.800 3.600.9 5.200-4.600-2.500-4.600 2.500.9-5.200L4.500 10l5.200-.7z",
  more: "M9.500 6l6 6-6 6",
  none: "",
};
const icons: Record<string, string> = {
  back: "back", forward: "forward", reload: "reload", saveAs: "save", saveImageAs: "save", saveLinkAs: "save", saveMediaAs: "save",
  print: "print", copy: "copy", copyImage: "copy", copyLinkLocation: "copy", copyImageLocation: "copy", cut: "cut", paste: "paste",
  openLinkInNewWindow: "tab", inspectElement: "code",
};
function icon(name: string, className = "") {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  if (className) svg.setAttribute("class", className);
  const path = document.createElementNS(svg.namespaceURI, "path");
  path.setAttribute("d", paths[name]);
  svg.append(path);
  return svg;
}
function element<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, ...inside: (Node | string)[]) {
  const made = document.createElement(tag);
  made.className = className;
  made.append(...inside);
  return made;
}

/** Montre la fenêtre à la taille du contenu, puis joue l'ouverture. */
async function show() {
  const mine = turn;
  const { right, bottom } = await ask<{ right: boolean; bottom: boolean }>("place", {
    width: box.offsetWidth + 2 * MARGIN,
    height: box.offsetHeight + 2 * MARGIN,
  });
  if (mine !== turn) return;
  box.style.setProperty("--from", `${bottom ? "bottom" : "top"} ${right ? "right" : "left"}`);
  await frame();
  if (mine === turn && showing) box.classList.add("open");
}
function start(next: number, what: typeof showing) {
  clearTimeout(leaving);
  turn = next;
  showing = what;
  box.classList.remove("open");
  box.replaceChildren();
}
async function close() {
  if (!showing) return;
  const mine = turn;
  showing = "";
  clearTimeout(leaving);
  box.classList.remove("open");
  await new Promise((resolve) => setTimeout(resolve, 100));
  if (mine !== turn || showing) return;
  await empty();
  if (mine === turn && !showing) await ask("hidden", { turn: mine });
}
/** Efface tout avant de cacher la fenêtre : sinon l'ancien contenu clignote à la prochaine ouverture. */
async function empty() {
  box.classList.remove("open");
  box.replaceChildren();
  await frame();
  await frame();
}

// Clic droit
function makeItems(items: Item[], into: HTMLElement, count = { n: 0 }) {
  for (let item of items) {
    // Un sous-menu d'une seule ligne : autant la montrer directement
    if (item.kind === "submenu" && item.items.length === 1) item = item.items[0];
    // Un réglage d'Edge, qui n'existe pas ici
    if (/mots de passe|password/i.test(item.label)) continue;
    if (item.kind === "separator") {
      const last = into.lastElementChild;
      if (last && !last.classList.contains("line")) into.append(element("div", "line"));
      continue;
    }
    const label = item.name === "openLinkInNewWindow" ? "Ouvrir dans un nouvel onglet" : item.label;
    const button = element("button", "item", icon(item.checked ? "check" : (icons[item.name] ?? "none")), element("span", "label", label));
    button.type = "button";
    button.disabled = !item.on;
    button.setAttribute("role", "menuitem");
    button.style.setProperty("--n", String(count.n++));
    if (item.keys) button.append(element("span", "keys", item.keys));
    into.append(button);
    if (item.kind === "submenu") {
      const inside = element("div", "sub");
      inside.hidden = true;
      makeItems(item.items, inside, { n: 0 });
      button.append(icon("more", "more"));
      button.setAttribute("aria-expanded", "false");
      button.addEventListener("click", () => {
        inside.hidden = !inside.hidden;
        button.setAttribute("aria-expanded", String(!inside.hidden));
        void show();
      });
      into.append(inside);
    } else {
      button.addEventListener("click", async () => {
        if (showing !== "menu") return;
        showing = "";
        await empty();
        await ask("pick", { id: item.id });
      });
    }
  }
  if (into.lastElementChild?.classList.contains("line")) into.lastElementChild.remove();
}
await listen<{ turn: number; items: Item[] }>("menu", ({ payload }) => {
  start(payload.turn, "menu");
  const menu = element("div", "menu");
  menu.setAttribute("role", "menu");
  makeItems(payload.items, menu);
  box.append(menu);
  void show();
});
window.addEventListener("keydown", (event) => {
  if (event.key === "Escape") return void close();
  if (showing !== "menu" || !["ArrowDown", "ArrowUp"].includes(event.key)) return;
  event.preventDefault();
  const items = [...box.querySelectorAll<HTMLElement>(".item:enabled")].filter((item) => item.offsetParent);
  const at = items.indexOf(document.activeElement as HTMLElement);
  const next = event.key === "ArrowDown" ? at + 1 : at < 0 ? -1 : at - 1;
  items.at(next % items.length)?.focus();
});

// Propositions sous la barre d'adresse : les flèches et Entrée sont lues là-bas, ici on ne fait que montrer et cliquer
type Suggestion = { kind: "tab" | "favorite" | "site" | "idea"; title: string; note: string; icon: string };
await listen<{ turn: number; width: number; at: number; items: Suggestion[] }>("suggest", ({ payload }) => {
  const again = showing === "suggest";
  if (again) turn = payload.turn;
  else start(payload.turn, "suggest");
  const list = element("div", "suggest");
  list.style.width = `${payload.width - 2}px`;
  payload.items.forEach((item, index) => {
    const face = element("span", "face");
    if (item.icon) {
      const image = element("img", "");
      image.alt = "";
      image.src = item.icon;
      face.append(image);
    } else face.append(item.kind === "idea" ? icon("search") : ([...item.title][0] ?? "").toUpperCase());
    const button = element("button", "item", face, element("span", "label", item.title), element("span", "keys", item.note));
    button.type = "button";
    button.tabIndex = -1;
    button.style.setProperty("--n", String(index));
    button.classList.toggle("chosen", index === payload.at);
    if (item.kind === "favorite") button.append(icon("star", "mark"));
    if (item.kind === "tab") button.append(icon("tab", "mark"));
    button.addEventListener("pointerdown", (event) => {
      if (event.button === 0) void ask("choose", { index });
    });
    list.append(button);
  });
  // Déjà ouverte : les lignes changent sans refaire leur entrée
  list.classList.toggle("still", again);
  box.replaceChildren(list);
  void show();
});

// Téléchargements
let downloads: Download[] = [];
const rows = new Map<number, { row: HTMLElement; before: Download; speed: number; at: number; full: number }>();
const size = (bytes: number) => {
  const units = ["o", "Ko", "Mo", "Go"];
  let step = 0;
  while (bytes >= 1000 && step < 3) {
    bytes /= 1000;
    step++;
  }
  return `${bytes.toLocaleString("fr-FR", { maximumFractionDigits: step > 1 && bytes < 100 ? 1 : 0 })} ${units[step]}`;
};
const time = (seconds: number) => (seconds < 60 ? `${Math.ceil(seconds)} s` : seconds < 3600 ? `${Math.ceil(seconds / 60)} min` : `${Math.ceil(seconds / 3600)} h`);
const program = /\.(exe|msi|bat|cmd|ps1|scr|vbs|js|jar|reg|hta|lnk|com)$/i;

function action(name: string, title: string, run: () => unknown) {
  const button = element("button", "small", icon(name));
  button.type = "button";
  button.title = title;
  button.setAttribute("aria-label", title);
  button.addEventListener("click", run);
  return button;
}
function makeRow(download: Download) {
  const { name } = download;
  const end = name.includes(".") ? name.split(".").pop()!.slice(0, 4).toUpperCase() : "";
  const kind = element("span", "kind", end || icon("save"));
  const title = element("div", "name", name);
  title.title = name;
  const fill = element("div", "fill");
  return element("div", "row new", kind, element("div", "about", title, element("div", "bar", fill), element("div", "state")), element("div", "actions"));
}
function showRow(download: Download) {
  const { id, name, received, total, state } = download;
  let known = rows.get(id);
  const now = performance.now();
  if (!known) {
    known = { row: makeRow(download), before: download, speed: 0, at: now, full: 0 };
    rows.set(id, known);
  }
  const { row, before } = known;
  // Tout est arrivé mais rien ne finit : la protection de Windows retient un programme peu connu
  const waiting = state === "running" && total > 0 && received >= total;
  if (waiting && !known.full) {
    known.full = now;
    setTimeout(showDownloads, 4100);
  }
  const held = waiting && now - known.full > 4000;
  const changed = row.dataset.state !== state || row.classList.contains("held") !== held;
  row.classList.toggle("held", held);
  if (state === "running" && now - known.at > 400) {
    const speed = ((received - before.received) / (now - known.at)) * 1000;
    known.speed = known.speed ? known.speed * 0.7 + speed * 0.3 : speed;
    known.at = now;
    known.before = download;
  }
  row.classList.toggle("unknown", state === "running" && total <= 0);
  if (state === "done" && row.dataset.state === "running") row.classList.add("fresh");
  row.dataset.state = state;
  row.style.setProperty("--part", String(state === "done" ? 1 : total > 0 ? Math.min(received / total, 1) : 0));

  let line = row.querySelector<HTMLElement>(".state")!;
  if (changed) {
    const next = element(state === "done" ? "button" : "div", "state");
    if (state === "done") {
      next.title = program.test(name) ? "C'est un programme : ouvre-le seulement si tu fais confiance au site" : "";
      next.addEventListener("click", () => {
        void ask("open", { id });
        void close();
      });
    }
    line.replaceWith(next);
    line = next;
    const folder = action("folder", "Montrer dans le dossier", () => ask("folder", { id }));
    const actions: Record<Download["state"], HTMLElement[]> = {
      running: [...(held ? [] : [action("pause", "Pause", () => ask("pause", { id }))]), action("stop", "Annuler", () => ask("cancel", { id }))],
      paused: [action("play", "Reprendre", () => ask("resume", { id })), action("stop", "Annuler", () => ask("cancel", { id }))],
      done: [folder, action("trash", "Mettre à la corbeille", () => ask("trash", { id }))],
      failed: [],
      cancelled: [],
      gone: [],
    };
    row.querySelector(".actions")!.replaceChildren(...actions[state]);
  }
  const far = total > 0 ? `${size(received)} sur ${size(total)}` : size(received);
  const left = known.speed > 0 && total > 0 ? ` · ${time((total - received) / known.speed)}` : "";
  line.textContent = held ? "Retenu par la sécurité de Windows" : {
    running: far + left,
    paused: `En pause · ${far}`,
    done: `${program.test(name) ? "Ouvrir le programme" : "Ouvrir"} · ${size(total)}`,
    failed: "Échec : relance-le depuis le site",
    cancelled: "Annulé",
    gone: "Supprimé",
  }[state];
  return row;
}
function showDownloads() {
  const list = box.querySelector(".list");
  if (!list) return;
  for (const [id, { row }] of rows) {
    if (downloads.some((download) => download.id === id)) continue;
    row.remove();
    rows.delete(id);
  }
  downloads.forEach((download, index) => {
    const row = showRow(download);
    if (list.children[index] !== row) list.insertBefore(row, list.children[index] ?? null);
  });
  box.querySelector<HTMLElement>(".empty")!.hidden = downloads.length > 0;
  if (box.offsetHeight !== height) {
    height = box.offsetHeight;
    if (box.classList.contains("open")) void show();
  }
}
let height = 0;
// Seulement tant que la liste est ouverte et qu'un téléchargement avance
setInterval(() => {
  if (showing === "downloads" && downloads.some(({ state }) => state === "running")) void ask("refresh");
}, 1000);
let stay = false;
/** Ouvert tout seul au début d'un téléchargement : il repart tout seul aussi. */
function leaveSoon() {
  clearTimeout(leaving);
  if (!stay) leaving = window.setTimeout(close, 4500);
}
await listen<{ turn: number; focus: boolean }>("panel", ({ payload }) => {
  start(payload.turn, "downloads");
  stay = payload.focus;
  rows.clear();
  const panel = element("div", "downloads");
  panel.append(
    element(
      "div",
      "head",
      element("strong", "", "Téléchargements"),
      action("broom", "Vider la liste (garde les fichiers)", () => ask("clear")),
      action("folder", "Ouvrir le dossier Téléchargements", () => ask("folder", { id: null })),
    ),
    element("div", "list"),
    element("p", "empty", "Rien pour l'instant."),
  );
  box.append(panel);
  showDownloads();
  // Ce qui était déjà là n'a pas à refaire son entrée
  rows.forEach(({ row }, id) => row.classList.toggle("new", id === downloads[0]?.id && !payload.focus));
  void show();
  leaveSoon();
});
box.addEventListener("pointerenter", () => clearTimeout(leaving));
box.addEventListener("pointerleave", () => showing === "downloads" && leaveSoon());
await listen<Download[]>("downloads", ({ payload }) => {
  downloads = payload;
  showDownloads();
});

await listen("close", close);
window.addEventListener("contextmenu", (event) => event.preventDefault());
window.addEventListener("dragstart", (event) => event.preventDefault());
await ask("ready");
