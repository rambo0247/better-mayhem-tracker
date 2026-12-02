import { describe, expect, test } from "bun:test";
import type { ClipInfo, EventActor, GameEvent, RecordedGame } from "../bindings";
import { buildMarkers } from "./gameEvents";
import * as lib from "./recordings";
import {
  NO_FILTERS,
  SHOW_ALL_MARKERS,
  activeFilters,
  adjacentSeekMs,
  championsIn,
  clipSource,
  clipSpans,
  filterMarkers,
  flattenClips,
  groupGames,
  kindsIn,
  mediaTimeMs,
  parseViewerQuery,
  pickSource,
  placeMarkers,
  recordingSource,
  seekPointMs,
  startMsIn,
  storageShare,
  viewerPath,
  videoMsAt,
} from "./recordings";

const clip = (id: number, over: Partial<ClipInfo> = {}): ClipInfo => ({
  id,
  gameId: 1,
  recordingId: null,
  startMs: 100_000,
  endMs: 130_000,
  source: "auto",
  kind: "tripleKill",
  title: "Triple kill",
  favorite: false,
  hasThumbnail: false,
  sizeBytes: 1,
  createdAt: 1,
  videoOffsetMs: 20_000,
  ...over,
});

const recording = {
  id: 7,
  gameId: 1,
  videoOffsetMs: 20_000,
  durationMs: 600_000,
  sizeBytes: 1,
  width: 1920,
  height: 1080,
  fps: 60,
  createdAt: 1,
  hasCover: true,
  favorite: false,
};

const game = (over: Partial<RecordedGame> = {}): RecordedGame => ({
  gameId: 1,
  gameCreation: 1000,
  gameDuration: 600,
  queueId: 2400,
  championId: 103,
  win: true,
  kills: 5,
  deaths: 2,
  assists: 7,
  recording: null,
  clips: [],
  ...over,
});

const me: EventActor = { name: "Me", side: "me", championId: 103 };
const foe: EventActor = { name: "Foe", side: "enemy", championId: 238 };
const kill = (seq: number, seconds: number, killer = me, victim = foe): GameEvent => ({
  seq,
  kind: "ChampionKill",
  gameTimeMs: seconds * 1000,
  killer,
  victim,
  assisters: [],
  detail: {},
});

describe("time mapping", () => {
  test("a recording's time 0 is the video's start, so an event sits at game time plus the offset", () => {
    expect(mediaTimeMs(300_000, recordingSource(recording))).toBe(320_000);
  });

  test("a clip's time 0 is its start on the video clock", () => {
    const c = clip(1, { startMs: 100_000, videoOffsetMs: 20_000 });
    expect(mediaTimeMs(95_000, clipSource(c))).toBe(15_000);
    expect(clipSource(c).durationMs).toBe(30_000);
  });

  test("a game time becomes a video time through the recording's offset, else a clip's", () => {
    expect(videoMsAt(game({ recording }), 300_000, 3000)).toBe(317_000);
    expect(videoMsAt(game({ clips: [clip(1, { videoOffsetMs: 5000 })] }), 300_000)).toBe(305_000);
    expect(videoMsAt(game({ recording }), 1000, 3000)).toBe(18_000);
    expect(videoMsAt(game({ recording: { ...recording, videoOffsetMs: 0 } }), 1000, 3000)).toBe(0);
  });
});

test("the viewer's route carries the clip and the moment it opens on", () => {
  expect(viewerPath(12)).toBe("/recordings/12");
  expect(viewerPath(12, { clipId: 3 })).toBe("/recordings/12?clip=3");
  expect(viewerPath(12, { videoMs: 317_000.4 })).toBe("/recordings/12?t=317000");
  expect(viewerPath(12, { gameMs: 300_000 })).toBe("/recordings/12?g=300000");
  expect(viewerPath(12, { clipId: 3, videoMs: 0 })).toBe("/recordings/12?clip=3&t=0");
});

test("a viewer link reads back as what it asked for, dropping what isn't a number", () => {
  expect(parseViewerQuery({ clip: "3", t: "317000", g: "300000" })).toEqual({
    clipId: 3,
    videoMs: 317_000,
    gameMs: 300_000,
  });
  expect(parseViewerQuery({ clip: "abc", t: "", g: undefined })).toEqual({});
  expect(parseViewerQuery({ t: "-5" })).toEqual({ videoMs: 0 });
  expect(parseViewerQuery({ clip: ["4", "5"] })).toEqual({ clipId: 4 });
});

describe("what plays", () => {
  const clips = [
    clip(1, { startMs: 10_000, endMs: 40_000 }),
    clip(2, { startMs: 200_000, endMs: 230_000 }),
  ];

  test("the full recording plays while it is kept, whichever clip was picked", () => {
    const g = game({ recording, clips: clips.map((c) => ({ ...c, recordingId: 7 })) });
    expect(pickSource(g, { clipId: 2 })).toMatchObject({ kind: "recording", id: 7 });
    expect(pickSource(g)).toMatchObject({ kind: "recording", id: 7 });
  });

  test("without a recording the picked clip plays, else the one nearest the moment, else the first", () => {
    const g = game({ clips });
    expect(pickSource(g, { clipId: 2 })).toMatchObject({ kind: "clip", id: 2 });
    expect(pickSource(g, { videoMs: 205_000 })).toMatchObject({ id: 2 });
    expect(pickSource(g, { videoMs: 120_000 })).toMatchObject({ id: 1 });
    expect(pickSource(g, { videoMs: 190_000 })).toMatchObject({ id: 2 });
    expect(pickSource(g)).toMatchObject({ id: 1 });
    expect(pickSource(game())).toBeNull();
  });

  test("a clip that outlived its recording plays as the clip", () => {
    const g = game({ recording, clips: [clip(3, { recordingId: null })] });
    expect(pickSource(g, { clipId: 3 })).toMatchObject({ kind: "clip", id: 3 });
  });

  test("it starts at the requested moment, in the video's own time, held inside it", () => {
    const g = game({ recording, clips });
    const rec = recordingSource(recording);
    expect(startMsIn(g, rec, { videoMs: 317_000 })).toBe(317_000);
    expect(startMsIn(g, rec, { videoMs: 9_999_999 })).toBe(600_000);
    const inClip = clipSource(clips[1]!);
    expect(startMsIn(g, inClip, { videoMs: 205_000 })).toBe(5_000);
    expect(startMsIn(g, inClip, { videoMs: 150_000 })).toBe(0);
  });

  test("a picked clip starts inside the recording where it begins; a clip file starts at 0", () => {
    const g = game({ recording, clips });
    expect(startMsIn(g, recordingSource(recording), { clipId: 2 })).toBe(200_000);
    expect(startMsIn(g, clipSource(clips[1]!), { clipId: 2 })).toBe(0);
    expect(startMsIn(g, recordingSource(recording), {})).toBe(0);
  });
});

describe("markers on the track", () => {
  const events = [kill(1, 100), kill(2, 101), kill(3, 300, foe, me), kill(4, 5000)];
  const markers = buildMarkers(events);

  test("only those inside the playing video are placed, on its own time, in order", () => {
    const placed = placeMarkers(markers, recordingSource(recording));
    expect(placed.map((p) => [p.marker.kind, p.mediaMs])).toEqual([
      ["kill", 120_000],
      ["death", 320_000],
    ]);
    expect(placed[0]!.marker.events).toHaveLength(2);
  });

  test("a clip shows the markers in its range, at their offset inside it", () => {
    const c = clip(1, { startMs: 110_000, endMs: 140_000 });
    const placed = placeMarkers(markers, clipSource(c));
    expect(placed.map((p) => p.mediaMs)).toEqual([10_000]);
  });

  test("the filter keeps the chosen kinds and sides", () => {
    const placed = placeMarkers(markers, recordingSource(recording));
    expect(filterMarkers(placed, SHOW_ALL_MARKERS)).toHaveLength(2);
    expect(
      filterMarkers(placed, { kinds: new Set(["death"]), sides: SHOW_ALL_MARKERS.sides }).map(
        (p) => p.marker.kind,
      ),
    ).toEqual(["death"]);
    expect(
      filterMarkers(placed, { kinds: SHOW_ALL_MARKERS.kinds, sides: new Set(["ally"]) }),
    ).toEqual([]);
  });

  test("clicking a marker seeks to 3 s before it, never before the start", () => {
    expect(seekPointMs(120_000)).toBe(117_000);
    expect(seekPointMs(1000)).toBe(0);
  });

  test("next and previous move between seek points", () => {
    const placed = placeMarkers(markers, recordingSource(recording));
    expect(adjacentSeekMs(placed, 0, 1)).toBe(117_000);
    // Just seeked to the first marker: next is the second, previous nothing
    expect(adjacentSeekMs(placed, 117_000, 1)).toBe(317_000);
    expect(adjacentSeekMs(placed, 117_000, -1)).toBeNull();
    expect(adjacentSeekMs(placed, 317_000, -1)).toBe(117_000);
    // A few seconds into the event, previous goes back to its own start
    expect(adjacentSeekMs(placed, 121_000, -1)).toBe(117_000);
    expect(adjacentSeekMs(placed, 400_000, 1)).toBeNull();
  });

  test("a fight's markers share a pill, one entry per kind and side", () => {
    const at = (seq: number, ms: number, killer = me, victim = foe) => ({
      marker: buildMarkers([kill(seq, ms / 1000, killer, victim)])[0]!,
      mediaMs: ms,
    });
    // Two fights: 10-17 s and 60 s. A 10-minute video on a 1000 px row has room
    const placed = [at(1, 10_000), at(2, 14_000), at(3, 17_000, foe, me), at(4, 60_000)];
    const groups = lib.layoutMarkers(placed, 1000, 600_000);
    expect(groups.map((g) => [g.mediaMs, g.endMs])).toEqual([
      [10_000, 17_000],
      [60_000, 60_000],
    ]);
    // My two kills fold into one entry with both events; the death is its own
    expect(groups[0]!.entries.map((e) => [e.marker.kind, e.marker.events.length])).toEqual([
      ["kill", 2],
      ["death", 1],
    ]);
    // A pill sits at its first moment, or just past the pill before it:
    // the first, two entries wide, ends a little past the second's 100 px
    const firstEnd = 10_000 / 600 + lib.pillWidth(2) + 4;
    expect(groups.map((g) => g.x)).toEqual([10_000 / 600, Math.max(100, firstEnd)]);
    // The input is left as it was
    expect(placed[0]!.marker.events).toHaveLength(1);
  });

  test("pills never cover each other, and merge only when the row can't hold them", () => {
    const at = (seq: number, ms: number) => ({
      marker: buildMarkers([kill(seq, ms / 1000)])[0]!,
      mediaMs: ms,
    });
    // Five fights 10 s apart, each pill 46 px, at 1 px per second
    const placed = [10, 20, 30, 40, 50].map((s, i) => at(i + 1, s * 1000));
    const wide = lib.layoutMarkers(placed, 600, 600_000);
    expect(wide).toHaveLength(5);
    for (let i = 1; i < wide.length; i++) {
      expect(wide[i]!.x!).toBeGreaterThanOrEqual(wide[i - 1]!.x! + lib.pillWidth(1) + 4);
    }
    // 120 px holds only two pills: the closest neighbours merge until it fits
    const narrow = lib.layoutMarkers(placed, 120, 600_000);
    expect(narrow.length).toBeLessThanOrEqual(2);
    expect(narrow.flatMap((g) => g.entries).reduce((n, e) => n + e.marker.events.length, 0)).toBe(
      5,
    );
    // The last pill stays inside the row
    const last = narrow[narrow.length - 1]!;
    expect(last.x! + lib.pillWidth(last.entries.length)).toBeLessThanOrEqual(120);
  });

  test("before the row is measured every marker is its own pill, placed by time", () => {
    const placed = placeMarkers(markers, recordingSource(recording));
    expect(lib.layoutMarkers(placed, 0, 600_000).map((g) => [g.mediaMs, g.x])).toEqual([
      [120_000, undefined],
      [320_000, undefined],
    ]);
  });

  test("a recording's clips are spans of its track", () => {
    const spans = clipSpans(
      [
        clip(1, { recordingId: 7, startMs: 60_000, endMs: 120_000 }),
        clip(2, { recordingId: null }),
      ],
      7,
      600_000,
    );
    expect(spans).toEqual([{ id: 1, left: 0.1, width: 0.1 }]);
    expect(clipSpans([], 7, 0)).toEqual([]);
  });
});

describe("the library", () => {
  const a = game({
    gameId: 1,
    championId: 103,
    recording,
    clips: [
      clip(1, { gameId: 1, kind: "pentaKill", favorite: true, startMs: 300 }),
      clip(2, { gameId: 1, kind: "ace", startMs: 100 }),
    ],
  });
  const b = game({ gameId: 2, championId: 238, clips: [clip(3, { gameId: 2, kind: "ace" })] });
  const c = game({ gameId: 3, championId: 103, recording: { ...recording, gameId: 3 }, clips: [] });
  const games = [a, b, c];

  test("groups keep the games' order, and a game with only a recording stays", () => {
    expect(groupGames(games, NO_FILTERS).map((g) => [g.game.gameId, g.clips.length])).toEqual([
      [1, 2],
      [2, 1],
      [3, 0],
    ]);
  });

  test("champion and full-game filters pick games", () => {
    expect(groupGames(games, { ...NO_FILTERS, championId: 103 }).map((g) => g.game.gameId)).toEqual(
      [1, 3],
    );
    expect(
      groupGames(games, { ...NO_FILTERS, fullGameOnly: true }).map((g) => g.game.gameId),
    ).toEqual([1, 3]);
  });

  test("event kind and favorites narrow each game's clips and drop games left with none", () => {
    const aces = groupGames(games, { ...NO_FILTERS, kind: "ace" });
    expect(aces.map((g) => [g.game.gameId, g.clips.map((x) => x.id)])).toEqual([
      [1, [2]],
      [2, [3]],
    ]);
    const favs = groupGames(games, { ...NO_FILTERS, favoritesOnly: true });
    expect(favs.map((g) => [g.game.gameId, g.clips.map((x) => x.id), g.fullGame])).toEqual([
      [1, [1], false],
    ]);
    // An event filter picks clips, so no full game is a result
    expect(aces.some((g) => g.fullGame)).toBe(false);
  });

  test("favorites find a favorite full game, alone or beside favorite clips", () => {
    const starred = { ...recording, favorite: true };
    const withStars = [
      { ...a, recording: starred },
      b,
      { ...c, recording: { ...starred, gameId: 3 } },
    ];
    const favs = groupGames(withStars, { ...NO_FILTERS, favoritesOnly: true });
    expect(favs.map((g) => [g.game.gameId, g.clips.map((x) => x.id), g.fullGame])).toEqual([
      [1, [1], true],
      [3, [], true],
    ]);
    // The flat view shows a favorite full game even beside its clips
    expect(flattenClips(favs).map((f) => [f.game.gameId, f.clip?.id ?? null])).toEqual([
      [1, null],
      [1, 1],
      [3, null],
    ]);
  });

  test("the flat view lists clips game by game, each game's in play order, a clipless game once", () => {
    expect(flattenClips(groupGames(games, NO_FILTERS)).map((f) => f.clip?.id ?? null)).toEqual([
      2,
      1,
      3,
      null,
    ]);
  });

  test("the filter menu's options come from what the library holds", () => {
    expect(championsIn(games)).toEqual([103, 238]);
    expect(kindsIn(games)).toEqual(["pentaKill", "ace"]);
    expect(
      kindsIn([game({ clips: [clip(1, { kind: "custom" }), clip(2, { kind: "manual" })] })]),
    ).toEqual(["manual", "custom"]);
  });

  test("the filter badge counts the filters in use", () => {
    expect(activeFilters(NO_FILTERS)).toBe(0);
    expect(
      activeFilters({ championId: 1, kind: "ace", favoritesOnly: true, fullGameOnly: true }),
    ).toBe(4);
  });

  test("storage fills the meter up to the cap", () => {
    expect(storageShare(5e9, 20)).toBe(0.25);
    expect(storageShare(30e9, 20)).toBe(1);
    expect(storageShare(1, 0)).toBe(0);
  });
});

describe("clipSpan", () => {
  test("orders the marked point and the playhead", () => {
    expect(lib.clipSpan(12_000, 30_500.4)).toEqual({ startMs: 12_000, endMs: 30_500 });
    expect(lib.clipSpan(30_000, 12_000)).toEqual({ startMs: 12_000, endMs: 30_000 });
  });

  test("refuses a span under a second", () => {
    expect(lib.clipSpan(10_000, 10_999)).toBeNull();
    expect(lib.clipSpan(10_000, 11_000)).toEqual({ startMs: 10_000, endMs: 11_000 });
  });
});

test("a highlight reel plays on its own and draws no game markers", () => {
  const reel = clip(9, { startMs: 0, endMs: 30_000, source: "reel", recordingId: null });
  const source = lib.clipSource(reel);
  expect(source.stitched).toBe(true);
  const markers = buildMarkers([
    {
      seq: 1,
      kind: "Bookmark",
      gameTimeMs: 5_000,
      killer: null,
      victim: null,
      assisters: [],
      detail: {},
    },
  ]);
  expect(lib.placeMarkers(markers, { ...source, videoOffsetMs: 0 })).toEqual([]);
});

describe("a full game's cover", () => {
  const withRecording = game({ recording });
  test("is taken in the middle of the stretch with the most kills", () => {
    // One kill at 1:00, then three within 20 s from 5:00 (video clock +20 s)
    const events = [kill(1, 60), kill(2, 300), kill(3, 305), kill(4, 316)];
    expect(lib.coverMs(withRecording, events)).toBe(328_000);
  });

  test("is halfway through a game without kills", () => {
    expect(lib.coverMs(withRecording, [])).toBe(300_000);
    // Kills past the video's end don't count
    expect(lib.coverMs(withRecording, [kill(1, 900)])).toBe(300_000);
  });
});
