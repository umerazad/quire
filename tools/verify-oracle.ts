// Checks that the test oracle is what the frozen rt reference says it is, so a test can only go
// green by changing the product:
//   1. every file tests/reference/UPSTREAM.json records a hash for still has that hash;
//   2. every fixture a tools/*-vectors.ts generator writes is byte for byte what it writes now.
// It reports the files under tests/reference that no recorded hash covers; those, and the
// fixtures of the two generators named below, are pinned by review alone. The tree is left as it
// was found, modification times included, so Cargo does not rebuild the tests that embed
// fixtures. Run with `bun tools/verify-oracle.ts`.
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, normalize, resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
process.chdir(root);
const fixtures = "tests/fixtures";
// Generators whose output cannot be compared byte for byte, with the entries of tests/fixtures
// they write; review pins those instead. rt-state-vectors.ts drives rt's own writers, which mint
// fresh IDs and SQLite files on every run. search-vectors.ts records SQLite's bm25 scores, whose
// last digit differs between macOS and Linux.
const unrepeatable = new Map([
  ["rt-state-vectors.ts", ["rt-state", "rt-state-rollback"]],
  ["search-vectors.ts", ["search-vectors.json"]],
]);
const problems: string[] = [];
const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");

type Recorded = { destination?: string; sha256?: string; adaptations?: unknown };
const manifest = JSON.parse(readFileSync("tests/reference/UPSTREAM.json", "utf8"));
const recorded = new Map<string, string>(Object.entries(manifest.files as Record<string, string>));
const adapted: string[] = [];
const collect = (value: unknown) => {
  if (Array.isArray(value)) return value.forEach(collect);
  if (!value || typeof value !== "object") return;
  const entry = value as Recorded;
  // An entry with adaptations records its source's hash, not the adapted copy's.
  if (entry.destination && entry.sha256 && !entry.adaptations) recorded.set(entry.destination, entry.sha256);
  else if (entry.destination && entry.adaptations) adapted.push(normalize(join("tests/reference", entry.destination)));
  Object.values(value).forEach(collect);
};
collect(manifest);
for (const [name, expected] of recorded) {
  const path = join("tests/reference", name);
  let actual: string;
  try {
    actual = sha256(readFileSync(path));
  } catch {
    actual = "missing";
  }
  if (actual !== expected)
    problems.push(`${path} is not the file tests/reference/UPSTREAM.json records (sha256 ${actual}, recorded ${expected}). It is copied from rt and frozen: undo the edit, or if the copy was refreshed from rt on purpose, record its new hash in UPSTREAM.json.`);
}
const covered = new Set([...recorded.keys()].map((name) => normalize(join("tests/reference", name))));
const uncovered: string[] = [];
const survey = (folder: string) => {
  for (const entry of readdirSync(folder, { withFileTypes: true })) {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) survey(path);
    else if (!covered.has(path) && path !== "tests/reference/UPSTREAM.json") uncovered.push(path);
  }
};
survey("tests/reference");
uncovered.push(...adapted);

const skipped = new Set([...unrepeatable.values()].flat());
function snapshot() {
  const files = new Map<string, Buffer>();
  const walk = (folder: string) => {
    for (const entry of readdirSync(folder, { withFileTypes: true })) {
      const path = join(folder, entry.name);
      if (folder === fixtures && skipped.has(entry.name)) continue;
      if (entry.isDirectory()) walk(path);
      else files.set(path, readFileSync(path));
    }
  };
  walk(fixtures);
  return files;
}
function firstDifference(before: Buffer, after: Buffer) {
  let at = 0;
  while (at < before.length && at < after.length && before[at] === after[at]) at++;
  const show = (bytes: Buffer) => JSON.stringify(bytes.subarray(Math.max(0, at - 40), at + 80).toString("utf8"));
  return `first difference at byte ${at}: committed ${show(before)}, generated ${show(after)}`;
}

const committed = snapshot();
const times = new Map([...committed.keys()].map((path) => [path, statSync(path)] as const));
const generators = readdirSync("tools").filter((name) => name.endsWith("-vectors.ts") && !unrepeatable.has(name)).sort();
const regenerated = mkdtempSync(join(tmpdir(), "quire-oracle-"));
let previous = committed;
let kept = false;
try {
  for (const generator of generators) {
    const run = Bun.spawnSync([process.execPath, join("tools", generator)], { cwd: root, stdout: "pipe", stderr: "pipe" });
    if (run.exitCode !== 0) {
      problems.push(`bun tools/${generator} exited with ${run.exitCode}: ${run.stderr.toString().trim().split("\n").slice(-5).join(" | ")}. Fix the generator or the reference module it imports.`);
      continue;
    }
    const current = snapshot();
    for (const path of new Set([...previous.keys(), ...current.keys()])) {
      const before = previous.get(path);
      const after = current.get(path);
      if (before && after && before.equals(after)) continue;
      if (after) {
        const copy = join(regenerated, path);
        mkdirSync(dirname(copy), { recursive: true });
        writeFileSync(copy, after);
        kept = true;
      }
      const what = !before ? "is not committed" : !after ? "was removed by the generator" : `differs from what the generator writes (${firstDifference(before, after!)})`;
      problems.push(`${path} ${what}; generator: bun tools/${generator}. Fixtures are generated from the frozen rt reference and never edited by hand: if the product disagrees with a vector, fix the product. If you changed the generator or tests/reference on purpose, run the generator and commit its output.${after ? ` Generated copy: ${join(regenerated, path)}` : ""}`);
    }
    previous = current;
  }
} finally {
  // Put the committed bytes back, so a failed check leaves the tree as it was found.
  const current = snapshot();
  for (const [path, bytes] of committed) if (!current.get(path)?.equals(bytes)) writeFileSync(path, bytes);
  for (const path of current.keys()) if (!committed.has(path)) rmSync(path);
  for (const [path, { atime, mtime }] of times) utimesSync(path, atime, mtime);
  if (!kept) rmSync(regenerated, { recursive: true, force: true });
}

if (problems.length) {
  console.error(`Error: the test oracle has ${problems.length} problem${problems.length === 1 ? "" : "s"}.`);
  console.error(problems.join("\n"));
  process.exit(1);
}
console.log(`Verified ${recorded.size} frozen reference files and the output of ${generators.length} vector generators (${committed.size} fixture files).`);
if (uncovered.length) console.log(`Not checked, because UPSTREAM.json records no hash of the copy: ${uncovered.sort().join(", ")}.`);
