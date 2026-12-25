#!/usr/bin/env python3
"""Times `--lint headless` of several binaries on one checkout of T3 Code, in turn.

Usage: bench.py ROOT [--cpus 4,8,16] [--rounds 3] [--files PATH,.. | --request FILE] NAME=BINARY ..

ROOT: a checkout of T3 Code at 01468ea622e with node_modules. Without --files it is the captured request (remap.py), with
--files only these files of it. `NAME=[VAR:VALUE,..]BINARY` sets variables. For each number of CPUs (the first ones, by
affinity) and each binary: the median wall time, the user and system time, the largest peak memory, and if all runs gave the
same bytes. --all prints each run.
"""
import argparse
import hashlib
import os
import statistics
import sys
import tempfile
import time

import remap


def run(binary, env, cpus, request, root):
    with tempfile.TemporaryFile() as stdin, tempfile.TemporaryFile() as stdout:
        stdin.write(request)
        stdin.seek(0)
        start = time.monotonic()
        pid = os.fork()
        if pid == 0:
            os.sched_setaffinity(0, range(cpus))
            os.dup2(stdin.fileno(), 0)
            os.dup2(stdout.fileno(), 1)
            os.chdir(root)
            os.execve(binary, [binary, "--lint", "headless"], {**os.environ, "GOPORT_LAUNCH": "0", "TSRS_LINT_HUGE_PAGES": "0", **env})
        _, status, usage = os.wait4(pid, 0)
        wall = time.monotonic() - start
        stdout.seek(0)
        digest = hashlib.sha256(stdout.read()).hexdigest()[:8]
    if status:
        digest = f"status {status}"
    return wall, usage.ru_utime, usage.ru_stime, usage.ru_maxrss / 1024, digest


def main():
    parser = argparse.ArgumentParser(usage=__doc__, add_help=False)
    parser.add_argument("root", type=os.path.abspath)
    parser.add_argument("binaries", nargs="+")
    parser.add_argument("--cpus", default="8")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--files")
    parser.add_argument("--request")
    parser.add_argument("--all", action="store_true")
    args = parser.parse_args()
    if args.request:
        request = open(args.request, "rb").read()
    else:
        configs = remap.Configs()
        files = {path: configs.files[path] for path in args.files.split(",")} if args.files else configs.files
        request = configs.request(args.root, files)
    print(f"{'cpus':>4} {'binary':16} {'wall s':>7} {'user s':>7} {'sys s':>6} {'peak MB':>8}  output")
    for cpus in map(int, args.cpus.split(",")):
        runs = {}
        for _ in range(args.rounds):
            for binary in args.binaries:
                name, _, path = binary.partition("=")
                *variables, path = path.split(",")
                env = dict(variable.split(":", 1) for variable in variables)
                done = run(os.path.abspath(os.path.expanduser(path)), env, cpus, request, args.root)
                runs.setdefault(name, []).append(done)
                if args.all:
                    print(f"{cpus:4} {name:16} {done[0]:7.2f} {done[1]:7.1f} {done[2]:6.1f} {done[3]:8.0f}  {done[4]}", flush=True)
        for name, done in runs.items():
            wall, user, system = (statistics.median(one[i] for one in done) for i in range(3))
            digests = sorted({one[4] for one in done})
            print(f"{cpus:4} {name:16} {wall:7.2f} {user:7.1f} {system:6.1f} {max(one[3] for one in done):8.0f}  {' '.join(digests)}", flush=True)


if __name__ == "__main__":
    sys.exit(main())
