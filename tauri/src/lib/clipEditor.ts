// The clip editor's arithmetic: the selected range and its handles, the
// filmstrip's window onto the video, and the time fields. All in the video's
// own milliseconds.

import { MIN_CLIP_MS } from "./recordings";

export interface ClipRange {
  startMs: number;
  endMs: number;
}

export type Handle = "start" | "end" | "move";

/** How long a new clip is, from the playhead. */
export const NEW_CLIP_MS = 20_000;

/** How much of the video the filmstrip shows at each zoom step, narrowest first. */
export const ZOOM_STEPS_MS = [10_000, 30_000, 60_000, 120_000, 300_000, 600_000];

const clamp = (value: number, min: number, max: number) => Math.min(Math.max(value, min), max);

/** The range a new clip starts as: from the playhead, as long as the video allows. */
export function initialRange(nowMs: number, durationMs: number): ClipRange {
  const length = Math.min(NEW_CLIP_MS, durationMs);
  const startMs = clamp(nowMs, 0, Math.max(0, durationMs - length));
  return { startMs, endMs: startMs + length };
}

/**
 * The range after dragging `handle` to `toMs` (`start`, `end`), or by
 * `toMs` (`move`, a change since the drag began, applied to `from`). A handle
 * stops a second short of the other one, and nothing leaves the video.
 */
export function dragRange(
  from: ClipRange,
  handle: Handle,
  toMs: number,
  durationMs: number,
): ClipRange {
  const min = Math.min(MIN_CLIP_MS, durationMs);
  switch (handle) {
    case "start":
      return { startMs: clamp(toMs, 0, from.endMs - min), endMs: from.endMs };
    case "end":
      return { startMs: from.startMs, endMs: clamp(toMs, from.startMs + min, durationMs) };
    case "move": {
      const length = from.endMs - from.startMs;
      const startMs = clamp(from.startMs + toMs, 0, durationMs - length);
      return { startMs, endMs: startMs + length };
    }
  }
}

export interface View {
  startMs: number;
  endMs: number;
}

/** The narrowest zoom step that shows the range with room around it. */
export function fitZoom(range: ClipRange, durationMs: number): number {
  const want = (range.endMs - range.startMs) * 1.5;
  return ZOOM_STEPS_MS.find((step) => step >= want && step < durationMs) ?? durationMs;
}

/** The filmstrip's window of `spanMs` centred on the range, kept inside the video. */
export function viewAround(range: ClipRange, spanMs: number, durationMs: number): View {
  const span = Math.min(spanMs, durationMs);
  const centre = (range.startMs + range.endMs) / 2;
  const startMs = clamp(centre - span / 2, 0, Math.max(0, durationMs - span));
  return { startMs, endMs: startMs + span };
}

/** The window moved by `deltaMs`, kept inside the video. */
export function shiftView(view: View, deltaMs: number, durationMs: number): View {
  const span = view.endMs - view.startMs;
  const startMs = clamp(view.startMs + deltaMs, 0, Math.max(0, durationMs - span));
  return { startMs, endMs: startMs + span };
}

/** The window moved by most of its width, `direction` -1 back or 1 on. */
export const panView = (view: View, direction: 1 | -1, durationMs: number): View =>
  shiftView(view, direction * (view.endMs - view.startMs) * 0.8, durationMs);

/**
 * The window scaled by `factor` (below 1 zooms in) around `anchorMs`, which
 * keeps its place in the window: no narrower than the narrowest zoom step and
 * no wider than the whole video.
 */
export function zoomAt(view: View, anchorMs: number, factor: number, durationMs: number): View {
  const span = view.endMs - view.startMs;
  const next = clamp(span * factor, Math.min(ZOOM_STEPS_MS[0]!, durationMs), durationMs);
  const share = span > 0 ? clamp((anchorMs - view.startMs) / span, 0, 1) : 0.5;
  const startMs = clamp(anchorMs - share * next, 0, Math.max(0, durationMs - next));
  return { startMs, endMs: startMs + next };
}

/** Times to label under the filmstrip: a round step that gives about six. */
export function tickTimes(view: View): number[] {
  const span = view.endMs - view.startMs;
  const step =
    [1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000].find(
      (s) => span / s <= 8,
    ) ?? 1_200_000;
  const out: number[] = [];
  for (let ms = Math.ceil(view.startMs / step) * step; ms <= view.endMs; ms += step) out.push(ms);
  return out;
}

/** Where each filmstrip frame is taken: the middle of each of `count` equal slots. */
export function frameTimes(view: View, count: number): number[] {
  const slot = (view.endMs - view.startMs) / Math.max(1, count);
  return Array.from({ length: Math.max(0, count) }, (_, i) =>
    Math.round(view.startMs + slot * (i + 0.5)),
  );
}

/** `m:ss.t` for a time field. */
export function formatPrecise(ms: number): string {
  const tenths = Math.round(Math.max(0, ms) / 100);
  const minutes = Math.floor(tenths / 600);
  const seconds = (tenths % 600) / 10;
  return `${minutes}:${seconds.toFixed(1).padStart(4, "0")}`;
}

/** A time typed as `m:ss`, `m:ss.t`, `h:mm:ss` or plain seconds, or null. */
export function parseTime(text: string): number | null {
  const parts = text.trim().split(":");
  if (parts.length > 3 || parts.some((p) => !/^\d+(\.\d+)?$/.test(p))) return null;
  const seconds = parts.reduce((total, part) => total * 60 + Number(part), 0);
  return Number.isFinite(seconds) ? Math.round(seconds * 1000) : null;
}
