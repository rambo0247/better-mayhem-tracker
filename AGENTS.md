# Working in this repository

## Tests leave nothing behind

Both suites run in random order: `bun test --randomize` in `tauri` and `parity`, and
`cargo test -- -Z unstable-options --shuffle` in CI. A test that leans on what another
left behind fails on some seed. The output prints the seed; replay it with
`bun test --randomize --seed=<n>` or `cargo test -- -Z unstable-options --shuffle-seed <n>`.

- One `bun test` run is one process with one happy-dom window. `test/setup.ts`
  empties the fake API before every test, so a file sets the fake's returns in
  `beforeEach`, never `beforeAll`. Each file's `afterEach` undoes the rest its tests
  set: the DOM (`document.body.innerHTML = ""`) and Tauri's mocks (`clearMocks()`).
- A module's own variables live for the whole run, not one test. Code that latches once
  per launch, like `reportFirstContent` in `tauri/src/lib/perf.ts`, is tested on a fresh
  copy of its module, which is what a new launch loads:
  `await import("./perf.ts?launch")`. Never count on another file having run first.
- A test that sets `process.env` puts it back in a `finally`.
- Rust tests are threads of one process. The environment is process-wide, and setting it
  is unsound while another thread reads it, so a test that sets it gets a test binary of
  its own (`tests/paths_env.rs`).
- Every test writes under its own temporary folder, never the checkout. A debug build
  refuses the real data folder.
- A test that compares two clocks, or a clock with a deadline, brackets each read
  with reads of the other and allows the time the brackets measured, never a fixed
  tolerance: a busy runner pauses threads between reads
  (`the_host_clock_agrees_with_instant` in `recording/macos/session.rs`).
- Time comes through the app's clock (`Ctx::now_ms`; clippy refuses `SystemTime::now`).
  Files a test copies from a fixture are dated now, since the asset cache dates its
  copies on the wall clock (`copy_dir` in `tests/golden.rs`).

