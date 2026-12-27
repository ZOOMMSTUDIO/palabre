// Notifications Windows, seulement quand Palabre n'est pas devant
import { invoke } from "@tauri-apps/api/core";

const choices = document.querySelectorAll<HTMLInputElement>("[name=notify]");
choices.forEach((choice) => {
  choice.checked = choice.value === (localStorage.getItem("notify") === "off" ? "off" : "on");
  choice.addEventListener("change", () => localStorage.setItem("notify", choice.value));
});

const last = new Map<number, number>();
export function notify(user: number, title: string, text: string, isCall = false) {
  if (document.hasFocus() || localStorage.getItem("notify") === "off") return;
  // Plusieurs messages d'affilée : une seule notification
  const now = Date.now();
  if (!isCall && now - (last.get(user) ?? 0) < 4000) return;
  if (!isCall) last.set(user, now);
  invoke("notify", { user, title, text, quiet: isCall }).catch(console.warn);
}
