#!/usr/bin/env python3
"""Merges the raw profiles of one training (scripts/goport/pgo-train.sh) and sorts the functions into tiers.

usage: pgo-merge.py <llvm-profdata> <raw profile dir> <out.profdata> [<out tiers.csv>]

The raw dir has one dir for each time that the training set ran. With more than one, a run counts when two of its profiles
are the same; one of them is taken. Exits 3 when a run has no such pair yet.

Counts: a block that ran less than LOW times gets the count RAN; the rest keeps its count. So a few steps more or less do
not change the profile. The watch run and the editor sessions are short here, so they only say what is not cold: a block
that ran only there gets RAN too.

Tiers (the file of the LLVM option -forceattrs-csv-path): the smallest set of functions that has HOT of the counts of a
project is compiled for speed, for each project. All others get minsize. (With one set for the sum of all projects, a small
project, where parsing and binding are a larger part, would run more code that is compiled for size.)
"""

import collections
import hashlib
import pathlib
import subprocess
import sys

LOW, RAN = 4096, 256
HOT = 0.999
SESSIONS = ("watch", "lsp")
# These functions do not do the same on each machine: std looks for CPU features, and a hash map of fanotify_linux.rs has
# file handles as keys, which the kernel makes up. They get no counts.
SKIP = ("std_detect", "fanotify")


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


def hot(total):
    """The smallest set of functions that has HOT of the counts."""
    names, rest = set(), sum(total.values()) * HOT
    for name in sorted(total, key=lambda n: (-total[n], n)):
        if rest <= 0:
            break
        names.add(name)
        rest -= total[name]
    return names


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


def skip(name):
    return any(word in name for word in SKIP)


def main():
    profdata, raw, out, *tiers = sys.argv[1:]
    sets = sorted(pathlib.Path(raw).iterdir())
    names = sorted(f.name for f in sets[0].iterdir())
    runs = pick(sets, [n for n in names if not n.startswith(SESSIONS)], lambda f: hashlib.sha256(f.read_bytes()).digest())
    lines, functions = read(profdata, runs)

    added = {}
    for name in names:
        if name.startswith(SESSIONS):
            for d in sets:
                text, others = read(profdata, [d / name])
                added[d / name] = frozenset(
                    at[n]
                    for function, at in functions.items()
                    if not skip(function[0])
                    for n, i in enumerate(others.get(function, ()))
                    if text[i] != "0" and lines[at[n]] == "0"
                )
    sessions = pick(sets, [n for n in names if n.startswith(SESSIONS)], added.get)
    added = frozenset().union(*map(added.get, sessions))

    for (name, _), at in functions.items():
        for i in at:
            if skip(name):
                lines[i] = "0"
            elif int(lines[i]) < LOW:
                lines[i] = str(RAN if lines[i] != "0" or i in added else 0)
    text = pathlib.Path(out).with_suffix(".txt")
    text.write_text("\n".join(lines))
    merge(profdata, [text], "-o", out)
    text.unlink()
    if not tiers:
        return
    projects = collections.defaultdict(list)
    for f in runs:
        projects[f.name.rsplit("-", 1)[0]].append(f)
    speed = set()
    for files in projects.values():
        text, functions = read(profdata, files)
        total = collections.Counter()
        for (name, _), at in functions.items():
            if not skip(name):
                total[name] += sum(int(text[i]) for i in at)
        speed |= hot(total)
    # The name of a local function has its file in front.
    size = sorted({name.rsplit(";", 1)[-1] for name, _ in functions if name not in speed})
    with open(tiers[0], "w") as f:
        f.writelines(f"{name},minsize\n{name},optsize\n" for name in size)
    print(f"pgo-merge: {len(names)} runs, {len(speed)} functions for speed, {len(size)} for size")


if __name__ == "__main__":
    main()
