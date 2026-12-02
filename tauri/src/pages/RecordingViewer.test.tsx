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
  hasCover: true,
  favorite: false,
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

test("Clip opens the editor on the 20 s from the playhead, and Create clip saves what it shows", async () => {
  await open("", game({ recording: RECORDING }));
  await loadVideo();
  const button = (label: string) =>
    [...view!.container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === label,
    )!;
  button("Clip").click();
  await settle();
  const editor = view!.container.querySelector("[data-clip-editor]")!;
  expect(editor).not.toBeNull();
  const field = (label: string) =>
    editor.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)!;
  expect(field("Clip start").value).toBe("0:00.0");
  expect(field("Clip end").value).toBe("0:20.0");
  // The playhead opened on the game's start: move the end by typing it
  field("Clip end").value = "0:35.5";
  field("Clip end").dispatchEvent(new FocusEvent("blur"));
  await settle();
  expect(editor.querySelector("[data-testid=clip-length]")!.textContent).toBe("0:35");
  // A start that can't be read goes back to what it was
  field("Clip start").value = "soon";
  field("Clip start").dispatchEvent(new FocusEvent("blur"));
  await settle();
  expect(field("Clip start").value).toBe("0:00.0");

  fake.returns.set("createClip", 77);
  field("Clip title").value = "Flash in";
  field("Clip title").dispatchEvent(new Event("input", { bubbles: true }));
  await settle();
  button("Create clip").click();
  await settle();
  const call = (method: string) => fake.calls.find((c) => c.method === method)?.args;
  expect(call("createClip")).toEqual([42, 0, 35_500]);
  expect(call("renameClip")).toEqual([77, "Flash in"]);
  // Saved: the editor closes
  expect(view!.container.querySelector("[data-clip-editor]")).toBeNull();
});

test("the editor names a new clip after what happens in it, zooms on scroll, and closes on another video", async () => {
  await open("", game({ recording: RECORDING, clips: [clip(3, 400_000)] }));
  await loadVideo();
  const button = (label: string) =>
    [...view!.container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === label,
    )!;
  button("Clip").click();
  await settle();
  const editor = () => view!.container.querySelector("[data-clip-editor]");
  const field = (label: string) =>
    editor()!.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)!;
  // The kill at 1:40 of the game is 2:00 on the video clock
  field("Clip end").value = "2:10";
  field("Clip end").dispatchEvent(new FocusEvent("blur"));
  await settle();
  field("Clip start").value = "1:55";
  field("Clip start").dispatchEvent(new FocusEvent("blur"));
  await settle();
  expect(field("Clip title").placeholder).toBe("Killed Champion 238");

  // Scrolling over the filmstrip widens its window
  const ticks = () =>
    [...editor()!.querySelectorAll(".font-num.absolute")].map((t) => t.textContent).join(" ");
  const before = ticks();
  editor()!
    .querySelector("[data-testid=filmstrip]")!
    .dispatchEvent(new WheelEvent("wheel", { deltaY: 600, bubbles: true, cancelable: true }));
  await settle();
  expect(ticks()).not.toBe(before);

  fake.returns.set("createClip", 77);
  button("Create clip").click();
  await settle();
  expect(fake.calls.find((c) => c.method === "renameClip")?.args).toEqual([
    77,
    "Killed Champion 238",
  ]);

  // Open again, then pick a clip: the editor cuts from the full game only
  button("Clip").click();
  await settle();
  expect(editor()).not.toBeNull();
  listed(3).click();
  await settle();
  expect(editor()).toBeNull();
});
