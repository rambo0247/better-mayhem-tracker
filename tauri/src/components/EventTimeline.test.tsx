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
