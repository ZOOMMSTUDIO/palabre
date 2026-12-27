import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { UserAttentionType, getCurrentWindow } from "@tauri-apps/api/window";
import { calls, type CallEvent } from "./call";
import { crop, type Shape } from "./crop";
import { notify } from "./notify";

type Person = { id: number; name: string; avatar: string | null };
type Profile = Person & { bio: string; banner: string | null; since: number };
type Friend = Profile & { online: boolean; unread: number };
type State = { me: Profile; friends: Friend[]; incoming: Person[]; outgoing: Person[] };
type Message = { id: number; from: number; to: number; text: string; at: number };
type Page = { messages: Message[]; more: boolean };
type Talk = { messages: Map<number, Message>; more: boolean };
type Status = {
  link: "none" | "connecting" | "login" | "online" | "offline" | "wrong" | "refused";
  host: boolean;
  server: {
    on: boolean;
    error: string | null;
    invite: string | null;
    port: number;
    open: boolean;
    domain: string;
    outside: number;
    address: { ok: boolean; error?: string } | null;
  };
};

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const all = <T extends HTMLElement>(selector: string) => document.querySelectorAll<T>(selector);
function make<K extends keyof HTMLElementTagNameMap>(tag: K, name = "", text = "") {
  const element = document.createElement(tag);
  element.className = name;
  element.textContent = text;
  return element;
}
const ask = <T = null>(op: string, data: object = {}) => invoke<T>("request", { body: { op, ...data } });

let status: Status = {
  link: "none",
  host: false,
  server: { on: false, error: null, invite: null, port: 0, open: false, domain: "", outside: 0, address: null },
};
let state: State | null = null;
let open: number | null = null;
const talks = new Map<number, Talk>();
const drafts = new Map<number, string>();

// Ce qui s'affiche selon la connexion
function showStatus() {
  const { link, host, server } = status;
  const cut = link === "offline" || link === "wrong" || link === "refused" || link === "connecting";
  const stopped = host && !server.on;
  $("#welcome").hidden = link !== "none";
  $("#sign").hidden = link !== "login";
  $("#talk").hidden = !state || !(link === "online" || cut);
  $("#waiting").hidden = Boolean(state) || !(link === "online" || cut);

  let title = "Serveur éteint ou injoignable";
  let detail = "Le PC qui héberge est peut-être éteint. Palabre réessaie tout seul.";
  if (stopped) {
    title = "Ton serveur est arrêté";
    detail = server.error ?? "Personne ne peut envoyer de message tant qu'il est arrêté.";
  } else if (link === "wrong") {
    title = "Ce n'est pas le bon serveur";
    detail = "Celui qui répond ne correspond pas à ton invitation. Demande une nouvelle invitation.";
  } else if (link === "refused") {
    title = "Ton invitation ne marche plus";
    detail = "Elle a sans doute été changée. Demande la nouvelle, puis clique sur « Changer de serveur » pour la coller. Ton compte est gardé.";
  } else if (link === "connecting" || link === "online") {
    title = "Connexion…";
    detail = "";
  }
  $("#waiting h1").textContent = title;
  $("#waiting .note").textContent = detail;
  $("#banner span").textContent = `${title}. ${detail}`;
  $("#banner").hidden = link === "online" || link === "connecting";
  all(".start-server").forEach((button) => (button.hidden = !stopped));

  $("[data-view=server]").hidden = !host;
  $("#server-state").textContent = server.on ? "Allumé" : "Arrêté";
  $("#server-state").classList.toggle("on", server.on);
  $("#server-note").textContent = server.on
    ? "Il démarre avec Palabre, et s'arrête si tu fermes Palabre."
    : (server.error ?? "Il redémarrera au prochain lancement de Palabre. Rien n'est effacé.");
  $("#server-toggle").textContent = server.on ? "Arrêter" : "Démarrer";
  $<HTMLInputElement>("#invite").value = server.invite ?? "";
  $("#invite-note").textContent = server.open
    ? "Donne-la seulement à tes amis, avec le mot de passe d'accès. Ils la collent une seule fois."
    : "Pour l'instant, elle marche seulement sur ce PC.";
  showNet();
  // Serveur coupé : on ne sait plus qui est là
  $("#talk").classList.toggle("cut", link !== "online");
  showWrite();
}

// Réglages d'accès au serveur. Le formulaire n'est rempli que si les réglages ont changé,
// pour ne pas effacer ce qui est en train d'être tapé.
let netShown = "";
function showNet() {
  const { port, open, domain, outside, address, on } = status.server;
  const net = $<HTMLFormElement>("#net");
  const key = JSON.stringify([port, open, domain]);
  if (key !== netShown) {
    netShown = key;
    (net.elements.namedItem("port") as HTMLInputElement).value = String(port);
    (net.elements.namedItem("domain") as HTMLInputElement).value = domain;
    (net.elements.namedItem("open") as RadioNodeList).value = open ? "yes" : "no";
  }
  (net.elements.namedItem("token") as HTMLInputElement).placeholder = domain ? "Déjà enregistré" : "";
  const shown = on && open;
  $("#address-note").hidden = $("#outside-note").hidden = !shown;
  $("#address-note").textContent = !address
    ? "Adresse : vérification…"
    : address.ok ? "Adresse : à jour chez DuckDNS." : `Adresse : ${address.error}`;
  $("#outside-note").textContent = outside
    ? `Dernier ami arrivé d'Internet : ${day(outside)} à ${hour(outside)}.`
    : "Personne n'est encore arrivé d'Internet depuis le démarrage.";
}

async function follow(next: Status) {
  const before = status;
  status = next;
  if (next.link !== "online") call.cut();
  if (next.link === "none" || next.link === "login") forget();
  showStatus();
  if (next.link === "online" && before.link !== "online") await refresh();
  // Le bouton du serveur disparaît : on ne reste pas sur sa page
  if (!next.host && $("#view-server").classList.contains("active")) $("[data-view=talk]").click();
}

function forget() {
  state = open = null;
  closeProfile();
  pictures.forEach((url) => url.then(URL.revokeObjectURL, () => {}));
  pictures.clear();
  talks.clear();
  drafts.clear();
  $("#messages").replaceChildren();
  $("#chat").hidden = true;
  $("#no-chat").hidden = false;
  $("#badge").hidden = true;
}

/** Après chaque (re)connexion : tout relire, des messages ont pu arriver entre-temps. */
async function refresh() {
  try {
    const next = await ask<State>("state");
    talks.clear();
    setState(next);
    if (open !== null) await loadTalk(open);
  } catch (error) {
    console.warn("Lecture impossible :", error);
  }
}

// Amis et demandes
function setState(next: State) {
  state = next;
  if (open !== null && !next.friends.some((friend) => friend.id === open)) closeTalk();
  forgetPictures(next);
  showProfile();
  showFriends();
  showStatus();
}

const initial = (name: string) => [...name][0]?.toUpperCase() ?? "";

// Images : demandées une fois au serveur, puis gardées tant qu'elles servent
const pictures = new Map<string, Promise<string>>();
function picture(id: string) {
  let url = pictures.get(id);
  if (!url) {
    url = ask<string>("image", { image: id }).then((data) => {
      const bytes = Uint8Array.from(atob(data), (char) => char.charCodeAt(0));
      return URL.createObjectURL(new Blob([bytes], { type: "image/webp" }));
    });
    pictures.set(id, url);
    url.catch(() => pictures.delete(id));
  }
  return url;
}
function forgetPictures({ me, friends, incoming, outgoing }: State) {
  const used = new Set([me, ...friends].flatMap((who) => [who.avatar, who.banner]));
  [...incoming, ...outgoing].forEach((who) => used.add(who.avatar));
  for (const [id, url] of pictures) {
    if (used.has(id)) continue;
    pictures.delete(id);
    url.then(URL.revokeObjectURL, () => {});
  }
}
/** Met la photo dans un rond, ou l'initiale s'il n'y en a pas. */
function paint(face: HTMLElement, { name, avatar }: { name: string; avatar: string | null }) {
  if (face.dataset.avatar === (avatar ?? "") && face.dataset.name === name) return;
  face.dataset.avatar = avatar ?? "";
  face.dataset.name = name;
  face.textContent = initial(name);
  if (avatar) {
    picture(avatar).then((url) => {
      if (face.dataset.avatar === avatar) showImage(face, url);
    }, console.warn);
  }
}
function showImage(face: HTMLElement, url: string) {
  const image = make("img");
  image.alt = "";
  image.src = url;
  face.replaceChildren(image);
}

function request(person: Person, incoming: boolean) {
  const card = make("div", "request");
  const face = make("span", "face");
  paint(face, person);
  const who = make("div");
  who.append(make("span", "name", person.name), incoming ? "veut t'ajouter" : "Demande envoyée");
  const top = make("div", "top");
  top.append(face, who);
  card.append(top);
  const row = make("div", "row");
  const answer = (label: string, name: string, op: string) => {
    const button = make("button", name, label);
    button.type = "button";
    button.addEventListener("click", () => act(button, () => ask(op, { user: person.id })));
    row.append(button);
  };
  if (incoming) answer("Accepter", "main", "friend_accept");
  answer(incoming ? "Refuser" : "Annuler", "main no", "friend_remove");
  card.append(row);
  return card;
}

/** Bloque le bouton pendant la demande, et montre l'erreur s'il y en a une. */
async function act(button: HTMLButtonElement, work: () => Promise<unknown>, note = $("#add-note")) {
  button.disabled = true;
  try {
    await work();
    note.textContent = "";
  } catch (error) {
    note.textContent = String(error);
  }
  button.disabled = false;
}

let requestsShown = "";
function showFriends() {
  if (!state) return;
  $("#me-name").textContent = state.me.name;
  paint($("#me-face"), state.me);
  // Refait seulement si ça a changé, pour ne pas rejouer l'animation
  const key = JSON.stringify([state.incoming, state.outgoing]);
  if (key !== requestsShown || !$("#requests").childElementCount) {
    requestsShown = key;
    $("#requests").replaceChildren(
      ...state.incoming.map((person) => request(person, true)),
      ...state.outgoing.map((person) => request(person, false)),
    );
  }

  const list = $("#friends");
  const focused = list.contains(document.activeElement) ? (document.activeElement as HTMLElement).dataset.id : null;
  list.replaceChildren(
    $("#friends .pill"),
    ...state.friends.map((friend) => {
      const button = make("button", "friend");
      button.type = "button";
      button.dataset.id = String(friend.id);
      const face = make("span", "face");
      paint(face, friend);
      face.dataset.online = String(friend.online);
      button.append(face, make("span", "name", friend.name));
      button.setAttribute("aria-label", `${friend.name}, ${friend.online ? "en ligne" : "hors ligne"}`);
      if (friend.id === open) button.setAttribute("aria-current", "true");
      if (friend.unread) button.append(make("span", "count", friend.unread > 99 ? "99+" : String(friend.unread)));
      button.addEventListener("click", () => openTalk(friend.id));
      return button;
    }),
  );
  if (focused) list.querySelector<HTMLElement>(`[data-id="${focused}"]`)?.focus();
  $("#no-friends").hidden = state.friends.length > 0;
  movePill();

  const waiting = state.incoming.length + state.friends.reduce((sum, friend) => sum + friend.unread, 0);
  $("#badge").hidden = !waiting;
  $("#badge").textContent = waiting > 99 ? "99+" : String(waiting);

  const friend = state.friends.find(({ id }) => id === open);
  if (friend) {
    $("#chat-name").textContent = friend.name;
    paint($("#chat-face"), friend);
    $("#chat-online").textContent = friend.online ? "En ligne" : "Hors ligne";
    $<HTMLButtonElement>("#call").disabled = !friend.online || call.busy();
  }
}

function movePill() {
  const pill = $("#friends .pill");
  const index = state?.friends.findIndex(({ id }) => id === open) ?? -1;
  pill.hidden = index < 0;
  if (index < 0) return;
  const top = index * 48;
  pill.classList.toggle("up", top < parseFloat(pill.style.top || "0"));
  pill.style.top = `${top}px`;
  pill.style.bottom = `${(state!.friends.length - index - 1) * 48}px`;
}

const add = $<HTMLFormElement>("#add");
const addName = add.elements.namedItem("name") as HTMLInputElement;
function openAdd(next: boolean) {
  add.classList.toggle("open", next);
  addName.tabIndex = next ? 0 : -1;
}
add.addEventListener("submit", async (event) => {
  event.preventDefault();
  const name = addName.value.trim();
  if (!name) {
    const next = !add.classList.contains("open");
    openAdd(next);
    if (next) addName.focus();
    return;
  }
  try {
    await ask("friend_ask", { name });
    addName.value = "";
    openAdd(false);
    $("#add-note").textContent = "";
  } catch (error) {
    $("#add-note").textContent = String(error);
  }
});

// Discussion
const box = $("#messages");
const write = $<HTMLFormElement>("#write");
const field = write.elements.namedItem("text") as HTMLTextAreaElement;

function openTalk(friend: number) {
  if (open === friend) return field.focus();
  keepDraft();
  // Un profil ouvert suit la discussion choisie, sauf si on modifie le sien
  if (profile !== null && !editing) profile = friend;
  open = friend;
  showProfile();
  field.value = drafts.get(friend) ?? "";
  $("#send-error").textContent = "";
  $("#chat").hidden = false;
  $("#no-chat").hidden = true;
  showFriends();
  showWrite();
  if (talks.has(friend)) {
    drawTalk();
    markRead();
  } else {
    box.replaceChildren(...[46, 62, 38].map((width) => {
      const bone = make("div", "bone");
      bone.style.width = `${width}%`;
      return bone;
    }));
    void loadTalk(friend);
  }
  field.focus();
}
function closeTalk() {
  open = null;
  $("#chat").hidden = true;
  $("#no-chat").hidden = false;
}
function keepDraft() {
  if (open === null) return;
  if (field.value) drafts.set(open, field.value);
  else drafts.delete(open);
}

async function loadTalk(friend: number) {
  try {
    const page = await ask<Page>("history", { user: friend });
    // Un message a pu arriver pendant la lecture : on garde les deux
    const messages = talks.get(friend)?.messages ?? new Map();
    page.messages.forEach((message) => messages.set(message.id, message));
    talks.set(friend, { messages, more: page.more });
    if (friend !== open) return;
    drawTalk();
    markRead();
  } catch (error) {
    if (friend === open) $("#send-error").textContent = String(error);
  }
}

const hour = (at: number) => new Date(at).toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
const day = (at: number) =>
  new Date(at).toLocaleDateString("fr-FR", { weekday: "long", day: "numeric", month: "long", year: "numeric" });

/** Rend les adresses web ouvrables avec Ctrl+clic. Le reste demeure du texte simple. */
function linked(text: string) {
  const parts: (string | HTMLElement)[] = [];
  let from = 0;
  for (const match of text.matchAll(/(?:https?:\/\/|www\.)[^\s<>"«»]+/gi)) {
    let found = match[0].replace(/[.,;:!?'’…\]}]+$/, "");
    // « (voir https://exemple.fr) » : la parenthèse finale n'est pas dans l'adresse
    while (found.endsWith(")") && found.split(")").length > found.split("(").length) found = found.slice(0, -1).replace(/[.,;:!?]+$/, "");
    let url: URL;
    try {
      url = new URL(/^www\./i.test(found) ? `https://${found}` : found);
    } catch {
      continue;
    }
    const link = make("a", "link", found);
    link.tabIndex = 0;
    link.setAttribute("role", "link");
    // Le vrai nom du site, même si le texte essaie d'en imiter un autre
    link.title = `Ctrl+clic pour ouvrir ${url.host}`;
    link.dataset.url = url.href;
    parts.push(text.slice(from, match.index), link);
    from = match.index + found.length;
  }
  parts.push(text.slice(from));
  return parts;
}
function followLink(event: MouseEvent | KeyboardEvent) {
  const link = (event.target as Element).closest?.<HTMLElement>(".link");
  if (!link || !event.ctrlKey) return;
  event.preventDefault();
  invoke("open_link", { url: link.dataset.url }).catch(console.warn);
}
document.addEventListener("click", followLink);
document.addEventListener("keydown", (event) => event.key === "Enter" && followLink(event));

function bubbles(messages: Message[], previous?: Message) {
  const parts: HTMLElement[] = [];
  for (const message of messages) {
    const newDay = !previous || day(previous.at) !== day(message.at);
    if (newDay) parts.push(make("p", "day", day(message.at)));
    const bubble = make("div", "message");
    bubble.append(...linked(message.text));
    if (message.from === state?.me.id) bubble.classList.add("mine");
    if (newDay || previous?.from !== message.from) bubble.classList.add("first");
    bubble.append(make("time", "", hour(message.at)));
    parts.push(bubble);
    previous = message;
  }
  return parts;
}
const sorted = (talk: Talk) => [...talk.messages.values()].sort((a, b) => a.id - b.id);

function drawTalk() {
  const talk = open === null ? undefined : talks.get(open);
  if (!talk) return;
  const messages = sorted(talk);
  box.replaceChildren(...(messages.length ? bubbles(messages) : [make("p", "day", "Aucun message pour l'instant.")]));
  box.scrollTop = box.scrollHeight;
}

// Fenêtre redimensionnée : si on était en bas de la discussion, on y reste
let height = 0;
new ResizeObserver(() => {
  if (box.scrollHeight - box.scrollTop - height < 80) box.scrollTop = box.scrollHeight;
  height = box.clientHeight;
}).observe(box);

let loadingMore = false;
box.addEventListener("scroll", async () => {
  const friend = open;
  const talk = friend === null ? undefined : talks.get(friend);
  if (!talk?.more || loadingMore || box.scrollTop > 120) return;
  loadingMore = true;
  try {
    const before = Math.min(...talk.messages.keys());
    const page = await ask<Page>("history", { user: friend, before });
    page.messages.forEach((message) => talk.messages.set(message.id, message));
    talk.more = page.more;
    if (friend === open && talks.get(friend!) === talk) {
      // On reste sur le message qu'on était en train de lire
      const fromBottom = box.scrollHeight - box.scrollTop;
      box.replaceChildren(...bubbles(sorted(talk)));
      box.scrollTop = box.scrollHeight - fromBottom;
    }
  } catch (error) {
    console.warn("Anciens messages :", error);
  }
  loadingMore = false;
});

function receive(message: Message) {
  if (!state) return;
  const mine = message.from === state.me.id;
  const friend = state.friends.find(({ id }) => id === (mine ? message.to : message.from));
  if (!friend) return;
  const talk = talks.get(friend.id);
  if (talk && !talk.messages.has(message.id)) {
    const messages = sorted(talk);
    talk.messages.set(message.id, message);
    if (friend.id === open) {
      const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
      if (!messages.length) box.replaceChildren();
      const parts = bubbles([message], messages.at(-1));
      parts.at(-1)!.classList.add("new");
      box.append(...parts);
      if (mine || atBottom) box.scrollTop = box.scrollHeight;
    }
  }
  if (!mine) friend.unread++;
  // La discussion la plus récente passe en haut
  state.friends = [friend, ...state.friends.filter((other) => other !== friend)];
  if (!mine && !document.hasFocus()) {
    void getCurrentWindow().requestUserAttention(UserAttentionType.Informational);
    notify(friend.id, friend.name, message.text);
  }
  if (!markRead()) showFriends();
}

/** « Lu » seulement si la discussion est vraiment sous les yeux. */
function markRead() {
  const friend = state?.friends.find(({ id }) => id === open);
  const talk = friend && talks.get(friend.id);
  const seen = document.hasFocus() && $("#view-talk").classList.contains("active");
  if (!friend?.unread || !talk?.messages.size || !seen || status.link !== "online") return false;
  friend.unread = 0;
  ask("read", { user: friend.id, last: Math.max(...talk.messages.keys()) }).catch(console.warn);
  showFriends();
  return true;
}
window.addEventListener("focus", markRead);
$("[data-view=talk]").addEventListener("click", () => markRead());

function showWrite() {
  $<HTMLButtonElement>(".send").disabled = sending || status.link !== "online" || !field.value.trim();
}
let sending = false;
/** Même texte renvoyé après une coupure = même numéro, donc pas de doublon. */
let last = { friend: 0, text: "", nonce: "" };
write.addEventListener("submit", async (event) => {
  event.preventDefault();
  const text = field.value.trim();
  const friend = open;
  if (!text || friend === null || sending || status.link !== "online") return;
  if (last.friend !== friend || last.text !== text) last = { friend, text, nonce: crypto.randomUUID() };
  sending = true;
  showWrite();
  try {
    receive(await ask<Message>("send", { user: friend, text, nonce: last.nonce }));
    last = { friend: 0, text: "", nonce: "" };
    if (open === friend) {
      if (field.value.trim() === text) field.value = "";
      $("#send-error").textContent = "";
    } else if (drafts.get(friend)?.trim() === text) drafts.delete(friend);
  } catch (error) {
    if (open === friend) $("#send-error").textContent = `Message non envoyé. ${error}`;
  }
  sending = false;
  showWrite();
});
field.addEventListener("input", showWrite);
field.addEventListener("keydown", (event) => {
  if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
  event.preventDefault();
  write.requestSubmit();
});

// Profils
let profile: number | null = null;
let editing = false;
/** Les images choisies mais pas encore enregistrées. `null` : enlevée. */
let picked: { avatar?: { data: string; url: string } | null; banner?: { data: string; url: string } | null } = {};
const profileForm = $<HTMLFormElement>("#profile-form");
const bio = profileForm.elements.namedItem("bio") as HTMLTextAreaElement;

function openProfile(who: number) {
  if (profile === who && !editing) return closeProfile();
  stopEditing();
  profile = who;
  showProfile();
}
function closeProfile() {
  stopEditing();
  profile = null;
  showProfile();
}
function showProfile() {
  const mine = profile !== null && profile === state?.me.id;
  const friend = state?.friends.find(({ id }) => id === profile);
  const who: Profile | undefined = mine ? state!.me : friend;
  if (!who) profile = null;
  $("#profile").hidden = !who;
  $("#talk").classList.toggle("with-profile", Boolean(who));
  if (!who) return;
  $("#profile-name").textContent = who.name;
  $("#profile-online").textContent = mine ? "C'est toi" : friend!.online ? "En ligne" : "Hors ligne";
  $("#profile-online").classList.toggle("presence", !mine);
  $("#profile-bio").replaceChildren(...(who.bio ? linked(who.bio) : ["Rien pour l'instant."]));
  $("#profile-bio").classList.toggle("none", !who.bio);
  $("#profile-since").textContent = who.since
    ? new Date(who.since).toLocaleDateString("fr-FR", { day: "numeric", month: "long", year: "numeric" })
    : "";
  $("#since-title").hidden = !who.since;
  $("#profile-edit").hidden = !mine;
  $("#profile-view").hidden = editing;
  profileForm.hidden = !editing;

  const portrait = $("#portrait");
  if (editing && picked.avatar !== undefined) {
    portrait.dataset.avatar = "?";
    if (picked.avatar) showImage(portrait, picked.avatar.url);
    else portrait.textContent = initial(who.name);
  } else paint(portrait, who);

  const cover = $<HTMLImageElement>("#cover");
  const show = (url: string | null) => {
    cover.hidden = !url;
    if (url) cover.src = url;
  };
  if (editing && picked.banner !== undefined) show(picked.banner?.url ?? null);
  else if (!who.banner) show(null);
  else {
    const { banner, id } = who;
    picture(banner).then((url) => {
      const now = id === state?.me.id ? state.me : state?.friends.find((other) => other.id === id);
      if (profile === id && now?.banner === banner && !(editing && picked.banner !== undefined)) show(url);
    }, console.warn);
  }
}
function stopEditing() {
  editing = false;
  Object.values(picked).forEach((image) => image && URL.revokeObjectURL(image.url));
  picked = {};
  profileForm.querySelector(".error")!.textContent = "";
}
$("#me-who").addEventListener("click", () => state && openProfile(state.me.id));
$("#chat-who").addEventListener("click", () => open !== null && openProfile(open));
$("#profile-close").addEventListener("click", closeProfile);
$("#profile-cancel").addEventListener("click", () => {
  stopEditing();
  showProfile();
});
$("#profile-edit").addEventListener("click", () => {
  editing = true;
  bio.value = state!.me.bio;
  showProfile();
});

async function read(file: File) {
  if (file.type === "image/gif") throw "Les GIF arriveront plus tard. Choisis une image fixe.";
  if (file.size > 25 * 1024 * 1024) throw "Cette image est trop lourde : 25 Mo au maximum.";
  try {
    return await createImageBitmap(file);
  } catch {
    throw "Palabre n'arrive pas à lire cette image. Essaie en PNG ou en JPEG.";
  }
}
const heaviest = { avatar: 150 * 1024, banner: 400 * 1024 };
/** Convertit en image légère. Les infos cachées de la photo (lieu, appareil) disparaissent. */
async function pack(canvas: HTMLCanvasElement, shape: Shape) {
  for (const quality of [0.86, 0.7, 0.5, 0.3]) {
    const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/webp", quality));
    if (!blob || blob.size > heaviest[shape]) continue;
    const reader = new FileReader();
    await new Promise((done) => {
      reader.onload = done;
      reader.readAsDataURL(blob);
    });
    return { data: String(reader.result).split(",")[1], url: URL.createObjectURL(blob) };
  }
  throw "Palabre n'arrive pas à réduire cette image. Essaie avec une autre.";
}
const fileInput = $<HTMLInputElement>("#picture");
let choosing: Shape = "avatar";
for (const shape of ["avatar", "banner"] as const) {
  $(`#pick-${shape}`).addEventListener("click", () => {
    choosing = shape;
    fileInput.value = "";
    fileInput.click();
  });
  $(`#drop-${shape}`).addEventListener("click", () => {
    if (picked[shape]) URL.revokeObjectURL(picked[shape].url);
    picked[shape] = null;
    showProfile();
  });
}
fileInput.addEventListener("change", async () => {
  const [file] = fileInput.files ?? [];
  const shape = choosing;
  if (!file) return;
  const note = profileForm.querySelector(".error")!;
  try {
    note.textContent = "";
    // L'autre image, telle qu'elle est affichée en ce moment, complète l'aperçu
    const other = shape === "avatar" ? $<HTMLImageElement>("#cover:not([hidden])") : $<HTMLImageElement>("#portrait img");
    const canvas = await crop(await read(file), shape, other, initial(state?.me.name ?? ""));
    if (!canvas) return;
    const image = await pack(canvas, shape);
    if (!editing) return URL.revokeObjectURL(image.url);
    if (picked[shape]) URL.revokeObjectURL(picked[shape].url);
    picked[shape] = image;
    showProfile();
  } catch (error) {
    note.textContent = String(error);
  }
});
profileForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  const changes: Record<string, string | null> = { bio: bio.value };
  for (const shape of ["avatar", "banner"] as const) {
    const image = picked[shape];
    if (image !== undefined) changes[shape] = image && image.data;
  }
  await act(profileForm.querySelector<HTMLButtonElement>("[type=submit]")!, async () => {
    await ask("profile", changes);
    setState(await ask<State>("state"));
    stopEditing();
    showProfile();
  }, profileForm.querySelector<HTMLElement>(".error")!);
});

// Appels
const call = calls(ask, (id) => state?.friends.find((friend) => friend.id === id), paint, showFriends, () => state?.me);
$<HTMLButtonElement>("#call").addEventListener("click", async (event) => {
  const friend = state?.friends.find(({ id }) => id === open);
  if (!friend) return;
  await act(event.currentTarget as HTMLButtonElement, () => call.start(friend), $("#send-error"));
  showFriends();
});

// Menus qui naissent de leur bouton
function closeMenus() {
  all(".menu.open").forEach((menu) => {
    menu.classList.remove("open");
    menu.inert = true;
    menu.previousElementSibling!.setAttribute("aria-expanded", "false");
    menu.querySelectorAll<HTMLElement>(".sure").forEach(resetSure);
  });
}
all("[data-menu]").forEach((button) =>
  button.addEventListener("click", () => {
    const menu = button.nextElementSibling as HTMLElement;
    closeMenus();
    menu.classList.add("open");
    menu.inert = false;
    button.setAttribute("aria-expanded", "true");
    menu.querySelector("button")!.focus({ focusVisible: false } as FocusOptions);
  }),
);
document.addEventListener("pointerdown", (event) => {
  if (!(event.target as Element).closest(".menu-slot")) closeMenus();
});
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  if (document.querySelector(".menu.open")) closeMenus();
  else if (!editing) closeProfile();
});

/** Un premier clic demande confirmation, le deuxième agit. */
const labels = new WeakMap<HTMLElement, string>();
function resetSure(button: HTMLElement) {
  button.classList.remove("sure");
  button.textContent = labels.get(button)!;
}
function sure(button: HTMLButtonElement, question: () => string, work: () => Promise<unknown>, note?: HTMLElement) {
  labels.set(button, button.textContent!);
  button.addEventListener("blur", () => button.classList.contains("sure") && resetSure(button));
  button.addEventListener("click", async () => {
    if (!button.classList.contains("sure")) {
      button.classList.add("sure");
      button.textContent = question();
      return;
    }
    resetSure(button);
    closeMenus();
    await act(button, work, note);
  });
}
sure($<HTMLButtonElement>("#unfriend"), () => "Confirmer le retrait", () => ask("friend_remove", { user: open }), $("#send-error"));
all<HTMLButtonElement>(".leave").forEach((button) =>
  sure(button, () => (status.host ? "Arrêter et changer ?" : "Confirmer"), () => invoke("leave_server")),
);
$<HTMLButtonElement>("#sign-out").addEventListener("click", (event) => {
  closeMenus();
  void act(event.currentTarget as HTMLButtonElement, () => invoke("sign_out"));
});

// Formulaires
function form(selector: string, work: (data: Record<string, string>) => Promise<unknown>) {
  const target = $<HTMLFormElement>(selector);
  target.addEventListener("submit", async (event) => {
    event.preventDefault();
    const data = Object.fromEntries(new FormData(target)) as Record<string, string>;
    await act(target.querySelector("button")!, async () => {
      await work(data);
      target.reset();
    }, target.querySelector<HTMLElement>(".error")!);
  });
}
form("#join", ({ invite }) => invoke("join", { invite }));
form("#host", ({ password }) => invoke("host_start", { password }));
const signing = () => $<HTMLInputElement>("[name=sign]:checked").value === "register";
form("#sign-form", ({ name, password, access }) =>
  invoke("sign_in", { register: signing(), name, password, access: access ?? "" }),
);
all<HTMLInputElement>("[name=role]").forEach((choice) =>
  choice.addEventListener("change", () => {
    $("#join").hidden = choice.value !== "join";
    $("#host").hidden = choice.value !== "host";
  }),
);
all<HTMLInputElement>("[name=sign]").forEach((choice) =>
  choice.addEventListener("change", () => {
    const access = $("#access");
    access.hidden = !signing();
    access.querySelector("input")!.disabled = !signing();
    $("#sign-form button").textContent = signing() ? "Créer mon compte" : "Se connecter";
    $("#sign-form .error").textContent = "";
  }),
);

// Mon serveur
const startServer = () => invoke("host_start", { password: null });
$<HTMLButtonElement>("#server-toggle").addEventListener("click", (event) =>
  act(event.currentTarget as HTMLButtonElement, () => (status.server.on ? invoke("host_stop") : startServer()), $("#access-note")),
);
all<HTMLButtonElement>(".start-server").forEach((button) =>
  button.addEventListener("click", () => act(button, startServer)),
);
$<HTMLFormElement>("#net").addEventListener("submit", (event) => {
  event.preventDefault();
  const net = event.currentTarget as HTMLFormElement;
  const { port, open, domain, token } = Object.fromEntries(new FormData(net)) as Record<string, string>;
  void act(net.querySelector("button")!, async () => {
    await invoke("host_settings", { port: Number(port), open: open === "yes", domain, token });
    (net.elements.namedItem("token") as HTMLInputElement).value = "";
    netShown = "";
    showNet();
  }, net.querySelector<HTMLElement>(".error")!);
});
$("#copy").addEventListener("click", async () => {
  await navigator.clipboard.writeText($<HTMLInputElement>("#invite").value);
  $("#copy").textContent = "Copié";
  setTimeout(() => ($("#copy").textContent = "Copier"), 1500);
});
$<HTMLFormElement>("#new-access").addEventListener("submit", async (event) => {
  event.preventDefault();
  const target = event.currentTarget as HTMLFormElement;
  const { password } = Object.fromEntries(new FormData(target));
  const note = $("#access-note");
  await act(target.querySelector("button")!, () => invoke("host_password", { password }), note);
  if (!note.textContent) {
    target.reset();
    note.textContent = "Mot de passe changé.";
  }
});

sure($<HTMLButtonElement>("#renew"), () => "Confirmer : l'ancienne ne marchera plus", () => invoke("host_renew"), $("#renew-note"));

type Account = { id: number; name: string; blocked: boolean };
async function showAccounts() {
  if (!status.server.on) return $("#accounts").replaceChildren();
  const accounts = await invoke<Account[]>("host_accounts");
  $("#accounts").replaceChildren(
    ...accounts.map(({ id, name, blocked }) => {
      const line = document.createElement("li");
      const who = document.createElement("span");
      who.textContent = blocked ? `${name} (bloqué)` : name;
      line.append(who);
      if (id !== state?.me.id) {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "soft";
        button.textContent = blocked ? "Débloquer" : "Bloquer";
        const work = async () => {
          await invoke("host_block", { user: id, blocked: !blocked });
          await showAccounts();
        };
        sure(button, () => "Confirmer", work, $("#accounts-note"));
        line.append(button);
      }
      return line;
    }),
  );
}
const loadAccounts = () => void showAccounts().catch((error) => ($("#accounts-note").textContent = String(error)));
$("[data-view=server]").addEventListener("click", loadAccounts);
$("#server-toggle").addEventListener("click", () => $("#accounts").replaceChildren());

// Clic sur une notification
await listen<number>("open-talk", ({ payload }) => {
  if (!state?.friends.some(({ id }) => id === payload)) return;
  $("[data-view=talk]").click();
  if (open !== payload) void openTalk(payload);
});
await listen<Status>("status", ({ payload }) => follow(payload));
await listen<{ event: string; data: never }>("server-event", ({ payload }) => {
  if (payload.event === "state") setState(payload.data);
  else if (payload.event === "message") receive(payload.data);
  else if (payload.event === "call") call.event(payload.data as CallEvent);
});
await follow(await invoke<Status>("status"));
