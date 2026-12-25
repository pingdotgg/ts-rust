#!/usr/bin/env python3
"""The Effect rules of T3 Code on real Effect code: the sources of the packages of Effect and alchemy, against the reference.

Usage: corpus.py make T3CODE CASES OUT        (makes the projects in OUT)
       corpus.py run OUT REFERENCE BINARY [--only WORD] [--show N] [--keep]

T3CODE: a checkout of T3 Code with node_modules. CASES: a checkout of Effect-TS/tsgo with its test packages installed
(reference-cases.mjs says how). REFERENCE: the Go tsc of the npm package `@effect/tsgo` for our TypeScript pin.
Each project is a copy of the `src` of a package, with the package.json and the dependencies of the package, and all rules of
T3 Code (scripts/lint/expected/request.txt) as warnings. The packages have type errors like this, so only the rules count.
The output of the reference stays in <project>/reference.txt and is used again; --keep writes ours to <project>/ours.txt.
Exit code: 0 = same, 1 = different.
"""
import argparse
import collections
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
RULE = re.compile(r" effect\((\w+)\)$")
START = re.compile(r"^(\S.*\(\d+,\d+\): )?(error|warning|suggestion|message) TS-?\d+: ")


def lint_name(rule):
    return re.sub(r"(?<=[a-z])(?=[A-Z])|(?<=.)(?=[A-Z][a-z])", "-", rule).lower()


def rules():
    """The camel case names of the rules of the request."""
    data = json.load(open(os.path.join(HERE, "../../crates/ts_goport/data/effect/effectDiagnosticMessages.json"), encoding="utf-8"))
    names = {match for text in data for match in re.findall(r" effect\((\w+)\)$", text)}
    wanted = {line[2:].strip().removeprefix("effecttsgo/") for line in open(os.path.join(HERE, "../lint/expected/request.txt"), encoding="utf-8") if line.startswith("r effecttsgo/")}
    found = {name for name in names if lint_name(name) in wanted}
    assert len(found) == len(wanted), wanted - {lint_name(name) for name in found}
    return sorted(found), sorted(names - found)


def make(t3code, cases, out):
    on, off = rules()
    severity = {**{rule: "warning" for rule in on}, **{rule: "off" for rule in off}}
    plugin = {"name": "@effect/language-service", "includeSuggestionsInTsc": False, "diagnosticSeverity": severity}
    options = dict(target="esnext", module="esnext", moduleResolution="bundler", strict=True, exactOptionalPropertyTypes=True, noEmit=True)
    options |= dict(skipLibCheck=True, allowImportingTsExtensions=True, jsx="react-jsx", resolveJsonModule=True, plugins=[plugin])
    places = {}
    for package in glob.glob(f"{t3code}/node_modules/.pnpm/*/node_modules/@*/*") + glob.glob(f"{t3code}/node_modules/.pnpm/*/node_modules/*"):
        name = package.split("/node_modules/")[-1]
        if os.path.islink(package) or not os.path.isdir(f"{package}/src") or not re.match(r"alchemy$|effect$|@effect/|@alchemy\.run/", name):
            continue
        places[name] = package, "src", os.path.dirname(package if "@" not in name else os.path.dirname(package))
    for version in ("effect-v3", "effect-v4"):
        modules = f"{cases}/testdata/tests/{version}/node_modules"
        package = os.path.realpath(f"{modules}/effect")
        places[f"{version}/effect"] = package, "src", os.path.dirname(package)
        if os.path.isdir(f"{package}/ai-docs/src"):
            places[f"{version}/ai-docs"] = f"{package}/ai-docs", "src", modules
    for name, (package, folder, modules) in sorted(places.items()):
        project = os.path.join(out, name.replace("/", "-").replace("@", ""))
        if os.path.exists(project):
            continue
        shutil.copytree(f"{package}/{folder}", f"{project}/{folder}")
        shutil.copy(f"{package}/package.json", project)
        os.symlink(modules, f"{project}/node_modules")
        with open(f"{project}/tsconfig.json", "w", encoding="utf-8") as file:
            json.dump({"compilerOptions": options, "include": [folder]}, file, indent=2)
        print(project)


def findings(output):
    """The messages of the rules. The type errors have no rule."""
    entries = []
    for line in output.split("\n"):
        if START.match(line) or not entries:
            entries.append(line)
        else:
            entries[-1] += "\n" + line
    return collections.Counter(text.rstrip("\n") for text in entries if RULE.search(text.rstrip("\n")))


def check(binary, project):
    start = time.time()
    done = subprocess.run([binary, "-p", ".", "--pretty", "false"], capture_output=True, cwd=project, env={**os.environ, "GOPORT_LAUNCH": "0"})
    if done.returncode not in (0, 1, 2):
        print(f"  {binary}: exit code {done.returncode} {done.stderr[-2000:].decode(errors='replace')}")
    return done.stdout.decode(), time.time() - start


def run(args):
    total = collections.Counter()
    different = False
    for name in sorted(os.listdir(args.out)):
        project = os.path.join(args.out, name)
        if args.only not in name or not os.path.exists(f"{project}/tsconfig.json"):
            continue
        saved = f"{project}/reference.txt"
        if not os.path.exists(saved):
            with open(saved, "w", encoding="utf-8") as file:
                file.write(check(os.path.abspath(args.reference), project)[0])
        want = findings(open(saved, encoding="utf-8").read())
        output, seconds = check(os.path.abspath(args.binary), project)
        if args.keep:
            open(f"{project}/ours.txt", "w", encoding="utf-8").write(output)
        have = findings(output)
        missing, extra = want - have, have - want
        total += collections.Counter(RULE.search(text)[1] for text in want.elements())
        print(f"{name}: {sum(want.values())} of {len(set(RULE.search(t)[1] for t in want))} rules, missing {sum(missing.values())}, extra {sum(extra.values())}, {seconds:.1f} s", flush=True)
        by_rule = collections.defaultdict(lambda: [0, 0])
        for side, counter in enumerate((missing, extra)):
            for text, count in counter.items():
                by_rule[RULE.search(text)[1]][side] += count
        for rule, (less, more) in sorted(by_rule.items()):
            print(f"    {rule}: missing {less}, extra {more}")
        for sign, counter in (("-", missing), ("+", extra)):
            for text in sorted(counter)[: args.show]:
                print(f"  {sign} {text[:400]}")
        different |= bool(missing or extra)
    print("findings of the reference:", ", ".join(f"{rule} {count}" for rule, count in total.most_common()))
    return 1 if different else 0


def main():
    if len(sys.argv) == 5 and sys.argv[1] == "make":
        return make(*map(os.path.abspath, sys.argv[2:]))
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=["run"])
    parser.add_argument("out")
    parser.add_argument("reference")
    parser.add_argument("binary")
    parser.add_argument("--only", default="")
    parser.add_argument("--show", type=int, default=0)
    parser.add_argument("--keep", action="store_true")
    return run(parser.parse_args())


if __name__ == "__main__":
    sys.exit(main())
