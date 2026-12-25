#!/usr/bin/env python3
"""A stress test: real files of T3 Code with many small mistakes in them, our binary against the reference.

Usage: mutate.py BINARY [--seed N] [--rounds N] [--edits N] [--mode all|hub|dense|staged|config|files|odd|syntax|effect|types] [--tree ROOT] [--out DIR]
                        [--cases N] [--seconds N] [--cpus A,B] [--repeat N]
       mutate.py --summary [--out DIR]    the counts of all rounds in DIR, by kind of difference
       mutate.py --restore [--tree ROOT]  takes back what a killed run left in the tree
       mutate.py --replay CASE BINARY     makes the edits of a case (<out>/cases/*.json) again, runs all sides on its file, prints the frames

A round takes N random edits (default 800; mutations.py has the kinds) in files of the captured request (`expected/request.txt`), runs
the reference tsrs and BINARY on the whole request, and compares the frames of each file. The same seed gives the same edits.
`staged` gives both only 60 files, as a commit does: half of them have edits. `config` also breaks some tsconfig.json and package.json
files and deletes some files. `files` copies and moves files: beside another one with the same name, into another package, out of each tsconfig.json.
`dense` puts 30 edits into each of its files. `odd` takes JavaScript files and files that no tsconfig.json has.
Modes: `all` (default) spreads the edits over all packages; `hub` makes few edits (default 25) in files that many others import;
`syntax` breaks brackets and words; `effect` and `types` only take edits of that kind.

A file with other frames goes to the Go tsc with the rules of Effect 0.76.2 at our pin (pin.py) and to a second run of the binaries
with only these files. Then each difference has a verdict:
  MISSED    the reference and Go have the frame, BINARY does not. The judge of the 7 rules that Go does not have is $TSRS_NEW, a newer tsrs
  INVENTED  only BINARY has the frame
  version   BINARY has what Go has at our pin, and the reference has what Go has at 7.1.0-beta
  newer     a finding of an Effect rule that the reference does not have, and tsrs of $TSRS_NEW has it. The rules of Effect 0.80.0 keep the
            relation errors of a file that another file's check finds first (crates/ts_goport/src/effect/PORTING.md), as BINARY does
  reference BINARY has what Go has, and the reference has something that no Go has. For a finding on a relation error: Go has it when it
            checks the file first
  order     as MISSED or INVENTED, but BINARY is right when it gets only this file
  split     not a verdict above, and with one checker for the program both sides say the same. After a circular type
            (TS7022) what a checker reports depends on the files that it has checked before, in Go too
For each new kind of difference the edits are taken away one by one until the difference goes (--cases N: for the first N of each kind,
default 2; --seconds N: at most this long for one case, default 240). The case is in <out>/cases, as JSON and as text.

--repeat N runs BINARY N more times in each round, on 2, 4, 16 and 8 CPUs in turn: the bytes must be the same.

ROOT: a checkout of its own, as README.md says for t3code-seed (default: $T3CODE_MUT, else ~/.cache/ts-rust-t3tsrs/t3code-mut).
DIR: default ~/.cache/ts-rust-t3tsrs/mut. One run of the tree takes 15 to 40 s, and 3 to 5 GB for each binary.
Exit code: 0 = no MISSED and no INVENTED.
"""
import argparse
import collections
import concurrent.futures
import difflib
import fcntl
import glob
import json
import os
import posixpath
import random
import re
import subprocess
import sys
import time

import cmpframes
import mutations
import pin
import remap
import seeds
import verify

CACHE = "~/.cache/ts-rust-t3tsrs"
MODES = {
    "all": {"ts": 45, "jsx": 12, "effect": 42, "syntax": 1},
    "hub": {"ts": 60, "effect": 40},
    "syntax": {"syntax": 60, "ts": 20, "effect": 20},
    "effect": {"effect": 100},
    "types": {"ts": 80, "jsx": 20},
    "staged": {"ts": 45, "jsx": 12, "effect": 40, "syntax": 3},
    "config": {"ts": 60, "jsx": 10, "effect": 30},
    "dense": {"ts": 45, "jsx": 12, "effect": 43},
    "files": {"ts": 60, "jsx": 10, "effect": 30},
    "odd": {"ts": 58, "effect": 40, "syntax": 2},
}
DELETE, NEW = "delete-file", "new-file"
HUB = 25  # A file with more importers than this is a hub.


class Tree:
    """The checkout and what is changed in it."""

    def __init__(self, root):
        self.root, self.clean, self.changed = root, {}, {}
        self.configs = remap.Configs()

    def path(self, path):
        return os.path.join(self.root, path)

    def text(self, path):
        """The text of T3 Code, without edits. None: T3 Code does not have the file."""
        if path not in self.clean and not os.path.exists(self.path(path)):
            self.clean[path] = None
        if path not in self.clean:
            with open(self.path(path), encoding="utf-8", newline="") as file:
                self.clean[path] = file.read()
        return self.clean[path]

    def set(self, edits):
        """Puts exactly these edits into the tree. edits: [(path, kind, changes)]"""
        by_path = collections.defaultdict(list)
        for path, kind, changes in edits:
            by_path[path].append((kind, changes))
            if kind == NEW and path not in self.configs.files:
                try:
                    self.configs.files[path] = self.configs.neighbour(path)
                except IndexError:  # No file of this kind near it.
                    self.configs.files[path] = self.configs.neighbour("scripts/lib/a.ts")
        deleted = lambda some: any(kind == DELETE for kind, _ in some)
        want = {path: None if deleted(some) else mutations.apply(self.text(path) or "", some) for path, some in by_path.items()}
        for path in self.changed.keys() | want.keys():
            text = want.get(path, self.text(path))
            if text == self.changed.get(path, self.text(path)):
                continue
            if text is not None:
                seeds.write(self.path(path), text)
            else:
                os.remove(self.path(path))
                if not os.listdir(os.path.dirname(self.path(path))):
                    os.rmdir(os.path.dirname(self.path(path)))
        self.changed = want

    def now(self, path):
        """The text with the edits, or None."""
        return self.changed.get(path, self.text(path))

    def importers(self):
        """path -> how many files import it, from the text of the imports."""
        packages, count = {}, collections.Counter()
        for path in glob.glob("*/*/package.json", root_dir=self.root):
            package = json.load(open(self.path(path), encoding="utf-8"))
            for name, target in (package.get("exports") or {}).items() if isinstance(package.get("exports"), dict) else ():
                while isinstance(target, dict):
                    target = target.get("types") or next(iter(target.values()))
                packages[posixpath.normpath(f"{package.get('name')}/{name}")] = posixpath.normpath(f"{posixpath.dirname(path)}/{target}")
        for path in self.configs.files:
            for name in set(re.findall(r"""\bfrom ["']([^"']+)["']""", self.text(path))):
                if name.startswith("."):
                    count[posixpath.normpath(f"{posixpath.dirname(path)}/{name}")] += 1
                elif name.startswith("~/"):
                    base = "/".join(path.split("/")[:2]) + "/src/" + name[2:]
                    for end in ("", ".ts", ".tsx"):
                        count[base + end] += 1
                elif name in packages:
                    count[packages[name]] += 1
        return count

    def request(self, files):
        return self.configs.request(self.root, {path: self.configs.files[path] for path in files if self.now(path) is not None})


def new_files(tree, files, rng, count):
    """Edits that copy or move a file. The request asks for the new file too."""
    edits = []
    for path in rng.sample(files, count):
        folder, name = os.path.split(path)
        stem, end = name.split(".", 1)
        other = os.path.dirname(rng.choice(files))
        new = rng.choice(
            [
                f"{folder}/{stem}.{'tsx' if end == 'ts' else 'ts'}",
                f"{folder}/{stem}.d.ts",
                f"{folder}/{stem}.js",
                f"{folder}/{stem}.mts",
                f"{folder}/{stem}Copy.{end}",
                f"{folder}/{stem}/index.ts",
                f"{folder}/{stem.swapcase()}.{end}",
                f"{other}/{name}",
                f"{other}/{name}",
                "/".join(path.split("/")[:2]) + f"/{name}",
                f"lintMut{stem}.{end}",
            ]
        )
        if tree.text(new) is not None or any(new == edit[0] for edit in edits):
            continue
        edits.append((new, NEW, [(0, 0, tree.text(path))]))
        if rng.random() < 0.3:
            edits.append((path, DELETE, []))
    return edits


def choose(tree, importers, rng, mode, count):
    """`count` edits: mostly one or two in a file, over all packages."""
    files = [p for p in sorted(tree.configs.files) if tree.text(p) is not None and os.path.realpath(tree.path(p)) == tree.path(p)]
    groups = collections.defaultdict(list)
    for path in files:
        odd = not path.endswith((".ts", ".tsx")) or os.path.basename(path).startswith("vite.") or path.count("/") < 3
        if (mode != "hub" or importers[path] > HUB or path.endswith(".d.ts")) and (mode != "odd" or odd):
            groups["/".join(path.split("/")[:2])].append(path)
    names, weights = list(groups), [len(paths) ** 0.6 for paths in groups.values()]
    edits, used = [], set()
    if mode == "config":
        found = [path for of in ("apps", "packages", "infra") for path in glob.glob(f"{of}/*/tsconfig.json", root_dir=tree.root)]
        found += ["tsconfig.base.json"] + glob.glob("scripts/tsconfig.json", root_dir=tree.root)
        found += [path for path in glob.glob("packages/*/package.json", root_dir=tree.root)] if rng.random() < 0.5 else []
        for path in rng.sample(sorted(found), 7):
            used.add(path)
            edits += [(path, kind, changes) for kind, changes in mutations.make(rng, tree.text(path), {"json": 1}, 1)]
        for path in rng.sample(files, 12):
            used.add(path)
            edits.append((path, DELETE, []))
    if mode == "files":
        edits = new_files(tree, [path for path in files if path.endswith((".ts", ".tsx"))], rng, 60)
        used = {edit[0] for edit in edits}
    while len(edits) < count:
        path = rng.choice(groups[rng.choices(names, weights)[0]])
        if path in used or mode != "hub" and importers[path] > HUB and rng.random() < 0.95:
            continue
        used.add(path)
        shares = dict(MODES[mode])
        if not path.endswith("x"):
            shares.pop("jsx", None)
        if "effect" in shares and "effect" not in tree.text(path):
            if len(shares) == 1:
                continue
            del shares["effect"]
        number = min(30 if mode == "dense" else rng.choice((1, 1, 1, 2, 2, 3, 5)), count - len(edits))
        edits += [(path, kind, changes) for kind, changes in mutations.make(rng, tree.text(path), shares, number)]
    return edits


class Sides:
    """The binaries."""

    def __init__(self, tree, args):
        self.tree, self.cpus = tree, args.cpus.split(",")
        self.reference, self.ours = os.path.join(tree.root, pin.TSRS), args.binary
        self.new = os.environ.get("TSRS_NEW")

    def is_stable(self, files, repeat, log):
        """More runs of ours, on other numbers of CPUs."""
        body, first = self.tree.request(files), None
        for turn in range(repeat + 1):
            cpus = ("0-7", "0-1", "0-3", "0-15")[turn % 4]
            done = subprocess.run(["timeout", "300", "taskset", "-c", cpus, self.ours, "--lint", "headless"], input=body, capture_output=True, cwd=self.tree.root)
            first = first or done.stdout
            if done.stdout != first or done.returncode or done.stderr:
                log(f"  UNSTABLE: run {turn} on CPUs {cpus}, exit code {done.returncode} {done.stderr[-300:]}")
                return False
        return True

    def run(self, binary, body, cpus):
        """(frames by file, seconds, what is wrong or None)"""
        start = time.time()
        command = ["timeout", "300", "taskset", "-c", cpus, binary, "--lint", "headless"]
        done = subprocess.run(command, input=body, capture_output=True, cwd=self.tree.root)
        wrong = f"exit code {done.returncode}, stderr: {done.stderr[-600:].decode(errors='replace')}" if done.returncode or done.stderr else None
        try:
            frames = cmpframes.decode(done.stdout, self.tree.root)
        except cmpframes.Broken as error:
            frames, wrong = collections.Counter(), f"{error} {wrong or ''}"
        return cmpframes.by_file(frames), time.time() - start, wrong

    def both(self, files):
        """The answers of the reference and of ours."""
        body = self.tree.request(files)
        with concurrent.futures.ThreadPoolExecutor() as pool:
            one = pool.submit(self.run, self.reference, body, self.cpus[0])
            two = pool.submit(self.run, self.ours, body, self.cpus[-1])
            return one.result(), two.result()

    def go(self, files, version=pin.PIN):
        """What Go says about each file, or None when its language server fails. Go does not have the 7 other rules."""
        rules = {path: set(self.tree.configs.lists[self.tree.configs.files[path]]) for path in files}
        schema = json.load(open(self.tree.path("node_modules/@effect/tsgo/schema.json"), encoding="utf-8"))["definitions"]
        undo = pin.turn_on(self.tree.root, schema["effectLanguageServicePluginDiagnosticSeverityDefinition"]["properties"])
        out, server = {}, None
        try:
            for path in sorted(files):
                try:
                    server = server or pin.Server(self.tree.root, version)
                    out[path] = pin.frames_of(server, path, rules[path])
                except (AssertionError, OSError, ValueError, KeyError, IndexError) as error:
                    print(f"  Go gives no answer for {path}: {str(error)[:200]}")
                    out[path] = None
                    if server:
                        server.process.kill()
                    server = None
        finally:
            if server:
                server.process.kill()
                server.process.wait()
            undo()
        return out


def is_effect(frame):
    return frame.get("rule", "").startswith("effecttsgo/")


def one_checker(tree, path):
    """An edit of the tsconfig.json of `path`: the program gets one checker."""
    folder = os.path.dirname(path)
    while folder and tree.now(f"{folder}/tsconfig.json") is None:
        folder = os.path.dirname(folder)
    config = f"{folder}/tsconfig.json"
    at = (tree.text(config) or "").find('"compilerOptions": {') if folder and config not in tree.changed else -1
    return (config, "one-checker", [(at + 20, at + 20, ' "checkers": 1,')]) if at >= 0 else None


def same_with_one_checker(sides, edits, files, path, kind):
    """True when the difference of `kind` in the file `path` is not there with one checker."""
    config = one_checker(sides.tree, path)
    if not config:
        return False
    folder = "/".join(path.split("/")[:2]) + "/" if path.count("/") > 1 and not path.startswith("scripts/") else "scripts/"
    sides.tree.set([*edits, config])
    (old, _, _), (ours, _, _) = sides.both([file for file in files if file.startswith(folder)])
    sides.tree.set(edits)
    empty = collections.Counter()
    old, ours = old.get(path, empty), ours.get(path, empty)
    return bool(old or ours) and all(name_of(a, b) != kind for a, b in pairs(*without(old, ours)))


def pairs(only_old, only_ours):
    """[(frame or None, frame or None)]: the frames of both sides at one place go together."""
    out, rest = [], [json.loads(text) for text in only_ours.elements()]
    for text in only_old.elements():
        frame, best = json.loads(text), None
        for other in rest:
            same = (other["kind"] == frame["kind"], cmpframes.rule_of(json.dumps(other)) == cmpframes.rule_of(text), other.get("range") == frame.get("range"))
            near = other.get("range", {}).get("pos") == frame.get("range", {}).get("pos")
            if same[0] and (same[2] or near) and (frame["kind"] == 1 or same[1]) and (best is None or same > best[0]):
                best = same, other
        if best:
            rest.remove(best[1])
        out.append((frame, best and best[1]))
    return out + [(None, frame) for frame in rest]


def name_of(old, ours):
    """The kind of a difference, for the table."""
    rule = lambda frame: cmpframes.rule_of(json.dumps(frame)) if frame else "-"
    if old and ours and rule(old) == rule(ours):
        what = "another range" if old.get("range") != ours.get("range") else "another text" if old["message"] != ours["message"] else "other labels"
        return f"{rule(old)}: {what}"
    return f"{rule(old)} | {rule(ours)}"


def has(frames, frame):
    return cmpframes.canonical(frame) in frames


def verdict(old, ours, go, beta, new, small_ours):
    """old, ours: the frames of the pair. go, beta, new, small_ours: all frames that these have for the file, or None."""
    frame = old or ours
    judge = go if frame["kind"] == 1 or is_effect(frame) else new
    if judge is None:
        return "no judge"
    if is_effect(frame) and new is not None and not old and has(new, ours):
        return "newer"
    if (not old or not has(judge, old)) and (not ours or has(judge, ours)):
        return "version" if beta and (not old or has(beta, old)) and (not ours or not has(beta, ours)) else "reference"
    bad = "MISSED" if old and has(judge, old) else "INVENTED" if ours else "only the reference"
    if bad != "only the reference" and small_ours is not None and (not old or has(small_ours, old)) and (not ours or not has(small_ours, ours)):
        return f"order, {bad}"
    return bad


def without(old, ours):
    return old - ours, ours - old


def compare(sides, edits, files, whole, log):
    """All differences between the reference and ours: ([record], numbers for the log)."""
    (old, old_time, old_wrong), (ours, our_time, our_wrong) = sides.both(files)
    known = cmpframes.by_file(cmpframes.load(os.path.join(verify.EXPECTED, "captured.pin.txt"), "-"))
    ours = {path: some - known.get(path, collections.Counter()) + (some & old.get(path, collections.Counter()) & known.get(path, collections.Counter())) for path, some in ours.items()}
    numbers = {"old frames": sum(sum(f.values()) for f in old.values()), "our frames": sum(sum(f.values()) for f in ours.values()), "old seconds": round(old_time, 1), "our seconds": round(our_time, 1)}
    if old_wrong or our_wrong:
        numbers["wrong"] = f"reference: {old_wrong}; ours: {our_wrong}"
    empty = collections.Counter()
    clean = cmpframes.counts(cmpframes.load(os.path.join(verify.EXPECTED, "captured.txt"), "-"))
    numbers["new frames of the reference"] = dict(cmpframes.counts(sum(old.values(), collections.Counter())) - (clean if whole else empty))
    different = sorted(path for path in {**old, **ours} if old.get(path, empty) != ours.get(path, empty))
    numbers["different files"] = len(different)
    log(f"  frames {numbers['old frames']} / {numbers['our frames']}, {old_time:.0f} s / {our_time:.0f} s, {len(different)} files differ {numbers.get('wrong', '')}")
    listed = [path for path in different if path in sides.tree.configs.files]
    if not listed:
        return [], numbers
    go, beta = sides.go(listed), sides.go(listed, "7.1.0-beta")
    (_, _, _), (small, _, _) = sides.both(listed)
    new = sides.run(sides.new, sides.tree.request(listed), sides.cpus[0])[0] if sides.new else {}
    records, alone = [], {}
    for path in different:
        for a, b in pairs(*without(old.get(path, empty), ours.get(path, empty))):
            known = path in go
            of_new = new.get(path, empty) if sides.new and known else None
            small_ours = small.get(path, empty) if known else None
            right = verdict(a, b, go.get(path), beta.get(path), of_new, small_ours)
            if right.endswith(("MISSED", "INVENTED")) and len(alone) < 12:
                # What Go says about a file can depend on the files that it has checked before.
                if path not in alone:
                    alone[path] = sides.go([path])[path]
                right = verdict(a, b, alone[path], beta.get(path), of_new, small_ours)
            one_side = right == "reference" and None in (a, b)
            if (one_side or right.endswith(("MISSED", "INVENTED"))) and same_with_one_checker(sides, edits, files, path, name_of(a, b)):
                right = "split"
            records.append({"file": path, "kind": name_of(a, b), "verdict": right, "old": a, "ours": b, "type errors": sum(json.loads(text)["kind"] for text in ours.get(path, empty))})
    return records, numbers


def fewest(items, still, stop):
    """The items without the ones that `still(items)` does not need. stop(): no more time."""
    size = max(1, len(items) // 2)
    while not stop():
        at = 0
        while at < len(items) and len(items) > 1 and not stop():
            less = items[:at] + items[at + size :]
            if less and still(less):
                items = less
            else:
                at += size
        if size == 1:
            break
        size = max(1, size // 2)
    return items


def shrink(sides, edits, all_files, record, seconds, log):
    """(the fewest edits, the fewest files in the request) that keep the difference. None: it needs too much time."""
    path, tests, end = record["file"], 0, time.time() + seconds

    def still(some, files):
        nonlocal tests
        tests += 1
        sides.tree.set(some)
        (old, _, _), (ours, _, _) = sides.both(files)
        empty = collections.Counter()
        return any(name_of(a, b) == record["kind"] for a, b in pairs(*without(old.get(path, empty), ours.get(path, empty))))

    stop = lambda: time.time() > end
    here, files = [edit for edit in edits if edit[0] == path], [path]
    if still(edits, files):
        here = here if here and still(here, files) else edits
    else:
        # It needs the check of other files too: first those of the same package.
        folder = "/".join(path.split("/")[:2]) + "/"
        files = [file for file in all_files if file.startswith(folder)]
        if record["verdict"] in ("version", "reference", "split") or not still(edits, files):
            log(f"    {record['kind']} in {path}: not there in a smaller request")
            return None
        others = fewest([file for file in files if file != path], lambda some: still(edits, [path, *some]), stop)
        files, here = [path, *others], edits
    here = fewest(here, lambda some: still(some, files), stop)
    log(f"    {record['kind']} in {path}: {len(here)} of {len(edits)} edits, {len(files)} files in the request, after {tests} runs")
    return here, files


def show_frame(tree, frame):
    if frame is None:
        return "-"
    data = (tree.now(frame["file_path"]) or "").removeprefix("\ufeff").encode() if frame["file_path"] in tree.configs.files else b""
    span = frame.get("range", {"pos": 0, "end": 0})
    line = data[: span["pos"]].count(b"\n") + 1
    code = data[span["pos"] : span["end"]].decode(errors="replace")
    return f"{cmpframes.rule_of(json.dumps(frame))} line {line} [{code[:120]!r}] {frame['message']['description']}"


def show_case(sides, edits, files, record):
    """The case as text, with the tree in the state of the edits."""
    tree, path = sides.tree, record["file"]
    out = [f"# {record['verdict']}: {record['kind']}", f"# {path}", *(f"# with {file}" for file in files if file != path), ""]
    tree.set(edits)
    for changed in sorted({edit[0] for edit in edits}):
        out.append("edits: " + ", ".join(kind for at, kind, _ in edits if at == changed))
        out += difflib.unified_diff((tree.text(changed) or "").splitlines(), (tree.now(changed) or "").splitlines(), changed, changed, lineterm="", n=2)
    out.append("")
    (old, _, old_wrong), (ours, _, our_wrong) = sides.both(files)
    some = files if len(files) < 40 else [path]
    answers = {"reference": old, "ours": ours, "go": sides.go(some), "go beta": sides.go(some, "7.1.0-beta")}
    if sides.new:
        answers["tsrs new"] = sides.run(sides.new, tree.request(files), sides.cpus[0])[0]
    if old_wrong or our_wrong:
        out.append(f"WRONG: reference {old_wrong}, ours {our_wrong}")
    frames = {name: (answer.get(path) or collections.Counter()) for name, answer in answers.items()}
    every = sum(frames.values(), collections.Counter())
    same = collections.Counter()
    for text in sorted(every, key=lambda text: json.loads(text).get("range", {}).get("pos", -1)):
        counts = {name: some[text] for name, some in frames.items()}
        if len(set(counts.values())) == 1:
            same[cmpframes.rule_of(text)] += 1
        else:
            out.append(f"{' '.join(f'{name}:{count}' for name, count in counts.items())}  {show_frame(tree, json.loads(text))}")
    out.append(f"the same everywhere: {dict(same)}")
    return "\n".join(out) + "\n"


def play(tree, sides, args, importers, seed, known, log):
    """One round. Returns its record."""
    rng = random.Random(f"{args.mode} {seed}")
    count = args.edits or {"hub": 25, "staged": 300, "config": 200, "files": 200, "odd": 200}.get(args.mode, 800)
    edits = choose(tree, importers, rng, args.mode, count)
    log(f"== seed {seed}, {args.mode}: {len(edits)} edits in {len({edit[0] for edit in edits})} files")
    tree.set(edits)
    files = list(tree.configs.files)
    if args.mode == "staged":
        edited = sorted({edit[0] for edit in edits})
        files = sorted({*rng.sample(edited, 30), *rng.sample(sorted(files), 30)})
    records, numbers = compare(sides, edits, files, args.mode != "staged", log)
    if args.repeat and not sides.is_stable(files, args.repeat, log):
        numbers["wrong"] = "the bytes of ours change from run to run"
    table = collections.Counter((record["verdict"], record["kind"]) for record in records)
    for (right, kind), times in table.most_common():
        log(f"  {times:4} {right:20} {kind}")
    made = collections.Counter(edit[1] for edit in edits)
    for record in records:
        key = f"{record['verdict']} {record['kind']}"
        if known[key] >= args.cases:
            continue
        known[key] += 1
        less, needs = shrink(sides, edits, sorted(files), record, args.seconds, log) or (None, None)
        name = re.sub(r"[^\w-]+", "_", f"{key}_{args.mode}{seed}_{known[key]}")
        with open(os.path.join(args.out, "cases", name + ".json"), "w", encoding="utf-8") as file:
            json.dump({"seed": seed, "mode": args.mode, "record": record, "edits": less or edits, "files": needs or sorted(files)}, file, ensure_ascii=False)
        if less:
            with open(os.path.join(args.out, "cases", name + ".txt"), "w", encoding="utf-8") as file:
                file.write(show_case(sides, less, needs, record))
    return {"seed": seed, "mode": args.mode, "edits": len(edits), "edited files": len({edit[0] for edit in edits}), "kinds of edits": dict(made), **numbers, "records": records, "changes": edits}


def summary(out):
    rounds = [json.load(open(path, encoding="utf-8")) for path in sorted(glob.glob(os.path.join(out, "round-*.json")))]
    total = lambda name: sum(one.get(name, 0) for one in rounds)
    modes = collections.Counter(one["mode"] for one in rounds)
    print(f"{len(rounds)} rounds ({', '.join(f'{n} {mode}' for mode, n in modes.items())}), {total('edits')} edits, frames: reference {total('old frames')}, ours {total('our frames')}")
    table, where = collections.Counter(), {}
    for one in rounds:
        if one.get("wrong"):
            print(f"  seed {one['seed']} {one['mode']}: {one['wrong']}")
        for record in one["records"]:
            key = record["verdict"], record["kind"]
            table[key] += 1
            where.setdefault(key, []).append(f"{one['mode']} {one['seed']} {record['file']}")
    seen = sum((collections.Counter(one["new frames of the reference"]) for one in rounds), collections.Counter())
    codes, rules = {name for name in seen if name.startswith("TS")}, {name for name in seen if not name.startswith("TS")}
    print(f"new frames: {sum(seen.values())}, {len(codes)} codes of type errors, {len(rules)} rules")
    print("rules that never came up: " + " ".join(rule.split("/")[-1] for rule in remap.Configs().rules if rule not in rules))
    for (right, kind), times in sorted(table.items(), key=lambda item: (item[0][0], -item[1])):
        print(f"{times:6} {right:20} {kind:60} {where[right, kind][0]}")
    return table


def replay(tree, sides, path, log):
    case = json.load(open(path, encoding="utf-8"))
    edits = [(edit[0], edit[1], edit[2]) for edit in case["edits"]]
    log(show_case(sides, edits, case["files"], case["record"]))


def main():
    parser = argparse.ArgumentParser(usage=__doc__, add_help=False)
    parser.add_argument("binary", nargs="?", type=os.path.abspath)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--edits", type=int)
    parser.add_argument("--mode", choices=MODES, default="all")
    parser.add_argument("--tree", default=os.environ.get("T3CODE_MUT", f"{CACHE}/t3code-mut"))
    parser.add_argument("--out", default=f"{CACHE}/mut")
    parser.add_argument("--cases", type=int, default=2)
    parser.add_argument("--seconds", type=int, default=240)
    parser.add_argument("--repeat", type=int, default=0)
    parser.add_argument("--cpus", default="0-7,8-15")
    parser.add_argument("--summary", action="store_true")
    parser.add_argument("--restore", action="store_true")
    parser.add_argument("--replay")
    args = parser.parse_args()
    args.out = os.path.expanduser(args.out)
    if args.summary:
        summary(args.out)
        return 0
    root = os.path.realpath(os.path.expanduser(args.tree))
    git = lambda *words: subprocess.run(["git", "-C", root, *words], capture_output=True, text=True, check=True).stdout
    assert git("rev-parse", "HEAD").startswith(verify.COMMIT), f"{root} is not at {verify.COMMIT}"
    lock = open(os.path.join(root, "node_modules", ".lint-seeds.lock"), "w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    if args.restore:
        git("checkout", "--", ".")
        return 0
    if not args.binary:
        parser.error("needs a binary")
    assert not git("status", "--porcelain"), f"{root} has changes: mutate.py --restore"
    os.makedirs(os.path.join(args.out, "cases"), exist_ok=True)
    log = lambda text: print(text, flush=True)
    tree = Tree(root)
    sides = Sides(tree, args)
    bad = 0
    try:
        if args.replay:
            replay(tree, sides, args.replay, log)
            return 0
        importers, known_path = tree.importers(), os.path.join(args.out, "known.json")
        for seed in range(args.seed, args.seed + args.rounds):
            known = collections.Counter(json.load(open(known_path)) if os.path.exists(known_path) else {})
            record = play(tree, sides, args, importers, seed, known, log)
            with open(os.path.join(args.out, f"round-{args.mode}-{seed}.json"), "w", encoding="utf-8") as file:
                json.dump(record, file, ensure_ascii=False)
            with open(known_path, "w") as file:
                json.dump(known, file, indent=0)
            bad += sum(one["verdict"].endswith(("MISSED", "INVENTED")) for one in record["records"]) + ("wrong" in record)
    finally:
        tree.set([])
    print(f"{'FAIL' if bad else 'PASS'}: {bad} frames missed or invented")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
