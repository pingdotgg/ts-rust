#!/usr/bin/env python3
"""run.py: the stages of gate-rest.sh. It runs on a Boat box from the snapshot <prefix>-gate72 (setup.sh makes it).

usage: run.py --bin NAME=DIR [--bin NAME=DIR...] [--stages typesyms,build,editor] [--out DIR] [--no-fast] [-j N] [TEXT...]
       run.py --golden     writes the answers of Go for the stage typesyms again (setup.sh does it)

DIR holds `tsc`, and `goport_typesyms` for the stage typesyms. A tsc without embedded lib files is compared with the
tsc of npm typescript@7.2.0-dev.20261208.1, one with embedded lib files with a Go build of the same commit. TEXT: only the items
that contain one of these texts. Each build runs in the default mode and in fast mode (NAME+fast): `--fast` in the
stage build, GOPORT_FAST=1 in typesyms and editor.

One line for each item: MATCH or DIFF, the item, what each build gave, and the folder with the outputs: go/ and one
folder for each build that differs. A remark after "equal" says when a build is equal only by a rule of the stage. Then
the totals, and what each build loses against the build with the name main. Last line: PASS or FAIL (exit code 1).
"""
import argparse, concurrent.futures, dataclasses, hashlib, json, os, re, shutil, signal, stat, subprocess, sys, tempfile, threading
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
WORK = Path.home() / "gate"
REPOS = WORK / "repos"  # one read-only mount for each repo
TOOL = WORK / "tool"  # each build is mounted here, so that all paths in the outputs are equal
FAST = "+fast"
# $1 repo, $2 folder of the written files, $3 folder of the build, $4 TOOL, $5 cwd, then the command
MOUNT = ('mount -t overlay overlay -o "lowerdir=$1,upperdir=$2/up,workdir=$2/work,userxattr" "$1" && mount --bind "$3" "$4" '
         '&& cd "$5" && shift 5 && exec "$@"')
lock = threading.Lock()


@dataclasses.dataclass(frozen=True)
class Build:
    name: str
    dir: Path
    fast: bool
    go: Path  # the Go build with the lib files in the same place


@dataclasses.dataclass
class Result:  # What one run gave. Two results are equal when all of it is equal
    rc: object
    text: str
    files: dict  # path -> hash of the content
    touched: list  # the files that the run wrote, also with the same content


class Box:
    """A copy-on-write copy of a repo: only the written files are in it."""

    def __init__(self, repo, go, like=None):
        self.repo, self.go, self.dir = REPOS / repo, go, Path(tempfile.mkdtemp(dir=WORK / "tmp"))
        self.up, self.seen = self.dir / "up", like.seen if like else {}
        if like: subprocess.run(["cp", "-a", like.up, self.up], check=True)
        else: self.up.mkdir()
        (self.dir / "work").mkdir()

    def read(self, file):
        return next(p for p in (self.up / file, self.repo / file) if p.exists()).read_text()

    def write(self, file, text):
        (self.up / file).parent.mkdir(parents=True, exist_ok=True)
        (self.up / file).unlink(missing_ok=True)  # it can be the mark of a deleted file
        (self.up / file).write_text(text)

    def remove(self, file):
        (self.up / file).parent.mkdir(parents=True, exist_ok=True)
        (self.up / file).unlink(missing_ok=True)
        if (self.repo / file).exists(): os.mknod(self.up / file, stat.S_IFCHR)  # how an overlay marks a deleted file

    def run(self, tool, argv, cwd="", env=(), timeout=1800):
        cmd = ["unshare", "-Urm", "sh", "-c", MOUNT, "sh", self.repo, self.dir, tool, TOOL, self.repo / cwd, *argv]
        p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
                             env={"PATH": os.environ["PATH"], "HOME": os.environ["HOME"], "LANG": "C.UTF-8", **dict(env)})
        try: out, err = p.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            p.communicate()
            return "timeout", ""
        return p.returncode, (out + (b"\n[stderr]\n" + err if err else b"")).decode("utf-8", "backslashreplace")

    def files(self):
        """Path -> (hash, time) of the written files. A deleted file of the repo is in it too."""
        res = {}
        for p in self.up.rglob("*"):
            info, name = p.lstat(), str(p.relative_to(self.up))
            if stat.S_ISCHR(info.st_mode): res[name] = "deleted", 0
            elif stat.S_ISREG(info.st_mode):
                old = self.seen.get(name, ("", 0))
                res[name] = old if old[1] == info.st_mtime_ns else (hashlib.sha256(p.read_bytes()).hexdigest(), info.st_mtime_ns)
        self.seen = res
        return res

    def drop(self):
        subprocess.run(["chmod", "-R", "u+rwX", self.dir], stderr=subprocess.DEVNULL)  # overlay makes a folder of mode 0
        shutil.rmtree(self.dir)


# ---- the report ------------------------------------------------------------------------------------------------------

class Report:
    def __init__(self, out):
        self.out, self.rows, self.log = out, {}, open(out / "report.txt", "w")

    def say(self, line):
        with lock:
            print(line, flush=True)
            self.log.write(line + "\n"); self.log.flush()

    def item(self, item, results, note=""):
        """results: build -> "" for a match, else what differs. A match with a remark starts with "="."""
        bad = {b: r for b, r in results.items() if r and r[0] != "="}
        good = [b for b in results if b not in bad]
        self.rows[item] = {b: "DIFF " + r if b in bad else ("MATCH " + r[2:]).strip() for b, r in results.items()}
        same = lambda some: {r: " ".join(b for b in some if results[b] == r) for r in dict.fromkeys(results[b] for b in some)}
        notes = "".join(f"  ({names}: {r[2:]})" for r, names in same([b for b in good if results[b]]).items()) + (note and f"  ({note})")
        self.say(f"{'DIFF ' if bad else 'MATCH'} {item:36} {self.out / item}  equal: {' '.join(good) or '-'}{notes}"
                 + "".join(f"\n      {names}: {r}" for r, names in same(bad).items()))

    def save(self, item, name, result, box=None, files=()):
        """Writes the text of a result, and these files of its box."""
        d = self.out / item / name
        d.mkdir(parents=True, exist_ok=True)
        (d / "output.txt").write_text(f"{result.text}\n[exit {result.rc}]\n")
        for f in files:
            if (box.up / f).is_file():
                (d / "files" / f).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(box.up / f, d / "files" / f)

    def end(self):
        """Prints the totals. A loss: main is equal to Go in this item and mode, and the build is not. A build that is
        equal only by the known rule of a stage loses too when main is equal without it."""
        (self.out / "results.json").write_text(json.dumps(self.rows, indent=1))
        wrong = lambda row, b: row.get(b, "").startswith(("DIFF", "MATCH known"))
        names = list(dict.fromkeys(b for row in self.rows.values() for b in row))
        for b in names:
            all_, bad = [i for i, row in self.rows.items() if b in row], [i for i, row in self.rows.items() if row.get(b, "").startswith("DIFF")]
            line = f"{b}: {len(all_) - len(bad)} of {len(all_)} items equal to Go" + (f", {len(bad)} differ" if bad else "")
            main = "main" + (FAST if b.endswith(FAST) else "")
            if main in names and b != main:
                lost = [i for i in all_ if wrong(self.rows[i], b) and main in self.rows[i] and not wrong(self.rows[i], main)]
                line += f", lost against {main}: {len(lost)}" + "".join(f"\n      {i}" for i in lost)
            self.say(line)
        bad = any(r.startswith("DIFF") for row in self.rows.values() for r in row.values())
        self.say("FAIL" if bad else "PASS")
        return int(bad)


def first_difference(go, ours, width=180):
    x, y = go.splitlines(), ours.splitlines()
    i = next((i for i, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
    p, q = (t[i] if i < len(t) else "(no line)" for t in (x, y))
    at = max(0, len(os.path.commonprefix([p, q])) - 60)
    return f"line {i + 1}: go `{p[at:at + width]}` ours `{q[at:at + width]}`"


def difference(go, ours, go_box, box):
    """What differs between two results in one line, and the names of the files that differ."""
    what, names = [], [f for f in sorted(go.files | ours.files) if go.files.get(f) != ours.files.get(f)]
    if go.rc != ours.rc: what.append(f"exit code: go {go.rc}, ours {ours.rc}")
    if go.text != ours.text: what.append("text, " + first_difference(go.text, ours.text))
    if names:
        x, y = ((b.up / names[0]).read_text(errors="replace") if (b.up / names[0]).is_file() else "(no file)" for b in (go_box, box))
        what.append(f"{len(names)} files, {names[0]}, " + first_difference(x, y))
    if go.touched != ours.touched:
        x, y = set(go.touched), set(ours.touched)
        what.append(f"written files: only go {len(x - y)} {sorted(x - y)[:2]}, only ours {len(y - x)} {sorted(y - x)[:2]}")
    return "; ".join(what), names


# ---- main ------------------------------------------------------------------------------------------------------------

def write_mini():
    """The repo of mini.txt."""
    shutil.rmtree(REPOS / "mini", ignore_errors=True)
    for path, text in re.findall(r"^-- (\S+) --\n(.*?)(?=^-- |\Z)", (HERE / "mini.txt").read_text(), re.M | re.S):
        (REPOS / "mini" / path).parent.mkdir(parents=True, exist_ok=True)
        (REPOS / "mini" / path).write_bytes(text.replace("{BOM}", "\ufeff").replace("{CR}", "\r").encode())
    link = REPOS / "mini/node_modules/@mini/core"
    link.parent.mkdir(parents=True, exist_ok=True)
    link.symlink_to("../../core")


def lib_kind(tool):
    """`files` when the tsc in this folder reads its lib files from the folder, else `embed`."""
    with tempfile.TemporaryDirectory() as d:
        Path(d, "a.ts").write_text("export {}\n")
        out = subprocess.run([tool / "tsc", "--listFilesOnly", "--types", "", "a.ts"], cwd=d, capture_output=True, text=True).stdout
    return "embed" if "bundled://" in out else "files"


def add_builds(bins, fast):
    builds = []
    for spec in bins:
        name, _, path = spec.partition("=")
        src, kind = Path(path), "embed"
        dest = WORK / "bin" / name
        shutil.rmtree(dest, ignore_errors=True)
        dest.mkdir(parents=True)
        for f in (WORK / "go/files").glob("lib*.d.ts"): os.link(f, dest / f.name)
        for f in ("tsc", "goport_typesyms"):
            if (src / f).exists(): shutil.copy(src / f, dest / f)
        kind = lib_kind(dest)
        print(f"{name}: {src}, lib files: {kind}, sha256 {hashlib.sha256((dest / 'tsc').read_bytes()).hexdigest()[:12]}", flush=True)
        builds += [Build(name + (FAST if on else ""), dest, on, WORK / "go" / kind) for on in ([False, True] if fast else [False])]
    return builds


def main():
    ap = argparse.ArgumentParser(usage=__doc__.split("\n\n")[1], add_help=False)
    ap.add_argument("--bin", action="append", default=[])
    ap.add_argument("--golden", action="store_true")
    ap.add_argument("--stages", default="typesyms,build,editor")
    ap.add_argument("--out", type=Path, default=WORK / "out/run")
    ap.add_argument("--no-fast", action="store_true")
    ap.add_argument("-j", type=int, default=6)
    ap.add_argument("texts", nargs="*")
    a = ap.parse_args()
    if not a.bin and not a.golden: ap.error("give --bin NAME=DIR")
    shutil.rmtree(a.out, ignore_errors=True)
    for d in (a.out, WORK / "tmp", TOOL): d.mkdir(parents=True, exist_ok=True)
    for image in (WORK / "img").glob("*.sqfs"):
        (REPOS / image.stem).mkdir(parents=True, exist_ok=True)
        if not os.path.ismount(REPOS / image.stem):
            subprocess.run(["sudo", "mount", "-o", "loop,ro", "-t", "squashfs", image, REPOS / image.stem], check=True)
    write_mini()
    pool = concurrent.futures.ThreadPoolExecutor(256)
    if a.golden: return __import__("typesyms_stage").golden(sys.modules[__name__], pool)
    report, builds = Report(a.out), add_builds(a.bin, not a.no_fast)
    wanted = lambda item: not a.texts or any(t in item for t in a.texts)
    run = lambda stage: __import__(stage + "_stage").run(sys.modules[__name__], report, builds, wanted, pool, a.j)
    stages = a.stages.split(",")
    if "typesyms" in stages: run("typesyms")  # alone, because it takes up to 25 GB of memory
    with concurrent.futures.ThreadPoolExecutor(2) as both: list(both.map(run, [s for s in stages if s != "typesyms"]))
    sys.exit(report.end())


if __name__ == "__main__":
    sys.modules["run"] = sys.modules[__name__]
    main()
