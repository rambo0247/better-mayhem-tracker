# Working in this repository

Tests, lints and CI check most of this repository's rules, and a failure names the
rule. These they cannot check:

- A module's own variables live for the whole `bun test` run, not one test. Test code
  that latches once per launch, like `reportFirstContent` in `tauri/src/lib/perf.ts`,
  on a fresh copy of its module, as a new launch loads it:
  `await import("./perf.ts?launch")`.
- A test that compares two clocks, or a clock with a deadline, brackets each read
  with reads of the other and allows the time the brackets measured, never a fixed
  tolerance (`the_host_clock_agrees_with_instant` in `recording/macos/session.rs`).
- A CI job over its budget has slowed down. Find out why before raising the budget
  in `ci.yml`, and never meet a budget by skipping, retrying or loosening a check.
