#!/usr/bin/env node
// Generates crates/ts_goport/tests/effect_pipings (the test target tests/effect_pipings.rs runs it): the flows
// that Effect-TS/tsgo finds in its Effect 4 test cases, from its own baselines
// testdata/baselines/reference/effect-v4/<case>.pipings.txt.
//
//   cases.gz    each case: the project files and the expected text
//   modules.gz  the files of node_modules that the cases load, and the package.json and LICENSE files of each package
//   names.rs    the test names
//
// Both .gz files are texts of sections, as in gen-effect-cases.mjs: a line `#### <marker>` starts one, and the lines up
// to the next one are its content (joined with "\n").
//   #### case <name>           then the sections of the case:
//   #### links <package>...    the packages of modules.gz that node_modules of the case has
//   #### file <path>           a file of the project, relative to the case dir, in the order of the case
//   #### config <path>         the tsconfig
//   #### flows                 the expected text
//   #### file <path>           in modules.gz: a file under node_modules
//
// usage: node scripts/effect/gen-effect-pipings.mjs --tsc <tsc> --effect-repo DIR [--work DIR] [--check]
// --effect-repo is the Effect-TS/tsgo checkout with `pnpm install --filter ./testdata/tests/effect-v4`. --tsc only
// lists the files that a case loads. --check writes nothing: exit 1 when a generated file differs from the committed
// one.
import { execFile } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs, promisify } from "node:util";
import zlib from "node:zlib";
import { referenceCase } from "./reference-source.mjs";

const run = promisify(execFile);
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const OUT = path.join(root, "crates/ts_goport/tests/effect_pipings");
const { values: args } = parseArgs({
  options: {
    tsc: { type: "string" },
    "effect-repo": { type: "string" },
    work: { type: "string", default: "/tmp/effect-gen-pipings" },
    check: { type: "boolean", default: false },
  },
});
if (!args.tsc || !args["effect-repo"]) {
  console.error("--tsc and --effect-repo are required");
  process.exit(2);
}
const repo = fs.realpathSync(args["effect-repo"]);
const tests = path.join(repo, "testdata/tests/effect-v4");
const modules = path.join(tests, "node_modules");
fs.rmSync(args.work, { recursive: true, force: true });

function section(marker, content) {
  if (content?.split("\n").some((line) => line.startsWith("#### "))) throw new Error(`"${marker}" has a line of ####`);
  return content === undefined ? `#### ${marker}\n` : `#### ${marker}\n${content}\n`;
}
const read = (file) => {
  const bytes = fs.readFileSync(file);
  const text = bytes.toString("utf8");
  if (!Buffer.from(text, "utf8").equals(bytes)) throw new Error(`${file} is not UTF-8`);
  return text;
};
const packagesIn = (dir) =>
  fs.readdirSync(dir).flatMap((name) => {
    if (name.startsWith(".")) return [];
    return name.startsWith("@") ? fs.readdirSync(path.join(dir, name)).map((sub) => `${name}/${sub}`) : [name];
  });
const isVitest = (name) => name === "vitest" || name.startsWith("@vitest/") || name === "@effect/vitest";

// The cases, and the files of packages that each one loads: path under node_modules -> real path.
const loaded = new Map();
const packages = new Map(packagesIn(modules).map((name) => [name, fs.realpathSync(path.join(modules, name))]));
const linked = [...packages.keys()].sort();
const pnpm = path.join(repo, "node_modules/.pnpm") + "/";

async function listFiles(c) {
  const dir = path.join(args.work, c.name);
  for (const [rel, text] of c.files) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(dir, rel), text);
  }
  for (const name of c.links) {
    const link = path.join(dir, "node_modules", name);
    if (fs.existsSync(link)) continue;
    fs.mkdirSync(path.dirname(link), { recursive: true });
    fs.symlinkSync(packages.get(name), link);
  }
  const { stdout } = await run(args.tsc, ["-p", c.config, "--listFilesOnly"], { cwd: dir, maxBuffer: 64 << 20 });
  for (const file of stdout.split("\n")) {
    if (!file.startsWith(pnpm)) continue;
    const [, name, rest] = /^[^/]+\/node_modules\/((?:@[^/]+\/)?[^/]+)\/(.+)$/.exec(file.slice(pnpm.length));
    const other = loaded.get(`${name}/${rest}`);
    if (other !== undefined && other !== file) throw new Error(`two versions of ${name}/${rest}`);
    loaded.set(`${name}/${rest}`, file);
    packages.set(name, file.slice(0, -rest.length - 1));
  }
}

const cases = fs
  .readdirSync(tests)
  .filter((file) => file.endsWith(".ts"))
  .sort()
  .map((file) => {
    const c = referenceCase(path.join(tests, file));
    const config = JSON.parse(c.files.get(c.config));
    // Go gives the program each file of the case, JavaScript too.
    const isRoot = (rel) => /\.[cm]?[jt]sx?$/.test(rel) && !rel.startsWith("node_modules/");
    config.files = [...c.files.keys()].filter(isRoot).map((rel) => path.relative(path.dirname(c.config), rel));
    c.files.set(c.config, JSON.stringify(config));
    const flows = read(path.join(repo, `testdata/baselines/reference/effect-v4/${c.name}.pipings.txt`));
    return { ...c, flows, links: linked.filter((name) => c.vitest || !isVitest(name)) };
  });
const queue = [...cases];
await Promise.all(
  Array.from({ length: os.availableParallelism() }, async () => {
    while (queue.length) await listFiles(queue.shift());
  }),
);

// The package.json files (not of nested packages) and the LICENSE files of each package.
for (const [name, dir] of packages) {
  for (const entry of fs.readdirSync(dir, { recursive: true, withFileTypes: true })) {
    const rel = path.relative(dir, path.join(entry.parentPath, entry.name));
    if (!entry.isFile() || rel.split("/").includes("node_modules")) continue;
    if (entry.name === "package.json" || /^licen[cs]e[^/]*$/i.test(rel)) loaded.set(`${name}/${rel}`, path.join(dir, rel));
  }
}
const versions = [...packages].map(([name, dir]) => `${name}@${JSON.parse(read(path.join(dir, "package.json"))).version}`);
const byName = ([a], [b]) => (a < b ? -1 : 1);

const from = `Effect-TS/tsgo ${JSON.parse(read(path.join(repo, "_packages/tsgo/package.json"))).version}`;
const files = new Map();
const gzip = (text) => zlib.gzipSync(Buffer.from(text, "utf8"), { level: 9 });
files.set(
  "cases.gz",
  gzip(
    `# The Effect 4 test cases of ${from} (MIT License, see NOTICE.md) and their flows.\n` +
      cases
        .map(
          (c) =>
            section(`case ${c.name}`) +
            section(`links ${c.links.join(" ")}`) +
            [...c.files].map(([rel, text]) => section(`file ${rel}`, text)).join("") +
            section(`config ${c.config}`) +
            section("flows", c.flows),
        )
        .join(""),
  ),
);
files.set(
  "modules.gz",
  gzip(
    `# The files of these packages that the cases of cases.gz load: ${versions.sort().join(", ")}.\n` +
      [...loaded].sort(byName).map(([rel, file]) => section(`file ${rel}`, read(file))).join(""),
  ),
);
files.set(
  "names.rs",
  "// The test names of tests/effect_pipings.rs. Generated by scripts/effect/gen-effect-pipings.mjs. Do not edit.\n" +
    `cases! {\n${cases.map((c) => `    ${c.name},\n`).join("")}}\n`,
);

let differs = false;
fs.mkdirSync(OUT, { recursive: true });
for (const [name, content] of files) {
  const file = path.join(OUT, name);
  const same = fs.existsSync(file) && fs.readFileSync(file).equals(Buffer.from(content));
  console.log(`${name}: ${Buffer.byteLength(content)} bytes${same ? ", no change" : ""}`);
  differs ||= !same;
  if (!args.check && !same) fs.writeFileSync(file, content);
}
console.log(`${cases.length} cases, ${loaded.size} files of ${packages.size} packages`);
if (args.check && differs) process.exit(1);
