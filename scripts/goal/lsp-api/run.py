#!/usr/bin/env python3
"""Box side of scripts/goal/lsp-api.sh (Boat snapshot `<prefix>-lsp72`): checks one tsgo binary against Go.

usage: run.py check    --bin TSGO --label L [--quick]
       run.py baseline --bin TSGO --label L --name NAME [--commit SHA] [--new]
                       run everything and add L to the runs of the base. --new: remove the old base of this kind first
       run.py varies   --label L     L is a run of Go itself (`check` with Go's binary): add what it varied on to the list

Two kinds of binaries, each with its own Go binary, Go answers and base, because the lib URIs in the answers differ:
  embedded  a normal tsgo build: libs in the binary (bundled:///libs/...). Go: built from source at the pin
  files     the shipped tsc (cargo feature noembed): it reads lib.*.d.ts from its own folder. Go: the linux-x64 tsc of
            npm. All of them run from one folder, so their lib URIs are equal

Parts, each with the repo's own unchanged tool:
  LSP     lsp_oracle.py check on b1, b2, b4, b5, fourslash and recover (requests that make Go panic, recover_traces.py):
          each answer against the recorded Go answer
  API     api_oracle.py check on the 13 batteries of candidate.sh
  np      np-suite.sh run: the TypeScript API client tests of the pin
  editor  ls_edit_bench.py as gate.sh runs it (typing-paced, errfix-paced, imports, long on Query core and Hono):
          memory and answers of an editor session against Go. Latency is printed, not judged

Verdict. The base is some runs of one binary. With the name `Go` it is Go itself: then the binary must give Go's answer to each
request that Go answers the same way each time. A request is protected when a base run gives the recorded Go answer
(oracle-compare.py: `same` or `oracle_error_same`). Requests that Go varies on are not protected.
A lost request runs again twice, with the candidate and with the base binary (not when many traces have one):
  LOST         the loss repeats, and the base keeps the answer in both of its runs
  not steady   the candidate gives the answer in both repeats, or the base (ours) loses it too
  Go varies    with the base Go: the request is in baseline/varies.json (a run of Go, of any kind of binary, gave another answer than
               the recorded one), or a repeat of Go gives another answer. Listed, not judged. On Hono Go varies on about 30 new
               completions in each run: names from a file with `declare module "../.."` come from `..` or from their own file
Known: the request is in baseline/known.json (known.py): a difference that main had at the last version too. Not judged.
With a base of our own the known ones are the requests where its runs do not agree, and every answer is also compared with its
answers. A request that is not protected is `changed` when the candidate gives none of the base's answers (base runs and two
more) in any of its three runs. Go varies there or the base is not equal to Go, so a person must look at it.
np: a test that passed in a base run must pass (one repeat).
Editor: rss, growth and answers (no error, crash or timeout) must be within the limits of the bench (one repeat).
Where a base of our own is over a limit, the candidate must stay within its worst run plus 10%. More answers unlike Go
than in any base run is `changed`, if a repeat with the base beside it, against the same Go session, shows an answer that
the base does not give. (Go varies: in hono/long its auto-import completions at edits 60 and 160 are `.` in some runs.)
Exit: 0 PASS, 1 FAIL, 3 CHECK (only not steady losses and changed answers: read them), 2 a tool failed.
Output: /home/theo/lsp-api/runs/<label>/ verdict.txt, verdict.json, lost-lsp.json and lost-api.json (all lost requests),
compare-*.json, editor/, np results, logs.
"""
import argparse
import collections
import concurrent.futures
import contextlib
import fcntl
import gzip
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import traceback

REPO = "/home/theo/Code/sandbox/ts-rust"
ROOT = f"{REPO}/target/continuation-r97-goport"
DATA = "/home/theo/lsp-api"
VARIES = f"{DATA}/baseline/varies.json"
with open(f"{REPO}/UPSTREAM.json", encoding="utf-8") as pins:
    PIN = json.load(pins)["current"]
TS_DIR = f"/home/theo/.explore/repos/microsoft__TypeScript@{PIN}"
FILES = f"{DATA}/files/lib"
# go: the Go binary, main: the binary of the base, base: the record of its runs
KINDS = {
    "embedded": {"go": f"/home/theo/.local/bin/tsgo-oracle-{PIN}", "main": f"{DATA}/baseline/tsgo", "base": f"{DATA}/baseline/embedded.json"},
    "files": {"go": f"{FILES}/tsc", "main": f"{FILES}/main", "base": f"{DATA}/baseline/files.json"},
}
# Read-only trees with 440,000 files. As images (setup-box.sh pack), a new box restores in 30 s, not in 3 minutes. They
# are unpacked, not mounted: many walks at a time are very slow in squashfs.
TREES = {**{n: f"{REPO}/target/project-inputs/{n}/source" for n in ("query", "hono", "effect", "zod", "ts-pattern")}, "typescript": TS_DIR}
QUICK_TREES = ("query", "hono", "ts-pattern", "typescript")
NO_INPUTS = ("fourslash-1", "fourslash-2", "fourslash-3", "b1-inline", "b4-inline", "recover")  # they run while the inputs unpack
OUT = {"lsp": f"{ROOT}/ls-oracle/battery", "api": f"{ROOT}/tests2/api"}
NP = f"{ROOT}/compat-backlog/np-suite"
# lsp_oracle.py and api_oracle.py are one Python process each, so their threads share one core. The batteries run as
# WORKERS processes at a time, the long ones first, with JOBS sessions each.
WORKERS, JOBS = 7, 6
BATTERIES = {
    "lsp": ["fourslash-1", "fourslash-2", "fourslash-3", "b1-inline", "b2-hono", "b4-hono", "b1-hono", "b4-zod", "b2-query-core", "b4-utf8",
            "b1-query-core", "b5-hono", "b5-effect", "b4-query-core", "b5-zod", "b5-query-core", "b4-inline", "recover"],
    "api": ["qc", "qc-proto", "qc-callbacks", "qc-lsp", "tsp-lsp", "qc-xchecker", "hono", "hono-xchecker", "zod",
            "effect", "qc-ext", "hono-ext", "zod-ext"],
}
QUICK = {
    "lsp": ["fourslash-1", "fourslash-2", "fourslash-3", "b1-inline", "b1-query-core", "b4-query-core", "b5-query-core", "b4-inline", "recover"],
    "api": ["qc", "qc-proto", "qc-callbacks", "qc-lsp", "tsp-lsp", "qc-xchecker", "hono-xchecker", "qc-ext", "hono-ext"],
}
FIRST = "b4-inline"  # 1 second; it runs alone first, to stop early when the server is dead
EDITOR = ["query-core", "hono"], ["typing-paced", "errfix-paced", "imports", "long"]
EDITOR_QUICK = ["query-core"], ["long"]
JUDGED = ("rss", "growth", "answers")  # as gate.sh EDITOR_LIMITS
PROTECTED = ("same", "oracle_error_same")
DIVERGENT = ("diff", "id_only", "oracle_error_diff", "goport_error", "crash", "timeout", "oracle_crash")
MAX_REPEAT_TRACES = 25


class ToolFailed(Exception):
    pass


class Dead(Exception):
    """The binary answers nothing: no need for the rest."""


def log(text):
    print(f"{time.strftime('%H:%M:%S')} {text}", flush=True)


def sha(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def read_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def write_json(path, value):
    with open(path, "w", encoding="utf-8") as f:
        json.dump(value, f, indent=1)
        f.write("\n")


@contextlib.contextmanager
def box():
    """One run at a time on a box."""
    with open(f"{DATA}/lock", "w", encoding="utf-8") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            log("another run uses this box: waiting")
            fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def place(binary, label):
    """(kind, path to run) of a binary. It runs once in the folder of the lib files, to see which libs it lists."""
    path = f"{FILES}/cand-{label}"
    shutil.copy2(binary, path)
    with tempfile.TemporaryDirectory() as tmp:
        with open(f"{tmp}/a.ts", "w", encoding="utf-8") as f:
            f.write("export {}\n")
        ran = subprocess.run(["timeout", "60", path, "--listFilesOnly", "--lib", "es5", f"{tmp}/a.ts"], capture_output=True, text=True)
    if f"{FILES}/lib.es5.d.ts" in ran.stdout.splitlines():
        return "files", path
    os.remove(path)
    if "bundled:///libs/lib.es5.d.ts" in ran.stdout.splitlines():
        return "embedded", os.path.realpath(binary)
    raise Dead(f"--listFilesOnly does not work: exit {ran.returncode} {(ran.stdout + ran.stderr)[:300]!r}")


def call(cmd, logfile, ok=(0,), env=None):
    with open(logfile, "a", encoding="utf-8") as f:
        rc = subprocess.run(cmd, cwd=REPO, stdout=f, stderr=subprocess.STDOUT, env={**os.environ, **(env or {})}).returncode
    if rc not in ok:
        with open(logfile, encoding="utf-8", errors="replace") as f:
            tail = "".join(f.readlines()[-8:])
        raise ToolFailed(f"{' '.join(cmd[:4])} ... exit {rc} (log {logfile})\n{tail}")
    return rc


class Trees:
    """The trees of the images. A new box unpacks them in the background; the wait_ functions wait for them."""

    def __init__(self, names, logs):
        pool = concurrent.futures.ThreadPoolExecutor(len(TREES))
        self.jobs = {n: pool.submit(self.unpack, n, f"{logs}/unpack-{n}.log") for n in names
                     if os.path.exists(f"{DATA}/images/{n}.sqfs") and not (os.path.isdir(TREES[n]) and os.listdir(TREES[n]))}

    def unpack(self, name, logfile):
        part = f"{TREES[name]}.part"
        shutil.rmtree(part, ignore_errors=True)
        os.makedirs(os.path.dirname(part), exist_ok=True)
        call(["unsquashfs", "-quiet", "-no-progress", "-dest", part, f"{DATA}/images/{name}.sqfs"], logfile)
        os.rename(part, TREES[name])
        log(f"unpacked {name}")

    def wait_inputs(self):
        for name, job in self.jobs.items():
            if name != "typescript":
                job.result()

    def wait_typescript(self):
        if "typescript" in self.jobs:
            self.jobs["typescript"].result()


class Run:
    """One binary, one label."""

    def __init__(self, binary, label, quick):
        self.label, self.quick = label, quick
        self.dir = f"{DATA}/runs/{label}"
        if os.path.exists(self.dir):
            raise ToolFailed(f"label {label} is used; take a new one")
        os.makedirs(f"{self.dir}/logs")
        self.kind, self.bin = place(binary, label)
        self.go, self.main, self.base = (KINDS[self.kind][k] for k in ("go", "main", "base"))
        self.trees = Trees(QUICK_TREES if quick else TREES, f"{self.dir}/logs")
        self.started, self.seconds = time.time(), {}

    def timed(self, name, fn, *args):
        start = time.time()
        fn(*args)
        self.seconds[name] = round(time.time() - start)
        log(f"{name} done in {self.seconds[name]}s")

    def oracle(self, kind, batteries, label=None, binary=None, only=None):
        """lsp_oracle.py check or api_oracle.py check of these batteries, one after the other."""
        label = label or self.label
        for battery in batteries:
            if battery not in NO_INPUTS:
                self.trees.wait_inputs()
            call([sys.executable, f"scripts/goport/{kind}_oracle.py", "check", "--out-root", OUT[kind], "--oracle", self.go,
                  "--goport", binary or self.bin, "--label", label, "--jobs", str(JOBS), "--battery", battery,
                  *(["--only", only] if only else [])], f"{self.dir}/logs/{label}-{kind}-{battery}.log")

    def np(self, label=None, binary=None):
        self.trees.wait_typescript()
        call(["bash", "scripts/goport/np-suite.sh", "run", label or self.label, binary or self.bin], f"{self.dir}/logs/np.log",
             env={"NP_GO_DIR": f"{TS_DIR}/tsc", "NP_TIMEOUT": "300", "NP_TEST_TIMEOUT": "60000"})  # main needs 22 to 55 s for all

    def editor(self, projects, scenarios, out, *more):
        self.trees.wait_inputs()
        call([sys.executable, "scripts/goport/ls_edit_bench.py", "--go", self.go, "--rust", f"cand={self.bin}", *more, "--projects",
              ",".join(projects), "--scenarios", ",".join(scenarios), "--out", out], f"{self.dir}/logs/editor.log", ok=(0, 1))

    def all(self):
        sets = {kind: [b for b in names if b != FIRST] for kind, names in (QUICK if self.quick else BATTERIES).items()}
        self.timed(f"lsp {FIRST}", self.oracle, "lsp", [FIRST])
        if not read_json(f"{results('lsp', self.label)}/summary.json")["batteries"][FIRST]["classes"].get("same"):
            raise Dead(f"no right answer in {FIRST}: the LSP server of this binary does not work (log {self.dir}/logs)")
        lsp = sets["lsp"]
        with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool:
            jobs = [pool.submit(self.timed, f"lsp {b}", self.oracle, "lsp", [b]) for b in lsp[:WORKERS - 3]]
            # One API process at a time: they share the manifest of the label.
            jobs += [pool.submit(self.timed, "np", self.np), pool.submit(self.timed, "api", self.oracle, "api", sets["api"])]
            if self.quick:
                jobs.append(pool.submit(self.timed, "editor", self.editor, *EDITOR_QUICK, f"{self.dir}/editor"))
            jobs += [pool.submit(self.timed, f"lsp {b}", self.oracle, "lsp", [b]) for b in lsp[WORKERS - 3:]]
            for job in jobs:
                job.result()
        # Each LSP process wrote summary.json from the batteries that were done then. Write it again from all.
        call([sys.executable, "scripts/goport/lsp_oracle.py", "summary", "--out-root", OUT["lsp"], "--label", self.label],
             f"{self.dir}/logs/lsp-summary.log")
        if not self.quick:  # alone, for steady latency. The verdict uses memory and answers only
            self.timed("editor", self.editor, *EDITOR, f"{self.dir}/editor")


# -- LSP and API ------------------------------------------------------------------------------------------------


def results(kind, label):
    return f"{OUT[kind]}/results/{label}"


def base_dirs(kind, labels, run):
    """The base result dirs; for a quick run, hard-link copies that hold only its batteries."""
    if not run.quick:
        return [results(kind, x) for x in labels]
    out = []
    for label in labels:
        src, view = results(kind, label), f"{run.dir}/base-{kind}-{label}"
        for name in QUICK[kind]:  # not the batteries that the run has: a battery without results must show as absent
            shutil.copytree(f"{src}/traces/{name}", f"{view}/traces/{name}", copy_function=os.link)
        shutil.copy(f"{src}/summary.json", view)
        out.append(view)
    return out


def classes(kind, label, battery, trace):
    path = f"{results(kind, label)}/traces/{battery}/{trace}.json"
    if not os.path.exists(path):
        return {}
    return {str(e.get("i", e.get("event"))): e["class"] for e in read_json(path)["events"]}


def hash_answers(path):
    """{event: short sha256 of the answer} of one responses file."""
    out = {}
    with gzip.open(path, "rt", encoding="utf-8") as f:
        for r in map(json.loads, f):
            event = r.get("i", r.get("event"))
            if event is not None:
                answer = json.dumps([r.get("status"), r.get("response")], sort_keys=True)
                out[str(event)] = hashlib.sha256(answer.encode("utf-8", "surrogatepass")).hexdigest()[:16]
    return out


def answers(kind, label):
    """{battery/trace: {event: hash}} of a result, kept beside its responses."""
    cache = f"{results(kind, label)}/answers.json.gz"
    if os.path.exists(cache):
        with gzip.open(cache, "rt") as f:
            return json.load(f)
    root = f"{results(kind, label)}/responses"
    paths = sorted(os.path.join(d, f) for d, _, files in os.walk(root) for f in files)
    with concurrent.futures.ProcessPoolExecutor() as pool:
        got = dict(zip((p[len(root) + 1:-len(".jsonl.gz")] for p in paths), pool.map(hash_answers, paths, chunksize=8)))
    with gzip.open(cache, "wt", compresslevel=1) as f:
        json.dump(got, f)
    return got


def changed_answers(run, kind, base):
    """Requests that no base run protects, whose answer is not one of main's in the base runs. Not the requests where
    the base runs already have different answers."""
    new, mains = answers(kind, run.label), [answers(kind, x) for x in base["labels"]]
    rows = []
    if base["name"] == "Go":  # another run of Go gives other answers there
        return rows
    for name, events in new.items():
        old = [m.get(name, {}) for m in mains]
        odd = [e for e, h in events.items() if {m.get(e) for m in old} != {h} and len({m.get(e) for m in old}) == 1]
        if odd:
            battery, trace = name.split("/", 1)
            main = [classes(kind, x, battery, trace) for x in base["labels"]]
            now = {str(e.get("i", e.get("event"))): e for e in read_json(f"{results(kind, run.label)}/traces/{name}.json")["events"]}
            rows += [{"battery": battery, "trace": trace, "event": e, "method": now[e].get("method"), "base": main[0].get(e, "absent"),
                      "new": now[e]["class"]} for e in odd
                     if e in now and now[e]["class"] not in PROTECTED and not any(m.get(e) in PROTECTED for m in main)]
    return rows


def add_varies(label):
    """Adds the requests that this run of Go answered in another way than the recorded answer to the list."""
    found = read_json(VARIES) if os.path.exists(VARIES) else {"runs": [], "lsp": {}, "api": {}}
    for kind in ("lsp", "api"):
        root, before = f"{results(kind, label)}/traces", sum(map(len, found[kind].values()))
        for d, _, files in os.walk(root):
            for f in files:
                name = os.path.relpath(os.path.join(d, f), root)[:-len(".json")]
                if bad := {str(e.get("i", e.get("event"))) for e in read_json(f"{d}/{f}")["events"] if e["class"] in DIVERGENT}:
                    found[kind][name] = sorted(bad | set(found[kind].get(name, [])))
        print(f"{label}: Go varies on {sum(map(len, found[kind].values()))} {kind} requests, {sum(map(len, found[kind].values())) - before} of them new")
    found["runs"] = sorted({*found["runs"], label})
    write_json(VARIES, found)


def lost_in(kind, labels, label, name):
    """The requests of one trace that a base run gets right and the new run does not."""
    bases, new = ([classes(kind, x, *name.split("/", 1)) for x in xs] for xs in (labels, [label]))
    lost = [e for e in dict.fromkeys(e for b in bases for e in b) if any(b.get(e) in PROTECTED for b in bases) and new[0].get(e) not in PROTECTED]
    if not lost:
        return []
    path = f"{results(kind, labels[0])}/traces/{name}.json"
    methods = {str(e.get("i", e.get("event"))): e.get("method") for e in read_json(path)["events"]} if os.path.exists(path) else {}
    battery, trace = name.split("/", 1)
    return [{"battery": battery, "trace": trace, "event": e, "method": methods.get(e), "base": next(b[e] for b in bases if b.get(e) in PROTECTED),
             "new": new[0].get(e, "absent"), "bases": [b.get(e, "absent") for b in bases]} for e in lost]


def lost_rows(run, kind, base):
    names = set()
    for label in base["labels"]:
        for battery in (QUICK if run.quick else BATTERIES)[kind]:
            root = f"{results(kind, label)}/traces"
            names |= {os.path.relpath(os.path.join(d, f), root)[:-len(".json")] for d, _, files in os.walk(f"{root}/{battery}") for f in files}
    names = sorted(names)
    with concurrent.futures.ProcessPoolExecutor() as pool:
        return [r for rows in pool.map(lost_in, *zip(*((kind, base["labels"], run.label, n) for n in names)), chunksize=16) for r in rows]


def compare_oracle(run, kind, base):
    """The compare with the base, then two repeats of each lost trace with the candidate and with the base."""
    out = f"{run.dir}/compare-{kind}.json"
    call([sys.executable, "scripts/goport/oracle-compare.py", *base_dirs(kind, base["labels"], run),
          results(kind, run.label), "--kind", kind, "--out", out], f"{run.dir}/logs/compare.log", ok=(0, 1))
    doc = read_json(out)
    rows, changed = lost_rows(run, kind, base), changed_answers(run, kind, base)
    summary = read_json(f"{results(kind, run.label)}/summary.json")
    found = {"total": doc["total"], "requests": doc["new"]["requests"], "lost": [], "unsteady": [], "changed": [], "known": [], "varies": [],
             "crashExits": sum(b.get("crashExits", 0) for b in summary["batteries"].values())}
    if base["name"] == "Go":
        known = read_json(f"{DATA}/baseline/known.json")[run.kind][kind] if os.path.exists(f"{DATA}/baseline/known.json") else {}
        found["known"] = [r for r in rows if r["event"] in known.get(f"{r['battery']}/{r['trace']}", {})]
        varies = read_json(VARIES)[kind]
        found["varies"] = [r for r in rows if r not in found["known"] and r["event"] in varies.get(f"{r['battery']}/{r['trace']}", ())]
    else:
        found["known"] = [r for r in rows if any(c not in PROTECTED for c in r["bases"])]
    rows = [r for r in rows if r not in found["known"] and r not in found["varies"]]
    write_json(f"{run.dir}/lost-{kind}.json", rows)
    traces = sorted({(r["battery"], r["trace"]) for r in rows + changed})
    if len(traces) > MAX_REPEAT_TRACES:
        found.update(lost=rows, changed=changed)  # a broad change: no repeat needed
        return found
    # A label holds one trace: lsp_oracle.py never adds to the results of a battery.
    label = {(t, side, n): f"{run.label}-{side}{n}-{i}" for i, t in enumerate(traces) for side in ("again", "main") for n in (1, 2)}
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        list(pool.map(lambda k: run.oracle(kind, [k[0][0]], label[k], run.bin if k[1] == "again" else run.main, k[0][1]), label))
    for r in rows:
        t = (r["battery"], r["trace"])
        again, main = ([classes(kind, label[t, side, n], *t).get(r["event"], "absent") for n in (1, 2)] for side in ("again", "main"))
        r.update(again=again, main=main)
        steady = all(c in PROTECTED for c in main)
        lost = steady and any(c not in PROTECTED for c in again)
        found["lost" if lost else "varies" if base["name"] == "Go" and not steady else "unsteady"].append(r)
    for r in changed:
        t, name = (r["battery"], r["trace"]), f"{r['battery']}/{r['trace']}"
        ours, mains = ({answers(kind, x).get(name, {}).get(r["event"]) for x in [*first, *(label[t, side, n] for n in (1, 2))]}
                       for side, first in (("again", [run.label]), ("main", base["labels"])))
        if not ours & mains:
            found["changed"].append(r)
    return found


# -- np-suite ---------------------------------------------------------------------------------------------------


def np_tests(label):
    tests, seen = {}, collections.Counter()
    with open(f"{NP}/{label}/results.jsonl", encoding="utf-8") as f:
        for r in map(json.loads, filter(str.strip, f)):
            if r["kind"] != "test":
                continue
            key = f"{r['file']} :: {r['name']}"
            seen[key] += 1
            tests[key if seen[key] == 1 else f"{key} #{seen[key]}"] = r["status"]
    return tests


def compare_np(run, _, base):
    passed = {k for x in base["labels"] for k, status in np_tests(x).items() if status == "pass"}
    new = np_tests(run.label)
    lost = sorted(k for k in passed if new.get(k) != "pass")
    found = {"tests": len(new), "pass": sum(s == "pass" for s in new.values()), "base": len(passed), "lost": [], "unsteady": [], "changed": [], "known": []}
    if len(lost) > 50:
        found["lost"] = [f"{k} ({new.get(k, 'absent')})" for k in lost]
    elif lost:
        run.np(f"{run.label}-again")
        again = np_tests(f"{run.label}-again")
        for k in lost:
            found["unsteady" if again.get(k) == "pass" else "lost"].append(f"{k} ({new.get(k, 'absent')})")
    return found


# -- editor -----------------------------------------------------------------------------------------------------


def sessions(path, name="cand"):
    out = {}
    for s in read_json(f"{path}/result.json")["sessions"]:
        if s["go"]["error"] or name not in s["rust"]:
            raise ToolFailed(f"editor {s['project']}/{s['scenario']}: the Go session failed: {s['go']['error']}")
        rec = s["rust"][name]
        methods = rec.get("compare", {})
        out[(s["project"], s["scenario"])] = {
            "limits": rec["limits"], "go": s["go"]["summary"], "rust": rec["summary"],
            "differ": sum(m["differ"] for m in methods.values()),
            "unlike": {(k, e["edit"], e["request"], e["path"], e["rust"]) for k, m in methods.items() for e in m["examples"]}}
    return out


FIELD = {"rss": "rssAdded", "growth": "growthMiBPerEdit"}


def over(found, key, base):
    """The judged limits that a session breaks, with the allowance of a base of our own."""
    bad = []
    for name in JUDGED:
        ok, text = found["limits"].get(name, (True, ""))
        if ok:
            continue
        worst = max((b[key]["rust"].get(FIELD.get(name)) or 0 for b in base if key in b and not b[key]["limits"].get(name, (True,))[0]),
                    default=None) if name in FIELD else None
        value = found["rust"].get(FIELD.get(name)) if name in FIELD else None
        if worst is not None and value is not None and value <= worst * 1.1:
            continue
        bad.append(f"{name} {text}" + (f", base {worst:.2f}" if worst is not None else ""))
    return bad


def compare_editor(run, _, base):
    old, new = [sessions(f"{DATA}/runs/{x}/editor") for x in base["labels"]], sessions(f"{run.dir}/editor")
    found = {"sessions": {}, "lost": [], "unsteady": [], "changed": [], "known": []}
    projects, scenarios = EDITOR_QUICK if run.quick else EDITOR
    if missing := {(p, s) for p in projects for s in scenarios} - new.keys():  # the bench ends with 1 for a limit and for a crash
        raise ToolFailed(f"editor: no result of {sorted(missing)} (log {run.dir}/logs/editor.log)")
    ours = [] if base["name"] == "Go" else old
    for key, s in new.items():
        name, mains = "/".join(key), [b[key] for b in old if key in b]
        differ = max(m["differ"] for m in mains)
        bad = over(s, key, ours)
        if bad or s["differ"] > differ:
            out = f"{run.dir}/editor-again-{'-'.join(key)}"
            run.editor([key[0]], [key[1]], out, "--rust", f"main={run.main}")
            again, beside = sessions(out)[key], sessions(out, "main")[key]
            worse = over(again, key, ours)
            if bad:
                found["lost" if worse else "unsteady"].append(f"{name}: {'; '.join(bad)} | again: {'; '.join(worse) or 'within limits'}")
            elif again["differ"] > beside["differ"] or again["unlike"] - beside["unlike"]:
                found["changed"].append(f"{name}: {s['differ']} answers unlike Go, again {again['differ']}, the base beside it {beside['differ']} "
                                        f"and at most {differ} before (editor/report.md)")
        found["sessions"][name] = {
            "rssAdded": s["rust"]["rssAdded"], "mainRssAdded": [m["rust"]["rssAdded"] for m in mains], "goRssAdded": s["go"]["rssAdded"],
            "growth": s["rust"]["growthMiBPerEdit"], "mainGrowth": [m["rust"]["growthMiBPerEdit"] for m in mains], "goGrowth": s["go"]["growthMiBPerEdit"],
            "editMedianMs": s["rust"]["editMedianMs"], "goEditMedianMs": s["go"]["editMedianMs"],
            "differ": s["differ"], "mainDiffer": [m["differ"] for m in mains]}
    return found


# -- commands ---------------------------------------------------------------------------------------------------


def num(values, digits=0):
    """A number, or main's numbers of its runs as a/b/c. A session that crashed has None."""
    return "/".join("none" if v is None else f"{v:.{digits}f}" for v in (values if isinstance(values, list) else [values]))


def verdict_text(run, base, parts, status):
    libs, go = ("embedded", "source build") if run.kind == "embedded" else ("in files", "npm binary")
    lines = [f"lsp-api {'quick' if run.quick else 'full'} {run.label}: {sha(run.bin)[:12]} ({os.path.getsize(run.bin):,} bytes, libs {libs}) "
             f"against Go {PIN} ({go}). Base: {len(base['labels'])} runs of {base['name']} {base['commit'][:12]}"]
    for kind in ("lsp", "api"):
        p, t = parts[kind], parts[kind]["total"]
        methods = collections.Counter(r["method"] for r in p["lost"])
        lines.append(f"{kind.upper():6} {p['requests']:,} requests: retained {t['retained']:,}, recovered {t['recovered']}, lost {t['lost']}, "
                     f"unrun {t['unrun']}, absent {t['absent']}; of these known {len(p['known'])}; changed {len(p['changed'])}; crash exits {p['crashExits']}")
        if methods:
            lines.append(f"       lost and not known: {len(p['lost'])}, in {len({(r['battery'], r['trace']) for r in p['lost']})} traces: "
                         + ", ".join(f"{m} {n}" for m, n in methods.most_common(12)) + f" (all: lost-{kind}.json)")
    p = parts["np"]
    lines.append(f"np     {p['tests']} tests: {p['pass']} pass, base {p['base']} pass, lost {len(p['lost'])}")
    lines.append(f"editor {len(parts['editor']['sessions'])} sessions, over limits {len(parts['editor']['lost'])}")
    for name, s in parts["editor"]["sessions"].items():
        lines.append(f"       {name}: added {num(s['rssAdded'])} MiB (base {num(s['mainRssAdded'])}, Go {num(s['goRssAdded'])}), "
                     f"growth {num(s['growth'], 2)} MiB/edit (base {num(s['mainGrowth'], 2)}, Go {num(s['goGrowth'], 2)}), "
                     f"edit {num(s['editMedianMs'], 1)} ms (Go {num(s['goEditMedianMs'], 1)}), answers unlike Go {s['differ']} (base {num(s['mainDiffer'])})")
    for kind, p in parts.items():
        for name, title in (("lost", "LOST"), ("unsteady", "not steady"), ("changed", "changed"), ("known", "known"), ("varies", "Go varies")):
            for r in p.get(name, [])[:15]:
                text = r if isinstance(r, str) else (f"{r['battery']}/{r['trace']}#{r['event']} {r['method']}: {r['base']} -> {r['new']}"
                                                     + (f"; again {r['again']}, base {r['main']}" if "again" in r else ""))
                lines.append(f"  {title} {kind} {text}")
            more = len(p.get(name, [])) - 15
            if more > 0:
                lines.append(f"  {title} {kind} ... {more} more")
    lines.append(f"VERDICT: {status} ({round(time.time() - run.started)}s on the box)")
    return "\n".join(lines) + "\n"


def cmd_check(args):
    run = Run(args.bin, args.label, args.quick)
    base = read_json(run.base)
    run.all()
    parts = {}
    for name, fn in (("lsp", compare_oracle), ("api", compare_oracle), ("np", compare_np), ("editor", compare_editor)):
        run.timed(f"compare {name}", lambda: parts.update({name: fn(run, name, base)}))
    lost = any(p["lost"] for p in parts.values()) or any(parts[k]["crashExits"] > base["crashExits"][k] for k in ("lsp", "api"))
    status = "FAIL" if lost else "CHECK" if any(p["unsteady"] or p["changed"] for p in parts.values()) else "PASS"
    text = verdict_text(run, base, parts, status)
    with open(f"{run.dir}/verdict.txt", "w", encoding="utf-8") as f:
        f.write(text)
    write_json(f"{run.dir}/verdict.json", {"status": status, "label": run.label, "quick": run.quick, "libs": run.kind, "sha256": sha(run.bin),
                                           "bytes": os.path.getsize(run.bin), "seconds": run.seconds, "base": base, "parts": parts})
    for kind in ("lsp", "api"):
        shutil.copy(f"{results(kind, run.label)}/summary.json", f"{run.dir}/summary-{kind}.json")
        for label in base["labels"]:
            shutil.rmtree(f"{run.dir}/base-{kind}-{label}", ignore_errors=True)
    shutil.copy(f"{NP}/{run.label}/results.jsonl", f"{run.dir}/np-results.jsonl")
    print(text, end="")
    return {"PASS": 0, "FAIL": 1, "CHECK": 3}[status]


def cmd_baseline(args):
    run = Run(args.bin, args.label, False)
    new = args.new or not os.path.exists(run.base)
    base = {"name": args.name, "libs": run.kind, "labels": [], "sha256": sha(run.bin)} if new else read_json(run.base)
    if base["sha256"] != sha(run.bin):
        raise ToolFailed(f"{run.base} is of another binary ({base['sha256'][:12]}): use --new")
    if not base["labels"]:
        shutil.copy2(run.bin, run.main)
    run.all()
    crash = {k: sum(b.get("crashExits", 0) for b in read_json(f"{results(k, run.label)}/summary.json")["batteries"].values()) for k in ("lsp", "api")}
    old = base.get("crashExits", {})
    base.update(labels=[*base["labels"], run.label], bytes=os.path.getsize(run.bin), oracleSha256=sha(run.go), commit=args.commit or base.get("commit", "unknown"),
                crashExits={k: max(v, old.get(k, 0)) for k, v in crash.items()}, seconds={**base.get("seconds", {}), run.label: run.seconds})
    count = {}
    for kind in ("lsp", "api"):
        answers(kind, run.label)  # makes its cache
        count[kind] = collections.Counter()
        for d, _, files in os.walk(f"{results(kind, run.label)}/traces"):
            for f in files:
                trace = read_json(f"{d}/{f}")
                count[kind].update(f"{trace['battery']} {e['class']}" for e in trace["events"])
    base.setdefault("classes", {})[run.label] = {k: dict(sorted(v.items())) for k, v in count.items()}
    write_json(run.base, base)
    if args.name == "Go":
        add_varies(run.label)
    print(json.dumps({k: base[k] for k in ("libs", "commit", "sha256", "labels", "crashExits")}, indent=1))
    return 0


def cmd_varies(args):
    add_varies(args.label)
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("check", "baseline"):
        p = sub.add_parser(name)
        p.add_argument("--bin", required=True)
        p.add_argument("--label", required=True)
        if name == "check":
            p.add_argument("--quick", action="store_true")
        else:
            p.add_argument("--name", required=True, help="Go, or a name for a build of ours")
            p.add_argument("--commit", help="the commit of the binary")
            p.add_argument("--new", action="store_true")
    sub.add_parser("varies").add_argument("--label", required=True)
    args = ap.parse_args()
    if not os.path.isdir("/opt/ascii-agent"):
        print("run.py runs on a Boat box only: it writes to the paths of the main checkout", file=sys.stderr)
        return 2
    try:
        with box():
            return {"check": cmd_check, "baseline": cmd_baseline, "varies": cmd_varies}[args.cmd](args)
    except Dead as e:
        text = f"VERDICT: FAIL ({e})\n"
        with open(f"{DATA}/runs/{args.label}/verdict.txt", "w", encoding="utf-8") as f:
            f.write(text)
        print(text, end="")
        return 1
    except ToolFailed as e:
        print(f"run.py: {e}", file=sys.stderr)
        return 2
    except Exception:  # not a verdict on the binary
        traceback.print_exc()
        return 2


if __name__ == "__main__":
    sys.exit(main())
