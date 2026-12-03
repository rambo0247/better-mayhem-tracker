import type {
  BackfillProgress,
  BackfillResult,
  ImportProgress,
  PermissionState,
} from "../bindings";
import { isBookmarkKey } from "../lib/bookmarkKey";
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

/** How far back older backups are kept; the newest five always are. */
export type BackupKeep = "week" | "month" | "halfYear";

export const BACKUP_KEEP_OPTIONS: { value: BackupKeep; label: string }[] = [
  { value: "week", label: "1 week" },
  { value: "month", label: "1 month" },
  { value: "halfYear", label: "6 months" },
];

export function parseBackupKeep(raw: unknown): BackupKeep {
  return raw === "week" || raw === "month" ? raw : "halfYear";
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
/** Over the storage limit, the kind that is deleted first */
export type DeleteFirst = "fullGame" | "clip";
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
  /** Everything the computer plays: the game, voice chat, music */
  desktopAudio: AudioSource;
  /** An output device id (Windows); null is the system default */
  desktopDevice: string | null;
  micAudio: AudioSource;
  micDevice: string | null;
  bookmarkHotkey: boolean;
  hotkey: string;
  folder: string | null;
  maxStorageGb: number;
  deleteFirst: DeleteFirst;
  keepFullGamesDays: number;
  /** Favorite clips and full games are left out of both deletions */
  keepFavorites: boolean;
}

export const RECORDING_DEFAULTS = recordingDefaults as RecordingSettings;

const QUALITIES: readonly Quality[] = ["p720At30", "p1080At60", "nativeAt60"];
const KEEPS: readonly Keep[] = ["clips", "fullGame", "both"];
const DELETE_FIRSTS: readonly DeleteFirst[] = ["fullGame", "clip"];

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
  // Before desktop audio, the game's own audio was the main source
  if (stored && typeof stored === "object" && !("desktopAudio" in stored) && "gameAudio" in stored)
    stored = { ...stored, desktopAudio: (stored as { gameAudio: unknown }).gameAudio };
  const s = overlay(RECORDING_DEFAULTS, stored) as RecordingSettings;
  if (
    !QUALITIES.includes(s.quality) ||
    !KEEPS.includes(s.keep) ||
    !DELETE_FIRSTS.includes(s.deleteFirst)
  )
    return RECORDING_DEFAULTS;
  const volume = (a: AudioSource) => ({ ...a, volume: whole(a.volume, 0, 200) });
  return {
    ...s,
    secondsBefore: whole(s.secondsBefore, 0, 60),
    secondsAfter: whole(s.secondsAfter, 0, 60),
    desktopAudio: volume(s.desktopAudio),
    micAudio: volume(s.micAudio),
    maxStorageGb: whole(s.maxStorageGb, 1, 100_000),
    keepFullGamesDays: whole(s.keepFullGamesDays, 0, 3650),
    hotkey: isBookmarkKey(s.hotkey) ? s.hotkey : RECORDING_DEFAULTS.hotkey,
  };
}

/** `bytes` as Settings prints storage: MB below a gigabyte, GB from there. */
export function formatStorage(bytes: number): string {
  return bytes < 1e9 ? `${(bytes / 1e6).toFixed(0)} MB` : `${(bytes / 1e9).toFixed(1)} GB`;
}

export type PermissionTone = "ok" | "warn" | "bad" | "muted";

export type PermissionWhat = "Screen Recording" | "Microphone" | "Input Monitoring";

/** What going without the grant costs, said where it was had and then lost. */
const WITHOUT: Record<PermissionWhat, string> = {
  "Screen Recording": "Games are not recorded until you allow it again.",
  Microphone: "Your voice is left out of recordings until you allow it again.",
  "Input Monitoring": "The bookmark key won't work in fullscreen games until you allow it again.",
};

/** What each grant is for, said before it is asked for. */
const NEEDED_FOR: Record<PermissionWhat, string> = {
  "Screen Recording": "The app needs it to record the League game window.",
  Microphone: "The app needs it to put your voice in recordings.",
  "Input Monitoring":
    "macOS needs it for the bookmark key to work while League is fullscreen. Without it, the key works only when League is windowed.",
};

/** What a grant's state reads as in Settings, and which buttons it offers. */
export function permissionView(
  state: PermissionState,
  what: PermissionWhat,
): {
  label: string;
  tone: PermissionTone;
  note?: string;
  /** Offers to ask now */
  ask: boolean;
  settings: boolean;
  restart: boolean;
} {
  const none = { ask: false, settings: false, restart: false };
  switch (state) {
    case "granted":
      return { label: "Allowed", tone: "ok", ...none };
    case "notNeeded":
      return { label: "No permission needed", tone: "ok", ...none };
    case "notDetermined":
      return { label: "Not allowed yet", tone: "warn", note: NEEDED_FOR[what], ...none, ask: true };
    case "needsRestart":
      return {
        label: "Restart needed",
        tone: "warn",
        note: `If you allowed ${what} in System Settings, macOS applies it the next time the app starts.`,
        ask: false,
        settings: true,
        restart: true,
      };
    case "lost":
      return {
        label: "Permission lost",
        tone: "bad",
        note: `An update replaced the app, and macOS dropped its ${what} permission. ${WITHOUT[what]}`,
        // Asking clears the old build's entry first, so macOS prompts again
        ask: true,
        settings: true,
        restart: true,
      };
    case "denied":
      return {
        label: "Not allowed",
        tone: "bad",
        note: `Allow ${what} for Better Mayhem Tracker in System Settings.`,
        ask: false,
        settings: true,
        restart: false,
      };
    case "unsupported":
      return { label: "Not available", tone: "muted", ...none };
  }
}
