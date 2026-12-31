// Les propositions sous une barre de recherche. Les sites recouvrent l'interface :
// la liste est donc dessinée par la petite fenêtre (popup.ts), et le clavier reste ici.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { sites } from "./sites";

type Site = { url: string; title: string; icon: string };
export type Suggestion = Site & { kind: "tab" | "favorite" | "site" | "idea"; note: string; id?: number };
export type Sources = {
  tabs: () => (Site & { id: number })[];
  favorites: () => Site[];
  /** Le moteur à qui demander des idées, ou rien si c'est coupé. */
  ideas: () => string;
  choose: (choice: Suggestion) => void;
};

const MAX = 7;
const plain = (text: string) => text.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");
const short = (url: string) => url.replace(/^https?:\/\/(www\.)?/, "").replace(/\/$/, "");

/** 0 : rien à voir. Plus c'est haut, plus ça ressemble. */
function score(text: string, { title, url }: { title: string; url: string }, known: boolean) {
  const name = plain(title);
  const address = plain(short(url));
  if (address.startsWith(text) || name.startsWith(text)) return 3;
  if (name.split(/[\s\-–|·:.,'’()/]+/).some((word) => word.startsWith(text))) return 2;
  // Au milieu d'un mot, c'est utile pour ce qu'on a choisi, mais ça mélange tout avec les sites connus
  return !known && text.length > 2 && (name.includes(text) || address.includes(text)) ? 1 : 0;
}

export function matches(typed: string, sources: Pick<Sources, "tabs" | "favorites">): Suggestion[] {
  const text = plain(typed.trim()).replace(/^https?:\/\/(www\.)?|^www\./, "");
  if (!text) return [];
  const all: Suggestion[] = [
    ...sources.tabs().map((tab) => ({ ...tab, kind: "tab" as const, note: "Aller à l'onglet" })),
    ...sources.favorites().map((site) => ({ ...site, kind: "favorite" as const, note: short(site.url) })),
    ...sites.map((site) => ({ ...site, icon: "", kind: "site" as const, note: short(site.url) })),
  ];
  const seen = new Set<string>();
  return all
    .map((one) => ({ one, points: score(text, one, one.kind === "site") }))
    .filter(({ points }) => points > 0)
    .sort((a, b) => b.points - a.points)
    .map(({ one }) => one)
    .filter(({ url }) => !seen.has(short(url)) && seen.add(short(url)))
    .slice(0, MAX);
}

let current: { items: Suggestion[]; pick: (index: number) => void } | null = null;
listen<number>("suggested", ({ payload }) => current?.pick(payload));

export function suggestions(input: HTMLInputElement, anchor: HTMLElement, sources: Sources) {
  let items: Suggestion[] = [];
  let at = -1;
  let typed = "";
  let asked = 0;
  let timer = 0;
  const send = () => {
    const { left, bottom, width } = anchor.getBoundingClientRect();
    void invoke("browse", { action: { do: "suggest", left, top: bottom + 6, width, at, items: items.map(({ kind, title, note, icon }) => ({ kind, title, note, icon })) } });
  };
  const set = (next: Suggestion[]) => {
    const was = items.length;
    items = next;
    if (items.length || was) send();
  };
  const stop = () => {
    asked++;
    clearTimeout(timer);
    at = -1;
    set([]);
  };
  const pick = (index: number) => {
    const choice = items[index];
    if (!choice) return;
    stop();
    input.blur();
    sources.choose(choice);
  };
  input.addEventListener("input", () => {
    typed = input.value;
    at = -1;
    current = { items, pick };
    const own = matches(typed, sources);
    // Les idées d'avant restent tant que les nouvelles n'arrivent pas : la liste ne saute pas à chaque lettre
    set(own);
    clearTimeout(timer);
    const mine = ++asked;
    const engine = sources.ideas();
    const text = typed.trim();
    if (!engine || text.length < 2) return;
    timer = window.setTimeout(async () => {
      const ideas = await invoke<string[]>("ideas", { text, engine }).catch(() => []);
      if (mine !== asked) return;
      const more = ideas.map((title): Suggestion => ({ kind: "idea", title, url: "", icon: "", note: "" }));
      set([...items.slice(0, 4), ...more].slice(0, MAX));
    }, 160);
  });
  input.addEventListener("keydown", (event) => {
    if (!items.length) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      // Une place de plus : revenir à ce qu'on avait tapé
      const places = items.length + 1;
      at = ((at + 1 + (event.key === "ArrowDown" ? 1 : places - 1)) % places) - 1;
      const choice = items[at];
      input.value = !choice ? typed : choice.kind === "idea" ? choice.title : short(choice.url);
      asked++;
      send();
    } else if (event.key === "Enter" && at >= 0) {
      event.preventDefault();
      pick(at);
    } else if (event.key === "Enter") stop();
    else if (event.key === "Escape") {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (at >= 0) input.value = typed;
      stop();
    }
  });
  // Un clic dans la liste enlève le clavier d'ici : on la laisse finir avant de tout oublier
  input.addEventListener("blur", () => {
    asked++;
    clearTimeout(timer);
    if (!items.length) return;
    void invoke("browse", { action: { do: "suggest", left: 0, top: 0, width: 0, at: -1, items: [] } });
    setTimeout(() => document.activeElement === input && document.hasFocus() ? 0 : ((items = []), (at = -1)), 400);
  });
}
