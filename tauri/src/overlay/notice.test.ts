import { expect, test } from "bun:test";
import { noticeText } from "./notice";

test("a saved bookmark says when, and whether the game's end clips it", () => {
  expect(noticeText("saved/754250/1")).toEqual({
    tone: "saved",
    title: "Bookmark saved",
    detail: "12:34 · Clipped when the game ends",
  });
  expect(noticeText("saved/0/0")?.detail).toBe("0:00 · On the game's timeline");
});

test("a failed save says so, and anything else shows nothing", () => {
  expect(noticeText("failed")?.title).toBe("Bookmark not saved");
  for (const junk of ["", "saved", "saved/12/2", "saved/x/1"]) expect(noticeText(junk)).toBeNull();
});
