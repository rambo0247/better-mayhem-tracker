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

## CI budgets

Every CI job has a budget, counted from the start of its setup, and its last step
(`.github/ci/budget.sh`) fails the job when it ran over. A job whose Rust cache
restored on its exact key is held to the warm budget. One that rebuilt its
dependencies, after a change to the lockfile, the toolchain or `ci.yml`, is held to
the cold one. `timeout-minutes` stops a job that hangs.

| Job     | warm    | cold    | timeout |
| ------- | ------- | ------- | ------- |
| changes | none    | none    | 3 min   |
| js      | 120 s   | 120 s   | 5 min   |
| release | 660 s   | 1300 s  | 26 min  |
| test    | 660 s   | 900 s   | 20 min  |
| driver  | 480 s   | 900 s   | 20 min  |
| lint    | 420 s   | 1650 s  | 32 min  |
| guards  | 480 s   | 2000 s  | 38 min  |

Each budget is one and a half times the slowest run measured on the branch's CI, the
same for macOS and Windows: warm from the runs that restored their exact key, cold
from runs that built every dependency (guards on macOS from main's first run on this
shape, 1333 s). Each timeout is the cold budget plus a few minutes. The slowest runs
measured were on the slowest macOS runners seen, which took up to twice as long as
others for the same work. Time spent waiting for a runner is not counted: the free
plan runs 5 macOS jobs at once, and GitHub has queued them for 5 to 10 minutes and
sometimes cancelled one it never started.

A job over budget has slowed down. Find out why before raising its budget, and
change the number here and in `ci.yml` together. Never meet a budget by skipping,
retrying or loosening a check.
