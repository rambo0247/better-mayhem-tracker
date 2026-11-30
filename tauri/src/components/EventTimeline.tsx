import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { Dynamic } from "@solidjs/web";
import type { EventActor, GameEvent } from "../bindings";
import { useMediaCounts } from "../hooks/useMediaCounts";
import { api } from "../lib/api-shim";
import {
  buildMarkers,
  formatGameTime,
  largestStreak,
  STREAK_NAMES,
  type Marker,
  type MarkerSide,
} from "../lib/gameEvents";
import { viewerPath } from "../lib/recordings";
import ChampionIcon from "./ChampionIcon";
import HoverCard from "./HoverCard";
import MarkerPills from "./MarkerPills";
import { ShieldIcon, SkullIcon, SwordsIcon } from "./icons";
import { BookmarkIcon, PlayIcon } from "./recordingIcons";

// A game's kills, deaths, aces and bookmarks along its length, from the event
// log the live poll kept while the game ran. Games played before the app kept
// the log, or while it was closed, have none and draw nothing.

export const SIDE_TEXT: Record<MarkerSide, string> = {
  me: "text-lol-gold",
  ally: "text-lol-blue",
  enemy: "text-lol-loss",
};

export function MarkerIcon(props: { marker: Marker; size?: number }) {
  const size = () => props.size ?? 14;
  return (
    <>
      {props.marker.kind === "death" ? (
        <SkullIcon width={size()} height={size()} />
      ) : props.marker.kind === "ace" ? (
        <ShieldIcon width={size()} height={size()} />
      ) : props.marker.kind === "bookmark" ? (
        <BookmarkIcon width={size()} height={size()} />
      ) : (
        <SwordsIcon width={size()} height={size()} />
      )}
    </>
  );
}

function Portrait(props: { actor: EventActor | null; size: number }) {
  return (
    <Show
      when={props.actor?.championId}
      fallback={
        <span
          title={props.actor?.name}
          style={{ width: `${props.size}px`, height: `${props.size}px` }}
          class="flex shrink-0 items-center justify-center rounded-md bg-lol-raised text-[9px] font-bold uppercase text-lol-text"
        >
          {actorInitial(props.actor)}
        </span>
      }
    >
      {(id) => <ChampionIcon championId={id()} size={props.size} title={props.actor?.name} />}
    </Show>
  );
}

/** What stands in for a minion, turret or monster that has no portrait. */
function actorInitial(actor: EventActor | null): string {
  const name = actor?.name ?? "";
  if (name.startsWith("Minion")) return "M";
  if (name.startsWith("Turret")) return "T";
  if (name.startsWith("SRU") || name.startsWith("Monster")) return "J";
  return name.slice(0, 1) || "?";
}

function EventLine(props: { event: GameEvent }) {
  const victimSide = () => props.event.victim?.side;
  return (
    <div class="flex items-center gap-2">
      <span class="font-num w-10 shrink-0 text-[12px] text-lol-text">
        {formatGameTime(props.event.gameTimeMs)}
      </span>
      <div class="flex -space-x-1">
        <For each={props.event.assisters.slice(0, 4)}>
          {(assister) => <Portrait actor={assister} size={18} />}
        </For>
      </div>
      <Portrait actor={props.event.killer} size={24} />
      <Show when={props.event.kind === "ChampionKill"} fallback={null}>
        <SwordsIcon
          width={13}
          height={13}
          class={victimSide() === "enemy" ? "text-lol-blue" : "text-lol-loss"}
        />
        <Portrait actor={props.event.victim} size={24} />
      </Show>
    </div>
  );
}

/** What a marker's card offers to do: open the viewer on it, or seek the player to it. */
export type MarkerAction = { href: string } | { onSelect: () => void };

export function MarkerCard(props: { marker: Marker; events: GameEvent[]; action?: MarkerAction }) {
  const title = () => {
    const streak = largestStreak(props.marker, props.events);
    if (streak >= 2) return STREAK_NAMES[Math.min(streak, 5)]!;
    switch (props.marker.kind) {
      case "death":
        return props.marker.events.length > 1 ? `${props.marker.events.length} deaths` : "Death";
      case "ace":
        return "Ace";
      case "bookmark":
        return "Bookmark";
      default:
        return props.marker.events.length > 1 ? `${props.marker.events.length} kills` : "Kill";
    }
  };
  return (
    <div class="space-y-1.5">
      <div
        class={[
          "font-display text-[13px] font-bold uppercase tracking-[0.06em]",
          SIDE_TEXT[props.marker.side],
        ]}
      >
        {title()}
      </div>
      <For each={props.marker.events}>{(event) => <EventLine event={event} />}</For>
      <Show when={props.action}>
        {(action) => {
          const href = () => ("href" in action() ? (action() as { href: string }).href : undefined);
          return (
            <Dynamic
              component={href() !== undefined ? "a" : "button"}
              href={href()}
              type={href() !== undefined ? undefined : "button"}
              onClick={() => {
                const a = action();
                if ("onSelect" in a) a.onSelect();
              }}
              class="label -mx-1 flex items-center gap-1 rounded px-1 pt-0.5 text-[11px] text-lol-gold transition-colors hover:bg-lol-gold/10 hover:text-lol-gold-light"
            >
              <PlayIcon class="h-2.5 w-2.5" fill="currentColor" />
              {href() !== undefined ? "Watch this moment" : "Jump to this moment"}
            </Dynamic>
          );
        }}
      </Show>
    </div>
  );
}

/**
 * One marker with its hover card. With `href` or `onSelect` it is a play
 * button: a link to the viewer, or a handler (the viewer's own track seeks).
 */
export function TimelineMarker(props: {
  marker: Marker;
  events: GameEvent[];
  href?: string;
  onSelect?: () => void;
  title?: string;
  /** The count beside the icon, as in the player's pills, not over its corner */
  countBeside?: boolean;
}) {
  const playable = () => props.href !== undefined || props.onSelect !== undefined;
  const action = (): MarkerAction | undefined =>
    props.href !== undefined
      ? { href: props.href }
      : props.onSelect
        ? { onSelect: props.onSelect }
        : undefined;
  return (
    <HoverCard
      width={260}
      interactive={playable()}
      content={() => <MarkerCard marker={props.marker} events={props.events} action={action()} />}
    >
      <Dynamic
        component={props.href !== undefined ? "a" : props.onSelect ? "button" : "span"}
        href={props.href}
        type={props.onSelect ? "button" : undefined}
        onClick={props.onSelect}
        aria-label={playable() ? props.title : undefined}
        class={[
          "relative flex items-center justify-center",
          SIDE_TEXT[props.marker.side],
          playable() ? "cursor-pointer transition-transform hover:scale-125" : "",
        ]}
      >
        <MarkerIcon marker={props.marker} />
        <Show when={props.marker.events.length > 1}>
          <span
            class={
              props.countBeside
                ? "font-num ml-1 text-[12px] font-bold leading-none text-lol-text-bright"
                : "font-num absolute -right-2 -top-1.5 rounded-[2px] bg-lol-raised px-[3px] text-[9px] font-bold leading-[12px] text-lol-text-bright"
            }
          >
            {props.marker.events.length}
          </span>
        </Show>
      </Dynamic>
    </HoverCard>
  );
}

export default function EventTimeline(props: { gameId: number; durationS: number }) {
  const [events, setEvents] = createSignal<GameEvent[]>([]);
  onSettled(() => {
    void api
      .getGameEvents(props.gameId)
      .then((list) => setEvents(list ?? []))
      .catch(() => setEvents([]));
  });
  const markers = createMemo(() => buildMarkers(events()));
  // With a recording or clips of the game, a marker opens the viewer on its moment
  const counts = useMediaCounts();
  const watchable = () => {
    const found = counts().get(props.gameId);
    return found !== undefined && (found.clips > 0 || found.hasRecording);
  };
  const watchHref = (marker: Marker) =>
    watchable() ? `#${viewerPath(props.gameId, { gameMs: marker.timeMs })}` : undefined;
  const lengthMs = createMemo(() => {
    const last = events().reduce((max, e) => Math.max(max, e.gameTimeMs), 0);
    return Math.max(props.durationS * 1000, last, 1);
  });
  const at = (ms: number) => `${Math.min(100, (ms / lengthMs()) * 100)}%`;
  const ticks = createMemo(() => {
    const out: number[] = [];
    for (let ms = 300_000; ms < lengthMs(); ms += 300_000) out.push(ms);
    return out;
  });
  // Your side's moments above the line, the enemy's below; moments close
  // enough to overlap share a pill, as on the player's track
  const placed = (side: (m: Marker) => boolean) =>
    createMemo(() =>
      markers()
        .filter(side)
        .map((marker) => ({ marker, mediaMs: marker.timeMs }))
        .sort((a, b) => a.mediaMs - b.mediaMs),
    );
  const friendly = placed((m) => m.side !== "enemy");
  const hostile = placed((m) => m.side === "enemy");

  return (
    <Show when={markers().length > 0}>
      <div class="panel flex items-center gap-5 px-5 py-2.5" data-testid="event-timeline">
        <div class="shrink-0">
          <div class="label text-[11px] leading-none">Timeline</div>
          <div class="mt-1.5 flex gap-2.5 text-[11px] leading-none">
            <span class="text-lol-gold">You</span>
            <span class="text-lol-blue">Allies</span>
            <span class="text-lol-loss">Enemies</span>
          </div>
        </div>
        <div class="min-w-0 flex-1">
          <MarkerPills
            placed={friendly()}
            startMs={0}
            endMs={lengthMs()}
            events={events()}
            href={watchHref}
          />
          <div class="relative h-px bg-lol-border">
            <For each={ticks()}>
              {(tick) => (
                <span
                  class="absolute -top-[3px] h-[7px] w-px -translate-x-1/2 bg-lol-border"
                  style={{ left: at(tick) }}
                />
              )}
            </For>
          </div>
          <MarkerPills
            placed={hostile()}
            startMs={0}
            endMs={lengthMs()}
            events={events()}
            href={watchHref}
            align="top"
          />
        </div>
        <span class="font-num shrink-0 text-[12px] text-lol-text">
          {formatGameTime(lengthMs())}
        </span>
      </div>
    </Show>
  );
}
