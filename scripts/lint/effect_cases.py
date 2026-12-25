#!/usr/bin/env python3
"""The test cases of Effect-TS/tsgo in lint form: all 123 Effect rules of T3 Code on each case, against the reference.

Usage: effect_cases.py PROJECTS REFERENCE BINARY [--only WORD] [--show N]

PROJECTS: the folder `<out>/projects/<version>` that `scripts/effect/reference-cases.mjs` leaves behind: one project for each case.
Or the folder that `scripts/effect/corpus.py make` made.
REFERENCE: the tsrs that T3 Code runs (README.md). BINARY: ours.
Only the findings of the rules count: TypeScript has another version in the reference, so type errors can differ, and also the text of a type.
All cases go into one request, and each case is a program of its own. Exit code: 0 = same, 1 = different.
"""
import argparse
import json
import os
import subprocess
import sys

import cmpframes
import remap


def files_of(project):
    """The files that the tsconfig of a case names, else all in `src`, and no declaration files."""
    for place in (os.path.join(project, ".src"), project):
        config = os.path.join(place, "tsconfig.json")
        if os.path.exists(config):
            names = json.load(open(config, encoding="utf-8")).get("files")
            if names is None:
                names = [os.path.join(at, name) for at, _, files in os.walk(os.path.join(place, "src")) for name in files]
            kinds, no_kinds = (".ts", ".tsx", ".mts", ".cts"), (".d.ts", ".d.mts", ".d.cts")
            return sorted(os.path.normpath(os.path.join(place, name)) for name in names if name.endswith(kinds) and not name.endswith(no_kinds))
    return []


def findings(binary, root, body):
    done = subprocess.run([binary, "--lint", "headless"], input=body, capture_output=True, cwd=root)
    if done.returncode != 0 or done.stderr:
        print(f"{binary}: exit code {done.returncode}, stderr: {done.stderr[-600:].decode(errors='replace')}")
    frames = cmpframes.decode(done.stdout, root)
    return cmpframes.collections.Counter({text: n for text, n in frames.items() if json.loads(text)["kind"] == 0})


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("projects")
    parser.add_argument("reference")
    parser.add_argument("binary")
    parser.add_argument("--only", default="")
    parser.add_argument("--show", type=int, default=20)
    args = parser.parse_args()
    root = os.path.realpath(args.projects)
    cases = [name for name in sorted(os.listdir(root)) if args.only in name]
    paths = [path for name in cases for path in files_of(os.path.join(root, name))]
    rules = [{"name": rule} for rule in remap.Configs().rules if rule.startswith("effecttsgo/")]
    body = remap.request_bytes([{"file_paths": paths, "rules": rules}])
    print(f"{len(cases)} cases, {len(paths)} files, {len(rules)} rules")
    want, have = (findings(os.path.abspath(binary), root, body) for binary in (args.reference, args.binary))
    return 1 if cmpframes.report(want, have, ("reference", "ours"), args.show) else 0


if __name__ == "__main__":
    sys.exit(main())
