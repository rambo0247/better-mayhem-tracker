import { api } from "./api-shim";
import { mediaUrl } from "./asset-url";
import { coverMs } from "./recordings";
import { drawFrameAt } from "./videoFrames";

// Thumbnails are drawn by the webview, which can decode the video: a clip's
// frame a second in, a full game's at its busiest fight, scaled down and saved
// back so the next launch just shows them.

export const THUMB_WIDTH = 320;
const WAIT_MS = 15_000;

/** Runs one job at a time, and one per key however often it is asked for. */
export function createSerialQueue<K, R>(run: (key: K) => Promise<R>, failed: R) {
  let tail: Promise<unknown> = Promise.resolve();
  const pending = new Map<K, Promise<R>>();
  return (key: K): Promise<R> => {
    const known = pending.get(key);
    if (known) return known;
    const job = tail
      .then(() => run(key))
      .catch(() => failed)
      .finally(() => pending.delete(key));
    pending.set(key, job);
    tail = job;
    return job;
  };
}

function once(target: HTMLVideoElement, event: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`video ${event} timed out`)), WAIT_MS);
    const done = () => {
      clearTimeout(timer);
      target.removeEventListener("error", fail);
      resolve();
    };
    const fail = () => {
      clearTimeout(timer);
      target.removeEventListener(event, done);
      reject(new Error("video failed to load"));
    };
    target.addEventListener(event, done, { once: true });
    target.addEventListener("error", fail, { once: true });
  });
}

/** A frame of `src` at `atMs` (or a second in), scaled down, as a JPEG data URL. */
async function frameAt(src: string, atMs: number | null): Promise<string | null> {
  const video = document.createElement("video");
  video.muted = true;
  video.preload = "auto";
  video.setAttribute("playsinline", "");
  try {
    video.src = src;
    await once(video, "loadeddata");
    const lengthMs = (video.duration || 0) * 1000;
    if (!video.videoWidth) return null;
    const canvas = document.createElement("canvas");
    canvas.width = THUMB_WIDTH;
    canvas.height = Math.round((THUMB_WIDTH * video.videoHeight) / video.videoWidth);
    const ctx = canvas.getContext("2d");
    const at = atMs === null ? Math.min(1000, lengthMs / 2) : Math.min(atMs, lengthMs);
    const area = { x: 0, y: 0, w: canvas.width, h: canvas.height };
    if (!ctx || !(await drawFrameAt(video, at, ctx, area, { timeoutMs: WAIT_MS }))) return null;
    return canvas.toDataURL("image/jpeg", 0.8);
  } finally {
    video.removeAttribute("src");
    video.load();
  }
}

async function drawThumbnail(clipId: number): Promise<boolean> {
  const jpeg = await frameAt(mediaUrl("clip", clipId), null);
  if (!jpeg) return false;
  await api.saveThumbnail("clip", clipId, jpeg);
  return true;
}

// A full game's cover is a frame from its busiest fight
async function drawCover(gameId: number): Promise<boolean> {
  const [game, events] = await Promise.all([api.getGameMedia(gameId), api.getGameEvents(gameId)]);
  const recording = game?.recording;
  if (!game || !recording) return false;
  const jpeg = await frameAt(mediaUrl("recording", recording.id), coverMs(game, events ?? []));
  if (!jpeg) return false;
  await api.saveThumbnail("recording", recording.id, jpeg);
  return true;
}

/** Draws and saves a clip's thumbnail; true once it is stored. */
export const ensureThumbnail = createSerialQueue(drawThumbnail, false);

/** Draws and saves a game's full-recording cover, by game id; true once it is stored. */
export const ensureCover = createSerialQueue(drawCover, false);
