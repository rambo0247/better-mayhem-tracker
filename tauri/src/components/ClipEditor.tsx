import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  onSettled,
  Show,
  untrack,
} from "solid-js";
import {
  type ClipRange,
  dragRange,
  fitZoom,
  formatPrecise,
  frameTimes,
  type Handle,
  panView,
  parseTime,
  shiftView,
  tickTimes,
  type View,
  viewAround,
  zoomAt,
} from "../lib/clipEditor";
import type { GameEvent } from "../bindings";
import { formatGameTime } from "../lib/gameEvents";
import type { PlacedMarker } from "../lib/recordings";
import { drawFrameAt } from "../lib/videoFrames";
import MarkerPills from "./MarkerPills";
import { ChevronLeftIcon, ChevronRightIcon, XIcon } from "./icons";
import { ScissorsIcon } from "./recordingIcons";

const STRIP_HEIGHT = 56;
/** Each filmstrip frame keeps the video's 16:9 at the strip's height. */
const FRAME_WIDTH = Math.round((STRIP_HEIGHT * 16) / 9);

/**
 * Keeps `set` at `el`'s width as it resizes; the cleanup to return from the
 * component's onSettled. Where there's no ResizeObserver (tests) the first
 * width is all there is.
 */
export function watchWidth(
  el: HTMLElement | undefined,
  set: (width: number) => void,
): (() => void) | undefined {
  if (!el) return undefined;
  set(el.clientWidth);
  if (typeof ResizeObserver === "undefined") return undefined;
  const observer = new ResizeObserver(() => set(el.clientWidth));
  observer.observe(el);
  return () => observer.disconnect();
}

/** Waits for `event` on `target`, or gives up after `ms`. */
function once(target: EventTarget, event: string, ms = 4000): Promise<boolean> {
  return new Promise((resolve) => {
    const done = (ok: boolean) => {
      target.removeEventListener(event, onEvent);
      clearTimeout(timer);
      resolve(ok);
    };
    const onEvent = () => done(true);
    const timer = setTimeout(() => done(false), ms);
    target.addEventListener(event, onEvent);
  });
}

// Frames from the video across the window, drawn left to right as they decode
// on a hidden copy of the video, so the one playing above never moves
function Filmstrip(props: { src: string; view: View; width: number }) {
  let canvas: HTMLCanvasElement | undefined;
  const reader = document.createElement("video");
  reader.muted = true;
  reader.preload = "auto";
  let generation = 0;
  onCleanup(() => {
    generation++;
    reader.removeAttribute("src");
    reader.load?.();
  });

  createEffect(
    () => [props.src, props.view.startMs, props.view.endMs, props.width] as const,
    ([src, startMs, endMs, width]) => {
      const run = ++generation;
      const ctx = canvas?.getContext("2d");
      if (!canvas || !ctx || width <= 0) return;
      const ratio = window.devicePixelRatio || 1;
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(STRIP_HEIGHT * ratio);
      ctx.scale(ratio, ratio);
      ctx.fillStyle = "#0b1230";
      ctx.fillRect(0, 0, width, STRIP_HEIGHT);
      const count = Math.max(1, Math.ceil(width / FRAME_WIDTH));
      const slot = width / count;
      const times = frameTimes({ startMs, endMs }, count);
      void (async () => {
        if (reader.getAttribute("src") !== src) {
          reader.src = src;
          if (!(await once(reader, "loadeddata"))) return;
        }
        for (const [i, ms] of times.entries()) {
          if (run !== generation) return;
          const area = { x: i * slot, y: 0, w: slot, h: STRIP_HEIGHT };
          const wanted = () => run === generation;
          if (!(await drawFrameAt(reader, ms, ctx, area, { wanted }))) return;
        }
      })();
    },
  );

  return (
    <canvas
      ref={(el) => (canvas = el)}
      class="absolute inset-0 h-full w-full rounded-[4px]"
      aria-hidden="true"
    />
  );
}

// A start or end time typed in place, applied when the field is left or
// Enter is pressed; anything it can't read puts the old time back
function TimeField(props: { label: string; ms: number; onCommit: (ms: number) => void }) {
  let field: HTMLInputElement | undefined;
  const commit = () => {
    if (!field) return;
    const ms = parseTime(field.value);
    if (ms === null) field.value = formatPrecise(props.ms);
    else props.onCommit(ms);
  };
  return (
    <input
      ref={(el) => (field = el)}
      aria-label={props.label}
      value={formatPrecise(props.ms)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        if (e.key === "Escape" && field) field.value = formatPrecise(props.ms);
      }}
      class="font-num h-9 w-[92px] rounded-md border border-lol-border bg-black/30 px-2.5 text-center text-[14px] text-lol-text-bright focus:border-lol-gold/60 focus:outline-none"
    />
  );
}

/**
 * The clip editor under the player: a filmstrip of the video around the
 * selection, handles to drag its start and end (or the whole of it), zoom
 * and pan, exact time fields, and Create clip. The selection is the parent's,
 * so the player can draw it on its own track and stop playback at its end.
 */
export default function ClipEditor(props: {
  /** The video's moments, drawn as pills over the filmstrip's window */
  placed: PlacedMarker[];
  events: GameEvent[];
  src: string;
  durationMs: number;
  /** The playhead, in the video's own time */
  nowMs: number;
  range: ClipRange;
  onRange: (range: ClipRange) => void;
  /** Shows a moment in the player, as a handle is dragged */
  onPreview: (ms: number) => void;
  onCancel: () => void;
  onCreate: (title: string) => void;
  /** The title a clip of the selection gets when none is typed */
  suggestedTitle: string;
  busy: boolean;
}) {
  let strip: HTMLDivElement | undefined;
  const [width, setWidth] = createSignal(0);
  onSettled(() => watchWidth(strip, setWidth));
  const [title, setTitle] = createSignal("");
  // The window starts fitted around the selection, then follows zoom and pan
  const [view, setView] = createSignal<View>(
    untrack(() =>
      viewAround(props.range, fitZoom(props.range, props.durationMs), props.durationMs),
    ),
  );
  const span = () => Math.max(1, view().endMs - view().startMs);
  const pct = (ms: number) => `${((ms - view().startMs) / span()) * 100}%`;
  const msAt = (clientX: number) => {
    const rect = strip!.getBoundingClientRect();
    return view().startMs + ((clientX - rect.left) / Math.max(1, rect.width)) * span();
  };

  let drag: { handle: Handle; downMs: number; from: ClipRange } | null = null;
  const startDrag = (handle: Handle) => (e: PointerEvent) => {
    e.stopPropagation();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    drag = { handle, downMs: msAt(e.clientX), from: props.range };
  };
  const moveDrag = (e: PointerEvent) => {
    if (!drag) return;
    const at = msAt(e.clientX);
    const to = drag.handle === "move" ? at - drag.downMs : at;
    const next = dragRange(drag.from, drag.handle, to, props.durationMs);
    props.onRange(next);
    props.onPreview(drag.handle === "end" ? next.endMs : next.startMs);
  };
  const endDrag = () => (drag = null);

  // Scrolling zooms around the moment under the cursor (a trackpad's pinch
  // too), and scrolling sideways pans
  let grid: HTMLDivElement | undefined;
  onSettled(() => {
    const el = grid;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const scale = e.deltaMode === 1 ? 16 : 1;
      const dx = e.deltaX * scale;
      const dy = e.deltaY * scale;
      if (Math.abs(dx) > Math.abs(dy)) {
        const rect = strip!.getBoundingClientRect();
        setView((v) => shiftView(v, (dx / Math.max(1, rect.width)) * span(), props.durationMs));
      } else {
        setView((v) => zoomAt(v, msAt(e.clientX), Math.exp(dy * 0.002), props.durationMs));
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  });
  const pan = (direction: 1 | -1) => setView((v) => panView(v, direction, props.durationMs));
  const lengthMs = createMemo(() => props.range.endMs - props.range.startMs);
  const ticks = createMemo(() => tickTimes(view()));

  return (
    <div class="mt-2 rounded-lg border border-lol-line bg-black/25 px-3 pb-3 pt-1" data-clip-editor>
      {/* One grid, so the pills, the filmstrip and its times line up at any
          width, with pan buttons either side of the strip */}
      <div
        ref={(el) => (grid = el)}
        class="grid grid-cols-[2rem_minmax(0,1fr)_2rem] items-center gap-x-1.5"
      >
        <div class="col-start-2">
          <MarkerPills
            placed={props.placed}
            startMs={view().startMs}
            endMs={view().endMs}
            events={props.events}
            onSeek={(ms) => props.onPreview(ms)}
          />
        </div>
        <button class="btn-icon col-start-1" title="Earlier" onClick={() => pan(-1)}>
          <ChevronLeftIcon class="h-4 w-4" />
        </button>
        <div
          ref={(el) => (strip = el)}
          class="relative min-w-0 cursor-pointer touch-none select-none overflow-hidden rounded-[4px]"
          style={{ height: `${STRIP_HEIGHT}px` }}
          onPointerDown={(e) => props.onPreview(msAt(e.clientX))}
          data-testid="filmstrip"
        >
          <Filmstrip src={props.src} view={view()} width={width()} />
          {/* Outside the selection is dimmed */}
          <div
            class="pointer-events-none absolute inset-y-0 left-0 bg-black/55"
            style={{ width: pct(props.range.startMs) }}
          />
          <div
            class="pointer-events-none absolute inset-y-0 right-0 bg-black/55"
            style={{ left: pct(props.range.endMs) }}
          />
          <div
            class="absolute inset-y-0 cursor-grab border-y-2 border-lol-gold active:cursor-grabbing"
            style={{
              left: pct(props.range.startMs),
              width: `calc(${pct(props.range.endMs)} - ${pct(props.range.startMs)})`,
            }}
            onPointerDown={startDrag("move")}
            onPointerMove={moveDrag}
            onPointerUp={endDrag}
            data-testid="clip-selection"
          >
            <span
              class="absolute inset-y-[-2px] left-0 flex w-3 -translate-x-1/2 cursor-ew-resize items-center justify-center rounded-[3px] bg-lol-gold"
              onPointerDown={startDrag("start")}
              onPointerMove={moveDrag}
              onPointerUp={endDrag}
              aria-label="Clip start"
            >
              <span class="h-4 w-0.5 rounded-full bg-black/60" />
            </span>
            <span
              class="absolute inset-y-[-2px] right-0 flex w-3 translate-x-1/2 cursor-ew-resize items-center justify-center rounded-[3px] bg-lol-gold"
              onPointerDown={startDrag("end")}
              onPointerMove={moveDrag}
              onPointerUp={endDrag}
              aria-label="Clip end"
            >
              <span class="h-4 w-0.5 rounded-full bg-black/60" />
            </span>
          </div>
          <Show when={props.nowMs >= view().startMs && props.nowMs <= view().endMs}>
            <span
              class="pointer-events-none absolute inset-y-0 w-0.5 -translate-x-1/2 bg-white shadow-[0_0_4px_rgb(0_0_0/0.8)]"
              style={{ left: pct(props.nowMs) }}
            />
          </Show>
        </div>
        <button class="btn-icon" title="Later" onClick={() => pan(1)}>
          <ChevronRightIcon class="h-4 w-4" />
        </button>
        <div class="relative col-start-2 mt-1 h-4">
          <For each={ticks()}>
            {(ms) => (
              <span
                class="font-num absolute -translate-x-1/2 text-[11px] text-lol-text"
                style={{ left: pct(ms) }}
              >
                {formatGameTime(ms)}
              </span>
            )}
          </For>
        </div>
      </div>

      {/* Title, then the times, then the actions: each group wraps whole */}
      <div class="mt-3 flex flex-wrap items-center gap-x-3 gap-y-2">
        <input
          aria-label="Clip title"
          placeholder={props.suggestedTitle}
          value={title()}
          onInput={(e) => setTitle((e.target as HTMLInputElement).value)}
          class="h-9 min-w-[8rem] flex-[1_1_9rem] rounded-md border border-lol-border bg-black/30 px-3 text-[14px] text-lol-text-bright placeholder:text-lol-text/60 focus:border-lol-gold/60 focus:outline-none"
        />
        <div class="flex items-center gap-2">
          <TimeField
            label="Clip start"
            ms={props.range.startMs}
            onCommit={(ms) => {
              const next = dragRange(props.range, "start", ms, props.durationMs);
              props.onRange(next);
              props.onPreview(next.startMs);
            }}
          />
          <span class="text-[13px] text-lol-text">to</span>
          <TimeField
            label="Clip end"
            ms={props.range.endMs}
            onCommit={(ms) => {
              const next = dragRange(props.range, "end", ms, props.durationMs);
              props.onRange(next);
              props.onPreview(next.endMs);
            }}
          />
          <span class="font-num w-12 text-[13px] text-lol-text" data-testid="clip-length">
            {formatGameTime(lengthMs())}
          </span>
        </div>
        <div class="ml-auto flex items-center gap-2">
          <button
            class="btn-icon"
            title="Cancel"
            onClick={() => props.onCancel()}
            disabled={props.busy}
          >
            <XIcon class="h-4 w-4" />
          </button>
          <button
            class="btn btn-primary"
            disabled={props.busy}
            onClick={() => props.onCreate(title().trim() || props.suggestedTitle)}
          >
            <ScissorsIcon class="h-4 w-4" />
            Create clip
          </button>
        </div>
      </div>
    </div>
  );
}
