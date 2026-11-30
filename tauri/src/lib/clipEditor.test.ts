import { describe, expect, test } from "bun:test";
import {
  dragRange,
  fitZoom,
  formatPrecise,
  frameTimes,
  initialRange,
  panView,
  parseTime,
  shiftView,
  tickTimes,
  viewAround,
  zoomAt,
} from "./clipEditor";

const TEN_MIN = 600_000;

describe("the selected range", () => {
  test("a new clip is the 20 s from the playhead, kept inside the video", () => {
    expect(initialRange(50_000, TEN_MIN)).toEqual({ startMs: 50_000, endMs: 70_000 });
    expect(initialRange(595_000, TEN_MIN)).toEqual({ startMs: 580_000, endMs: 600_000 });
    expect(initialRange(3_000, 8_000)).toEqual({ startMs: 0, endMs: 8_000 });
  });

  test("the handles stop a second apart and at the video's ends", () => {
    const range = { startMs: 50_000, endMs: 70_000 };
    expect(dragRange(range, "start", 40_000, TEN_MIN)).toEqual({ startMs: 40_000, endMs: 70_000 });
    expect(dragRange(range, "start", 69_800, TEN_MIN).startMs).toBe(69_000);
    expect(dragRange(range, "start", -5_000, TEN_MIN).startMs).toBe(0);
    expect(dragRange(range, "end", 50_200, TEN_MIN).endMs).toBe(51_000);
    expect(dragRange(range, "end", 900_000, TEN_MIN).endMs).toBe(TEN_MIN);
  });

  test("moving keeps the length and stays inside the video", () => {
    const range = { startMs: 50_000, endMs: 70_000 };
    expect(dragRange(range, "move", 5_000, TEN_MIN)).toEqual({ startMs: 55_000, endMs: 75_000 });
    expect(dragRange(range, "move", -90_000, TEN_MIN)).toEqual({ startMs: 0, endMs: 20_000 });
    expect(dragRange(range, "move", 900_000, TEN_MIN)).toEqual({
      startMs: 580_000,
      endMs: TEN_MIN,
    });
  });
});

describe("the filmstrip's window", () => {
  test("zooms to fit the range with room, centred on it", () => {
    const range = { startMs: 50_000, endMs: 70_000 };
    expect(fitZoom(range, TEN_MIN)).toBe(30_000);
    expect(viewAround(range, 30_000, TEN_MIN)).toEqual({ startMs: 45_000, endMs: 75_000 });
    // Near the start it stays inside the video
    expect(viewAround({ startMs: 0, endMs: 5_000 }, 60_000, TEN_MIN)).toEqual({
      startMs: 0,
      endMs: 60_000,
    });
    // A video shorter than the room the range wants shows whole
    expect(fitZoom({ startMs: 0, endMs: 20_000 }, 25_000)).toBe(25_000);
  });

  test("zooms around the moment under the cursor, between 10 s and the whole video", () => {
    const view = { startMs: 100_000, endMs: 160_000 };
    // The moment a quarter of the way in stays a quarter of the way in
    expect(zoomAt(view, 115_000, 0.5, TEN_MIN)).toEqual({ startMs: 107_500, endMs: 137_500 });
    expect(zoomAt(view, 115_000, 0.01, TEN_MIN)).toEqual({ startMs: 112_500, endMs: 122_500 });
    expect(zoomAt(view, 115_000, 100, TEN_MIN)).toEqual({ startMs: 0, endMs: TEN_MIN });
    // Near the start it stays inside the video
    expect(zoomAt({ startMs: 0, endMs: 30_000 }, 1_000, 2, TEN_MIN)).toEqual({
      startMs: 0,
      endMs: 60_000,
    });
  });

  test("scrolls sideways and pans by most of its width without leaving the video", () => {
    expect(shiftView({ startMs: 100_000, endMs: 130_000 }, -5_000, TEN_MIN)).toEqual({
      startMs: 95_000,
      endMs: 125_000,
    });
    expect(shiftView({ startMs: 580_000, endMs: 600_000 }, 5_000, TEN_MIN).endMs).toBe(TEN_MIN);
    expect(panView({ startMs: 100_000, endMs: 130_000 }, 1, TEN_MIN)).toEqual({
      startMs: 124_000,
      endMs: 154_000,
    });
    expect(panView({ startMs: 10_000, endMs: 40_000 }, -1, TEN_MIN)).toEqual({
      startMs: 0,
      endMs: 30_000,
    });
  });

  test("labels fall on round times, and frames on the middle of each slot", () => {
    expect(tickTimes({ startMs: 45_000, endMs: 75_000 })).toEqual([
      45_000, 50_000, 55_000, 60_000, 65_000, 70_000, 75_000,
    ]);
    expect(frameTimes({ startMs: 0, endMs: 10_000 }, 4)).toEqual([1250, 3750, 6250, 8750]);
  });
});

describe("the time fields", () => {
  test("show minutes, seconds and tenths, and read them back", () => {
    expect(formatPrecise(50_500)).toBe("0:50.5");
    expect(formatPrecise(70_500)).toBe("1:10.5");
    expect(formatPrecise(3_725_000)).toBe("62:05.0");
    expect(parseTime("1:10.5")).toBe(70_500);
    expect(parseTime("0:05")).toBe(5_000);
    expect(parseTime("75")).toBe(75_000);
    expect(parseTime("1:02:05")).toBe(3_725_000);
    expect(parseTime("1:xx")).toBeNull();
    expect(parseTime("")).toBeNull();
  });
});
