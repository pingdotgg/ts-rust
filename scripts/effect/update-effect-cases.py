#!/usr/bin/env python3
"""Writes the outputs of some stored Effect cases again, with another reference than the one of gen-effect-cases.mjs.

Usage: update-effect-cases.py --ref <tsc of effect-tsgo> [--check] <suite>::<case>...

For the rules that follow a later effect-tsgo than the rest of the port (crates/ts_goport/src/effect/PORTING.md, "The move to
0.76.2"). The project of a case and the packages stay: only its `out` and `pretty` sections get the text of the reference, and
the head of the file names these cases. --check writes nothing: exit 1 when a file would change.
gen-effect-cases.mjs has the format, and writes all cases with one reference: so give the names here again after a run of it.
"""
import argparse
import gzip
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile

CASES = os.path.join(os.path.dirname(os.path.realpath(__file__)), "../../crates/ts_goport/tests/effect_cases")
MARK = "#### "
RELATED = re.compile(r"^ {2}\S[^\n]*:\d+:\d+ - ", re.M)


def read(path):
    """(head, sections): each section is [marker, content]. `write` gives the same text."""
    parts = re.split(rf"^{MARK}", path, flags=re.M)
    return parts[0], [part.split("\n", 1) for part in parts[1:]]


def put(root, path, text):
    path = os.path.join(root, path)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="") as file:
        file.write(text)


def tsc(ref, cwd, config, pretty):
    done = subprocess.run([ref, "-p", config, "--pretty", pretty], cwd=cwd, capture_output=True, text=True)
    if done.returncode not in (0, 1, 2) or done.stderr:
        raise SystemExit(f"{cwd}: exit code {done.returncode} {done.stderr[-600:]}")
    return done.returncode != 0, re.sub(r"\x1b\[[0-9;]*m", "", done.stdout)


def run_case(ref, work, modules, sections):
    """The `out` and `pretty` sections of the reference for one case."""
    folder = os.path.join(work, "case")
    shutil.rmtree(folder, ignore_errors=True)
    links = []
    for marker, content in sections:
        kind, *words = marker.split(" ")
        if kind == "file":
            put(folder, marker[len("file ") :], content[:-1])
        elif kind == "links":
            links = words
        elif kind == "run":
            cwd, config = os.path.normpath(os.path.join(folder, words[0])), words[1]
    for name in links:
        link = os.path.join(folder, "node_modules", name)
        if not os.path.exists(link):
            os.makedirs(os.path.dirname(link), exist_ok=True)
            os.symlink(os.path.join(modules, name), link)

    def normal(text):
        text = text.replace(modules, "<modules>").replace(os.path.relpath(modules, cwd) + "/", "<modules>/")
        return text.replace(folder, "<case>")

    fails, plain = tsc(ref, cwd, config, "false")
    pretty = normal(tsc(ref, cwd, config, "true")[1])
    result = [[f"out {'fail' if fails else 'ok'}", normal(plain) + "\n"]]
    return result + ([["pretty", pretty + "\n"]] if RELATED.search(pretty) else [])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--ref", required=True, type=os.path.realpath)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("cases", nargs="+")
    args = parser.parse_args()
    version = subprocess.run([args.ref, "--version"], capture_output=True, text=True, check=True).stdout.strip()
    sha = hashlib.sha256(open(args.ref, "rb").read()).hexdigest()
    differ = False
    for suite in sorted({case.split("::")[0] for case in args.cases}):
        names = sorted(case.split("::")[1] for case in args.cases if case.startswith(f"{suite}::"))
        file = os.path.join(CASES, f"{suite}.txt")
        text = open(file, encoding="utf-8", newline="").read()
        head, sections = read(text)
        with tempfile.TemporaryDirectory() as work:
            work = os.path.realpath(work)
            modules = os.path.join(work, "store", "node_modules")
            pack = gzip.open(os.path.join(CASES, f"{suite}.modules.gz"), "rt", encoding="utf-8", newline="").read()
            for marker, content in read(pack)[1]:
                put(modules, marker[len("file ") :], content[:-1])
            starts = [i for i, (marker, _) in enumerate(sections) if marker.startswith("case ")] + [len(sections)]
            result, left = [], set(names)
            for start, end in zip(starts, starts[1:]):
                case, name = sections[start:end], sections[start][0].split(" ")[1]
                if name in left:
                    left.remove(name)
                    case = [part for part in case if part[0].split(" ")[0] not in ("out", "pretty")]
                    case += run_case(args.ref, work, modules, case)
                result += case
        if left:
            raise SystemExit(f"{suite} has no case {', '.join(sorted(left))}")
        head = re.sub(r"^# But these are from .*\n(#   .*\n)*", "", head, flags=re.M)
        line = f"# But these are from {version}, sha256 {sha} (update-effect-cases.py):\n"
        line += "".join(f"#   {name}\n" for name in names)
        head = re.sub(r"^(# Expected outputs: .*\n)", lambda found: found[0] + line, head, flags=re.M)
        new = head + "".join(f"{MARK}{marker}\n{content}" for marker, content in result)
        differ |= new != text
        print(f"{suite}: {len(names)} cases, {'changed' if new != text else 'the same'}")
        if not args.check:
            put("/", file, new)
    return 1 if differ and args.check else 0


if __name__ == "__main__":
    sys.exit(main())
