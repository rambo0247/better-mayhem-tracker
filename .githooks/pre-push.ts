// The checks CI would fail a push for first, on what the push changes: format,
// lint and types for the page and parity, cargo fmt, and clippy when Rust
// changed. `bun install` points git's hooks here (package.json's prepare).
// Git hands the hook one line per ref: local ref, local sha, remote ref, remote sha.
import { $ } from "bun";

const ZERO = /^0+$/;
const started = performance.now();
const root = (await $`git rev-parse --show-toplevel`.text()).trim();
$.cwd(root);

async function exists(sha: string): Promise<boolean> {
  return (await $`git cat-file -e ${sha}^{commit}`.nothrow().quiet()).exitCode === 0;
}

// A new branch has no remote sha: its changes are those since it left main
async function base(local: string, remote: string): Promise<string> {
  if (!ZERO.test(remote) && (await exists(remote))) return remote;
  return (await $`git merge-base ${local} origin/main`.text()).trim();
}

const changed = new Set<string>();
for (const line of (await Bun.stdin.text()).split("\n")) {
  const [, local, , remote] = line.trim().split(/\s+/);
  if (!local || !remote || ZERO.test(local)) continue;
  const from = await base(local, remote);
  const names = await $`git diff --name-only --diff-filter=ACMR ${from} ${local}`.text();
  for (const name of names.split("\n")) if (name) changed.add(name);
}

const SCRIPT = /\.(ts|tsx|js|jsx|mjs|cjs)$/;
const FORMATTED = /\.(ts|tsx|js|jsx|mjs|cjs|json|jsonc|css|md|html|yml|yaml|toml)$/;
const files = [...changed];
const inPackage = (pkg: string, pattern: RegExp) =>
  files.filter((f) => f.startsWith(`${pkg}/`) && pattern.test(f)).map((f) => f.slice(pkg.length + 1));
const rust = files.some((f) => f.startsWith("tauri/src-tauri/") && !f.startsWith("tauri/src-tauri/gen/"));

type Check = { name: string; cwd: string; cmd: string[] };
const checks: Check[] = [];
for (const pkg of ["tauri", "parity"]) {
  const scripts = inPackage(pkg, SCRIPT);
  const formatted = inPackage(pkg, FORMATTED);
  if (formatted.length) checks.push({ name: `${pkg} format`, cwd: pkg, cmd: ["bun", "fmt", "--check", ...formatted] });
  if (scripts.length) checks.push({ name: `${pkg} lint`, cwd: pkg, cmd: ["bun", "lint", "--max-warnings", "0", ...scripts] });
}
// Types cross files, so the whole page is checked; it takes a tenth of a second
if (inPackage("tauri", /\.(ts|tsx)$|^tsconfig\.json$|^package\.json$/).length) {
  checks.push({ name: "tauri types", cwd: "tauri", cmd: ["bun", "check"] });
}
checks.push({ name: "rust format", cwd: "tauri/src-tauri", cmd: ["cargo", "fmt", "--check"] });
if (rust) {
  checks.push({
    name: "rust lint",
    cwd: "tauri/src-tauri",
    cmd: ["cargo", "clippy", "--all-targets", "--", "-D", "warnings"],
  });
}

const results = await Promise.all(
  checks.map(async (check) => {
    const proc = Bun.spawn(check.cmd, { cwd: `${root}/${check.cwd}`, stdout: "pipe", stderr: "pipe" });
    const [out, err, code] = await Promise.all([
      new Response(proc.stdout).text(),
      new Response(proc.stderr).text(),
      proc.exited,
    ]);
    return { ...check, out: out + err, code };
  }),
);

const failed = results.filter((r) => r.code !== 0);
for (const r of failed) console.error(`\n✗ ${r.name}: ${r.cmd.join(" ")}\n${r.out.trim()}`);
const seconds = ((performance.now() - started) / 1000).toFixed(1);
const ran = results.map((r) => r.name).join(", ");
console.error(`pre-push: ${ran} on ${changed.size} changed files, ${seconds}s`);
if (failed.length) {
  process.exit(1);
}
