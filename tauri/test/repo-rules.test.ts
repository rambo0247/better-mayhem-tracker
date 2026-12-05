import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";

// Rules about the repository as a whole that no compiler or linter checks
const ROOT = join(import.meta.dir, "..", "..");
const read = (path: string) => readFileSync(join(ROOT, path), "utf8");

// Repository paths, written with / on every OS so they match the ones below
function rustFiles(dir: string): string[] {
  return readdirSync(join(ROOT, dir), { withFileTypes: true, recursive: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".rs"))
    .map((entry) => relative(ROOT, join(entry.parentPath, entry.name)).split(sep).join("/"));
}

describe("every suite runs in random order", () => {
  test.each(["tauri/package.json", "parity/package.json"])("%s", (path) => {
    const script: string = JSON.parse(read(path)).scripts.test;
    for (const run of script.split("&&").filter((part) => part.includes("bun test"))) {
      expect(run).toContain("--randomize");
    }
  });

  // A run filtered to named tests is a targeted check, not the suite
  const wholeSuite = (line: string) => {
    const args = line.split(" -- ")[1]?.split(/\s+/).filter(Boolean) ?? [];
    return args.every((arg, i) => arg.startsWith("-") || args[i - 1] === "-Z");
  };

  test("ci.yml's whole-suite cargo test runs", () => {
    const runs = read(".github/workflows/ci.yml")
      .split("\n")
      .filter((line) => /^\s*(run: )?cargo test\b/.test(line) && wholeSuite(line));
    expect(runs.length).toBe(2);
    for (const run of runs) expect(run).toContain("--shuffle");
  });
});

// Rust tests are threads of one process, and setting the environment while
// another thread reads it is unsound. A test that sets it gets a test binary of
// its own: a file under tests/ with one test, or a custom harness.
describe("Rust tests set the environment only in a test binary of their own", () => {
  // Unit tests that may: each runs only when invoked alone by name
  const ALLOWED = new Map([
    // electron_scenarios, which does nothing without BMT_T18_SCENARIOS
    ["tauri/src-tauri/src/commands/data.rs", 1],
  ]);
  const files = [...rustFiles("tauri/src-tauri/src"), ...rustFiles("tauri/src-tauri/tests")];

  test.each(files.filter((f) => /env::(set_var|remove_var)\(/.test(read(f))))("%s", (file) => {
    const text = read(file);
    if (file.startsWith("tauri/src-tauri/tests/")) {
      expect(text.match(/#\[(tokio::)?test\b/g)?.length ?? 0).toBeLessThanOrEqual(1);
      return;
    }
    const tests = text.indexOf("#[cfg(test)]");
    const inTests =
      tests === -1 ? 0 : (text.slice(tests).match(/env::(set_var|remove_var)\(/g)?.length ?? 0);
    expect(inTests).toBeLessThanOrEqual(ALLOWED.get(file) ?? 0);
  });
});

// A job's timeout stops a hung job; its budget step fails a slow one. The
// timeout leaves the cold budget a few minutes, so a slow run fails on its budget.
test("every CI job's timeout is over its cold budget", () => {
  const jobs = read(".github/workflows/ci.yml").split(/\n {2}(?=[a-z-]+:\n)/);
  let checked = 0;
  for (const job of jobs) {
    const budget = job.match(/budget\.sh (\d+) (\d+)/);
    if (!budget) continue;
    const timeout = Number(job.match(/timeout-minutes: (\d+)/)?.[1]);
    expect(timeout * 60).toBeGreaterThanOrEqual(Number(budget[2]) + 120);
    checked++;
  }
  expect(checked).toBe(6);
});
