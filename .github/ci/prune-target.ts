// Leaves in a Cargo target folder only what the next push can reuse: the
// dependency units this job's builds used. This repository's crates (the app and
// the vendored tauri-runtime-wry, which a fresh checkout's modified times rebuild
// anyway), uplifted binaries, bundles and incremental state all go.
//
// A cache restored from an older key also holds units no build uses any more: a
// crate's older version, or every crate built under flags ci.yml no longer sets.
// Saving them would grow the cache on every such change. A unit's name does not
// say whether it is still used: a crate built for build scripts and again for
// the app shares one name, and a flag change can rebuild only one of them. So
// this asks Cargo's own records. Each unit's fingerprint names the fingerprints
// of the units it was built from. Every build in a job compiles this
// repository's crates, so the units written since the job started, and all they
// were built from, are what the job used. Everything else goes.
//
// This is the layout of the pinned nightly: <profile>/build/<package>/<hash>/
// holding fingerprint/ and out/. A layout it does not know fails the job, since
// guessing would either drop what the next push needs or keep everything.
//
// Usage: bun .github/ci/prune-target.ts <target folder> <job start, epoch seconds>
import { existsSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";

const OWN =
  /^(better[-_]mayhem[-_]tracker[-_]tauri|bmt_lib|export_bindings|golden|score_golden|db_compat|contract_rules|handle_threads|paths_env|capture_probe|game_load|tauri[-_]runtime[-_]wry)$/;
const HASH = /^[0-9a-f]{16}$/;
// One entry of a fingerprint's deps: [package id, crate name, public, fingerprint].
// Read as text, since the fingerprint is a u64 that JSON numbers would round.
const DEP = /\[\d+,"[^"]*",(?:true|false),(\d+)\]/g;

type Unit = { dir: string; own: boolean; fingerprints: string[]; deps: string[]; newest: number };

function size(path: string): number {
  const stat = statSync(path);
  if (!stat.isDirectory()) return stat.size;
  return readdirSync(path).reduce((sum, name) => sum + size(join(path, name)), 0);
}

// Cargo writes a fingerprint's hash as the hex of its little-endian bytes
function hex(fingerprint: string): string {
  return Buffer.from(new BigUint64Array([BigInt(fingerprint)]).buffer).toString("hex");
}

function readUnit(dir: string, own: boolean): Unit {
  const unit: Unit = { dir, own, fingerprints: [], deps: [], newest: 0 };
  const fingerprint = join(dir, "fingerprint");
  if (!existsSync(fingerprint)) return unit;
  for (const name of readdirSync(fingerprint)) {
    const path = join(fingerprint, name);
    unit.newest = Math.max(unit.newest, statSync(path).mtimeMs);
    if (!name.endsWith(".json")) continue;
    const hashFile = path.slice(0, -".json".length);
    if (existsSync(hashFile)) unit.fingerprints.push(readFileSync(hashFile, "utf8").trim());
    const json = readFileSync(path, "utf8");
    const deps = json.slice(json.indexOf('"deps":['), json.indexOf('],"local"'));
    for (const match of deps.matchAll(DEP)) unit.deps.push(hex(match[1]!));
  }
  return unit;
}

// Profiles hold build/ and what Cargo uplifts from it; everything but build/ goes
function collect(dir: string, units: Unit[]): void {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (!statSync(path).isDirectory()) {
      if (name !== "CACHEDIR.TAG") rmSync(path, { force: true });
    } else if (name === "deps" || name === ".fingerprint") {
      throw new Error(`${path}: a Cargo layout this prune does not know; update it`);
    } else if (existsSync(join(path, "build"))) {
      for (const entry of readdirSync(path)) {
        if (entry !== "build") rmSync(join(path, entry), { recursive: true, force: true });
      }
      const build = join(path, "build");
      for (const pkg of readdirSync(build)) {
        for (const hash of readdirSync(join(build, pkg))) {
          if (!HASH.test(hash)) throw new Error(`${join(build, pkg, hash)}: not a unit; update the prune`);
          units.push(readUnit(join(build, pkg, hash), OWN.test(pkg)));
        }
      }
    } else {
      collect(path, units);
    }
  }
}

const target = process.argv[2];
const started = Number(process.argv[3]) * 1000;
if (!target || !started) throw new Error("usage: prune-target.ts <target folder> <job start>");
if (!existsSync(target)) process.exit(0);
const before = size(target);

const units: Unit[] = [];
collect(target, units);
// Units in different folders can share a fingerprint, so a dependency's names them all
const byFingerprint = new Map<string, Unit[]>();
for (const unit of units) {
  for (const fingerprint of unit.fingerprints) {
    byFingerprint.set(fingerprint, [...(byFingerprint.get(fingerprint) ?? []), unit]);
  }
}

const used = new Set<Unit>();
const queue = units.filter((unit) => unit.newest >= started);
const built = queue.length;
while (queue.length) {
  const unit = queue.pop()!;
  if (used.has(unit)) continue;
  used.add(unit);
  for (const dep of unit.deps) {
    for (const from of byFingerprint.get(dep) ?? []) if (!used.has(from)) queue.push(from);
  }
}

let dropped = 0;
for (const unit of units) {
  if (used.has(unit) && !unit.own) continue;
  rmSync(unit.dir, { recursive: true, force: true });
  if (!unit.own) dropped++;
}
const after = size(target);
const mb = (bytes: number) => `${Math.round(bytes / 1e6)} MB`;
console.log(
  `${target}: ${units.length} units, ${built} built this job, ${used.size} used; ` +
    `${mb(before)} before, ${mb(after)} kept, ${dropped} unused units dropped`,
);
