// Les boutons du mini-lecteur. La vidéo elle-même est posée par l'appli (src-tauri/src/tabs.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const $ = (selector: string) => document.querySelector<HTMLElement>(selector)!;
const ask = (action: string) => void invoke("mini", { action });
for (const name of ["toggle", "back", "close"]) $(`#${name}`).addEventListener("click", () => ask(name));
await listen<{ title: string; sound: string }>("mini", ({ payload: { title, sound } }) => {
  $("#title").textContent = title;
  const paused = sound === "off";
  document.body.classList.toggle("paused", paused);
  const button = $("#toggle");
  button.title = paused ? "Reprendre" : "Pause";
  button.setAttribute("aria-label", button.title);
});
window.addEventListener("contextmenu", (event) => event.preventDefault());
ask("ready");
