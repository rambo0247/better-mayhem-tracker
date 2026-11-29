import type { EventActor, GameEvent } from "../bindings";

// The markers a game's event log draws on a timeline: the scoreboard's strip
// and the recording viewer's scrubber read the same model.

export type MarkerKind = "kill" | "death" | "ace" | "bookmark";
/** Whose moment it was, from the app's player's side of the map. */
export type MarkerSide = "me" | "ally" | "enemy";

export interface Marker {
  kind: MarkerKind;
  side: MarkerSide;
  /** The first event's game time; a merged marker sits where its run began. */
  timeMs: number;
  /** Every event folded into this marker, in time order. */
  events: GameEvent[];
}

/** Markers this close together draw as one, with a count. */
export const MERGE_WINDOW_MS = 2000;

const isPlayerSide = (side: EventActor["side"] | undefined): side is MarkerSide =>
  side === "me" || side === "ally" || side === "enemy";

/** A kill's credit when a monster or an unresolved name landed it: the victim's opponents. */
function creditFor(event: GameEvent): MarkerSide | null {
  const killer = event.killer?.side;
  if (isPlayerSide(killer)) return killer;
  const victim = event.victim?.side;
  if (victim === "enemy") return "ally";
  if (victim === "me" || victim === "ally") return "enemy";
  return null;
}

/** One event's marker, or null for the events a timeline leaves out. */
export function markerOf(event: GameEvent): Omit<Marker, "events" | "timeMs"> | null {
  switch (event.kind) {
    case "ChampionKill": {
      if (event.victim?.side === "me") return { kind: "death", side: "me" };
      const side = creditFor(event);
      return side ? { kind: "kill", side } : null;
    }
    case "Ace": {
      const side = event.detail.acingSide;
      if (isPlayerSide(side as EventActor["side"]))
        return { kind: "ace", side: side as MarkerSide };
      const acer = event.killer?.side;
      return isPlayerSide(acer) ? { kind: "ace", side: acer === "me" ? "ally" : acer } : null;
    }
    case "Bookmark":
      return { kind: "bookmark", side: "me" };
    default:
      // Multikill and FirstBlood repeat a ChampionKill the timeline already has
      return null;
  }
}

/**
 * The timeline's markers: one per kill, death, ace and bookmark, with a run of
 * the same kind and side folded into one marker when each event lands within
 * {@link MERGE_WINDOW_MS} of the one before it.
 */
export function buildMarkers(events: GameEvent[]): Marker[] {
  const sorted = [...events].sort((a, b) => a.gameTimeMs - b.gameTimeMs || a.seq - b.seq);
  const open = new Map<string, Marker>();
  const out: Marker[] = [];
  for (const event of sorted) {
    const shape = markerOf(event);
    if (!shape) continue;
    const key = `${shape.kind}:${shape.side}`;
    const run = open.get(key);
    const last = run?.events[run.events.length - 1];
    if (run && last && event.gameTimeMs - last.gameTimeMs <= MERGE_WINDOW_MS) {
      run.events.push(event);
      continue;
    }
    const marker: Marker = { ...shape, timeMs: event.gameTimeMs, events: [event] };
    open.set(key, marker);
    out.push(marker);
  }
  return out;
}

/** `m:ss` for a game time in milliseconds. */
export function formatGameTime(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

/** The longest multikill a run of kills holds, from the feed's streak on its Multikill events. */
export function largestStreak(marker: Marker, all: GameEvent[]): number {
  if (marker.kind !== "kill") return 0;
  const start = marker.timeMs;
  const end = marker.events[marker.events.length - 1]!.gameTimeMs;
  let best = 0;
  for (const event of all) {
    if (event.kind !== "Multikill" || event.gameTimeMs < start || event.gameTimeMs > end) continue;
    if (event.killer?.side !== marker.side) continue;
    const streak = Number(event.detail.KillStreak);
    if (streak > best) best = streak;
  }
  return best;
}

/**
 * A lane (0 or 1) per marker so neighbours don't cover each other: a marker
 * whose time is within `minGapMs` of the last one in lane 0 takes lane 1,
 * unless lane 1 is crowded too, when it goes back to lane 0. `markers` is in
 * time order, as {@link buildMarkers} returns them.
 */
export function assignLanes(markers: Marker[], minGapMs: number): number[] {
  const last = [-Infinity, -Infinity];
  return markers.map((marker) => {
    const lane =
      marker.timeMs - last[0]! >= minGapMs || marker.timeMs - last[1]! < minGapMs ? 0 : 1;
    last[lane] = marker.timeMs;
    return lane;
  });
}
