#!/usr/bin/env python3
"""real-stress.py: `--fast` in other orders of the files than a normal run has, against the answer of Go, on the projects of real.py.

usage: real-stress.py --list FILE --bin ours=PATH [--cpus 2,4,8 [--tries N] | --seeds N [--first N]] [--modes default,strict]
                      [--results FILE [--max-files N]] [-j N] [--work DIR] --out NAME [PROJECT[/CONFIG]...]

--seeds N  (default 10) each run gives the files to the checkers in a random order (GOPORT_FAST_SPLIT=random:<seed>)
--cpus     no random order, but the real scheduler on so many CPUs, N times each: the number of checkers depends on it
--results  a results.json of `real.py run`: configs with more files than --max-files, or without a number there, are left out

Run it on the box, beside real.py, after `real.py prepare`, and not at the same time as real.py: both use <work>/bin.
A text or an exit code that differs from Go's is compared with the answers of Go with one checker and with 2, 3, 8 and 16.
`varies`: ours is one of them. `DIFF`: it is not. Both texts are in <work>/out/NAME/diff. On 16 CPUs 500 configs in 2 modes
need 4 minutes for Go (0 with the saved answers of `real.py record`) and 1 minute for each seed. A mode with `skip` in the list is left out.
"""
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
exec(compile((here / "real.py").read_text().rsplit("\nmain()", 1)[0], "real.py", "exec"))


def stress():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("names", nargs="*")
    ap.add_argument("--list", action="append", required=True)
    ap.add_argument("--work", type=Path, default=Path.home() / "real")
    ap.add_argument("--bin", action="append", default=[], required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--modes", default="default,strict")
    ap.add_argument("--cpus")
    ap.add_argument("--env", action="append", default=[], help="NAME=TEXT for our tool")
    ap.add_argument("--results", type=Path)
    for name, number in (("-j", 5), ("--tries", 2), ("--seeds", 10), ("--first", 1), ("--max-files", 5000)):
        ap.add_argument(name, type=int, default=number)
    a = ap.parse_intermixed_args()
    a.list = [Path(f).resolve() for f in a.list]
    a.results = a.results and a.results.resolve()
    a.work = a.work.resolve()
    a.out = a.work / "out" / a.out
    a.no_golden = False
    a.bin = {"go": GO} | {n: Path(p).resolve() for n, p in (b.split("=", 1) for b in a.bin)}
    _, configs = load(a)
    wait_for_disk(a)
    if a.results:
        size = {i: r.get("files") or 0 for i, r in json.load(a.results.open())["configs"].items()}
        configs = [c for c in configs if 0 < size.get(c.id, 0) <= a.max_files]
    for n, p in a.bin.items(): add_tool(a, n, p)
    for d in ("tmp", "tool"): (a.work / d).mkdir(exist_ok=True)
    wipe(a.out / "diff")
    (a.out / "diff").mkdir(parents=True)
    tool = next(n for n in a.bin if n != "go")
    pairs = [(c, m) for m in a.modes.split(",") for c in configs if m not in c.skip]
    cpus = sorted(os.sched_getaffinity(0))
    if a.cpus: rounds = [f"{n} cpus" for n in a.cpus.split(",") for _ in range(a.tries)]
    else: rounds = [f"seed {s}" for s in range(a.first, a.first + a.seeds)]

    def answer(t, c, m, *extra):
        s = steps(a, t, c, m, *extra)[0]
        return s.rc, s.text

    def fast(numbered):
        k, (c, m) = numbered
        n = int(name.split()[0]) if a.cpus else len(cpus)
        os.sched_setaffinity(0, {cpus[(k * n + i) % len(cpus)] for i in range(n)})  # of this thread, and so of its child
        try: return answer(tool, c, m, "--fast")
        finally: os.sched_setaffinity(0, cpus)

    start = time.time()
    with concurrent.futures.ThreadPoolExecutor(a.j) as pool, (a.out / "stress.txt").open("w") as log:
        def go_answer(pair):  # the saved one of `real.py record`, if there is one
            s = answers(a, *pair)[0][0]
            return s.rc, s.text

        go = dict(zip([(c.id, m) for c, m in pairs], pool.map(go_answer, pairs)))
        say(f"# {len(configs)} configs, {len(pairs)} with a mode, go done after {time.time() - start:.0f} s", log)
        bad = collections.defaultdict(lambda: collections.defaultdict(list))
        for name in rounds:
            if not a.cpus: ENV["GOPORT_FAST_SPLIT"] = "random:" + name.split()[1]
            ENV.update(e.split("=", 1) for e in a.env)
            for (c, m), r in zip(pairs, pool.map(fast, enumerate(pairs))):
                if r != go[c.id, m]: bad[c.id, m][r].append(name)
            say(f"# {name} done after {time.time() - start:.0f} s, with another answer than go: {len(bad)}", log)
        for e in ["GOPORT_FAST_SPLIT", *(e.split("=")[0] for e in a.env)]: ENV.pop(e, None)
        by, n = {c.id: c for c in configs}, collections.Counter()

        def judge_one(key):
            i, m = key
            counts = [["--singleThreaded"], *(["--checkers", str(k)] for k in (2, 3, 8, 16))]
            answers = {go[key]} | {answer("go", by[i], m, *x) for x in counts}
            wrong = {r: names for r, names in bad[key].items() if r not in answers}
            head = f"{i} {m}: {sum(map(len, bad[key].values()))} of {len(rounds)} runs differ, answers: go {len(answers)}, others of ours {len(wrong)}"
            if not wrong: return "varies", "varies " + head
            r, names = next(iter(wrong.items()))
            d = a.out / "diff" / i / m
            d.mkdir(parents=True)
            (d / "go.txt").write_text(go[key][1])
            (d / "ours.txt").write_text(r[1])
            return "DIFF", f"DIFF {head}, first with {', '.join(names[:4])}\n    exit go {go[key][0]} ours {r[0]}, text {brief(go[key][1], r[1])}"

        for kind, line in pool.map(judge_one, list(bad)):
            n[kind] += 1
            say(line, log)
        say(f"{'FAIL' if n['DIFF'] else 'PASS'} {len(pairs) * len(rounds)} runs: DIFF {n['DIFF']}, varies {n['varies']}, {time.time() - start:.0f} s", log)
        sys.exit(1 if n["DIFF"] else 0)


stress()
