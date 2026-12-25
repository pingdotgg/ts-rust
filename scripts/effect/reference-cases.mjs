#!/usr/bin/env node
// Differential check of the native Effect diagnostics against the reference
// Effect-patched tsc, on the Effect-TS/tsgo test cases (testdata/tests/effect-v3, effect-v4).
// Each case becomes a small project (its units under .src, the pinned Effect
// packages linked into node_modules). Both compilers check it with the same
// tsconfig and flags; their `--pretty false` outputs are compared line by line.
//
// usage: node scripts/effect/reference-cases.mjs --ours <tsc> --ref <tsc> [--effect-repo DIR]
//          [--versions effect-v4,effect-v3] [--filter SUBSTR] [--rules NAME,NAME] [--error NAME,NAME] [--out DIR] [--jobs N]
// --rules compares only the messages of these rules. Without it all messages count, and the output has one
// line for each rule with a difference: how many messages only the reference has (missing) and only ours (extra).
// --error gives these rules the severity error in all cases. Without it a rule that is off by default reports only in the cases
// that turn it on.
// The reference repo needs `pnpm install --filter ./testdata/tests/effect-v4 --filter ./testdata/tests/effect-v3`.
// Writes <out>/summary.json and <out>/<version>/<case>.diff for each mismatch. Exit 1 on any mismatch.
import { execFile } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { parseArgs, promisify } from "node:util";
import { referenceCase } from "./reference-source.mjs";

const run = promisify(execFile);
const { values: args } = parseArgs({
  options: {
    ours: { type: "string" },
    ref: { type: "string" },
    "effect-repo": { type: "string", default: path.join(os.homedir(), ".cache/repo-explorer/Effect-TS-tsgo") },
    versions: { type: "string", default: "effect-v4,effect-v3" },
    filter: { type: "string", default: "" },
    rules: { type: "string", default: "" },
    error: { type: "string", default: "" },
    out: { type: "string", default: "/tmp/effect-cases" },
    jobs: { type: "string", default: String(Math.max(1, os.availableParallelism() - 2)) },
    "keep-ts": { type: "boolean", default: false },
  },
});
if (!args.ours || !args.ref) {
  console.error("--ours and --ref are required");
  process.exit(2);
}

fs.mkdirSync(args.out, { recursive: true });
args.out = fs.realpathSync(args.out);

function linkPackages(srcModules, dstModules) {
  fs.mkdirSync(dstModules, { recursive: true });
  for (const entry of fs.readdirSync(srcModules)) {
    if (entry.startsWith(".")) continue;
    const src = path.join(srcModules, entry);
    if (entry.startsWith("@")) {
      for (const sub of fs.readdirSync(src)) {
        fs.mkdirSync(path.join(dstModules, entry), { recursive: true });
        const dst = path.join(dstModules, entry, sub);
        if (!fs.existsSync(dst)) fs.symlinkSync(fs.realpathSync(path.join(src, sub)), dst);
      }
    } else {
      const dst = path.join(dstModules, entry);
      if (!fs.existsSync(dst)) fs.symlinkSync(fs.realpathSync(src), dst);
    }
  }
}

function setErrors(text) {
  const config = JSON.parse(text);
  const plugin = config.compilerOptions.plugins?.find((p) => p.name === "@effect/language-service");
  if (!plugin) return text;
  const errors = args.error.split(",").map((rule) => [rule, "error"]);
  plugin.diagnosticSeverity = { ...plugin.diagnosticSeverity, ...Object.fromEntries(errors) };
  return JSON.stringify(config, null, 2);
}

function prepareCase(version, file) {
  const project = referenceCase(file);
  if (args.error) project.files.set(project.config, setErrors(project.files.get(project.config)));
  const dir = path.join(args.out, "projects", version, project.name);
  fs.rmSync(dir, { recursive: true, force: true });
  const srcDir = path.join(dir, ".src");
  fs.mkdirSync(srcDir, { recursive: true });
  for (const [rel, text] of project.files) {
    const target = path.join(dir, rel);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, text);
  }
  const modules = path.join(args["effect-repo"], "testdata/tests", version, "node_modules");
  linkPackages(modules, path.join(dir, "node_modules"));
  if (!project.vitest) {
    for (const p of ["vitest", "@vitest", "@effect/vitest"]) fs.rmSync(path.join(dir, "node_modules", p), { recursive: true, force: true });
  }
  return { base: project.name, dir, srcDir, configPath: path.join(dir, project.config) };
}

async function check(bin, c) {
  try {
    const { stdout } = await run(bin, ["-p", c.configPath, "--pretty", "false"], { cwd: c.srcDir, maxBuffer: 64 << 20 });
    return { code: 0, out: stdout };
  } catch (e) {
    if (typeof e.code !== "number") throw e;
    return { code: e.code, out: e.stdout ?? "" };
  }
}

// One diagnostic per entry: its first line has the place and the code. A message can have more lines, also ones without
// spaces at the start.
function diagnostics(out) {
  const result = [];
  for (const line of out.split("\n")) {
    if (!line.trim()) continue;
    if (/^(\S.*\(\d+,\d+\): )?(error|warning|suggestion|message) TS-?\d+: /.test(line) || !result.length) result.push(line);
    else result[result.length - 1] += "\n" + line;
  }
  return result;
}

const isEffect = (d) => / TS377\d\d\d: /.test(d);
const ruleOf = (d) => / effect\((\w+)\)/.exec(d)?.[1] ?? "none";
const rules = args.rules ? args.rules.split(",") : null;
const byRule = {};
// Counts the messages that only one side has.
function countByRule(ours, ref) {
  const rest = [...ref];
  for (const d of ours) {
    const i = rest.indexOf(d);
    if (i >= 0) rest.splice(i, 1);
    else (byRule[ruleOf(d)] ??= { missing: 0, extra: 0 }).extra++;
  }
  for (const d of rest) (byRule[ruleOf(d)] ??= { missing: 0, extra: 0 }).missing++;
}

const summary = { cases: 0, match: 0, effectMismatch: 0, tsOnlyMismatch: 0, crashes: 0, mismatches: [] };
const work = [];
for (const version of args.versions.split(",")) {
  const casesDir = path.join(args["effect-repo"], "testdata/tests", version);
  for (const f of fs.readdirSync(casesDir).sort()) {
    if (!f.endsWith(".ts") || !f.includes(args.filter)) continue;
    work.push({ version, file: path.join(casesDir, f) });
  }
}

async function worker() {
  while (work.length) {
    const { version, file } = work.shift();
    const c = prepareCase(version, file);
    const [ours, ref] = await Promise.all([check(args.ours, c), check(args.ref, c)]);
    summary.cases++;
    const crashed = ours.code > 2 || /^panic: |unported/m.test(ours.out);
    const counts = (d) => !rules || (isEffect(d) && rules.includes(ruleOf(d)));
    const od = diagnostics(ours.out).filter(counts);
    const rd = diagnostics(ref.out).filter(counts);
    countByRule(od.filter(isEffect), rd.filter(isEffect));
    const oe = od.filter(isEffect).join("\n");
    const re = rd.filter(isEffect).join("\n");
    const effectSame = oe === re;
    // tsc-rs follows its pinned TypeScript Go revision, where --noEmit with errors
    // exits 2 (outputs generated); TS 7.0.2 exits 1. Only failure vs success counts.
    const sameExit = rules !== null || (ours.code === 0) === (ref.code === 0);
    const allSame = od.join("\n") === rd.join("\n") && sameExit;
    if (crashed) summary.crashes++;
    if (allSame && !crashed) {
      summary.match++;
      continue;
    }
    if (!effectSame || crashed) summary.effectMismatch++;
    else summary.tsOnlyMismatch++;
    const kind = crashed ? "crash" : !effectSame ? "effect" : ours.code !== ref.code ? "exit" : "ts-only";
    summary.mismatches.push({ version, case: c.base, kind, exit: [ours.code, ref.code] });
    const diffDir = path.join(args.out, version);
    fs.mkdirSync(diffDir, { recursive: true });
    fs.writeFileSync(
      path.join(diffDir, c.base + ".diff"),
      `exit ours=${ours.code} ref=${ref.code}\n--- ours\n${ours.out}\n--- ref\n${ref.out}\n`,
    );
  }
}
fs.rmSync(path.join(args.out, "effect-v3"), { recursive: true, force: true });
fs.rmSync(path.join(args.out, "effect-v4"), { recursive: true, force: true });
await Promise.all(Array.from({ length: Number(args.jobs) }, worker));
summary.mismatches.sort((a, b) => (a.version + a.case).localeCompare(b.version + b.case));
summary.byRule = byRule;
fs.writeFileSync(path.join(args.out, "summary.json"), JSON.stringify(summary, null, 2));
console.log(
  `cases ${summary.cases}, identical ${summary.match}, Effect mismatches ${summary.effectMismatch}, TS-only mismatches ${summary.tsOnlyMismatch}, crashes ${summary.crashes}`,
);
const byKind = {};
for (const m of summary.mismatches) byKind[m.kind] = (byKind[m.kind] ?? 0) + 1;
console.log(JSON.stringify(byKind));
for (const [rule, { missing, extra }] of Object.entries(byRule).sort()) console.log(`  ${rule}: missing ${missing}, extra ${extra}`);
process.exit(summary.mismatches.length ? 1 : 0);
