import { api } from "./api-shim";
import { mediaUrl } from "./asset-url";

// A clip's cover is drawn by the webview, which can decode the video: the
// frame a second in, scaled down, saved back so the next launch just shows it.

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

async function capture(clipId: number): Promise<boolean> {
  const video = document.createElement("video");
  video.muted = true;
  video.preload = "auto";
  video.setAttribute("playsinline", "");
  try {
    video.src = mediaUrl("clip", clipId);
    await once(video, "loadeddata");
    video.currentTime = Math.min(1, video.duration / 2 || 0);
    await once(video, "seeked");
    if (!video.videoWidth) return false;
    const canvas = document.createElement("canvas");
    canvas.width = THUMB_WIDTH;
    canvas.height = Math.round((THUMB_WIDTH * video.videoHeight) / video.videoWidth);
    canvas.getContext("2d")?.drawImage(video, 0, 0, canvas.width, canvas.height);
    await api.saveClipThumbnail(clipId, canvas.toDataURL("image/jpeg", 0.8));
    return true;
  } finally {
    video.removeAttribute("src");
    video.load();
  }
}

/** Draws and saves a clip's thumbnail; true once it is stored. */
export const ensureThumbnail = createSerialQueue(capture, false);
