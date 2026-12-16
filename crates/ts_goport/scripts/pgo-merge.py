#!/usr/bin/env python3
"""Merges the raw profiles of one training (scripts/goport/pgo-train.sh) and sorts the functions into tiers.

usage: pgo-merge.py <llvm-profdata> <raw profile dir> <out.profdata> [<out tiers.csv>]

The raw dir has one dir for each time that the training set ran. With more than one, a run counts when two of its profiles
are the same; one of them is taken. Exits 3 when a run has no such pair yet.

Counts: a block that ran less than LOW times gets the count RAN; the rest keeps its count. So a few steps more or less do
not change the profile. The watch run and the editor sessions are short here, so each of them counts as SHARE of all other
runs. A block that ran only there gets RAN or more: with RAN alone, the editor was 3 to 15% slower.

Tiers (the file of the LLVM option -forceattrs-csv-path): the smallest set of functions that has HOT of all counts is
compiled for speed. All others get minsize. HOT = 0.99 makes the tsc 0.24 MB smaller and 1.3% slower.
"""

import collections
import hashlib
import pathlib
import subprocess
import sys

LOW, RAN = 4096, 256
HOT = 0.999
SESSIONS, SHARE = ("watch", "lsp"), 0.02
# std looks for CPU features, so these functions do not do the same on each machine. They get no counts.
SKIP = "std_detect"


def merge(profdata, files, *args):
    cmd = [profdata, "merge", "--num-threads=1", *args, *map(str, files)]
    return subprocess.run(cmd, check=True, stdout=subprocess.PIPE, text=True).stdout


def read(profdata, files):
    """The merged profile as lines of text, and for each function (name, hash) the numbers of the lines with its counts."""
    lines = merge(profdata, files, "--text", "-o", "-").split("\n")
    functions = {}
    for i, line in enumerate(lines):
        if line == "# Num Counters:":
            functions[lines[i - 3], lines[i - 1]] = range(i + 3, i + 3 + int(lines[i + 1]))
    return lines, functions


def pick(sets, names, key):
    """One profile of each run."""
    files, missing = [], []
    for name in names:
        same = collections.defaultdict(list)
        for d in sets:
            same[key(d / name)].append(d / name)
        best = max(same.values(), key=len)
        files.append(best[0])
        if len(sets) > 1 and len(best) == 1:
            missing.append(name)
    if missing:
        print(f"pgo-merge: {len(sets)} sets, no equal profiles of {' '.join(missing)}")
        sys.exit(3)
    return files


def main():
    profdata, raw, out, *tiers = sys.argv[1:]
    sets = sorted(pathlib.Path(raw).iterdir())
    names = sorted(f.name for f in sets[0].iterdir())
    runs = pick(sets, [n for n in names if not n.startswith(SESSIONS)], lambda f: hashlib.sha256(f.read_bytes()).digest())
    lines, functions = read(profdata, runs)

    def count(lines, functions):
        return sum(int(lines[i]) for (name, _), at in functions.items() if SKIP not in name for i in at)

    added, texts, whole = {}, {}, count(lines, functions)
    for name in names:
        if name.startswith(SESSIONS):
            for d in sets:
                text, others = texts[d / name] = read(profdata, [d / name])
                added[d / name] = frozenset(
                    at[n]
                    for function, at in functions.items()
                    if SKIP not in function[0]
                    for n, i in enumerate(others.get(function, ()))
                    if text[i] != "0" and lines[at[n]] == "0"
                )
    sessions = pick(sets, [n for n in names if n.startswith(SESSIONS)], added.get)
    added = frozenset().union(*map(added.get, sessions))
    for f in sessions:
        text, others = texts[f]
        scale = SHARE * whole / count(text, others)
        for function, at in functions.items():
            for n, i in enumerate(others.get(function, ())):
                if text[i] != "0":
                    lines[at[n]] = str(int(lines[at[n]]) + int(int(text[i]) * scale))

    total = collections.Counter()
    for (name, _), at in functions.items():
        if SKIP not in name:
            total[name] += sum(int(lines[i]) for i in at)
        for i in at:
            if SKIP in name:
                lines[i] = "0"
            elif int(lines[i]) < LOW:
                lines[i] = str(RAN if lines[i] != "0" or i in added else 0)
    text = pathlib.Path(out).with_suffix(".txt")
    text.write_text("\n".join(lines))
    merge(profdata, [text], "-o", out)
    text.unlink()
    if not tiers:
        return
    speed, rest = set(), sum(total.values()) * HOT
    for name in sorted(total, key=lambda n: (-total[n], n)):
        if rest <= 0:
            break
        speed.add(name)
        rest -= total[name]
    # The name of a local function has its file in front.
    size = sorted({name.rsplit(";", 1)[-1] for name, _ in functions if name not in speed})
    with open(tiers[0], "w") as f:
        f.writelines(f"{name},minsize\n{name},optsize\n" for name in size)
    print(f"pgo-merge: {len(names)} runs, {len(speed)} functions for speed, {len(size)} for size")


if __name__ == "__main__":
    main()
