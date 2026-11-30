import { describe, expect, test } from "bun:test";
import type { EventActor, GameEvent } from "../bindings";
import { buildMarkers, clipTitleFor, formatGameTime, largestStreak, markerOf } from "./gameEvents";

const actor = (name: string, side: EventActor["side"], championId: number | null = 1) => ({
  name,
  side,
  championId,
});
const me = actor("Me", "me", 103);
const friend = actor("Friend", "ally", 22);
const foe = actor("Foe", "enemy", 238);

let seq = 0;
function event(kind: string, seconds: number, fields: Partial<GameEvent> = {}): GameEvent {
  return {
    seq: seq++,
    kind,
    gameTimeMs: seconds * 1000,
    killer: null,
    victim: null,
    assisters: [],
    detail: {},
    ...fields,
  };
}
const kill = (seconds: number, killer: EventActor, victim: EventActor) =>
  event("ChampionKill", seconds, { killer, victim });

describe("markerOf", () => {
  test("a kill is credited to the killer's side and my death is a death", () => {
    expect(markerOf(kill(10, me, foe))).toEqual({ kind: "kill", side: "me" });
    expect(markerOf(kill(10, friend, foe))).toEqual({ kind: "kill", side: "ally" });
    expect(markerOf(kill(10, foe, friend))).toEqual({ kind: "kill", side: "enemy" });
    expect(markerOf(kill(10, foe, me))).toEqual({ kind: "death", side: "me" });
  });

  test("a monster's or minion's kill goes to the victim's opponents", () => {
    const baron = actor("SRU_Baron", "neutral", null);
    expect(markerOf(kill(10, baron, foe))).toEqual({ kind: "kill", side: "ally" });
    expect(markerOf(kill(10, baron, friend))).toEqual({ kind: "kill", side: "enemy" });
    expect(markerOf(kill(10, baron, me))).toEqual({ kind: "death", side: "me" });
  });

  test("an ace takes the acing team's side, and the feed's echoes are left out", () => {
    expect(markerOf(event("Ace", 5, { killer: me, detail: { acingSide: "ally" } }))).toEqual({
      kind: "ace",
      side: "ally",
    });
    expect(markerOf(event("Ace", 5, { killer: foe }))).toEqual({ kind: "ace", side: "enemy" });
    expect(markerOf(event("Bookmark", 5))).toEqual({ kind: "bookmark", side: "me" });
    expect(markerOf(event("Multikill", 5, { killer: me }))).toBeNull();
    expect(markerOf(event("FirstBlood", 5, { killer: me }))).toBeNull();
    expect(markerOf(event("TurretKilled", 5))).toBeNull();
  });
});

describe("buildMarkers", () => {
  test("a run of my kills within 2 s of each other is one marker with every kill", () => {
    const markers = buildMarkers([kill(100, me, foe), kill(101.5, me, foe), kill(103.4, me, foe)]);
    expect(markers).toHaveLength(1);
    expect(markers[0]!.timeMs).toBe(100_000);
    expect(markers[0]!.events).toHaveLength(3);
  });

  test("a gap over 2 s starts a new marker", () => {
    const markers = buildMarkers([kill(100, me, foe), kill(102.1, me, foe)]);
    expect(markers.map((m) => m.timeMs)).toEqual([100_000, 102_100]);
  });

  test("a teamfight keeps each side's kills apart, in time order", () => {
    const markers = buildMarkers([
      kill(200, foe, friend),
      kill(199, me, foe),
      kill(200.5, friend, foe),
      kill(201, foe, me),
    ]);
    expect(markers.map((m) => `${m.kind}:${m.side}:${m.events.length}`)).toEqual([
      "kill:me:1",
      "kill:enemy:1",
      "kill:ally:1",
      "death:me:1",
    ]);
  });

  test("the input order doesn't matter and nothing else is kept", () => {
    const markers = buildMarkers([event("GameStart", 0), event("TurretKilled", 400)]);
    expect(markers).toEqual([]);
  });
});

test("largestStreak reads the feed's multikill inside a run", () => {
  const all = [
    kill(100, me, foe),
    kill(101, me, foe),
    event("Multikill", 101, { killer: me, detail: { KillStreak: 2 } }),
    kill(102, me, foe),
    event("Multikill", 102, { killer: me, detail: { KillStreak: 3 } }),
    event("Multikill", 102, { killer: foe, detail: { KillStreak: 5 } }),
  ];
  const [run] = buildMarkers(all);
  expect(largestStreak(run!, all)).toBe(3);
});

test("formatGameTime", () => {
  expect(formatGameTime(0)).toBe("0:00");
  expect(formatGameTime(61_999)).toBe("1:01");
  expect(formatGameTime(3_600_000)).toBe("60:00");
  expect(formatGameTime(-5)).toBe("0:00");
});

describe("a new clip's title", () => {
  const names: Record<number, string> = { 103: "Akali", 22: "Ashe", 238: "Zed" };
  const title = (events: GameEvent[], from = 0, to = 60) =>
    clipTitleFor(events, from * 1000, to * 1000, (id) => names[id] ?? "");

  test("names my best multikill, then my team's ace", () => {
    const streak = event("Multikill", 12, { killer: me, detail: { KillStreak: 3 } });
    expect(title([kill(10, me, foe), kill(11, me, foe), kill(12, me, foe), streak])).toBe(
      "Triple kill",
    );
    const ace = event("Ace", 20, { killer: friend, detail: { acingSide: "ally" } });
    expect(title([kill(20, friend, foe), ace])).toBe("Ace");
  });

  test("names my kills, a teamfight, then my death", () => {
    expect(title([kill(10, me, foe)])).toBe("Killed Zed");
    expect(title([kill(10, me, foe), kill(30, me, foe)])).toBe("2 kills");
    const fight = [kill(10, friend, foe), kill(11, foe, friend), kill(12, foe, friend)];
    expect(title([...fight, kill(13, friend, foe)])).toBe("Teamfight");
    expect(title([kill(10, foe, me)])).toBe("Killed by Zed");
    expect(title(fight)).toBe("Fight");
  });

  test("looks only inside the clip, and falls back to a bookmark or no name", () => {
    expect(title([kill(90, me, foe)])).toBe("Untitled clip");
    expect(title([event("Bookmark", 5)])).toBe("Bookmark");
  });
});
