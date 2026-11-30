import { createMemo, createSignal, For, onSettled } from "solid-js";
import type { GameEvent } from "../bindings";
import { formatGameTime, type Marker } from "../lib/gameEvents";
import { layoutMarkers, type PlacedMarker, seekPointMs } from "../lib/recordings";
import { watchWidth } from "./ClipEditor";
import { TimelineMarker } from "./EventTimeline";

/**
 * A row of marker pills over a window of a video or a game, `startMs` to
 * `endMs`: the whole video above the player's track, the clip editor's zoomed
 * window above its filmstrip, where a fight gets a pill of its own, or one
 * side's moments on a match's timeline. Moments that would overlap share a
 * pill, an icon and a count per kind of moment. A moment seeks the player
 * (`onSeek`), links to the viewer (`href`), or with neither is only a mark.
 */
export default function MarkerPills(props: {
  placed: PlacedMarker[];
  startMs: number;
  endMs: number;
  events: GameEvent[];
  onSeek?: (ms: number) => void;
  href?: (marker: Marker) => string | undefined;
  /** Which edge of the row the pills sit on: the bottom, over a track, by default */
  align?: "top" | "bottom";
}) {
  let row: HTMLDivElement | undefined;
  const [width, setWidth] = createSignal(0);
  onSettled(() => watchWidth(row, setWidth));

  const span = () => Math.max(1, props.endMs - props.startMs);
  const groups = createMemo(() => {
    // The window's own moments, timed from its start
    const inside = props.placed
      .filter((p) => p.mediaMs >= props.startMs && p.mediaMs <= props.endMs)
      .map((p) => ({ ...p, mediaMs: p.mediaMs - props.startMs }));
    return layoutMarkers(inside, width(), span());
  });
  const pct = (ms: number) => `${Math.min(100, Math.max(0, (ms / span()) * 100))}%`;

  return (
    <div class="relative h-[36px]" data-testid="marker-row" ref={(el) => (row = el)}>
      <For each={groups()} keyed={(g) => g.mediaMs}>
        {(group) => (
          <div
            class={[
              "absolute flex h-7 items-center",
              props.align === "top" ? "top-1" : "bottom-1",
              "gap-2.5 rounded-full border border-white/10 bg-[#141c3d] px-2 shadow-[0_2px_8px_rgb(0_0_0/0.4)]",
            ]}
            // Laid out so none covers another; at its first moment before
            // the row has been measured
            style={{ left: group().x === undefined ? pct(group().mediaMs) : `${group().x}px` }}
            data-marker-group={group().entries.length}
          >
            <For each={group().entries}>
              {(entry) => {
                const at = () => entry.mediaMs + props.startMs;
                return (
                  <span data-marker={entry.marker.kind} class="flex items-center">
                    <TimelineMarker
                      marker={entry.marker}
                      events={props.events}
                      href={props.href?.(entry.marker)}
                      onSelect={props.onSeek ? () => props.onSeek?.(seekPointMs(at())) : undefined}
                      title={`${props.href ? "Watch" : "Jump to"} ${formatGameTime(at())}`}
                      countBeside
                    />
                  </span>
                );
              }}
            </For>
          </div>
        )}
      </For>
    </div>
  );
}
