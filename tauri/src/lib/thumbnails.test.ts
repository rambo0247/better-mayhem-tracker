import { expect, test } from "bun:test";
import { createSerialQueue } from "./thumbnails";

test("jobs run one at a time, in the order asked", async () => {
  const log: string[] = [];
  let running = 0;
  let peak = 0;
  const queue = createSerialQueue(async (id: number) => {
    running++;
    peak = Math.max(peak, running);
    log.push(`start ${id}`);
    await new Promise((resolve) => setTimeout(resolve, 5));
    log.push(`end ${id}`);
    running--;
    return true;
  }, false);
  await Promise.all([queue(1), queue(2), queue(3)]);
  expect(peak).toBe(1);
  expect(log).toEqual(["start 1", "end 1", "start 2", "end 2", "start 3", "end 3"]);
});

test("asking for a clip already queued shares its job", async () => {
  let runs = 0;
  const queue = createSerialQueue(async (_id: number) => {
    runs++;
    return true;
  }, false);
  const [a, b] = await Promise.all([queue(1), queue(1)]);
  expect([a, b, runs]).toEqual([true, true, 1]);
  await queue(1);
  expect(runs).toBe(2);
});

test("a failed job answers false and the next one still runs", async () => {
  const queue = createSerialQueue(async (id: number) => {
    if (id === 1) throw new Error("no frame");
    return true;
  }, false);
  expect(await Promise.all([queue(1), queue(2)])).toEqual([false, true]);
});
