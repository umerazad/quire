// Puts past bugs back, one at a time, and checks that the guards plans/regression-ledger.tsv names
// for each still fail. Run it in a clean checkout after changing a law or a guard:
//   bun tools/replay-breakages.ts [commit...]
// It edits files and restores them, so nothing else may use the checkout meanwhile.
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

type Mutation = {
  commit: string;
  what: string;
  /** Each edit's `from` must occur exactly once in its file. */
  edits: { file: string; from: string; to: string }[];
  /** The laws to run instead of the ledger's, where a row's guard is not a test. */
  tests?: string[];
};

const root = resolve(import.meta.dir, "..");
process.chdir(root);
const ledger = new Map(
  readFileSync("plans/regression-ledger.tsv", "utf8").trim().split("\n").slice(1).map((row) => {
    const [commit, , , guards] = row.split("\t");
    return [commit, guards.split(" ")] as const;
  }),
);
const mutations: Mutation[] = JSON.parse(readFileSync(join("plans", "regression-mutations.json"), "utf8"));
const wanted = process.argv.slice(2);

const run = (tests: string[]) => {
  const args = ["test", "--no-fail-fast", "--locked", "-p", "quire", "-p", "quire_store", "-p", "quire_core", "--features", "quire/test-support,gpui_platform/runtime_shaders", "--", ...tests];
  const env = { ...process.env, SEED: "0", ITERATIONS: "12", QUIRE_REPLY_DELAY_MS: "20" };
  const { stdout, stderr, status } = spawnSync("cargo", args, { encoding: "utf8", env, maxBuffer: 1 << 29 });
  const failed = [...new Set([...stdout.matchAll(/^test (\S+)(?: - .*)? \.\.\. .*FAILED/gm)].map((match) => match[1].split("::").pop()!))];
  return { failed, passed: status === 0, built: !stderr.includes("could not compile") };
};

const picked = mutations.filter(({ commit }) => wanted.length === 0 || wanted.some((prefix) => commit.startsWith(prefix)));
const testsOf = ({ commit, tests }: Mutation) =>
  tests ?? (ledger.get(commit) ?? []).filter((guard) => guard.startsWith("test:")).map((guard) => guard.slice(5));
let missed = 0;
const report = (commit: string, what: string, result: string, ok: boolean) => {
  if (!ok) missed += 1;
  console.log(`${ok ? "caught" : "MISSED"}  ${commit}  ${what}: ${result}`);
};

const all = [...new Set(picked.flatMap(testsOf))];
const control = run(all);
if (!control.passed) {
  console.error(`error: these fail with no bug put back: ${control.failed.join(", ") || "the build"}. Fix them, then replay.`);
  process.exit(1);
}
for (const mutation of picked) {
  const { commit, what, edits } = mutation;
  const files = [...new Set(edits.map(({ file }) => file))];
  const before = new Map(files.map((file) => [file, readFileSync(file, "utf8")]));
  const after = new Map(before);
  const stale = edits.find(({ file, from, to }) => {
    const text = after.get(file)!;
    if (text.split(from).length !== 2) return true;
    after.set(file, text.replace(from, () => to));
    return false;
  });
  if (stale) {
    report(commit, what, `the code it changes in ${stale.file} is gone. Update plans/regression-mutations.json`, false);
    continue;
  }
  try {
    for (const [file, text] of after) writeFileSync(file, text);
    const { failed, built } = run(testsOf(mutation));
    report(commit, what, built ? failed.join(", ") || "every guard passed" : "does not build", built && failed.length > 0);
  } finally {
    for (const [file, text] of before) writeFileSync(file, text);
  }
}
if (missed > 0) {
  console.error(`error: ${missed} of ${picked.length} were not caught. Fix the guard or the mutation, or mark the ledger row as not prevented.`);
  process.exit(1);
}
console.log(`all ${picked.length} are caught`);
