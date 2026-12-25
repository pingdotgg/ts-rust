#!/usr/bin/env python3
"""Runs all lint checks of one binary against T3 Code, and compares with the output of the tsrs that T3 Code runs.

Usage: verify.py BINARY [--tree ROOT] [--only captured|staged|seeds|whole] [--repeat N] [--show N] [--keep DIR]
       verify.py BINARY --write     makes scripts/lint/expected again (BINARY must be the reference: see README.md)

The requests:
  captured  the request that Oxlint sent for T3 Code (9,485 files), on the clean checkout
  staged    8 of these files, as in a commit. The inferred program is smaller then, so not all answers are those of `captured`
  seeds     only the seed files, all 130 rules on each of them
  whole     the captured files and the seeds in one request, with the rules that Oxlint would send, after the edits of seeds/edits.txt
ROOT: a checkout of T3 Code at 01468ea622e with node_modules (default: $T3CODE_SEED, else ~/.cache/ts-rust-t3tsrs/t3code-seed).
verify.py writes the seeds into it and takes them out again. A lock lets one run at a time use it.
expected/<request>.txt is the output of the reference. expected/<request>.pin.txt has files where TypeScript at our pin has another
answer (pin.py): for these a binary may give the one or the other.
--repeat N runs each request N times: each output must be right, and all must have the same bytes.
--keep DIR writes the raw outputs there.
The last line is `PASS` or `FAIL` with the counts. Exit code: 0 or 1.
"""
import argparse
import fcntl
import os
import subprocess
import sys
import time

import cmpframes
import remap
import seeds

HERE = os.path.dirname(os.path.abspath(__file__))
EXPECTED = os.path.join(HERE, "expected")
COMMIT = "01468ea622e"
REQUESTS = ("captured", "staged", "seeds", "whole")


def request(name, root):
    """Brings the checkout into the state that the request needs. Returns the bytes for stdin."""
    configs = remap.Configs()
    if name == "captured":
        seeds.remove(root)
        return configs.request(root, configs.files)
    if name == "staged":
        seeds.remove(root)
        return configs.request(root, {path: configs.files[path] for path in staged()})
    all_seeds = seeds.add(root, with_edits=name == "whole")
    if name == "seeds":
        return seeds.request(root, all_seeds)
    return configs.request(root, {**configs.files, **{seed.path: configs.neighbour(seed.path) for seed in all_seeds}})


def staged():
    """Files with findings, from all over the tree."""
    paths = sorted(cmpframes.by_file(cmpframes.load(os.path.join(EXPECTED, "captured.txt"), "-")))
    return paths[:: len(paths) // 7]


def expected(name, frames):
    """(what the binary must give, files where it gives the answer of our TypeScript pin)"""
    want = cmpframes.by_file(cmpframes.load(os.path.join(EXPECTED, f"{name}.txt"), "-"))
    have, as_pin = cmpframes.by_file(frames), []
    pin = os.path.join(EXPECTED, f"{name}.pin.txt")
    if os.path.exists(pin):
        for file, other in cmpframes.by_file(cmpframes.load(pin, "-")).items():
            if have.get(file) == other != want.get(file):
                want[file] = other
                as_pin.append(file)
    return sum(want.values(), cmpframes.collections.Counter()), as_pin


def run(name, args, root):
    """(the frames or None, what is wrong, seconds)"""
    body = request(name, root)
    first, wrong, best = None, None, None
    for turn in range(args.repeat):
        start = time.time()
        done = subprocess.run([args.binary, "--lint", "headless"], input=body, capture_output=True, cwd=root)
        seconds = time.time() - start
        best = min(best or seconds, seconds)
        if args.keep:
            os.makedirs(args.keep, exist_ok=True)
            with open(os.path.join(args.keep, f"{name}.{turn}.bin"), "wb") as file:
                file.write(done.stdout)
        if done.returncode or done.stderr:
            wrong = f"exit code {done.returncode}, stderr: {done.stderr[-800:].decode(errors='replace')}"
        if turn and done.stdout != first:
            wrong = wrong or f"run {turn + 1} has other bytes than run 1"
        first = done.stdout if turn == 0 else first
    try:
        return cmpframes.decode(first, root), wrong, best
    except cmpframes.Broken as error:
        return None, f"{error}. {wrong or ''}", best


def check_seeds(frames):
    """What each seed must do: (problems, the table rule -> reports in how many seeds)."""
    found = {}
    for text in frames:
        frame = cmpframes.json.loads(text)
        name = frame["rule"].split("/")[-1] if "rule" in frame else "types"
        found.setdefault(frame["file_path"], set()).add(name)
    problems, table = [], {rule.split("/")[-1]: 0 for rule in remap.Configs().rules}
    kinds = cmpframes.collections.Counter((seed.rule, seed.want) for seed in seeds.load()[0])
    problems += [f"{rule}: needs 2 bad seeds and 1 ok" for rule in table if kinds[rule, "bad"] < 2 or not kinds[rule, "ok"]]
    for seed in seeds.load()[0]:
        rules = found.get(seed.path, set())
        for rule in rules & set(table):
            table[rule] += 1
        if seed.want != "any" and (seed.rule in rules) != (seed.want == "bad"):
            problems.append(f"{seed.path}: {seed.rule} {'does not report' if seed.want == 'bad' else 'reports'}")
        if seed.want != "any" and "types" in rules and not seed.types:
            problems.append(f"{seed.path}: has a type error")
    return problems, table


def write_table(table):
    with open(os.path.join(EXPECTED, "rules.txt"), "w", encoding="utf-8") as file:
        file.write("# In how many seed files each rule reports with the reference binary (verify.py --write makes this file).\n")
        file.writelines(f"{count:4} {rule}\n" for rule, count in sorted(table.items()))


def main():
    parser = argparse.ArgumentParser(usage=__doc__, add_help=False)
    parser.add_argument("binary", type=os.path.abspath)
    parser.add_argument("--tree", default=os.environ.get("T3CODE_SEED", "~/.cache/ts-rust-t3tsrs/t3code-seed"))
    parser.add_argument("--only", choices=REQUESTS)
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--show", type=int, default=12)
    parser.add_argument("--keep")
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    root = os.path.realpath(os.path.expanduser(args.tree))
    head = subprocess.run(["git", "-C", root, "rev-parse", "HEAD"], capture_output=True, text=True).stdout
    if not head.startswith(COMMIT) or not os.path.isdir(os.path.join(root, "node_modules")):
        print(f"FAIL: {root} is not T3 Code at {COMMIT} with node_modules (README.md says how to make one)")
        return 1
    if args.write:
        args.repeat = max(args.repeat, 2)
    lock = open(os.path.join(root, "node_modules", ".lint-seeds.lock"), "w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    results, failed = [], False
    try:
        for name in (args.only,) if args.only else REQUESTS:
            print(f"== {name}", flush=True)
            frames, wrong, seconds = run(name, args, root)
            problems, table = check_seeds(frames) if name == "seeds" and frames is not None else ([], {})
            if wrong:
                print(f"  WRONG: {wrong}")
            for problem in problems:
                print(f"  {problem}")
            path = os.path.join(EXPECTED, f"{name}.txt")
            if args.write and not wrong and not problems:
                with open(path, "w", encoding="utf-8") as file:
                    file.write(cmpframes.to_text(frames))
                assert cmpframes.load(path, "-") == frames
                if table:
                    write_table(table)
            want, as_pin = expected(name, frames) if frames is not None else (None, [])
            different = cmpframes.report(want, frames, ("expected", "binary"), args.show) if frames is not None else 0
            for path in as_pin:
                print(f"  as TypeScript at our pin: {path}")
            quiet = [rule for rule, count in table.items() if not count]
            if quiet:
                print(f"  rules that report in no seed: {' '.join(quiet)}")
            total = sum(frames.values()) if frames is not None else 0
            bad = bool(wrong or different or problems)
            failed = failed or bad
            results.append(f"{name} {total} frames, {different} different" + (f", {len(as_pin)} files as our pin" if as_pin else "") + (", WRONG RUN" if wrong else "") + f", {seconds:.1f} s")
    finally:
        seeds.remove(root)
    print(("FAIL: " if failed else "PASS: ") + "; ".join(results))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
