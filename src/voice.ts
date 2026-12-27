// Micro et sortie du son : le choix fait dans Paramètres, utilisé par les appels
const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const mic = $<HTMLSelectElement>("#mic");
const speaker = $<HTMLSelectElement>("#speaker");
const volume = $<HTMLInputElement>("#volume");
const test = $<HTMLButtonElement>("#mic-test");
const note = $("#voice-note");

/** Prévenu quand un choix change, pour l'appliquer pendant un appel. */
export const changed = new EventTarget();
export const loudness = () => volume.valueAsNumber / 100;

/** Le micro choisi. S'il est débranché, celui de Windows. */
export async function openMic() {
  const audio = { echoCancellation: true, noiseSuppression: true, autoGainControl: true };
  const wanted = localStorage.getItem("mic");
  try {
    const stream = await navigator.mediaDevices
      .getUserMedia({ audio: wanted ? { ...audio, deviceId: { exact: wanted } } : audio })
      .catch((error: DOMException) => {
        if (wanted && ["NotFoundError", "OverconstrainedError"].includes(error.name)) {
          return navigator.mediaDevices.getUserMedia({ audio });
        }
        throw error;
      });
    // L'autorisation vient peut-être d'être donnée : les noms sont maintenant visibles
    void list();
    return stream;
  } catch (error) {
    const { name } = error as DOMException;
    if (name === "NotAllowedError") {
      throw "Palabre n'a pas accès au micro. Vérifie dans Windows : Paramètres, Confidentialité et sécurité, Microphone.";
    }
    if (name === "NotFoundError") throw "Aucun micro trouvé. Branche-en un, puis réessaie.";
    throw "Le micro ne répond pas. Une autre application l'utilise peut-être.";
  }
}

/** Envoie le son vers la sortie choisie, ou celle de Windows si elle a disparu. */
export async function route(sound: { setSinkId?: (id: string) => Promise<void> }) {
  await sound.setSinkId?.(localStorage.getItem("speaker") ?? "").catch(() => sound.setSinkId?.("").catch(() => {}));
}

async function list() {
  const devices = await navigator.mediaDevices.enumerateDevices();
  const fill = (select: HTMLSelectElement, kind: MediaDeviceKind, key: string) => {
    const found = devices.filter((d) => d.kind === kind && d.label && !["default", "communications", ""].includes(d.deviceId));
    select.replaceChildren(new Option("Par défaut de Windows", ""), ...found.map((d) => new Option(d.label, d.deviceId)));
    const wanted = localStorage.getItem(key) ?? "";
    select.value = found.some((d) => d.deviceId === wanted) ? wanted : "";
    return found.length;
  };
  const known = fill(mic, "audioinput", "mic") + fill(speaker, "audiooutput", "speaker");
  if (!stopTest) note.textContent = known ? "" : "Clique sur « Tester le micro » pour voir tes appareils.";
}

const keep = (select: HTMLSelectElement, key: string) =>
  select.addEventListener("change", () => {
    if (select.value) localStorage.setItem(key, select.value);
    else localStorage.removeItem(key);
    changed.dispatchEvent(new Event(key));
    if (key === "mic" && stopTest) {
      stopTest();
      void startTest();
    }
  });
keep(mic, "mic");
keep(speaker, "speaker");

function showVolume() {
  volume.style.setProperty("--fill", `${volume.value}%`);
  $("#volume-value").textContent = `${volume.value} %`;
}
const saved = Number(localStorage.getItem("volume") ?? 100);
volume.value = String(saved >= 0 && saved <= 100 ? saved : 100);
showVolume();
volume.addEventListener("input", () => {
  showVolume();
  localStorage.setItem("volume", volume.value);
  changed.dispatchEvent(new Event("volume"));
});

// Test du micro : une barre qui bouge avec la voix. Rien n'est enregistré ni envoyé.
let stopTest: (() => void) | null = null;
async function startTest() {
  test.disabled = true;
  try {
    const stream = await openMic();
    const context = new AudioContext();
    const meter = context.createAnalyser();
    context.createMediaStreamSource(stream).connect(meter);
    const wave = new Float32Array(meter.fftSize);
    let frame = 0;
    const draw = () => {
      meter.getFloatTimeDomainData(wave);
      const level = Math.sqrt(wave.reduce((sum, value) => sum + value * value, 0) / wave.length);
      $("#level").style.setProperty("--level", String(Math.min(1, level * 6)));
      frame = requestAnimationFrame(draw);
    };
    draw();
    stopTest = () => {
      cancelAnimationFrame(frame);
      stream.getTracks().forEach((track) => track.stop());
      void context.close();
      stopTest = null;
      $("#level").style.setProperty("--level", "0");
      test.textContent = "Tester le micro";
      note.textContent = "";
    };
    test.textContent = "Arrêter le test";
    note.textContent = "Parle : la barre doit bouger. Rien n'est enregistré.";
  } catch (error) {
    note.textContent = String(error);
  }
  test.disabled = false;
}
test.addEventListener("click", () => (stopTest ? stopTest() : startTest()));
// En quittant la page, le micro est coupé
document.querySelectorAll("[data-view]").forEach((tab) => tab.addEventListener("click", () => stopTest?.()));
navigator.mediaDevices.addEventListener("devicechange", () => void list());
void list();
