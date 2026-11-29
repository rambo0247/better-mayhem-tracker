import { afterEach, beforeEach, expect, test } from "bun:test";
import { createRouter } from "@solidjs/router";
import type { ClipInfo, EventActor, GameEvent, RecordedGame } from "../bindings";
import { fake } from "../../test/fakeApi";
import { FAKE_API } from "../../test/parity-cases";
import { mount, settle } from "../../test/render";
import { hashHistoryWithState } from "../lib/history";
import RecordingViewer from "./RecordingViewer";

let view: ReturnType<typeof mount> | undefined;
beforeEach(() => {
  fake.returns.set("getChampionData", FAKE_API.getChampionData);
});
afterEach(() => {
  view?.dispose();
  fake.reset();
  window.history.replaceState(null, "", "#/");
});

const me: EventActor = { name: "Me", side: "me", championId: 103 };
const foe: EventActor = { name: "Foe", side: "enemy", championId: 238 };
const kill = (seq: number, seconds: number): GameEvent => ({
  seq,
  kind: "ChampionKill",
  gameTimeMs: seconds * 1000,
  killer: me,
  victim: foe,
  assisters: [],
  detail: {},
});

const clip = (id: number, startMs: number, over: Partial<ClipInfo> = {}): ClipInfo => ({
  id,
  gameId: 42,
  recordingId: null,
  startMs,
  endMs: startMs + 30_000,
  source: "auto",
  kind: "tripleKill",
  title: `Clip ${id}`,
  favorite: false,
  hasThumbnail: true,
  sizeBytes: 1,
  createdAt: 1,
  videoOffsetMs: 20_000,
  ...over,
});

const RECORDING = {
  id: 7,
  gameId: 42,
  videoOffsetMs: 20_000,
  durationMs: 600_000,
  sizeBytes: 1,
  width: 1920,
  height: 1080,
  fps: 60,
  createdAt: 1,
};

const game = (over: Partial<RecordedGame> = {}): RecordedGame => ({
  gameId: 42,
  gameCreation: Date.UTC(2025, 8, 12, 18, 30),
  gameDuration: 1100,
  queueId: 2400,
  championId: 1,
  win: true,
  kills: 21,
  deaths: 3,
  assists: 14,
  recording: null,
  clips: [],
  ...over,
});

async function open(search: string, found: RecordedGame | null) {
  fake.returns.set("getGameMedia", found);
  fake.returns.set("getGameEvents", [kill(1, 100), kill(2, 300)]);
  window.history.replaceState(null, "", `#/recordings/42${search}`);
  const Router = createRouter({
    routes: [{ path: "/recordings/:gameId", component: RecordingViewer }],
    history: hashHistoryWithState(),
    explicitLinks: true,
  });
  view = mount(() => <Router>{(props) => props.children}</Router>);
  await settle();
}

const video = () => view!.container.querySelector("video")!;
const loadVideo = async () => {
  video().dispatchEvent(new Event("loadedmetadata"));
  await settle();
};
const listed = (id: number) =>
  view!.container.querySelector<HTMLButtonElement>(`[data-clip-id="${id}"]`)!;

test("a kept recording plays in full, opening on the clip and marking its range on the track", async () => {
  const clips = [clip(1, 100_000, { recordingId: 7 }), clip(2, 300_000, { recordingId: 7 })];
  await open("?clip=2", game({ recording: RECORDING, clips }));
  expect(video().getAttribute("src")).toBe("asset://media/recording/7");
  await loadVideo();
  expect(video().currentTime).toBe(300);
  expect(view!.container.querySelectorAll("[data-clip-span]")).toHaveLength(2);
  expect(listed(2).getAttribute("aria-pressed")).toBe("true");
  expect(view!.container.querySelectorAll("[data-marker]")).toHaveLength(2);
});

test("picking another clip while the recording plays moves the playhead, not the file", async () => {
  const clips = [clip(1, 100_000, { recordingId: 7 }), clip(2, 300_000, { recordingId: 7 })];
  await open("", game({ recording: RECORDING, clips }));
  await loadVideo();
  expect(video().currentTime).toBe(0);
  listed(2).click();
  await settle();
  expect(video().getAttribute("src")).toBe("asset://media/recording/7");
  expect(video().currentTime).toBe(300);
  expect(listed(2).getAttribute("aria-pressed")).toBe("true");
});

test("without a recording the selected clip plays, and the list switches between clips", async () => {
  const clips = [clip(1, 100_000), clip(2, 300_000)];
  await open("?clip=2", game({ clips }));
  expect(video().getAttribute("src")).toBe("asset://media/clip/2");
  // The kill at 300 s of game time is 320 s of video: 20 s into a clip that starts at 300 s
  expect(view!.container.querySelectorAll("[data-marker]")).toHaveLength(1);
  listed(1).click();
  await settle();
  expect(video().getAttribute("src")).toBe("asset://media/clip/1");
  // 100 s of game time is 120 s of video: 20 s into the first clip
  expect(view!.container.querySelectorAll("[data-marker]")).toHaveLength(1);
});

test("a game time in the link opens 3 s ahead of it on the video clock", async () => {
  await open("?g=300000", game({ recording: RECORDING }));
  await loadVideo();
  expect(video().currentTime).toBe(317);
});

test("a video time in the link picks the clip that holds it when there is no recording", async () => {
  await open("?t=310000", game({ clips: [clip(1, 100_000), clip(2, 300_000)] }));
  expect(video().getAttribute("src")).toBe("asset://media/clip/2");
  await loadVideo();
  expect(video().currentTime).toBe(10);
});

test("a game with nothing to watch says so", async () => {
  await open("", game());
  expect(view!.container.querySelector("video")).toBeNull();
  expect(view!.container.textContent).toContain("no recording or clips");
});

test("the control bar leaves room for the Clip and Highlight buttons", async () => {
  await open("", game({ recording: RECORDING }));
  expect(view!.container.querySelector("[data-slot=tools]")).not.toBeNull();
});
