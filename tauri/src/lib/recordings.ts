import type { ClipInfo, GameEvent, RecordedGame } from "../bindings";
import type { Marker, MarkerKind, MarkerSide } from "./gameEvents";

// The pure parts of the Recordings page and the viewer: which video a game
// plays, where an event sits on it, and how the library is filtered.

/** A click on a marker, or the next-event button, lands this far ahead of it. */
export const SEEK_LEAD_MS = 3000;

/**
 * One video the player can have loaded. A game's video clock starts with its
 * full recording: `video_ms = game_time_ms + videoOffsetMs`. A clip's own time
 * 0 is its `startMs` on that clock, so `originMs` is 0 for a recording and
 * `startMs` for a clip.
 */
export interface Playable {
  kind: "recording" | "clip";
  id: number;
  videoOffsetMs: number;
  originMs: number;
  durationMs: number;
  /** A highlight reel: moments from across the game back to back, on no one game clock */
  stitched?: boolean;
}

export const recordingSource = (recording: NonNullable<RecordedGame["recording"]>): Playable => ({
  kind: "recording",
  id: recording.id,
  videoOffsetMs: recording.videoOffsetMs,
  originMs: 0,
  durationMs: recording.durationMs,
});

export const clipSource = (clip: ClipInfo): Playable => ({
  kind: "clip",
  id: clip.id,
  videoOffsetMs: clip.videoOffsetMs,
  originMs: clip.startMs,
  durationMs: clip.endMs - clip.startMs,
  stitched: clip.source === "reel",
});

/** Where a game event sits inside a video: 0 is the start of that video. */
export const mediaTimeMs = (
  gameTimeMs: number,
  source: Pick<Playable, "videoOffsetMs" | "originMs">,
): number => gameTimeMs + source.videoOffsetMs - source.originMs;

/** The offset a game's video clock runs at, from its recording or else any clip. */
export function videoOffsetOf(game: RecordedGame): number {
  return game.recording?.videoOffsetMs ?? game.clips[0]?.videoOffsetMs ?? 0;
}

/** A moment on the game's video clock, from a game time. Never before the video starts. */
export const videoMsAt = (game: RecordedGame, gameTimeMs: number, leadMs = 0): number =>
  Math.max(0, gameTimeMs + videoOffsetOf(game) - leadMs);

/** A full game's cover is taken in the middle of its busiest stretch of this length. */
export const COVER_WINDOW_MS = 20_000;

/**
 * Where a full game's cover frame is taken, on its video clock: in the middle
 * of the stretch with the most kills, or halfway through a game without any.
 */
export function coverMs(game: RecordedGame, events: GameEvent[]): number {
  const length = game.recording?.durationMs ?? 0;
  const kills = events
    .filter((e) => e.kind === "ChampionKill")
    .map((e) => videoMsAt(game, e.gameTimeMs))
    .filter((ms) => ms > 0 && ms < length)
    .sort((a, b) => a - b);
  let best = { count: 0, at: length / 2 };
  for (let last = 0, first = 0; last < kills.length; last++) {
    while (kills[last]! - kills[first]! > COVER_WINDOW_MS) first++;
    const count = last - first + 1;
    if (count > best.count) best = { count, at: (kills[first]! + kills[last]!) / 2 };
  }
  return Math.round(best.at);
}

/**
 * The viewer's route for a game, opened on a clip, a moment of the game's
 * video clock (`t`), or a game time (`g`, which the viewer takes a few
 * seconds ahead of, as a marker click does).
 */
export function viewerPath(
  gameId: number,
  open: { clipId?: number; videoMs?: number; gameMs?: number } = {},
): string {
  const query = new URLSearchParams();
  if (open.clipId !== undefined) query.set("clip", String(open.clipId));
  if (open.videoMs !== undefined) query.set("t", String(Math.round(open.videoMs)));
  if (open.gameMs !== undefined) query.set("g", String(Math.round(open.gameMs)));
  const search = query.toString();
  return `/recordings/${gameId}${search ? `?${search}` : ""}`;
}

/** What a viewer link asks for: the reverse of {@link viewerPath}. Anything unreadable is dropped. */
export function parseViewerQuery(query: Record<string, string | string[] | undefined>): {
  clipId?: number;
  videoMs?: number;
  gameMs?: number;
} {
  const number = (value: string | string[] | undefined) => {
    const text = Array.isArray(value) ? value[0] : value;
    if (text === undefined || text.trim() === "") return undefined;
    const n = Number(text);
    return Number.isFinite(n) ? n : undefined;
  };
  const out: { clipId?: number; videoMs?: number; gameMs?: number } = {};
  const clipId = number(query.clip);
  const videoMs = number(query.t);
  const gameMs = number(query.g);
  if (clipId !== undefined) out.clipId = clipId;
  if (videoMs !== undefined) out.videoMs = Math.max(0, videoMs);
  if (gameMs !== undefined) out.gameMs = gameMs;
  return out;
}

// ---- What plays ----

export interface PlaybackRequest {
  /** The clip the link or the list picked */
  clipId?: number | null;
  /** A moment on the game's video clock */
  videoMs?: number | null;
}

function nearestClip(clips: ClipInfo[], videoMs: number): ClipInfo | undefined {
  const distance = (c: ClipInfo) =>
    videoMs < c.startMs ? c.startMs - videoMs : Math.max(0, videoMs - c.endMs);
  let best: ClipInfo | undefined;
  for (const clip of clips) if (!best || distance(clip) < distance(best)) best = clip;
  return best;
}

/**
 * The video a game plays: its full recording while that is kept, else the
 * picked clip, else the clip holding the requested moment, else the first one.
 */
export function pickSource(game: RecordedGame, request: PlaybackRequest = {}): Playable | null {
  const picked = game.clips.find((c) => c.id === request.clipId);
  if (game.recording && (!picked || picked.recordingId === game.recording.id)) {
    return recordingSource(game.recording);
  }
  const clip =
    picked ??
    (request.videoMs != null ? nearestClip(game.clips, request.videoMs) : undefined) ??
    game.clips[0];
  return clip ? clipSource(clip) : null;
}

/**
 * Where to start in `source`, in that video's own time: the requested moment,
 * else the picked clip's start inside a recording, else the beginning.
 */
export function startMsIn(game: RecordedGame, source: Playable, request: PlaybackRequest): number {
  const clamp = (ms: number) => Math.min(Math.max(0, ms), Math.max(0, source.durationMs));
  if (request.videoMs != null) return clamp(request.videoMs - source.originMs);
  const picked = game.clips.find((c) => c.id === request.clipId);
  return source.kind === "recording" && picked ? clamp(picked.startMs) : 0;
}

// ---- Markers on the track ----

export interface PlacedMarker {
  marker: Marker;
  /** In the playing video's own time */
  mediaMs: number;
}

/** The markers that fall inside `source`, placed on its own time. */
export function placeMarkers(markers: Marker[], source: Playable): PlacedMarker[] {
  if (source.stitched) return [];
  const placed: PlacedMarker[] = [];
  for (const marker of markers) {
    const mediaMs = mediaTimeMs(marker.timeMs, source);
    if (mediaMs >= 0 && mediaMs <= source.durationMs) placed.push({ marker, mediaMs });
  }
  return placed.sort((a, b) => a.mediaMs - b.mediaMs);
}

/** One pill on the track: a fight's markers, an icon and a count per kind and side. */
export interface MarkerGroup {
  /** Its first marker's time */
  mediaMs: number;
  /** Its last marker's time */
  endMs: number;
  /** One per kind and side, its events gathered from every marker of the group */
  entries: PlacedMarker[];
  /** Where the pill sits, in pixels from the row's left; absent before the row has a width */
  x?: number;
}

/** How wide a pill draws, in pixels, for its number of entries. */
export const pillWidth = (entries: number): number => 12 + entries * 34;
const PILL_GAP_PX = 4;
/** Moments closer together than this are one fight, and share a pill. */
export const FIGHT_GAP_MS = 8000;

const entryKey = (p: PlacedMarker) => `${p.marker.kind}:${p.marker.side}`;

/** `into` with `from`'s markers folded in, one entry per kind and side. */
function mergeGroups(into: MarkerGroup, from: MarkerGroup): MarkerGroup {
  const entries = into.entries.map((e) => ({ ...e }));
  for (const item of from.entries) {
    const same = entries.find((e) => entryKey(e) === entryKey(item));
    if (same)
      same.marker = { ...same.marker, events: [...same.marker.events, ...item.marker.events] };
    else entries.push({ ...item });
  }
  return { mediaMs: into.mediaMs, endMs: Math.max(into.endMs, from.endMs), entries };
}

/**
 * The track's pills, laid out on a row `rowWidth` pixels wide for a video of
 * `durationMs`: each fight (moments under {@link FIGHT_GAP_MS} apart) is one
 * pill; while they can't all fit side by side, the two closest neighbours
 * merge; then each sits at its first moment, pushed right of the one before
 * and pulled back from the end, so none covers another.
 */
export function layoutMarkers(
  placed: PlacedMarker[],
  rowWidth: number,
  durationMs: number,
): MarkerGroup[] {
  const single = (item: PlacedMarker): MarkerGroup => ({
    mediaMs: item.mediaMs,
    endMs: item.mediaMs,
    entries: [{ ...item }],
  });
  // Before the row has a width there's nothing to lay out against
  if (!(rowWidth > 0) || !(durationMs > 0)) return placed.map(single);

  let groups: MarkerGroup[] = [];
  for (const item of placed) {
    const last = groups[groups.length - 1];
    if (last && item.mediaMs - last.endMs < FIGHT_GAP_MS) {
      groups[groups.length - 1] = mergeGroups(last, single(item));
    } else {
      groups.push(single(item));
    }
  }

  const needed = () =>
    groups.reduce((sum, g) => sum + pillWidth(g.entries.length), 0) +
    PILL_GAP_PX * Math.max(0, groups.length - 1);
  while (groups.length > 1 && needed() > rowWidth) {
    let closest = 0;
    for (let i = 1; i < groups.length - 1; i++) {
      const gap = (k: number) => groups[k + 1]!.mediaMs - groups[k]!.endMs;
      if (gap(i) < gap(closest)) closest = i;
    }
    const merged = mergeGroups(groups[closest]!, groups[closest + 1]!);
    groups = [...groups.slice(0, closest), merged, ...groups.slice(closest + 2)];
  }

  const pxPerMs = rowWidth / durationMs;
  const xs = groups.map((g) => g.mediaMs * pxPerMs);
  for (let i = 1; i < xs.length; i++) {
    xs[i] = Math.max(xs[i]!, xs[i - 1]! + pillWidth(groups[i - 1]!.entries.length) + PILL_GAP_PX);
  }
  for (let i = xs.length - 1; i >= 0; i--) {
    const limit =
      i === xs.length - 1
        ? rowWidth - pillWidth(groups[i]!.entries.length)
        : xs[i + 1]! - PILL_GAP_PX - pillWidth(groups[i]!.entries.length);
    xs[i] = Math.max(0, Math.min(xs[i]!, limit));
  }
  return groups.map((g, i) => ({ ...g, x: xs[i] }));
}

export const MARKER_KINDS: MarkerKind[] = ["kill", "death", "bookmark", "ace"];
export const MARKER_SIDES: MarkerSide[] = ["me", "ally", "enemy"];

/** The kinds and sides the track shows. */
export interface MarkerFilter {
  kinds: ReadonlySet<MarkerKind>;
  sides: ReadonlySet<MarkerSide>;
}

export const SHOW_ALL_MARKERS: MarkerFilter = {
  kinds: new Set(MARKER_KINDS),
  sides: new Set(MARKER_SIDES),
};

export const isFiltered = (filter: MarkerFilter): boolean =>
  filter.kinds.size < MARKER_KINDS.length || filter.sides.size < MARKER_SIDES.length;

export function filterMarkers<T extends { marker: Marker }>(
  placed: T[],
  filter: MarkerFilter,
): T[] {
  return placed.filter((p) => filter.kinds.has(p.marker.kind) && filter.sides.has(p.marker.side));
}

/** A marker click, or the event buttons, seek to a little before the moment. */
export const seekPointMs = (mediaMs: number): number => Math.max(0, mediaMs - SEEK_LEAD_MS);

/**
 * Where the next (`1`) or previous (`-1`) event button goes from `currentMs`:
 * the seek point of the nearest marker past it. Previous steps back over a
 * point the playhead has barely left, so pressing it twice reaches the one
 * before. `null` when there is none.
 */
export function adjacentSeekMs(
  placed: PlacedMarker[],
  currentMs: number,
  direction: 1 | -1,
): number | null {
  const points = placed.map((p) => seekPointMs(p.mediaMs));
  if (direction === 1) return points.find((ms) => ms > currentMs + 250) ?? null;
  return points.findLast((ms) => ms < currentMs - 1000) ?? null;
}

/** The clips of a recording as spans of its track, in fractions of its length. */
export function clipSpans(
  clips: ClipInfo[],
  recordingId: number,
  durationMs: number,
): { id: number; left: number; width: number }[] {
  if (durationMs <= 0) return [];
  return clips
    .filter((c) => c.recordingId === recordingId)
    .map((c) => {
      const left = Math.min(1, Math.max(0, c.startMs / durationMs));
      const right = Math.min(1, Math.max(0, c.endMs / durationMs));
      return { id: c.id, left, width: Math.max(0, right - left) };
    });
}

export const PLAYBACK_SPEEDS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2];

// ---- The library ----

export interface RecordingFilters {
  championId?: number;
  /** A clip's `kind`: `tripleKill`, `ace`, `death`, `manual`, ... */
  kind?: string;
  favoritesOnly: boolean;
  fullGameOnly: boolean;
}

export const NO_FILTERS: RecordingFilters = { favoritesOnly: false, fullGameOnly: false };

export const activeFilters = (f: RecordingFilters): number =>
  (f.championId !== undefined ? 1 : 0) +
  (f.kind !== undefined ? 1 : 0) +
  (f.favoritesOnly ? 1 : 0) +
  (f.fullGameOnly ? 1 : 0);

/** A game and the clips of it that pass the filters. */
export interface GameGroup {
  game: RecordedGame;
  clips: ClipInfo[];
  /** Its full recording passes the filters too */
  fullGame: boolean;
}

/**
 * The library, grouped by game in the order given. A game with a full
 * recording and no clips stays listed, unless an event filter asks for clips
 * or the favorites filter finds neither a favorite clip nor a favorite full game.
 */
export function groupGames(games: RecordedGame[], filters: RecordingFilters): GameGroup[] {
  const out: GameGroup[] = [];
  for (const game of games) {
    if (filters.championId !== undefined && game.championId !== filters.championId) continue;
    if (filters.fullGameOnly && !game.recording) continue;
    const clips = game.clips.filter(
      (c) =>
        (filters.kind === undefined || c.kind === filters.kind) &&
        (!filters.favoritesOnly || c.favorite),
    );
    const fullGame =
      game.recording != null &&
      filters.kind === undefined &&
      (!filters.favoritesOnly || game.recording.favorite);
    if (clips.length === 0 && !fullGame) continue;
    out.push({ game, clips, fullGame });
  }
  return out;
}

/** One tile of the flat view: a clip, or a full game that is a favorite or has no clips. */
export interface FlatItem {
  game: RecordedGame;
  clip: ClipInfo | null;
}

/**
 * Every clip of the groups in one list, games in their order, each game's
 * clips in play order after its full game when that is shown.
 */
export function flattenClips(groups: GameGroup[]): FlatItem[] {
  return groups.flatMap(({ game, clips, fullGame }): FlatItem[] => [
    ...(fullGame && (clips.length === 0 || game.recording?.favorite) ? [{ game, clip: null }] : []),
    ...[...clips].sort((a, b) => a.startMs - b.startMs).map((clip) => ({ game, clip })),
  ]);
}

/** The champions the library holds games of, in the order they first appear. */
export function championsIn(games: RecordedGame[]): number[] {
  const seen = new Set<number>();
  for (const game of games) if (game.championId != null) seen.add(game.championId);
  return [...seen];
}

export const CLIP_KIND_LABELS: Record<string, string> = {
  pentaKill: "Penta kill",
  quadraKill: "Quadra kill",
  tripleKill: "Triple kill",
  doubleKill: "Double kill",
  ace: "Ace",
  killStreak: "Kill streak",
  firstBlood: "First blood",
  death: "Death",
  bookmark: "Bookmark",
  manual: "Clip",
  reel: "Highlights",
};

/** The clip kinds the library holds, in the order the labels above list them. */
export function kindsIn(games: RecordedGame[]): string[] {
  const held = new Set(games.flatMap((g) => g.clips.map((c) => c.kind)));
  const known = Object.keys(CLIP_KIND_LABELS).filter((k) => held.has(k));
  return [...known, ...[...held].filter((k) => !(k in CLIP_KIND_LABELS)).sort()];
}

export const clipKindLabel = (kind: string): string => CLIP_KIND_LABELS[kind] ?? kind;

/** Used storage as a share of the cap, held to 0..1. */
export function storageShare(usedBytes: number, maxStorageGb: number): number {
  const cap = maxStorageGb * 1e9;
  return cap > 0 ? Math.min(1, Math.max(0, usedBytes / cap)) : 0;
}

/** The shortest clip worth cutting, in ms. */
export const MIN_CLIP_MS = 1000;

/**
 * The span a manual clip takes between the point marked and the playhead,
 * in either order, or null when it is too short to cut.
 */
export function clipSpan(
  markedMs: number,
  nowMs: number,
): { startMs: number; endMs: number } | null {
  const startMs = Math.round(Math.min(markedMs, nowMs));
  const endMs = Math.round(Math.max(markedMs, nowMs));
  return endMs - startMs >= MIN_CLIP_MS ? { startMs, endMs } : null;
}
