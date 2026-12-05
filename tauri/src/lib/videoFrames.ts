// Drawing a video's frame onto a canvas. WebKit reports a fresh video's first
// seek done before that frame can be drawn, and the draw leaves the canvas
// as it was; a moment later, a frame or so on, the frame is there.

const delay = (ms: number) => new Promise((done) => setTimeout(done, ms));

function seeked(video: HTMLVideoElement, ms: number): Promise<boolean> {
  return new Promise((resolve) => {
    const done = (ok: boolean) => {
      video.removeEventListener("seeked", onSeeked);
      clearTimeout(timer);
      resolve(ok);
    };
    const onSeeked = () => done(true);
    const timer = setTimeout(() => done(false), ms);
    video.addEventListener("seeked", onSeeked);
  });
}

/** Every sampled pixel of the area is see-through or close to black. */
export function blank(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
): boolean {
  const t = ctx.getTransform();
  const left = Math.round(x * t.a + t.e);
  const top = Math.round(y * t.d + t.f);
  const width = Math.max(1, Math.round(w * t.a));
  const height = Math.max(1, Math.round(h * t.d));
  const data = ctx.getImageData(left, top, width, height).data;
  const step = 4 * 37;
  for (let i = 0; i < data.length; i += step) {
    if (data[i + 3]! > 0 && (data[i]! > 12 || data[i + 1]! > 12 || data[i + 2]! > 12)) return false;
  }
  return true;
}

/** Waits until the frame at the playhead has loaded, or `ms` passes. */
async function frameLoaded(video: HTMLVideoElement, ms: number): Promise<void> {
  for (let waited = 0; video.readyState < 2 && waited < ms; waited += 50) await delay(50);
}

/** Where each try seeks, after `ms`: a frame or so later each time, to make the decoder run again. */
const NUDGES_MS = [0, 0, 40, 80, 160, 320];

/**
 * Seeks `video` to `ms` and draws that frame into the area of `ctx`; false
 * when the seek never finished or the frame stopped being `wanted`. A frame
 * that draws black is tried again a moment later, a frame or so on, before it
 * is taken as black.
 */
export async function drawFrameAt(
  video: HTMLVideoElement,
  ms: number,
  ctx: CanvasRenderingContext2D,
  area: { x: number; y: number; w: number; h: number },
  { timeoutMs = 4000, wanted = () => true }: { timeoutMs?: number; wanted?: () => boolean } = {},
): Promise<boolean> {
  const { x, y, w, h } = area;
  const lengthMs = Number.isFinite(video.duration) ? video.duration * 1000 : Infinity;
  for (const [attempt, nudge] of NUDGES_MS.entries()) {
    if (attempt > 0) await delay(150);
    video.currentTime = Math.min(ms + nudge, lengthMs) / 1000;
    if (!(await seeked(video, timeoutMs))) return false;
    await frameLoaded(video, 1000);
    if (!wanted()) return false;
    // Cleared first, so a draw that leaves it untouched shows as blank
    ctx.clearRect(x, y, w, h);
    ctx.drawImage(video, x, y, w, h);
    if (!blank(ctx, x, y, w, h)) return true;
  }
  return true;
}
