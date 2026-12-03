import { describe, expect, test } from "bun:test";
import type { BackfillResult } from "../bindings";
import { readFileSync } from "node:fs";
import {
  backfillOutcome,
  backfillProgressLine,
  flipQueue,
  importProgressLine,
  formatStorage,
  parseBackupKeep,
  parseHiddenQueues,
  parseRecordingSettings,
  permissionView,
  RECORDING_DEFAULTS,
  toggleWrite,
  type RecordingSettings,
} from "./settings-model";

const count = (n: number) => n.toLocaleString("en-US");
const day = () => "Jan 5, 2026";
const result = (over: Partial<BackfillResult>): BackfillResult => ({
  added: 4,
  scanned: 100,
  checked: 100,
  totalGames: 100,
  limit: null,
  cancelled: false,
  ...over,
});

// Every boolean the React page writes through its shared toggle, in page order
const BOOLEAN_SETTINGS = [
  "auto_start",
  "minimize_to_tray",
  "remember_filters",
  "hide_remakes",
  "auto_update",
  "show_release_notes",
  "auto_backup",
];

test("each boolean setting is wired through the shared toggle", () => {
  const source = readFileSync(new URL("./Settings.tsx", import.meta.url), "utf8");
  const wired = [...source.matchAll(/toggle\(\s*"([a-z_]+)"/g)].map((m) => m[1]);
  expect(wired).toEqual(BOOLEAN_SETTINGS);
});

test("a switch writes the opposite of its current value as a string", () => {
  for (const key of BOOLEAN_SETTINGS) {
    expect(toggleWrite(key, true)).toEqual([key, "false"]);
    expect(toggleWrite(key, false)).toEqual([key, "true"]);
  }
});

test("flipping a queue adds then removes it and stores a comma list", () => {
  const off = flipQueue(new Set(), 450);
  expect(off.setting).toBe("450");
  const two = flipQueue(off.next, 900);
  expect(two.setting).toBe("450,900");
  const back = flipQueue(two.next, 450);
  expect(back.setting).toBe("900");
  expect(flipQueue(back.next, 900).setting).toBe("");
});

test("hidden queues parse from the stored list, empty when unset", () => {
  expect([...parseHiddenQueues("450,900")]).toEqual([450, 900]);
  expect(parseHiddenQueues(null).size).toBe(0);
  expect(parseHiddenQueues("").size).toBe(0);
});

test("import and backfill progress lines read as in Electron", () => {
  expect(importProgressLine({ current: 1200, total: 5000, imported: 30 }, count)).toBe(
    "Importing game 1,200 of 5,000, 30 new so far",
  );
  expect(backfillProgressLine({ current: 1, total: 0, added: 0 }, count)).toBe(
    "Nothing new to check",
  );
  expect(backfillProgressLine({ current: 2, total: 10, added: 1 }, count)).toBe(
    "Checking game 2 of 10, 1 added so far",
  );
});

test("backfill outcomes cover added, none, cancelled and both limits", () => {
  expect(backfillOutcome(result({}), count, day)).toBe(
    "Added 4 game(s) from 100 found in your Riot history",
  );
  expect(backfillOutcome(result({ added: 0 }), count, day)).toBe(
    "No new Mayhem games found (100 games checked)",
  );
  expect(backfillOutcome(result({ cancelled: true }), count, day)).toBe(
    "Stopped after adding 4 game(s). Run it again to finish.",
  );
  expect(
    backfillOutcome(result({ limit: { kind: "service", historyStart: 1 } }), count, day),
  ).toContain("only goes back to Jan 5, 2026");
  expect(backfillOutcome(result({ limit: { kind: "paging" } }), count, day)).toContain(
    "100-game paging limit",
  );
});

describe("recording settings", () => {
  test("nothing stored is the spec's defaults", () => {
    const s = parseRecordingSettings(null);
    expect(s).toEqual(RECORDING_DEFAULTS);
    expect(s.enabled).toBe(false);
    expect(s.keep).toBe("clips");
    expect(s.quality).toBe("p1080At60");
    expect([s.secondsBefore, s.secondsAfter]).toEqual([15, 5]);
    expect(s.clipEvents).toEqual({
      doubleKill: false,
      tripleKill: true,
      quadraKill: true,
      pentaKill: true,
      ace: true,
      firstBlood: false,
      killStreak: false,
      deaths: false,
      bookmarks: true,
    });
    expect([s.desktopAudio.enabled, s.desktopDevice, s.micAudio.enabled]).toEqual([
      true,
      null,
      false,
    ]);
    expect([s.maxStorageGb, s.keepFullGamesDays, s.bookmarkHotkey, s.hotkey]).toEqual([
      20,
      7,
      false,
      "F9",
    ]);
    // Over the limit, full games go before clips unless the user picks otherwise
    expect(s.deleteFirst).toBe("fullGame");
  });

  test("every field of the type round-trips, so the defaults file holds them all", () => {
    const full: RecordingSettings = {
      enabled: true,
      keep: "both",
      clipEvents: {
        doubleKill: true,
        tripleKill: false,
        quadraKill: false,
        pentaKill: false,
        ace: false,
        firstBlood: true,
        killStreak: true,
        deaths: true,
        bookmarks: false,
      },
      allyMultikills: true,
      secondsBefore: 10,
      secondsAfter: 8,
      quality: "nativeAt60",
      desktopAudio: { enabled: false, volume: 50 },
      desktopDevice: "speakers-1",
      micAudio: { enabled: true, volume: 80 },
      micDevice: "mic-1",
      bookmarkHotkey: true,
      hotkey: "F8",
      folder: "/videos",
      maxStorageGb: 50,
      deleteFirst: "clip",
      keepFullGamesDays: 3,
      keepFavorites: false,
    };
    expect(parseRecordingSettings(JSON.stringify(full))).toEqual(full);
  });

  test("a stored value keeps its fields, takes defaults for the rest, and is clamped", () => {
    const s = parseRecordingSettings(
      JSON.stringify({
        enabled: "yes",
        clipEvents: { deaths: true },
        secondsBefore: 600,
        desktopAudio: { volume: -5 },
        maxStorageGb: 0,
        extra: 1,
      }),
    );
    expect(s.enabled).toBe(false);
    expect(s.clipEvents.deaths).toBe(true);
    expect(s.clipEvents.tripleKill).toBe(true);
    expect(s.secondsBefore).toBe(60);
    expect(s.desktopAudio).toEqual({ enabled: true, volume: 0 });
    expect(s.maxStorageGb).toBe(1);
    expect("extra" in s).toBe(false);
  });

  test("a bookmark key Settings couldn't have stored is the default", () => {
    const stored = (hotkey: string) => parseRecordingSettings(JSON.stringify({ hotkey })).hotkey;
    expect(stored("Ctrl+Shift+KeyB")).toBe("Ctrl+Shift+KeyB");
    expect(stored("Numpad5")).toBe("Numpad5");
    expect(stored("Hyper+Q")).toBe("F9");
    expect(stored("")).toBe("F9");
  });

  test("game audio saved before desktop audio existed carries over", () => {
    const old = { gameAudio: { enabled: false, volume: 40 }, discordAudio: { enabled: true } };
    expect(parseRecordingSettings(JSON.stringify(old)).desktopAudio).toEqual({
      enabled: false,
      volume: 40,
    });
    const both = { ...old, desktopAudio: { enabled: true, volume: 90 } };
    expect(parseRecordingSettings(JSON.stringify(both)).desktopAudio.volume).toBe(90);
  });

  test("garbage or an unknown quality is the defaults", () => {
    expect(parseRecordingSettings("{")).toEqual(RECORDING_DEFAULTS);
    expect(parseRecordingSettings(JSON.stringify({ quality: "8k" }))).toEqual(RECORDING_DEFAULTS);
    expect(parseRecordingSettings(42)).toEqual(RECORDING_DEFAULTS);
  });

  test("formatStorage", () => {
    expect(formatStorage(0)).toBe("0 MB");
    expect(formatStorage(345_600_000)).toBe("346 MB");
    expect(formatStorage(12_345_000_000)).toBe("12.3 GB");
  });

  test("permissionView offers the fix each state needs", () => {
    expect(permissionView("granted", "Microphone")).toMatchObject({ tone: "ok", settings: false });
    expect(permissionView("denied", "Microphone")).toMatchObject({
      tone: "bad",
      settings: true,
      restart: false,
    });
    expect(permissionView("needsRestart", "Screen Recording")).toMatchObject({
      tone: "warn",
      settings: true,
      restart: true,
    });
    const lost = permissionView("lost", "Screen Recording");
    expect(lost.label).toBe("Permission lost");
    expect(lost.note).toContain("not recorded");
    expect(lost.restart).toBe(true);
  });

  test("a grant not asked for yet is offered by a button that says what it's for", () => {
    const fresh = permissionView("notDetermined", "Input Monitoring");
    expect(fresh).toMatchObject({ ask: true, settings: false, tone: "warn" });
    expect(fresh.note).toContain("fullscreen");
    expect(permissionView("notDetermined", "Screen Recording").note).toContain("game window");
    expect(permissionView("denied", "Microphone").ask).toBe(false);
    expect(permissionView("lost", "Input Monitoring").note).toContain("bookmark key");
    expect(permissionView("granted", "Input Monitoring")).toMatchObject({ ask: false, tone: "ok" });
  });
});

test("how long backups are kept reads its setting, and anything else is 6 months", () => {
  expect(parseBackupKeep("week")).toBe("week");
  expect(parseBackupKeep("month")).toBe("month");
  expect(parseBackupKeep("halfYear")).toBe("halfYear");
  expect(parseBackupKeep(null)).toBe("halfYear");
  expect(parseBackupKeep("forever")).toBe("halfYear");
  expect(parseBackupKeep(7)).toBe("halfYear");
});
