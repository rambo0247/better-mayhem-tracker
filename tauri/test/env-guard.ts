import { afterEach, beforeEach } from "bun:test";

// One `bun test` run is one process, so a variable a test sets and leaves set
// reaches every test after it. This fails the test that left it, and puts the
// variable back so the rest of the run starts clean.
export function guardEnv() {
  let before: Record<string, string | undefined> = {};
  beforeEach(() => {
    before = { ...process.env };
  });
  afterEach(() => {
    const keys = new Set([...Object.keys(before), ...Object.keys(process.env)]);
    const changed = [...keys].filter((key) => before[key] !== process.env[key]);
    if (changed.length === 0) return;
    for (const key of changed) {
      const value = before[key];
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    throw new Error(
      `This test left process.env changed (${changed.join(", ")}): put it back in a finally`,
    );
  });
}
