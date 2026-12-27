/** Recadrage : on déplace et on zoome l'image derrière un cadre fixe, avec un aperçu du profil. */
export type Shape = "avatar" | "banner";
export const sizes = {
  avatar: { width: 256, height: 256 },
  banner: { width: 960, height: 360 },
};
const MAX_ZOOM = 5;

const $ = <T extends Element>(selector: string) => document.querySelector<T>(selector)!;
const dialog = $<HTMLDialogElement>("#crop");
const stage = $<HTMLCanvasElement>("#crop-stage");
const zoomer = $<HTMLInputElement>("#crop-zoom");
const small = { avatar: $<HTMLCanvasElement>("#mini-avatar"), banner: $<HTMLCanvasElement>("#mini-banner") };

let image: ImageBitmap | null = null;
let shape: Shape = "avatar";
let zoom = 1;
/** Le point de l'image placé au centre du cadre. */
let center = { x: 0, y: 0 };
let frame = 0;

/** La plus petite échelle qui remplit le cadre, puis le zoom choisi. */
const scaleFor = (width: number, height: number) => Math.max(width / image!.width, height / image!.height) * zoom;

/** Le cadre, au milieu de la zone de travail. */
function frameSize() {
  const { width, height } = sizes[shape];
  const fit = Math.min((stage.clientWidth - 32) / width, (stage.clientHeight - 28) / height);
  return { width: width * fit, height: height * fit };
}
function clamp() {
  zoom = Math.max(1, Math.min(MAX_ZOOM, zoom));
  const { width, height } = sizes[shape];
  const scale = scaleFor(width, height);
  // L'image couvre toujours tout le cadre
  const [halfWidth, halfHeight] = [width / scale / 2, height / scale / 2];
  center.x = Math.max(halfWidth, Math.min(image!.width - halfWidth, center.x));
  center.y = Math.max(halfHeight, Math.min(image!.height - halfHeight, center.y));
}
function paintInto(canvas: HTMLCanvasElement, width: number, height: number) {
  canvas.width = Math.round(width);
  canvas.height = Math.round(height);
  const context = canvas.getContext("2d")!;
  context.imageSmoothingQuality = "high";
  const scale = scaleFor(width, height);
  const [w, h] = [width / scale, height / scale];
  context.drawImage(image!, center.x - w / 2, center.y - h / 2, w, h, 0, 0, canvas.width, canvas.height);
}
function draw() {
  frame = 0;
  if (!image) return;
  const dots = window.devicePixelRatio;
  const [width, height] = [stage.clientWidth, stage.clientHeight];
  stage.width = Math.round(width * dots);
  stage.height = Math.round(height * dots);
  const context = stage.getContext("2d")!;
  context.scale(dots, dots);
  context.imageSmoothingQuality = "high";
  const hole = frameSize();
  const scale = scaleFor(hole.width, hole.height);
  context.drawImage(
    image,
    width / 2 - center.x * scale,
    height / 2 - center.y * scale,
    image.width * scale,
    image.height * scale,
  );
  const outline = new Path2D();
  const [left, top] = [(width - hole.width) / 2, (height - hole.height) / 2];
  if (shape === "avatar") outline.arc(width / 2, height / 2, hole.width / 2, 0, Math.PI * 2);
  else outline.roundRect(left, top, hole.width, hole.height, 14);
  const around = new Path2D();
  around.rect(0, 0, width, height);
  around.addPath(outline);
  context.fillStyle = "rgb(12 12 14 / 0.68)";
  context.fill(around, "evenodd");
  context.strokeStyle = "#fff";
  context.lineWidth = 2;
  context.stroke(outline);

  const mini = small[shape];
  paintInto(mini, mini.clientWidth * dots, mini.clientHeight * dots);
}
function update() {
  clamp();
  zoomer.value = String(zoom);
  zoomer.style.setProperty("--fill", `${((zoom - 1) / (MAX_ZOOM - 1)) * 100}%`);
  frame ||= requestAnimationFrame(draw);
}
/** Zoome en gardant en place le point sous la souris. */
function zoomAt(next: number, x = 0, y = 0) {
  const hole = frameSize();
  const before = scaleFor(hole.width, hole.height);
  zoom = Math.max(1, Math.min(MAX_ZOOM, next));
  const after = scaleFor(hole.width, hole.height);
  center.x += x / before - x / after;
  center.y += y / before - y / after;
  update();
}
function move(x: number, y: number) {
  const hole = frameSize();
  const scale = scaleFor(hole.width, hole.height);
  center.x -= x / scale;
  center.y -= y / scale;
  update();
}
function reset() {
  zoom = 1;
  center = { x: image!.width / 2, y: image!.height / 2 };
  update();
}

let from = { x: 0, y: 0 };
stage.addEventListener("pointerdown", (event) => {
  if (event.button !== 0) return;
  stage.setPointerCapture(event.pointerId);
  from = { x: event.clientX, y: event.clientY };
});
function drag({ clientX: x, clientY: y }: PointerEvent) {
  move(x - from.x, y - from.y);
  from = { x, y };
}
stage.addEventListener("pointermove", (event) => {
  if (stage.hasPointerCapture(event.pointerId)) drag(event);
});
stage.addEventListener(
  "wheel",
  (event) => {
    event.preventDefault();
    const box = stage.getBoundingClientRect();
    const [x, y] = [event.clientX - box.left - box.width / 2, event.clientY - box.top - box.height / 2];
    zoomAt(zoom * Math.exp(-event.deltaY * 0.0015), x, y);
  },
  { passive: false },
);
stage.addEventListener("keydown", (event) => {
  const step = event.shiftKey ? 30 : 8;
  const moves: Record<string, [number, number]> = {
    ArrowLeft: [step, 0], ArrowRight: [-step, 0], ArrowUp: [0, step], ArrowDown: [0, -step],
  };
  if (moves[event.key]) move(...moves[event.key]);
  else if (event.key === "+") zoomAt(zoom * 1.1);
  else if (event.key === "-") zoomAt(zoom / 1.1);
  else return;
  event.preventDefault();
});
zoomer.addEventListener("input", () => zoomAt(zoomer.valueAsNumber));
$("#crop-reset").addEventListener("click", reset);
$("#crop-cancel").addEventListener("click", () => dialog.close());
$("#crop-form").addEventListener("submit", (event) => {
  event.preventDefault();
  dialog.close("ok");
});
// Échap ferme le recadrage, sans quitter aussi le plein écran
dialog.addEventListener("keydown", (event) => event.key === "Escape" && event.stopPropagation());
new ResizeObserver(() => image && update()).observe(stage);

/** Rend l'image recadrée, ou `null` si la personne a annulé. L'autre image du profil sert à l'aperçu. */
export async function crop(source: ImageBitmap, wanted: Shape, other: CanvasImageSource | null, letter: string) {
  image = source;
  shape = wanted;
  dialog.dataset.shape = wanted;
  $("#crop-title").textContent = wanted === "avatar" ? "Cadrer la photo" : "Cadrer la bannière";
  dialog.returnValue = "";
  dialog.showModal();
  stage.focus({ focusVisible: false } as FocusOptions);

  const rest = small[wanted === "avatar" ? "banner" : "avatar"];
  rest.width = rest.clientWidth * window.devicePixelRatio;
  rest.height = rest.clientHeight * window.devicePixelRatio;
  if (other) rest.getContext("2d")!.drawImage(other, 0, 0, rest.width, rest.height);
  $("#mini-letter").textContent = wanted === "banner" && !other ? letter : "";
  reset();

  await new Promise((done) => dialog.addEventListener("close", done, { once: true }));
  let result: HTMLCanvasElement | null = null;
  if (dialog.returnValue === "ok") {
    result = document.createElement("canvas");
    clamp();
    paintInto(result, sizes[wanted].width, sizes[wanted].height);
  }
  image = null;
  source.close();
  return result;
}
