#!/usr/bin/env python3
"""real.py: compares our tsc with the Go tsc on real projects from public repositories. It runs on a Boat box.

usage: real.py prepare [options] [PROJECT...]            clone, install, write the added files. Or unpack a saved project
       real.py save    [options] [PROJECT...]            pack each repo into one file and delete the package store. Do it
                                                         before a snapshot: with a million new files a box starts slowly
       real.py record  [options] [PROJECT[/CONFIG]...]   run only Go, 2 times for each mode, and save its answers. Again: 1 time more
       real.py run     [options] [PROJECT[/CONFIG]...]   compare every mode of every config with Go
       real.py time    [options] [PROJECT[/CONFIG]...]   wall time of --noEmit: ours, Go, tsrs, Bun
       real.py list    [options]                         print the projects and their configs
       real.py probe   [options] PROJECT...              Go on every tsconfig of the repo: files, errors, time. For a new list

  --list FILE      a list of projects (default: real.json beside this script). More than once: all lists
  --work DIR       repos, results and copies of the tools (default ~/real)
  --bin NAME=PATH  a tsc binary (default: ours=~/real/ship/tsc). More than once: each one is compared with `go`. Build ours with
                   --features noembed: Go's tsc of npm reads the lib files from its own folder too.
                   `go=PATH` replaces the Go tsc of the npm package typescript@7.2.0-dev.20261208.1
  --out NAME       result folder: <work>/out/NAME (default: the name of the list)
  -j N             run: configs at the same time (default 3). prepare: projects at the same time
  --modes A,B      run, record: only these modes
  --no-fast        run: without our flag --fast, for example with another Go tsc: --no-fast --bin old=PATH
  --no-golden      run Go now, and do not use or save its answers
  --env NAME=TEXT  a variable for all tools, for example GOPORT_STORE_THREADS=2. More than once
  --runs N         time: rounds (default 5)
  --force          time: also when the box is not idle. prepare: again from zero

The list is one JSON object, PROJECT -> {
  "repo": URL, "commit": SHA,
  "sparse": [DIR...],              optional: check out only these folders (for a very large repository)
  "install": COMMAND,              in the repo. Use the lock file and --ignore-scripts
  "files": {PATH: TEXT or JSON},   optional: files to add, for example a config for TypeScript 7
  "after": COMMAND,                optional: after the install and the files, for example a code generator of the repo, or
                                   "$TSC -b packages/a packages/b" for the .d.ts files of referenced projects (TSC: Go's tsc).
                                   Then prepare deletes each build info: with one, a run of tsc has nothing to check
  "configs": {CONFIG: "packages/a/tsconfig.json"}                (tsc runs in the folder of the config)
          or {CONFIG: {"config": "packages/a/tsconfig.json", "cwd": "packages", "edit": "packages/a/src/x.ts",
                       "skip": {MODE: WHY}, "known": {MODE: [TEXT, WHY]}, "time": false or "other flags"}}
                                   (known: a difference whose lines in the report contain TEXT is no DIFF)
A config with options that TypeScript 7 removed stops before the type check. Add a variant of it in "files".

The answers of Go are in <work>/golden/<sha256 of the Go tsc>/CONFIG.json.gz, with the sha256 of each written file. An answer counts
only for the same Go tsc, project and steps. So a run needs Go only for a difference, or for a config or a mode without an answer.

How a run works: tsc runs in a mount namespace with an overlay over the repo. So it writes nothing to the repo, and each
file that it writes can be compared. Both tools are mounted at the same path (<work>/tool) with the lib files beside the tool,
or else those of the Go package. So all paths are equal. A step must have the same stdout, stderr, exit code, counts and written files as Go.
Modes (MODES below): each is a list of tsc runs in one copy of the repo. `edit` = one source file gets a new export with
a type error. The modes in FAST also run N times with --fast (<mode>+fast) and must give the answer of Go each time.
When an answer differs, Go runs up to 11 times. `go varies`: ours is one of the answers of Go. `DIFF`: it is not. `known`: the
list knows it, or it is this one: after an edit in a project with noEmit our build info has file versions in the place of d.ts
signatures (docs/t3-code-dropin.md).

Results in <work>/out/NAME: report.txt (a line for each config), results.json, default/ (the text of Go), and for each
difference diff/PROJECT/CONFIG/MODE.<step>/{go,ours}.txt and the files that differ. The exit code is 1 with a DIFF.
"""
import argparse, collections, concurrent.futures, dataclasses, gzip, hashlib, json, os, re, shlex, shutil, signal, subprocess, sys
import tempfile, threading, time
from pathlib import Path

EDIT = "edit"
EDIT_TEXT = b'\nexport const realProbe: number = "text";\n'
INFO = "--incremental --tsBuildInfoFile @/info.json"
OUT = "--noEmit false --noEmitOnError false --outDir @/out --declaration"
STRICT = """--strict --strictNullChecks --noImplicitAny --noUnusedLocals --noUnusedParameters --noImplicitReturns --noImplicitOverride
  --noFallthroughCasesInSwitch --noUncheckedIndexedAccess --exactOptionalPropertyTypes --noPropertyAccessFromIndexSignature
  --skipLibCheck false --noErrorTruncation --pretty"""
MODES = {  # `@` is a new folder in the repo
    "default": ["--noEmit"],
    "pretty": ["--noEmit --pretty"],
    "one": ["--noEmit --singleThreaded --extendedDiagnostics"],
    "strict": [f"--noEmit {STRICT}"],
    "files": ["--listFilesOnly --explainFiles --singleThreaded"],  # with threads Go gives many answers
    "trace": ["--listFilesOnly --traceResolution --singleThreaded"],
    "config": ["--showConfig"],
    "dts": [f"{OUT} --emitDeclarationOnly"],
    "emit": [f"{OUT} --emitDeclarationOnly false --declarationMap --sourceMap --singleThreaded --extendedDiagnostics"],
    "inc": [f"--noEmit {INFO}", f"--noEmit {INFO}", EDIT, f"--noEmit {INFO}"],
    "incemit": [f"{OUT} {INFO}", f"{OUT} {INFO}", EDIT, f"{OUT} {INFO}"],
    "build": ["-b -v", "-b -v", EDIT, "-b -v", "-b -v --force"],  # only for a config with references or `composite`
}
RUNS = {"default": 3}  # of our tool. Else 1
FAST = {"default": 10, "strict": 4, "dts": 4}
AGAIN = 10
TIMEOUT = 900
COUNTS = ("Files", "Lines", "Identifiers", "Symbols", "Types", "Instantiations")
# One mount namespace per tsc run. $1 repo, $2 folder for the written files, $3 folder of the tool, $4 its mount point, $5 cwd
MOUNT = ('mount -t overlay overlay -o "lowerdir=$1,upperdir=$2/up,workdir=$2/work,userxattr" "$1" && mount --bind "$3" "$4" '
         '&& cd "$5" && shift 5 && exec "$@"')
ENV = {"PATH": os.environ["PATH"], "HOME": os.environ["HOME"], "LANG": "C.UTF-8"}
BENCH = Path.home() / "bench"  # of the snapshot <prefix>-bench
GO = BENCH / "node_modules/@typescript/typescript-linux-x64/lib/tsc"
RIVALS = {"tsrs": [BENCH / "node_modules/@tsrs/linux-x64-gnu/tsrs"], "tsrs-fast": [BENCH / "node_modules/@tsrs/linux-x64-gnu/tsrs", "--fast"],
          "bun": [BENCH / "bun-linux-x64/bun", "check", "--no-script", "--no-pretty", "--all"]}
say_lock = threading.Lock()


@dataclasses.dataclass
class Config:
    project: str
    name: str
    root: Path
    cwd: Path
    file: str
    edit: str = ""
    skip: dict = dataclasses.field(default_factory=dict)
    known: dict = dataclasses.field(default_factory=dict)
    time: object = ""
    source: str = ""  # the project in the list: the answers of Go count only for the same one
    go: dict = None   # mode -> the known answers of Go

    @property
    def id(self): return f"{self.project}/{self.name}"


@dataclasses.dataclass
class Step:  # What one tsc run gave. Two steps are equal when all of it is equal
    rc: object
    text: str
    counts: dict
    files: dict


def say(line, log=None):
    with say_lock:
        print(line, flush=True)
        if log: log.write(line + "\n"); log.flush()


def wait_for_disk(a):
    """A new box reads its disk through a FUSE mount for some minutes. The end of that mount breaks a running tar or tsc."""
    while any(kind.startswith("fuse") and a.work.is_relative_to(at) for _, at, kind, *_ in map(str.split, open("/proc/mounts"))):
        say("the disk of the box is not complete"); time.sleep(10)
    os.chdir("/")  # a working folder from before is gone


def load(a):
    """The projects of all lists, and the wanted configs."""
    projects, configs = {}, []
    for f in a.list:
        projects.update(json.loads(Path(f).read_text()))
    for name, p in projects.items():
        root = a.work / "repos" / name
        for key, c in p["configs"].items():
            c = {"config": c} if isinstance(c, str) else dict(c)
            path = root / c.pop("config")
            cwd = root / c.pop("cwd") if "cwd" in c else path.parent
            cfg = Config(name, key, root, cwd, os.path.relpath(path, cwd), **c)
            cfg.source = json.dumps([p.get(k) for k in ("repo", "commit", "sparse", "install", "after", "files")] + [str(cwd), cfg.file, cfg.edit])
            if not a.names or name in a.names or cfg.id in a.names: configs.append(cfg)
    wanted = {c.project for c in configs}
    if bad := [n for n in a.names if n.split("/")[0] not in wanted]: sys.exit(f"real.py: not in the list: {' '.join(bad)}")
    return {n: p for n, p in projects.items() if n in wanted}, configs


# ---- prepare -------------------------------------------------------------------------------------------------------

def prepare(a, name, p):
    repo, stamp, log = (a.work / d / name for d in ("repos", "stamps", "logs"))
    key = json.dumps([p.get(k) for k in ("repo", "commit", "sparse", "install", "after")])
    start, fresh = time.time(), a.force or not stamp.exists() or stamp.read_text() != key
    pack, packed = a.work / "saved" / f"{name}.tar.zst", a.work / "saved" / f"{name}.key"
    if fresh and not a.force and packed.exists() and packed.read_text() == key:
        wipe(repo)
        if subprocess.run(["tar", "-C", a.work, "-I", "zstd -T0", "-xf", pack]).returncode == 0: fresh = False
    store = a.work / "store"  # The packages of pnpm (XDG_DATA_HOME), yarn and npm. `save` deletes it
    env = {**os.environ, "XDG_DATA_HOME": str(store), "XDG_CACHE_HOME": str(store / "cache"), "npm_config_cache": str(store / "npm"), "CI": "1", "COREPACK_ENABLE_DOWNLOAD_PROMPT": "0", "HUSKY": "0", "npm_config_ignore_scripts": "true", "TSC": str(a.bin["go"])}
    with log.open("ab" if not fresh else "wb") as out:
        def do(cmd):
            out.write(f"\n$ {cmd}\n".encode()); out.flush()
            return subprocess.run(["bash", "-lc", cmd], cwd=repo, stdin=subprocess.DEVNULL, stdout=out, stderr=out, env=env).returncode
        if fresh:
            stamp.unlink(missing_ok=True); wipe(repo); repo.mkdir(parents=True)
            sparse = "git sparse-checkout set --no-cone " + shlex.join(p["sparse"]) + " && " if p.get("sparse") else ""
            filt = "--filter=blob:none " if sparse else ""
            get = f"git init -q . && git remote add origin {p['repo']} && {sparse}git fetch -q {filt}--depth 1 origin {p['commit']} && git checkout -q FETCH_HEAD"
            for step, cmd in (("clone", get), ("install", p.get("install"))):
                if cmd and do(cmd): return f"FAILED {name}: {step}, see {log}"
        for path, text in p.get("files", {}).items():
            (repo / path).parent.mkdir(parents=True, exist_ok=True)
            (repo / path).write_text(text if isinstance(text, str) else json.dumps(text, indent=2) + "\n")
        if fresh and p.get("after"):
            if do(p["after"]): return f"FAILED {name}: after, see {log}"
            if do("find . -name node_modules -prune -o -name '*.tsbuildinfo' -print -exec rm {} +"): return f"FAILED {name}: build info, see {log}"
    stamp.write_text(key)
    return f"ready {name} ({time.time() - start:.0f} s)"


def save(a, name):
    stamp, d = a.work / "stamps" / name, a.work / "saved"
    d.mkdir(exist_ok=True)
    subprocess.run(["tar", "-C", a.work, "-I", "zstd -3 -T0", "-cf", d / f"{name}.tar.zst", f"repos/{name}", f"stamps/{name}"], check=True)
    (d / f"{name}.key").write_text(stamp.read_text())
    wipe(a.work / "repos" / name); stamp.unlink()
    return f"saved {name}: {(d / f'{name}.tar.zst').stat().st_size / 1e6:.0f} MB"


def wipe(d):
    if d.exists():
        subprocess.run(["chmod", "-R", "u+rwX", d], stderr=subprocess.DEVNULL)  # the work folder of an overlay has mode 0
        shutil.rmtree(d)


# ---- run -----------------------------------------------------------------------------------------------------------

def add_tool(a, name, path):
    """A copy of the tool with its lib files beside it."""
    d = a.work / "bin" / name
    wipe(d); d.mkdir(parents=True)
    for f in list(path.parent.glob("lib*.d.ts")) or GO.parent.glob("lib*.d.ts"): shutil.copy(f, d)
    shutil.copy(path, d / "tsc")
    with tempfile.TemporaryDirectory() as t:
        Path(t, "a.ts").write_text("export {}\n")
        if "bundled://" in subprocess.run([d / "tsc", "--listFilesOnly", "--types", "", "a.ts"], cwd=t, capture_output=True, text=True).stdout:
            sys.exit(f"real.py: {name} has the lib files inside, so its paths differ from Go's. Build it with --features noembed")
    return f"{name}: {path}, sha256 {hashlib.sha256((d / 'tsc').read_bytes()).hexdigest()[:12]}, {(d / 'tsc').stat().st_size} bytes"


def tsc(a, tool, c, box, argv):
    cmd = ["unshare", "-Urm", "sh", "-c", MOUNT, "sh", c.root, box, a.work / "bin" / tool, a.work / "tool", c.cwd, a.work / "tool/tsc", *argv]
    p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=ENV, start_new_session=True)
    try:
        out, err = p.communicate(timeout=TIMEOUT)
        rc = p.returncode if p.returncode >= 0 else f"signal {-p.returncode}"
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        (out, err), rc = p.communicate(), f"no end after {TIMEOUT} s"
    return rc, (out + (b"\n[stderr]\n" + err if err else b"")).decode("utf-8", "backslashreplace")


def steps(a, tool, c, mode, *extra):
    """Runs the steps of a mode (a name or a list of steps) in a new copy of the repo."""
    box = Path(tempfile.mkdtemp(dir=a.work / "tmp")); up, done = box / "up", []
    up.mkdir(); (box / "work").mkdir()
    try:
        for args in MODES[mode] if isinstance(mode, str) else mode:
            if args is EDIT:
                f = up / c.edit
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_bytes((c.root / c.edit).read_bytes() + EDIT_TEXT)
                continue
            argv = [*args.replace("@", str(c.root / ".real")).split(), *extra]
            rc, text = tsc(a, tool, c, box, ["-b", c.file, *argv[1:]] if argv[0] == "-b" else ["-p", c.file, *argv])
            counts = {}
            if re.search(r"^Instantiations: ", text, re.M):  # A config can have extendedDiagnostics too
                counts = {k: int(v) for k, v in re.findall(rf"^({'|'.join(COUNTS)}):\s+(\d+)$", text, re.M)}
                text = re.sub(r"^[A-Z][\w /]+:\s+[\d.]+[sK]?\n", "", text, flags=re.M)
            if "--singleThreaded" not in argv:  # Which thread reads a package.json first is chance, also in Go
                text = re.sub(r"^Found 'package.json' at '(.*)'\.$", r"File '\1' exists according to earlier cached lookups.", text, flags=re.M)
                text = re.sub(r"^(File '.*' does not exist) according to earlier cached lookups\.$", r"\1.", text, flags=re.M)
            if argv[0] == "-b":  # the clock, and the oldest output of a project (files of the same moment)
                text = re.sub(r"^\d\d:\d\d:\d\d [AP]M", "TIME", text, flags=re.M)
                text = re.sub(r"(is up to date because .* is older than output) '.*'", r"\1 FILE", text)
            files = {str(p.relative_to(up)): p.read_bytes() for p in sorted(up.rglob("*")) if p.is_file() and not p.is_symlink()}
            done.append(Step(rc, text, counts, files))
    finally:
        wipe(box)
    return done


def sums(run):
    """The sha256 of each written file in the place of its text."""
    return [dataclasses.replace(s, files={f: hashlib.sha256(b).hexdigest() for f, b in s.files.items()}) for s in run]


def golden(a, c): return a.work / "golden" / hashlib.sha256(a.bin["go"].read_bytes()).hexdigest()[:12] / f"{c.project}.{c.name}.json.gz"


def answers(a, c, mode):
    """The known answers of Go for a mode, with `sums`. The first one is the one to compare with."""
    if c.go is None:
        c.go, f = {}, golden(a, c)
        saved = json.loads(gzip.decompress(f.read_bytes())) if not a.no_golden and f.exists() else {"modes": {}}
        for m, (args, known) in saved["modes"].items():
            if saved["source"] == c.source and args == MODES.get(m): c.go[m] = [[Step(*s) for s in r] for r in known]
    if mode not in c.go: add_answer(c, mode, steps(a, "go", c, mode))
    return c.go[mode]


def add_answer(c, mode, run):
    known = c.go.setdefault(mode, [])
    if (r := sums(run)) not in known: known.append(r)


def save_answers(a, c):
    """Not an answer of a Go that was killed."""
    modes = {m: [MODES[m], [[dataclasses.astuple(s) for s in r] for r in known]] for m, known in c.go.items()
             if all(isinstance(s.rc, int) for r in known for s in r)}
    f = golden(a, c)
    f.parent.mkdir(parents=True, exist_ok=True)
    f.with_suffix(".new").write_bytes(gzip.compress(json.dumps({"source": c.source, "modes": modes}).encode(), 6))
    f.with_suffix(".new").rename(f)


def listed(a, c):
    """The files of the program, in the order of Go. A config with traceResolution prints more lines."""
    names = [n for n in answers(a, c, "files")[0][0].text.splitlines() if n and not n[0].isspace()]
    return [n for n in names if "/tool/lib" in n or (c.cwd / n).is_file()]


def pick_edit(c, names):
    """The first source file of the program: the files that it imports come before a file, so many files depend on it."""
    own = []
    for n in names:
        p = Path(os.path.normpath(c.cwd / n))
        if p.is_relative_to(c.root) and "node_modules" not in p.parts: own.append(str(p.relative_to(c.root)))
    ts = [p for p in own if re.search(r"\.[cm]?tsx?$", p) and not re.search(r"\.d\.([\w-]+\.)?[cm]?ts$", p)]
    return next(iter(ts or own), "")


def brief(go, ours, width=170):
    """The first difference of two texts, and how many lines differ."""
    x, y = go.splitlines(), ours.splitlines()
    i = next((i for i, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
    p, q = (t[i] if i < len(t) else "(no line)" for t in (x, y))
    at = max(0, len(os.path.commonprefix([p, q])) - 60)
    lost, new = (sum((collections.Counter(s) - collections.Counter(t)).values()) for s, t in ((x, y), (y, x)))
    return f"line {i + 1}, lines -{lost} +{new}\n      go:   {p[at:at + width]}\n      ours: {q[at:at + width]}"


def unsigned(s):
    """A step without the signatures in the build info of a noEmit project (`known` in the usage)."""
    def clean(data):
        if b'"fileInfos"' not in data or b'"affectedFilesPendingEmit"' not in data: return data
        return re.sub(rb'\{"version":("\w+"),"impliedNodeFormat":1\}', rb"\1", re.sub(rb',"signature":(?:"\w+"|false)', b"", data))
    return dataclasses.replace(s, files={f: clean(data) for f, data in s.files.items()})


def plain(run): return [dataclasses.replace(s, counts={}) for s in run]


def judge(a, c, tool, mode, label, runs, again, view=lambda r: r):
    """Compares runs of our tool with the answers of Go. Go runs again until it gave each of our answers, or for all of `again`."""
    known, seen = [view(r) for r in answers(a, c, mode)], [view(sums(r)) for r in runs]
    bad = [i for i, r in enumerate(seen) if r != known[0]]
    if not bad: return "same"
    first = None
    for extra in [[], *again]:
        if all(seen[i] in known for i in bad): break
        go = steps(a, "go", c, mode, *extra)
        first = first or go
        if all([unsigned(s) for s in runs[i]] == [unsigned(s) for s in go] for i in bad): return "known: signatures in the build info"
        if not extra: add_answer(c, mode, go)
        if (r := view(sums(go))) not in known: known.append(r)
    own = [r for i, r in enumerate(seen) if r not in seen[:i]]
    n = f"{len(bad)} of {len(runs)} runs, answers: go {len(known)}, ours {len(own)}"
    if all(seen[i] in known for i in bad): return f"go varies: {n}"
    if any([s.counts for s in r] != [s.counts for s in known[0]] for r in known) and all(plain(seen[i]) in [plain(x) for x in known] for i in bad): return f"go varies: only counts, {n}"
    r = next(runs[i] for i in bad if seen[i] not in known)
    k, (g, o) = next((k, (g, o)) for k, (g, o) in enumerate(zip(view(first), view(r))) if g != o)
    d = a.out / "diff" / c.id / f"{label}.{k + 1}"
    d.mkdir(parents=True, exist_ok=True)
    (d / "go.txt").write_text(g.text); (d / f"{tool}.txt").write_text(o.text)
    what = []
    if g.rc != o.rc: what.append(f"exit code: go {g.rc}, ours {o.rc}")
    if g.counts != o.counts: what.append("counts: " + ", ".join(f"{x} go {g.counts.get(x)} ours {o.counts.get(x)}" for x in COUNTS if g.counts.get(x) != o.counts.get(x)))
    if g.text != o.text: what.append("text: " + brief(g.text, o.text))
    names = [f for f in sorted(g.files | o.files) if g.files.get(f) != o.files.get(f)]
    for f in names[:50]:
        for side, r in (("go", g), (tool, o)):
            if f in r.files:
                (d / side / f).parent.mkdir(parents=True, exist_ok=True)
                (d / side / f).write_bytes(r.files[f])
    if names:
        x, y = (s.files.get(names[0], b"(no file)").decode("utf-8", "replace") for s in (g, o))
        what.append(f"{len(names)} of {len(g.files | o.files)} files, first {names[0]}: {brief(x, y)}")
    what = f"step {k + 1}: {n}\n    " + "\n    ".join(what)
    part, why = c.known.get(label.split(":")[-1], ("", ""))
    return f"known: {why}" if part and part in what else "DIFF " + what


def check(a, c, tools, log):
    """All modes of one config."""
    start = time.time()
    names = listed(a, c)
    c.edit = c.edit or pick_edit(c, [n for n in names if "/tool/lib" not in n])
    res = {"files": len(names), "edit": c.edit, "modes": {}}
    refs = re.search(r'"references":|"composite": true', answers(a, c, "config")[0][0].text)
    for mode in a.modes or MODES:
        if mode == "build" and not refs: continue
        if mode in c.skip or (EDIT in MODES[mode] and not c.edit):
            res["modes"][mode] = "skipped: " + c.skip.get(mode, "no source file to edit"); continue
        if a.command == "record": answers(a, c, mode); add_answer(c, mode, steps(a, "go", c, mode))
        go = answers(a, c, mode)[0]
        if mode == "default":
            codes = collections.Counter(re.findall(r"error (TS\d+)", go[0].text))
            res |= {"rc": go[0].rc, "errors": sum(codes.values()), "codes": dict(codes.most_common(4))}
            (a.out / "default" / f"{c.project}.{c.name}.txt").write_text(go[0].text)
        if mode in ("dts", "emit"): res[mode] = len(go[0].files)
        if mode == "one": res["counts"] = go[0].counts
        if a.command == "record": res["modes"][mode] = "same" if len(c.go[mode]) == 1 else f"go varies: answers {len(c.go[mode])}"
        for t in tools:
            tag = "" if len(tools) == 1 else f"{t}:"
            res["modes"][tag + mode] = judge(a, c, t, mode, tag + mode, [steps(a, t, c, mode) for _ in range(RUNS.get(mode, 1))], [[]] * AGAIN)
            if mode in FAST and not a.no_fast:  # The answer of --fast can also be one that Go gives with other threads
                again = [[]] * AGAIN + [["--singleThreaded"], *(["--checkers", str(n)] for n in (2, 3, 8, 16))]
                res["modes"][f"{tag}{mode}+fast"] = judge(a, c, t, mode, f"{tag}{mode}+fast", [steps(a, t, c, mode, "--fast") for _ in range(FAST[mode])], again, plain)
    if not a.no_golden: save_answers(a, c)
    states = res["modes"]
    good = [m for m, s in states.items() if s == "same"]
    line = f"{c.id:34} {res['files']:6} files {res.get('errors', '-'):>5} errors  exit {res.get('rc', '-')}  dts {res.get('dts', '-'):>4}  emit {res.get('emit', '-'):>4}  "
    line += f"same {len(good)} of {len(states)}  {time.time() - start:4.0f} s" + (f"  {res['codes']}" if res.get("codes") else "")
    if not res.get("counts", {"Instantiations": 1})["Instantiations"]: line += "  NO CHECK (Go stops before it)"
    line += "  known: " + ", ".join(k) if (k := [m for m, s in states.items() if s.startswith("known")]) else ""
    say("\n".join([line, *(f"  {m}: {s}" for m, s in states.items() if m not in good + k)]), log)
    return res


def run(a, configs):
    tools = a.bin
    head = [add_tool(a, n, p) for n, p in tools.items()]
    others = [t for t in tools if t != "go"] if a.command == "run" else []
    for d in ("diff", "default"): wipe(a.out / d)
    (a.out / "default").mkdir(parents=True)
    for d in ("tmp", "tool"): (a.work / d).mkdir(exist_ok=True)
    results = {}
    with (a.out / "report.txt").open("w") as log:
        say("\n".join(f"# {h}" for h in head) + f"\n# {time.strftime('%F %T %Z')}, {os.cpu_count()} CPUs, configs: {len(configs)}", log)
        with concurrent.futures.ThreadPoolExecutor(a.j) as pool:
            jobs = {pool.submit(check, a, c, others, log): c for c in configs}
            for j in concurrent.futures.as_completed(jobs):
                try: results[jobs[j].id] = j.result()
                except Exception as e: say(f"{jobs[j].id}: DIFF real.py failed: {e!r}", log); results[jobs[j].id] = {"modes": {"tool": f"DIFF {e!r}"}}
                (a.out / "results.json").write_text(json.dumps({"tools": head, "configs": results}, indent=1))
        states = [s for r in results.values() for s in r["modes"].values()]
        n = {k: sum(s.startswith(k) for s in states) for k in ("same", "go varies", "known", "DIFF", "skipped")}
        say(f"{'FAIL' if n['DIFF'] else 'PASS'} configs {len(results)}, compares {len(states)}: " + ", ".join(f"{k} {v}" for k, v in n.items()), log)
    return 1 if n["DIFF"] else 0


def probe(a, name):
    root = a.work / "repos" / name
    found = subprocess.run(["git", "ls-files", "*tsconfig*.json", "*jsconfig*.json"], cwd=root, capture_output=True, text=True).stdout.splitlines()
    def one(f):
        c = Config(name, f, root, (root / f).parent, Path(f).name)
        start = time.time()
        r = steps(a, "go", c, ["--noEmit --extendedDiagnostics"])[0]
        codes = collections.Counter(re.findall(r"error (TS\d+)", r.text))
        say(f"{r.counts.get('Files', 0):6} files {sum(codes.values()):6} errors {time.time() - start:6.1f} s  {name}: {f}  {dict(codes.most_common(4)) or ''}")
    with concurrent.futures.ThreadPoolExecutor(a.j) as pool: list(pool.map(one, found))


# ---- time ----------------------------------------------------------------------------------------------------------

def errors(out):
    """The place and the code of each error. The tools have their lib files in other folders."""
    found = re.findall(rb"^(?:(.+?)\((\d+),(\d+)\): )?error TS-?(\d+)", out, re.M)
    return {(re.sub(rb".*/(?=lib\.[\w.]+$)", b"", file), *rest) for file, *rest in found}


def time_flags(a, c):
    """No build info, so each run checks all. A composite project emits declarations also without `composite`."""
    if c.time: return c.time.split()
    composite = '"composite": true' in answers(a, c, "config")[0][0].text
    return ["--incremental", "false", *(["--composite", "false", "--declaration"] if composite else [])]


def timed(cmd, cwd, sink=subprocess.DEVNULL):
    t = time.perf_counter()
    p = subprocess.Popen(cmd, cwd=cwd, stdin=subprocess.DEVNULL, stdout=sink, stderr=subprocess.STDOUT, env=ENV)
    _, status, use = os.wait4(p.pid, 0)
    p.returncode = os.waitstatus_to_exitcode(status)
    return {"wall": time.perf_counter() - t, "cpu": use.ru_utime + use.ru_stime, "rss": use.ru_maxrss * 1024, "rc": p.returncode}


def time_all(a, configs):
    tools = {}
    for n, p in a.bin.items():
        add_tool(a, n, p)
        tools[n] = [a.work / "bin" / n / "tsc"]
        if n != "go": tools[n + "-fast"] = [*tools[n], "--fast"]
    tools |= RIVALS
    for d in ("tmp", "tool"): (a.work / d).mkdir(exist_ok=True)
    a.out.mkdir(parents=True, exist_ok=True)
    while not a.force and os.getloadavg()[0] > 1.5: say(f"the box is not idle: load {os.getloadavg()[0]:.1f}"); time.sleep(20)
    res, names, ours, slow = {}, list(tools), next(n for n in tools if n.endswith("-fast")), {True: [], False: []}
    with (a.out / "time.txt").open("w") as log:
        say(f"# {time.strftime('%F %T %Z')}, {os.cpu_count()} CPUs. Median wall time in s of {a.runs} interleaved runs, --noEmit. `!`: other errors than Go.\n"
            f"# Last: the fastest rival (one with the errors of Go, if there is one), and its time / {ours}", log)
        say(f"{'':34} {'files':>6} " + " ".join(f"{n:>10}" for n in names), log)
        for c in (c for c in configs if c.time is not False):
            flags = ["-p", c.file, "--noEmit", *time_flags(a, c)]
            def cmd(t): return [*tools[t], *flags, *([] if t == "bun" else ["--pretty", "false"])]
            r, seen = {t: [] for t in names}, {}
            for t in names:
                with tempfile.TemporaryFile() as f:
                    rc = timed(cmd(t), c.cwd, f)["rc"]
                    f.seek(0); seen[t] = {rc if rc not in (0, 1, 2) else "", *errors(f.read())}
            for i in range(a.runs):
                for j in range(len(names)):
                    t = names[(i + j) % len(names)]
                    r[t].append(timed(cmd(t), c.cwd))
            mid = {t: sorted(x["wall"] for x in r[t])[a.runs // 2] for t in names}
            files = len(listed(a, c))
            right = [t for t in RIVALS if seen[t] == seen["go"]]
            rival = min(right or RIVALS, key=mid.get)
            ratio, note = mid[rival] / mid[ours], ""
            if ratio < 1:
                note += "  RIVAL IS FASTER" + ("" if right else ", but not with the errors of Go")
                slow[bool(right)].append(c.id)
            if mid[ours] > mid[ours.removesuffix("-fast")] * 1.05: note += "  --fast is slower than the default"
            if any(e and not e[0] for e in seen["go"] - errors(answers(a, c, "default")[0][0].text.encode())): note += "  a flag gives an option error: no check"
            res[c.id] = {"files": files, "median": mid, "runs": r, "same": {t: seen[t] == seen["go"] for t in names}}
            say(f"{c.id:34} {files:6} " + " ".join(f"{mid[t]:9.3f}{' ' if seen[t] == seen['go'] else '!'}" for t in names) + f"  {rival} x{ratio:.2f}{note}", log)
            (a.out / "time.json").write_text(json.dumps(res))
        say(f"# {len(res)} configs. A rival with the errors of Go is faster in {len(slow[True])}: {' '.join(slow[True])}\n"
            f"# A rival with other errors is faster in {len(slow[False])}: {' '.join(slow[False])}\n# load at the end: {os.getloadavg()[0]:.1f}", log)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, usage=argparse.SUPPRESS)
    ap.add_argument("command", choices=["prepare", "save", "record", "run", "time", "list", "probe"])
    ap.add_argument("names", nargs="*")
    ap.add_argument("--list", action="append"); ap.add_argument("--work", type=Path, default=Path.home() / "real")
    ap.add_argument("--bin", action="append", default=[]); ap.add_argument("--out"); ap.add_argument("-j", type=int, default=3)
    ap.add_argument("--modes", type=lambda s: s.split(",")); ap.add_argument("--runs", type=int, default=5); ap.add_argument("--force", action="store_true")
    ap.add_argument("--env", action="append", default=[]); ap.add_argument("--no-fast", action="store_true"); ap.add_argument("--no-golden", action="store_true")
    a = ap.parse_intermixed_args()
    ENV.update(e.split("=", 1) for e in a.env)
    a.list = [Path(f).resolve() for f in a.list or [Path(__file__).with_name("real.json")]]
    a.work = a.work.resolve()
    a.out = a.work / "out" / (a.out or a.list[0].stem)
    a.bin = {"go": GO} | {n: Path(p).resolve() for n, p in (b.split("=", 1) for b in a.bin)}
    if a.command in ("run", "time") and list(a.bin) == ["go"]: a.bin["ours"] = a.work / "ship/tsc"
    if bad := [m for m in a.modes or [] if m not in MODES]: sys.exit(f"real.py: no mode {' '.join(bad)}. The modes: {' '.join(MODES)}")
    projects, configs = load(a)
    if a.command != "list": wait_for_disk(a)
    if a.command == "list":
        for c in configs: print(f"{c.id:34} {projects[c.project]['commit'][:10]} {(c.cwd / c.file).relative_to(c.root)}")
    elif a.command == "prepare":
        for d in ("repos", "stamps", "logs"): (a.work / d).mkdir(parents=True, exist_ok=True)
        with concurrent.futures.ThreadPoolExecutor(a.j) as pool:
            lines = list(pool.map(lambda n: (r := prepare(a, n, projects[n]), say(r))[0], projects))
        lines += [f"FAILED {c.id}: no file {c.cwd / c.file}" for c in configs if not (c.cwd / c.file).exists()]
        sys.exit("\n".join(x for x in lines if x.startswith("FAILED")) or 0)
    elif a.command == "save":
        for n in projects: print(save(a, n), flush=True)
        wipe(a.work / "store")
    elif a.command in ("run", "record"): sys.exit(run(a, configs))
    elif a.command == "probe":
        add_tool(a, "go", a.bin["go"])
        for d in ("tmp", "tool"): (a.work / d).mkdir(exist_ok=True)
        for n in projects: probe(a, n)
    else: time_all(a, configs)


main()
