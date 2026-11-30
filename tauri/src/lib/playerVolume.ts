// The volume the user last set in a video player, kept so the next clip or
// game opens at the same level.
const KEY = "player:volume";

export type PlayerVolume = { volume: number; muted: boolean };

const DEFAULT: PlayerVolume = { volume: 1, muted: false };

export function readPlayerVolume(): PlayerVolume {
  const raw = localStorage.getItem(KEY);
  if (raw === null) return DEFAULT;
  try {
    const { volume, muted } = JSON.parse(raw) as Partial<PlayerVolume>;
    if (typeof volume !== "number" || !Number.isFinite(volume) || typeof muted !== "boolean")
      return DEFAULT;
    return { volume: Math.min(Math.max(volume, 0), 1), muted };
  } catch {
    return DEFAULT;
  }
}

export function writePlayerVolume(level: PlayerVolume): void {
  localStorage.setItem(KEY, JSON.stringify(level));
}
