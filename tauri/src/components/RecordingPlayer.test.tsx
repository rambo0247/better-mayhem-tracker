import { afterEach, expect, test } from "bun:test";
import type { EventActor, GameEvent } from "../bindings";
import { fake } from "../../test/fakeApi";
import { mount, settle } from "../../test/render";
import type { Playable } from "../lib/recordings";
import RecordingPlayer from "./RecordingPlayer";

let view: ReturnType<typeof mount> | undefined;
afterEach(() => {
  view?.dispose();
  fake.reset();
  localStorage.clear();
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

// Events at game 100 s (a double), 300 s (my death) and 5000 s (past the video)
const EVENTS = [kill(1, 100), kill(2, 101), kill(3, 300, foe, me), kill(4, 5000)];
const RECORDING: Playable = {
  kind: "recording",
  id: 7,
  videoOffsetMs: 20_000,
  originMs: 0,
  durationMs: 600_000,
};

function open(
  source: Playable = RECORDING,
  over: { startMs?: number; seek?: { ms: number } | null } = {},
) {
  view = mount(() => (
    <RecordingPlayer
      source={source}
      events={EVENTS}
      clips={[]}
      startMs={over.startMs ?? 0}
      seek={over.seek ?? null}
    />
  ));
}

const video = () => view!.container.querySelector("video")!;
const markers = () => [...view!.container.querySelectorAll<HTMLElement>("[data-marker]")];
const button = (label: string) =>
  view!.container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
/** Where a marker's pill starts, in percent of the track. */
const leftOf = (marker: HTMLElement) =>
  parseFloat(marker.closest<HTMLElement>("[data-marker-group]")!.style.left);

const press = (key: string) =>
  document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));

test("plays the recording's file and draws the markers inside it above the track", async () => {
  open();
  await settle();
  expect(video().getAttribute("src")).toBe("asset://media/recording/7");
  expect(markers().map((m) => m.dataset.marker)).toEqual(["kill", "death"]);
  // 100 s of game time is 120 s into the video, of 600 s
  expect(leftOf(markers()[0]!)).toBe(20);
  expect(markers()[0]!.textContent).toBe("2");
  expect(view!.container.querySelector("[data-testid=clock]")!.textContent).toBe("0:00 / 10:00");
});

test("a clip's markers sit at their offset inside it, and those outside it are left off", async () => {
  open({ kind: "clip", id: 3, videoOffsetMs: 20_000, originMs: 110_000, durationMs: 30_000 });
  await settle();
  expect(video().getAttribute("src")).toBe("asset://media/clip/3");
  // The double at 120 s of the video is 10 s into a clip that starts at 110 s
  expect(markers().map((m) => m.dataset.marker)).toEqual(["kill"]);
  expect(leftOf(markers()[0]!)).toBeCloseTo(33.333, 2);
});

test("clicking a marker seeks to 3 s before it", async () => {
  open();
  await settle();
  markers()[1]!.querySelector("button")!.click();
  await settle();
  // 300 s of game time is 320 s of video
  expect(video().currentTime).toBe(317);
});

test("the event buttons and the arrow keys step between markers", async () => {
  open();
  await settle();
  press("ArrowRight");
  await settle();
  expect(video().currentTime).toBe(117);
  press("ArrowRight");
  await settle();
  expect(video().currentTime).toBe(317);
  press("ArrowLeft");
  await settle();
  expect(video().currentTime).toBe(117);
  button("Next event (Right arrow)").click();
  await settle();
  expect(video().currentTime).toBe(317);
  expect(button("Next event (Right arrow)").disabled).toBe(true);
});

test("the marker filter hides what is switched off, by kind and by side", async () => {
  open();
  await settle();
  button("Filter markers").click();
  await settle();
  const toggle = (label: string) =>
    [...view!.container.querySelectorAll<HTMLElement>("[role=menuitemcheckbox]")]
      .find((el) => el.textContent?.includes(label))!
      .click();
  toggle("My deaths");
  await settle();
  expect(markers().map((m) => m.dataset.marker)).toEqual(["kill"]);
  toggle("You");
  await settle();
  expect(markers()).toEqual([]);
  toggle("You");
  toggle("Kills");
  await settle();
  expect(markers()).toEqual([]);
});

test("a seek request from the page moves the playhead", async () => {
  open(RECORDING, { seek: { ms: 200_000 } });
  await settle();
  expect(video().currentTime).toBe(200);
});

test("the speed menu sets the playback rate", async () => {
  open();
  await settle();
  button("Playback speed").click();
  await settle();
  [...view!.container.querySelectorAll<HTMLElement>("[role=menuitemradio]")]
    .find((el) => el.textContent?.includes("1.5x"))!
    .click();
  await settle();
  expect(video().playbackRate).toBe(1.5);
});

test("the volume set in one player is where the next one opens", async () => {
  open();
  await settle();
  const slider = () => view!.container.querySelector<HTMLElement>('[aria-label="Volume"]')!;
  expect(video().volume).toBe(1);
  video().volume = 0.3;
  video().dispatchEvent(new Event("volumechange"));
  await settle();
  expect(slider().getAttribute("aria-valuenow")).toBe("30");

  view!.dispose();
  open({ kind: "clip", id: 3, videoOffsetMs: 0, originMs: 0, durationMs: 20_000 });
  await settle();
  expect(video().volume).toBe(0.3);
  expect(video().muted).toBe(false);
  expect(slider().getAttribute("aria-valuenow")).toBe("30");
});
