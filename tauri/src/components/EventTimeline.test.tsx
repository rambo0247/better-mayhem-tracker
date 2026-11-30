import { afterEach, expect, test } from "bun:test";
import type { EventActor, GameEvent } from "../bindings";
import { fake } from "../../test/fakeApi";
import { mount, settle } from "../../test/render";
import EventTimeline from "./EventTimeline";

let view: ReturnType<typeof mount> | undefined;
afterEach(() => {
  view?.dispose();
  fake.reset();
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

test("draws the game's kills along its length, a run as one marker with a count", async () => {
  fake.returns.set("getGameEvents", [kill(1, 300), kill(2, 301), kill(3, 900, foe, me)]);
  view = mount(() => <EventTimeline gameId={42} durationS={1200} />);
  await settle();
  expect(fake.calls).toContainEqual({ method: "getGameEvents", args: [42] });
  const strip = view.container.querySelector("[data-testid=event-timeline]")!;
  const placed = [...strip.querySelectorAll<HTMLElement>("[style*='left']")].filter((el) =>
    el.querySelector("svg"),
  );
  expect(placed.map((el) => el.style.left)).toEqual(["25%", "75%"]);
  expect(placed[0]!.textContent).toBe("2");
  expect(strip.textContent).toContain("20:00");
});

test("a game with no event log draws nothing", async () => {
  fake.returns.set("getGameEvents", []);
  view = mount(() => <EventTimeline gameId={42} durationS={1200} />);
  await settle();
  expect(view.container.innerHTML).toBe("");
});

test("with a recording of the game, a marker links to the viewer at its moment", async () => {
  fake.returns.set("getGameEvents", [kill(1, 300), kill(2, 301), kill(3, 900, foe, me)]);
  fake.returns.set("getMediaCounts", [{ gameId: 42, clips: 1, hasRecording: true }]);
  view = mount(() => <EventTimeline gameId={42} durationS={1200} />);
  await settle();
  const links = [...view.container.querySelectorAll("a")];
  expect(links.map((a) => a.getAttribute("href"))).toEqual([
    "#/recordings/42?g=300000",
    "#/recordings/42?g=900000",
  ]);
});

test("without media the markers are plain marks, not links", async () => {
  fake.returns.set("getGameEvents", [kill(1, 300)]);
  fake.returns.set("getMediaCounts", []);
  view = mount(() => <EventTimeline gameId={42} durationS={1200} />);
  await settle();
  expect(view.container.querySelectorAll("a, button")).toHaveLength(0);
  expect(view.container.querySelector("[data-testid=event-timeline] svg")).not.toBeNull();
});

test("a marker's card stays open while the mouse moves onto it, to watch from there", async () => {
  fake.returns.set("getGameEvents", [kill(1, 300)]);
  fake.returns.set("getMediaCounts", [{ gameId: 42, clips: 1, hasRecording: true }]);
  view = mount(() => <EventTimeline gameId={42} durationS={1200} />);
  await settle();
  const marker = view.container.querySelector("a")!;
  const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
  marker.parentElement!.dispatchEvent(new MouseEvent("mouseenter"));
  await wait(300);
  await settle();
  const card = () => document.querySelector<HTMLElement>("[role=tooltip]");
  expect(card()).not.toBeNull();

  // Off the marker and onto the card, past the time it takes to cross
  marker.parentElement!.dispatchEvent(new MouseEvent("mouseleave"));
  card()!.dispatchEvent(new MouseEvent("mouseenter"));
  await wait(250);
  await settle();
  const watch = card()?.querySelector("a");
  expect(watch?.textContent).toContain("Watch this moment");
  expect(watch?.getAttribute("href")).toBe("#/recordings/42?g=300000");

  // Leaving the card closes it
  card()!.dispatchEvent(new MouseEvent("mouseleave"));
  await wait(250);
  await settle();
  expect(card()).toBeNull();
});
