#!/usr/bin/env python3
"""Merges the raw profiles of one training (scripts/goport/pgo-train.sh) and sorts the functions into tiers.

usage: pgo-merge.py <llvm-profdata> <raw profile dir> <out.profdata> [<out tiers.csv>]

The raw dir has one dir for each time that the training set ran. With more than one, a run counts when two of its profiles
are the same; one of them is taken. Exits 3 when a run has no such pair yet.

Each run has the same weight. With the counts as they are, the largest project (effect) had half of all counts, and the
editor and the emit were slower.

Tiers (the file of the LLVM option -forceattrs-csv-path): the smallest set of functions that has HOT of all counts is
compiled for speed. All others get minsize. HOT = 0.99 makes the tsc 0.24 MB smaller and 1.3% slower.
"""

import collections
import hashlib
import pathlib
import re
import subprocess
import sys

HOT = 0.999
COUNTS = 10**12  # of each run, all its blocks together
# std looks for CPU features, so these functions do not do the same on each machine. They get no counts.
SKIP = "std_detect"


def pick(sets):
    """One profile of each run."""
    files, missing = [], []
    for name in sorted(f.name for f in sets[0].iterdir()):
        same = collections.defaultdict(list)
        for d in sets:
            same[hashlib.sha256((d / name).read_bytes()).digest()].append(d / name)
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

    def llvm(*args):
        return subprocess.run([profdata, *map(str, args)], check=True, stdout=subprocess.PIPE, text=True).stdout

    runs = []
    for f in pick(sorted(pathlib.Path(raw).iterdir())):
        # The counts of the second training (after the inliner) are only in the text of --showcs.
        shown = llvm("show", "--detailed-summary", f) + llvm("show", "--detailed-summary", "--showcs", f)
        count = sum(map(int, re.findall(r"^Total count: (\d+)$", shown, re.MULTILINE)))
        runs.append(f"--weighted-input={COUNTS // count},{f}")
    lines = llvm("merge", "--num-threads=1", "--text", "-o", "-", *runs).split("\n")
    total = collections.Counter()
    for i, line in enumerate(lines):
        if line == "# Num Counters:":
            name, counts = lines[i - 3], slice(i + 3, i + 3 + int(lines[i + 1]))
            if SKIP in name:
                lines[counts] = ["0"] * int(lines[i + 1])
            total[name] += sum(map(int, lines[counts]))
    text = pathlib.Path(out).with_suffix(".txt")
    text.write_text("\n".join(lines))
    llvm("merge", "--num-threads=1", "-o", out, text)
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
    size = sorted({name.rsplit(";", 1)[-1] for name in total if name not in speed})
    with open(tiers[0], "w") as f:
        f.writelines(f"{name},minsize\n{name},optsize\n" for name in size)
    print(f"pgo-merge: {len(runs)} runs, {len(speed)} functions for speed, {len(size)} for size")


if __name__ == "__main__":
    main()
