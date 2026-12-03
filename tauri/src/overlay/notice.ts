import { formatGameTime } from "../lib/gameEvents";

// What the in-game notice says, from the fragment overlay.rs hands the page:
// `saved/<game ms>/<1 when the game's end clips it, else 0>` or `failed`.

export interface NoticeText {
  tone: "saved" | "failed";
  title: string;
  detail: string;
}

export function noticeText(fragment: string): NoticeText | null {
  if (fragment === "failed")
    return {
      tone: "failed",
      title: "Bookmark not saved",
      detail: "Something went wrong. Try again.",
    };
  const saved = /^saved\/(\d+)\/([01])$/.exec(fragment);
  if (!saved) return null;
  const at = formatGameTime(Number(saved[1]));
  return {
    tone: "saved",
    title: "Bookmark saved",
    detail:
      saved[2] === "1" ? `${at} · Clipped when the game ends` : `${at} · On the game's timeline`,
  };
}
