import type {
  BackfillProgress,
  BackfillResult,
  ImportProgress,
  PermissionState,
} from "../bindings";
import recordingDefaults from "../lib/recording-defaults.json";

type Count = (value: number) => string;
type Day = (timestamp: number) => string;

/** The pair `setSetting` receives when a switch holding `current` is flipped */
export function toggleWrite(key: string, current: boolean): [key: string, value: string] {
  return [key, String(!current)];
}

/** The queues switched off after flipping `queueId`, and the stored setting value */
export function flipQueue(
  hidden: ReadonlySet<number>,
  queueId: number,
): { next: Set<number>; setting: string } {
  const next = new Set(hidden);
  if (!next.delete(queueId)) next.add(queueId);
  return { next, setting: [...next].join(",") };
}

export function parseHiddenQueues(raw: string | null | undefined): Set<number> {
  return new Set(raw ? raw.split(",").map(Number) : []);
}

export function importProgressLine(progress: ImportProgress, count: Count): string {
  return `Importing game ${count(progress.current)} of ${count(progress.total)}, ${count(progress.imported)} new so far`;
}

export function backfillProgressLine(progress: BackfillProgress, count: Count): string {
  return progress.total === 0
    ? "Nothing new to check"
    : `Checking game ${count(progress.current)} of ${count(progress.total)}, ${count(progress.added)} added so far`;
}

export function backfillOutcome(result: BackfillResult, count: Count, day: Day): string {
  const summary =
    result.added > 0
      ? `Added ${count(result.added)} game(s) from ${count(result.scanned)} found in your Riot history`
      : `No new Mayhem games found (${count(result.scanned)} games checked)`;
  if (result.cancelled) {
    return `Stopped after adding ${count(result.added)} game(s). Run it again to finish.`;
  }
  if (result.limit?.kind === "service") {
    return `${summary}. Riot's match history for this account only goes back to ${day(result.limit.historyStart)}, so older games can't be imported, but every new game from here on is kept.`;
  }
  if (result.limit?.kind === "paging") {
    return `${summary}. Stopped at the ${count(result.scanned)}-game paging limit, so anything older was not checked.`;
  }
  return summary;
}

// ---------------------------------------------------------------------------
// Recording: one JSON value under the `recording` key. Rust reads the same
// defaults file and lays a stored value over it the same way.

export const RECORDING_SETTING = "recording";

export type Quality = "p720At30" | "p1080At60" | "nativeAt60";
export type Keep = "clips" | "fullGame" | "both";
export interface AudioSource {
  enabled: boolean;
  /** Percent, 0 to 200 */
  volume: number;
}
export interface ClipEvents {
  doubleKill: boolean;
  tripleKill: boolean;
  quadraKill: boolean;
  pentaKill: boolean;
  ace: boolean;
  firstBlood: boolean;
  killStreak: boolean;
  deaths: boolean;
  bookmarks: boolean;
}
export interface RecordingSettings {
  enabled: boolean;
  keep: Keep;
  clipEvents: ClipEvents;
  allyMultikills: boolean;
  secondsBefore: number;
  secondsAfter: number;
  quality: Quality;
  gameAudio: AudioSource;
  discordAudio: AudioSource;
  micAudio: AudioSource;
  micDevice: string | null;
  bookmarkHotkey: boolean;
  hotkey: string;
  folder: string | null;
  maxStorageGb: number;
  keepFullGamesDays: number;
}

export const RECORDING_DEFAULTS = recordingDefaults as RecordingSettings;

const QUALITIES: readonly Quality[] = ["p720At30", "p1080At60", "nativeAt60"];
const KEEPS: readonly Keep[] = ["clips", "fullGame", "both"];

const kind = (value: unknown) =>
  value === null ? "null" : Array.isArray(value) ? "array" : typeof value;

/** Lays `stored` over `base`: objects key by key, anything else where its kind matches or the default is null. */
function overlay(base: unknown, stored: unknown): unknown {
  if (kind(base) === "object" && kind(stored) === "object") {
    const out: Record<string, unknown> = { ...(base as Record<string, unknown>) };
    for (const [key, value] of Object.entries(stored as Record<string, unknown>)) {
      if (key in out) out[key] = overlay(out[key], value);
    }
    return out;
  }
  return base === null || kind(base) === kind(stored) ? stored : base;
}

const whole = (n: number, min: number, max: number) =>
  Math.min(max, Math.max(min, Math.round(Number.isFinite(n) ? n : min)));

/** The stored value over the defaults, clamped; anything unreadable is the defaults. */
export function parseRecordingSettings(raw: unknown): RecordingSettings {
  let stored: unknown = null;
  if (typeof raw === "string") {
    try {
      stored = JSON.parse(raw);
    } catch {
      stored = null;
    }
  }
  const s = overlay(RECORDING_DEFAULTS, stored) as RecordingSettings;
  if (!QUALITIES.includes(s.quality) || !KEEPS.includes(s.keep)) return RECORDING_DEFAULTS;
  const volume = (a: AudioSource) => ({ ...a, volume: whole(a.volume, 0, 200) });
  return {
    ...s,
    secondsBefore: whole(s.secondsBefore, 0, 60),
    secondsAfter: whole(s.secondsAfter, 0, 60),
    gameAudio: volume(s.gameAudio),
    discordAudio: volume(s.discordAudio),
    micAudio: volume(s.micAudio),
    maxStorageGb: whole(s.maxStorageGb, 1, 100_000),
    keepFullGamesDays: whole(s.keepFullGamesDays, 0, 3650),
  };
}

/** `bytes` as Settings prints storage: MB below a gigabyte, GB from there. */
export function formatStorage(bytes: number): string {
  return bytes < 1e9 ? `${(bytes / 1e6).toFixed(0)} MB` : `${(bytes / 1e9).toFixed(1)} GB`;
}

export type PermissionTone = "ok" | "warn" | "bad" | "muted";

/** What a grant's state reads as in Settings, and which buttons it offers. */
export function permissionView(
  state: PermissionState,
  what: "Screen Recording" | "Microphone",
): { label: string; tone: PermissionTone; note?: string; settings: boolean; restart: boolean } {
  switch (state) {
    case "granted":
      return { label: "Allowed", tone: "ok", settings: false, restart: false };
    case "notNeeded":
      return { label: "No permission needed", tone: "ok", settings: false, restart: false };
    case "notDetermined":
      return {
        label: "Not asked yet",
        tone: "muted",
        note: `The app asks for ${what} when you turn this on.`,
        settings: false,
        restart: false,
      };
    case "needsRestart":
      return {
        label: "Restart needed",
        tone: "warn",
        note: `If you allowed ${what} in System Settings, macOS applies it the next time the app starts.`,
        settings: true,
        restart: true,
      };
    case "lost":
      return {
        label: "Permission lost",
        tone: "bad",
        note: `An update replaced the app, and macOS dropped its ${what} permission. Games are not recorded until you allow it again.`,
        settings: true,
        restart: true,
      };
    case "denied":
      return {
        label: "Not allowed",
        tone: "bad",
        note: `Allow ${what} for Better Mayhem Tracker in System Settings.`,
        settings: true,
        restart: false,
      };
    case "unsupported":
      return { label: "Not available", tone: "muted", settings: false, restart: false };
  }
}
