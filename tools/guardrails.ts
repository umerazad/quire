// Checks that need no compiler: rules Clippy cannot express, the lint setup itself, and the ledger
// of past breakages. Run with `bun tools/guardrails.ts`; the gates run it first.
//
//   1. Text rules (`rules` below). Each carries samples it must flag and samples it must pass, and
//      every run checks them, so a rule cannot stop working unnoticed.
//   2. Every crate under crates/ has the shared [lints] block and is in the gates' package list.
//      Until 2026-12-27 no Quire crate had one, so the workspace lints never applied to our code.
//   3. Every guard plans/regression-ledger.tsv names still exists, so deleting or renaming the
//      check behind a past breakage fails here.
//
// To allow one line a text rule flags, end it, or the line above it, with
//   // guardrails: allow(<rule>) <why this one is right>
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
process.chdir(root);
const problems: string[] = [];

type Rule = {
  id: string;
  covers: (file: string) => boolean;
  pattern: RegExp;
  /** Flags only lines inside a call or block that a line matching this opens, by rustfmt's indents. */
  inside?: RegExp;
  /** Flags only lines not inside such a call or block. */
  outside?: RegExp;
  why: string;
  flags: string[];
  passes: string[];
};

const isTest = (file: string) => /(^|\/)tests?(\/|\.rs$)|_tests\.rs$/.test(file);
const waits = ["crates/quire/src/test_wait.rs", "crates/quire_store/tests/common/wait.rs"];
const app = (file: string) => file.startsWith("crates/quire/src/");

export const rules: Rule[] = [
  {
    id: "test-deadline",
    covers: (file) => isTest(file) && !waits.includes(file),
    pattern: /Instant::now\(\)\s*[+<>]|\.elapsed\(\)\s*[<>]|\bdeadline\s*=\s*Instant\b/,
    why: "a test with its own deadline fails when the machine is busy. Wait with test_wait::until (quire) or wait::until (quire_store), which share one limit, and assert the state rather than the speed",
    flags: ["let deadline = Instant::now() + Duration::from_secs(3);", "assert!(started.elapsed() < Duration::from_secs(1));"],
    passes: ["let started = Instant::now();", 'eprintln!("{:?}", started.elapsed());'],
  },
  {
    id: "racing-clock",
    covers: (file) => app(file) && !waits.includes(file),
    pattern: /\badvance_clock\(/,
    inside: /\b(?:until|wait_until)\(/,
    why: "A wait loop that moves the fake clock at every look runs it far ahead of the storage threads, so product timeouts and schedules fire under load. Step with test_wait::advance or test_wait::paced",
    flags: ["wait_until(cx, \"rows\", |cx| {\n    cx.executor()\n        .advance_clock(STEP);\n    rows(cx)\n});"],
    passes: ["wait_until(cx, \"rows\", |cx| {\n    rows(cx)\n});\ncx.executor().advance_clock(STEP);"],
  },
  {
    id: "unqueued-write",
    covers: (file) => app(file) && !isTest(file) && file !== "crates/quire/src/task_edit.rs",
    pattern: /\btask_edit::(update|capture)\(/,
    outside: /\bWriteQueue::run\(/,
    why: "a view that holds this write in a field cancels it when the next one starts or the view closes. Start it with WriteQueue::run",
    flags: ["let work = task_edit::update(tasks, change, open, storage, cx);\nself.work = Some(cx.spawn(async move |_, _| work.await));"],
    passes: ["WriteQueue::run(\n    self,\n    |this| &mut this.work,\n    move |cx| {\n        task_edit::update(tasks, change, open, storage, cx)\n    },\n    done,\n    cx,\n);"],
  },
  {
    id: "editor-action",
    covers: (file) => app(file) && file !== "crates/quire/src/editor_actions.rs",
    pattern: /\.register_action\(/,
    why: "an embed passes on an action it declines, and a handler here would then edit the page around it. Register with editor_actions::on_action, which leaves such an action alone",
    flags: ["        .register_action(move |_: &ToggleTask, window, cx| run(window, cx))"],
    passes: ["on_action(editor, cx, |editor, _: &ToggleTask, window, cx| true);", "workspace.register_actions();"],
  },
  {
    id: "menu-row-index",
    covers: app,
    pattern: /\b(?:index|row|ix)\b/,
    inside: /\bContextMenu::build\(/,
    why: "a list can sort anew while its menu is open, so a row index then names another row and the choice changes the wrong item. Capture the item itself, as quick_dates captures the task",
    flags: ["ContextMenu::build(window, cx, move |menu, _, _| {\n    menu.entry(\"Today\", None, move |_, cx| {\n        set(this, index, cx)\n    })\n})"],
    passes: ["ContextMenu::build(window, cx, move |menu, _, _| {\n    menu.entry(\"Today\", None, move |_, cx| {\n        set(this, &task, cx)\n    })\n})", "PopoverMenu::new((\"task-state\", index))"],
  },
  {
    id: "fold-placeholder",
    covers: (file) => app(file) && file !== "crates/quire/src/placeholder.rs",
    pattern: /(?<!->\s*)\bFoldPlaceholder\s*\{/,
    why: "a hand-built placeholder can use the fold's ID as its element ID, which drops clicks when the view refolds, or hold text the wrap map splits. Build it with crate::placeholder",
    flags: ["let placeholder = FoldPlaceholder {", "    FoldPlaceholder {", "hidden: editor::FoldPlaceholder {"],
    passes: ["fn spacer() -> FoldPlaceholder {", "use editor::{Editor, FoldPlaceholder};", "FoldPlaceholder::default()"],
  },
  {
    id: "endless-column",
    covers: app,
    pattern: /\bu32::MAX\b/,
    why: "Zed's fold map adds a column to an offset, so u32::MAX overflows on a row with a fold and aborts. Ask for the row's own length (line_len) or the map's max_point",
    flags: ["snapshot.clip_point(DisplayPoint::new(row, u32::MAX), Bias::Left)"],
    passes: ["snapshot.line_len(row)", "usize::MAX"],
  },
  {
    id: "icon-path",
    covers: (file) => app(file) && file !== "crates/quire/src/quire_assets.rs",
    pattern: /"(quire\/)?icons\/[^"]*"/,
    why: "a wrong icon path draws nothing, with no error. Add the file to QuireIcon in quire_assets.rs",
    flags: ['const SUN: &str = "icons/quire/chrome/sun.svg";', 'svg().path("quire/icons/tags/idea.svg")'],
    passes: ["QuireIcon::Sun.icon()", "Icon::new(IconName::Check)"],
  },
  {
    id: "unix-socket",
    covers: (file) => file.startsWith("crates/"),
    pattern: /\bos::unix::net\b/,
    why: "Windows has no std Unix sockets, so the feature would be missing there. Use net::UnixListener and net::UnixStream, which run on every OS",
    flags: ["use std::os::unix::net::{UnixListener, UnixStream};"],
    passes: ["use net::{UnixListener, UnixStream};", "use std::os::unix::fs::PermissionsExt;"],
  },
  {
    id: "inactive-window",
    covers: app,
    pattern: /\bStoredWindow::new\(/,
    inside: /\.add_window\(/,
    why: "a test window starts inactive, and GPUI reports focus moving only in an active one, so nothing that reacts to focus would run. Open it with navigation_tests::show",
    flags: ["let window = cx.add_window(|window, cx| {\n    StoredWindow::new(session, page, path, notebook, window, cx)\n});"],
    passes: ["let window = show(cx, |window, cx| {\n    StoredWindow::new(session, page, path, notebook, window, cx)\n});"],
  },
  {
    id: "hidden-page-focus",
    covers: (file) => app(file) && file.startsWith("crates/quire/src/editor_host/stored/") && !isTest(file),
    pattern: /\bsource\.focus_handle\(/,
    why: "a zoom hides the page's own editor, so focusing it leaves the keyboard nowhere. Focus shown_focus, which is the zoom when there is one",
    flags: ["window.focus(&editor.read(cx).source.focus_handle(cx), cx);", "window.focus(&source.focus_handle(cx), cx);"],
    passes: ["window.focus(&editor.read(cx).shown_focus(cx), cx);"],
  },
  {
    id: "mac-only-key",
    covers: isTest,
    pattern: /(simulate_keystrokes|\bkeys?|\bpress)\((?!.*cfg!).*"[^"]*\b(cmd|super|win)-/,
    why: "Cmd is Ctrl off macOS, so this passes on a Mac and fails on Linux. Press key(..) or MOD, or a const chosen with cfg!(target_os)",
    flags: ['cx.simulate_keystrokes(window, "cmd-k");', 'keys(window, "g g cmd-enter", cx);'],
    passes: ['cx.simulate_keystrokes(window, &key("k"));', 'keys(window, FOLD, cx);', 'keys(window, "ctrl-w d", cx);'],
  },
];

const allowed = (id: string, line: string) => {
  const match = line.match(/\/\/ guardrails: allow\(([a-z-]+)\)\s*(.*)/);
  return match?.[1] === id && match[2].trim().length > 8;
};
const isInside = (opens: RegExp, lines: string[], at: number) => {
  let indent = lines[at].search(/\S/);
  for (let above = at - 1; above >= 0 && indent > 0; above--) {
    const own = lines[above].search(/\S/);
    if (own < 0 || own >= indent) continue;
    if (opens.test(lines[above])) return true;
    indent = own;
  }
  return false;
};
export const violations = (rule: Rule, text: string): number[] => {
  const lines = text.split("\n");
  return lines.flatMap((line, at) => {
    const code = line.replace(/^\s*\/\/.*$/, "");
    if (!rule.pattern.test(code) || (rule.inside && !isInside(rule.inside, lines, at)) || (rule.outside && isInside(rule.outside, lines, at))) return [];
    return allowed(rule.id, line) || allowed(rule.id, lines[at - 1] ?? "") ? [] : [at + 1];
  });
};

for (const rule of rules) {
  for (const sample of rule.flags)
    if (violations(rule, sample).length === 0) problems.push(`tools/guardrails.ts: rule ${rule.id} no longer flags \`${sample}\`. Fix its pattern.`);
  for (const sample of rule.passes)
    if (violations(rule, sample).length > 0) problems.push(`tools/guardrails.ts: rule ${rule.id} wrongly flags \`${sample}\`. Fix its pattern.`);
}

const walk = (folder: string): string[] =>
  readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) return walk(path);
    return entry.name.endsWith(".rs") ? [path.replaceAll("\\", "/")] : [];
  });
const sources = new Map(walk("crates").map((file) => [file, readFileSync(file, "utf8")]));
for (const rule of rules) {
  const covered = [...sources].filter(([file]) => rule.covers(file));
  if (covered.length === 0) problems.push(`tools/guardrails.ts: rule ${rule.id} covers no file. Fix its \`covers\`.`);
  for (const [file, text] of covered)
    for (const line of violations(rule, text)) problems.push(`${file}:${line}: ${rule.id}: ${rule.why}.`);
}

// Lint setup.
const crates = readdirSync("crates", { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
const lintsOf = (crate: string) => {
  const manifest = Bun.TOML.parse(readFileSync(`crates/${crate}/Cargo.toml`, "utf8")) as { lints?: unknown };
  return JSON.stringify(manifest.lints ?? null);
};
const wanted = lintsOf("quire_core");
if (!wanted.includes("disallowed_methods")) problems.push("crates/quire_core/Cargo.toml: the shared [lints] block is gone. Restore it from git; the other crates copy it.");
for (const crate of crates)
  if (lintsOf(crate) !== wanted) problems.push(`crates/${crate}/Cargo.toml: its [lints] differ from quire_core's. Copy that block, comment included.`);
if (!existsSync("crates/clippy.toml")) problems.push("crates/clippy.toml is missing, so no call is disallowed. Restore it from git.");
const makefile = readFileSync("Makefile", "utf8");
for (const crate of crates)
  if (!new RegExp(`-p ${crate}\\b(?!_)`).test(makefile)) problems.push(`Makefile: ${crate} is not linted or tested. Add -p ${crate}.`);

// The ledger.
const ledger = "plans/regression-ledger.tsv";
const [header, ...rows] = readFileSync(ledger, "utf8").trimEnd().split("\n");
const columns = ["commit", "class", "breakage", "guards", "prevents", "evidence"];
if (header !== columns.join("\t")) problems.push(`${ledger}: the header must be ${columns.join(", ")}, separated by tabs.`);
const tests = new Set([...sources.values()].flatMap((text) => [...text.matchAll(/\bfn ([a-z0-9_]+)\s*[(<]/g)].map((match) => match[1])));
const vendored = existsSync("vendor/zed/crates") ? walk("vendor/zed/crates/editor/src").concat(walk("vendor/zed/crates/gpui/src")) : [];
for (const file of vendored) for (const match of readFileSync(file, "utf8").matchAll(/\bfn (test_[a-z0-9_]+)\s*\(/g)) tests.add(match[1]);
const gates = readFileSync("tools/gates.sh", "utf8");
const clippy = readFileSync("crates/clippy.toml", "utf8");
const exists: Record<string, (name: string) => boolean> = {
  rule: (name) => rules.some((rule) => rule.id === name),
  clippy: (name) => clippy.includes(`"${name}"`) || wanted.includes(`"${name}"`),
  test: (name) => tests.has(name),
  gate: (name) => gates.includes(`# guard: ${name}`),
  type: (name) => { const [file, symbol] = name.split("#"); return sources.get(file)?.includes(symbol) ?? false; },
};
let prevented = 0;
let guarded = 0;
let replayed = 0;
for (const [index, row] of rows.entries()) {
  const cells = row.split("\t");
  const at = `${ledger}:${index + 2}`;
  if (cells.length !== columns.length) { problems.push(`${at}: ${cells.length} columns, not ${columns.length}.`); continue; }
  const [, , , guards, prevents, evidence] = cells;
  if (!["yes", "no"].includes(prevents)) problems.push(`${at}: prevents must be yes or no.`);
  if (!["replayed", "reasoned"].includes(evidence)) problems.push(`${at}: evidence must be replayed or reasoned.`);
  for (const guard of guards.split(" ").filter((guard) => guard !== "-")) {
    const [kind, name] = [guard.slice(0, guard.indexOf(":")), guard.slice(guard.indexOf(":") + 1)];
    if (!exists[kind]?.(name)) problems.push(`${at}: its guard ${guard} no longer exists. Restore it, or name the check that replaced it.`);
  }
  if (prevents === "yes") prevented += 1;
  if (guards !== "-") guarded += 1;
  if (evidence === "replayed") replayed += 1;
}

if (problems.length > 0) {
  for (const problem of problems) console.error(problem);
  console.error(`error: ${problems.length} guardrail problem(s). Fix each line above, then run bun tools/guardrails.ts again.`);
  process.exit(1);
}
const share = (count: number) => `${count} of ${rows.length} (${Math.round((100 * count) / rows.length)}%)`;
console.log(`guardrails hold: ${rules.length} text rules over ${sources.size} files; past breakages a general check now prevents: ${share(prevented)}; with any named guard: ${share(guarded)}; judged by putting the bug back: ${share(replayed)}`);
