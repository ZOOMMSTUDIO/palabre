import { getVersion } from "@tauri-apps/api/app";
import { Effect, getCurrentWindow } from "@tauri-apps/api/window";
import { check, type Update } from "@tauri-apps/plugin-updater";

const win = getCurrentWindow();
const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;

// Boutons de fenêtre
$("#win-min").addEventListener("click", () => win.minimize());
$("#win-max").addEventListener("click", () => win.toggleMaximize());
$("#win-close").addEventListener("click", () => win.close());

// Changement de page
const tabs = document.querySelectorAll<HTMLButtonElement>("[data-view]");
tabs.forEach((tab) =>
  tab.addEventListener("click", () => {
    tabs.forEach((other) => {
      const active = other === tab;
      const view = $(`#view-${other.dataset.view}`);
      view.classList.toggle("active", active);
      view.inert = !active;
      if (active) other.setAttribute("aria-current", "page");
      else other.removeAttribute("aria-current");
    });
  }),
);

// Premier plan et plein écran
const pin = $("#pin");
pin.addEventListener("click", async () => {
  const next = !(await win.isAlwaysOnTop());
  await win.setAlwaysOnTop(next);
  pin.setAttribute("aria-pressed", String(next));
});

const fullscreen = $("#fullscreen");
async function setFullscreen(next: boolean) {
  await win.setFullscreen(next);
  fullscreen.setAttribute("aria-pressed", String(next));
}
fullscreen.addEventListener("click", async () => setFullscreen(!(await win.isFullscreen())));
window.addEventListener("keydown", async (event) => {
  if (event.key === "Escape" && (await win.isFullscreen())) await setFullscreen(false);
});

// Transparence, gardée d'un lancement à l'autre
const slider = $<HTMLInputElement>("#transparency");
function applyTransparency(value: number) {
  slider.value = String(value);
  slider.style.setProperty("--fill", `${value}%`);
  $("#transparency-value").textContent = `${value} %`;
  document.documentElement.style.setProperty("--tint", String(1 - value / 100));
}
const saved = Number(localStorage.getItem("transparency") ?? 50);
applyTransparency(saved >= 0 && saved <= 100 ? saved : 50);
slider.addEventListener("input", () => {
  applyTransparency(slider.valueAsNumber);
  moveBubble();
  localStorage.setItem("transparency", slider.value);
});

// Bulle du curseur : elle suit le rond et penche selon la vitesse
const bubble = $("#bubble");
const thumbX = () => 10 + (slider.valueAsNumber / 100) * (slider.offsetWidth - 20);
let bubbleX = 0, bubbleSpeed = 0, tilt = 0, tiltSpeed = 0, lastFrame = 0, bubbleFrame = 0;
function drawBubble() {
  bubble.style.transform = `translateX(${bubbleX.toFixed(2)}px) translateX(-50%) rotate(${tilt.toFixed(2)}deg)`;
}
function placeBubble() {
  bubble.textContent = `${slider.value} %`;
  if (bubbleFrame) return;
  bubbleX = thumbX();
  drawBubble();
}
function moveBubble() {
  bubble.textContent = `${slider.value} %`;
  if (bubbleFrame) return;
  lastFrame = performance.now();
  bubbleFrame = requestAnimationFrame(animateBubble);
}
function animateBubble(now: number) {
  // Petits pas fixes : même mouvement à 60 ou 240 images par seconde
  let left = Math.min(now - lastFrame, 50) / 1000;
  lastFrame = now;
  const target = thumbX();
  while (left > 0) {
    const dt = Math.min(left, 0.004);
    left -= dt;
    bubbleSpeed += ((target - bubbleX) * 900 - bubbleSpeed * 52) * dt;
    bubbleX += bubbleSpeed * dt;
    const lean = Math.max(-32, Math.min(32, -bubbleSpeed * 0.05));
    tiltSpeed += ((lean - tilt) * 420 - tiltSpeed * 19) * dt;
    tilt += tiltSpeed * dt;
  }
  const resting = Math.abs(target - bubbleX) < 0.1 && Math.abs(bubbleSpeed) < 1 && Math.abs(tilt) < 0.1 && Math.abs(tiltSpeed) < 1;
  if (resting) {
    bubbleX = target;
    bubbleSpeed = tilt = tiltSpeed = 0;
  }
  bubbleFrame = resting ? 0 : requestAnimationFrame(animateBubble);
  drawBubble();
}
slider.addEventListener("pointerenter", placeBubble);
slider.addEventListener("focus", placeBubble);

// Flou : Windows ne permet pas de doser sa force, seulement de l'activer ou non
const blurChoices = document.querySelectorAll<HTMLInputElement>("[name=blur]");
async function applyBlur(value: string) {
  blurChoices.forEach((choice) => (choice.checked = choice.value === value));
  document.documentElement.classList.toggle("no-blur", value === "none");
  if (value === "none") await win.clearEffects();
  else await win.setEffects({ effects: [Effect.Acrylic] });
}
applyBlur(localStorage.getItem("blur") === "none" ? "none" : "acrylic");
blurChoices.forEach((choice) =>
  choice.addEventListener("change", () => {
    applyBlur(choice.value);
    localStorage.setItem("blur", choice.value);
  }),
);

// Fond uni quand la fenêtre n'est pas active (Windows le fait déjà pour le verre dépoli)
const setIdle = (idle: boolean) => document.documentElement.classList.toggle("idle", idle);
// L'état de départ vient de la page : c'est elle qui a le focus, donc win.isFocused() répond toujours non.
// On le lit une fois l'écoute en place, pour ne rater aucun changement entre les deux.
win.onFocusChanged(({ payload: focused }) => setIdle(!focused)).then(() => setIdle(!document.hasFocus()));

// Les icônes se soulèvent selon la distance de la souris
const dock = $(".dock");
const icons = [...dock.querySelectorAll<HTMLElement>("button")];
dock.addEventListener("pointermove", (event) => {
  const left = dock.getBoundingClientRect().left;
  for (const icon of icons) {
    const center = left + icon.offsetLeft - dock.offsetLeft + icon.offsetWidth / 2;
    const near = Math.max(0, 1 - Math.abs(event.clientX - center) / 110);
    icon.style.setProperty("--lift", (near * near * (3 - 2 * near)).toFixed(3));
  }
});
dock.addEventListener("pointerleave", () => icons.forEach((icon) => icon.style.removeProperty("--lift")));

// Mises à jour : recherche au lancement, puis bouton -> progression -> « Terminé » -> redémarrage
const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const toast = $("#toast");
const searchButton = $<HTMLButtonElement>("#update");
const updateButtons = [searchButton, $<HTMLButtonElement>("#toast-update")];
let found: Update | null = null;
let busy = false;

function setUpdateText(text: string) {
  $("#update-status").textContent = text;
  $("#toast-text").textContent = text;
}
function setUpdateButtons(state: "idle" | "running" | "done", label: string) {
  for (const button of updateButtons) {
    button.dataset.state = state;
    button.setAttribute("aria-disabled", String(state !== "idle"));
    button.querySelector(".update-label")!.textContent = label;
    button.setAttribute("aria-label", label === "Rechercher" ? "Rechercher une mise à jour" : label);
  }
}
function showToast(visible: boolean) {
  toast.classList.toggle("visible", visible);
  toast.inert = !visible;
}

async function searchUpdate() {
  if (busy) return;
  busy = true;
  setUpdateText("Recherche en cours…");
  try {
    found = await check({ timeout: 15_000 });
    if (found) {
      setUpdateButtons("idle", "Mettre à jour");
      setUpdateText(`La version ${found.version} est disponible.`);
      showToast(true);
    } else {
      setUpdateText("Palabre est à jour.");
    }
  } catch (error) {
    console.warn("Recherche de mise à jour impossible :", error);
    setUpdateText("Impossible de vérifier. Regarde ta connexion, puis réessaie.");
  }
  busy = false;
}

async function installUpdate(update: Update) {
  if (busy) return;
  busy = true;
  const progress = (part: number) =>
    updateButtons.forEach((button) => button.style.setProperty("--progress", String(part)));
  progress(0);
  setUpdateButtons("running", "Mettre à jour");
  setUpdateText(`Téléchargement de la version ${update.version}…`);
  try {
    let total = 0;
    let received = 0;
    await update.download((event) => {
      if (event.event === "Started") total = event.data.contentLength ?? 0;
      else if (event.event === "Progress") received += event.data.chunkLength;
      if (total) progress(Math.min(received / total, 1));
    });
    progress(1);
    await wait(350);
    setUpdateButtons("done", "Terminé");
    setUpdateText("Palabre va redémarrer.");
    await wait(1200);
    // Windows ferme l'appli ici, installe la nouvelle version et la relance
    await update.install();
  } catch (error) {
    console.error("Mise à jour impossible :", error);
    setUpdateButtons("idle", "Mettre à jour");
    setUpdateText("La mise à jour a échoué. Tu peux réessayer.");
    busy = false;
  }
}
updateButtons.forEach((button) =>
  button.addEventListener("click", () => (found ? installUpdate(found) : searchUpdate())),
);
$("#toast-close").addEventListener("click", () => showToast(false));
getVersion().then((version) => ($("#version").textContent = `Version ${version}`));
setTimeout(searchUpdate, 1500);

// Horloge
let timer = 0;
function tick() {
  const now = new Date();
  $("#clock").textContent = now.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
  $("#date").textContent = now.toLocaleDateString("fr-FR", { weekday: "long", day: "numeric", month: "long" });
  // Un seul réveil par minute, pile au changement d'heure
  clearTimeout(timer);
  timer = window.setTimeout(tick, 60_050 - (now.getTime() % 60_000));
}
tick();
// Remet l'heure à jour au retour d'une fenêtre réduite ou d'une mise en veille
document.addEventListener("visibilitychange", () => document.hidden || tick());
win.onFocusChanged(({ payload: focused }) => focused && tick());
