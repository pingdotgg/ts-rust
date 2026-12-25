#!/usr/bin/env python3
"""The seeds: small files with rule findings and type errors, put into a checkout of T3 Code.

Usage: seeds.py add ROOT               writes the seed files (and makes the `edit`s with --edits)
       seeds.py remove ROOT            takes all of it out again
       seeds.py try ROOT BINARY [WORD] adds the seeds, runs BINARY on those with WORD in the name, prints the findings, removes them
       seeds.py list

The texts are in seeds/*.txt. A line `//// ` starts a file:
  //// <rule> bad <place>[<ext>]   must report the rule            -> <place>/lint-seeds/<rule>.bad<n><ext>
  //// <rule> ok <place>[<ext>]    a near miss: must not report it -> <place>/lint-seeds/<rule>.ok<n><ext>
  //// <name> any <place>[<ext>]   other seeds: type errors, comments
  //// file <path>                 a file for other seeds, for example a tsconfig.json or a package. It is not in the request
  //// edit <path>                 a change of a file of T3 Code: `<<<<`, old text, `====`, new text, `>>>>`
<rule> has no `effecttsgo/`. <ext> is .ts when it is missing. The places are in PLACES, and `@name` is a program of its own. For each module of Effect that a
text uses and does not import, an import line comes first (`Effect.` -> `import * as Effect from "effect/Effect";`).
A rule seed must not have a type error, unless its line ends with `+types`. `+crlf` writes Windows line ends.
"""
import os
import re
import subprocess
import sys

import cmpframes
import remap

HERE = os.path.dirname(os.path.abspath(__file__))
FOLDER = "lint-seeds"
PLACES = {
    "server": "apps/server/src",
    "web": "apps/web/src",
    "client": "packages/client-runtime/src",
    "contracts": "packages/contracts/src",
    "shared": "packages/shared/src",
}
# A program of its own: `@name` is the folder OWN + name, with a tsconfig.json. What is in it changes no other program.
OWN = "packages/shared/lint-seeds-"
MODULES = (
    "Cause Clock Config Context Data Deferred Duration Effect Exit Fiber Layer Metric Option Predicate Result Schedule Schema Scope Stream"
).split()


class Seed:
    def __init__(self, rule, want, path, text, types):
        self.rule, self.want, self.path, self.text, self.types = rule, want, path, text, types


def load():
    """(seeds, files, edits): files is path -> text of all files to write, edits is a list of (path, old, new)."""
    seeds, files, edits, numbers = [], {}, [], {}
    for name in sorted(os.listdir(os.path.join(HERE, "seeds"))):
        text = open(os.path.join(HERE, "seeds", name), encoding="utf-8").read()
        for part in re.split(r"^//// ", text, flags=re.M)[1:]:
            head, body = part.split("\n", 1)
            words = head.split()
            if words[0] == "file":
                files[words[1]] = body
            elif words[0] == "edit":
                for old, new in re.findall(r"^<<<<\n(.*?)^====\n(.*?)^>>>>$", body, flags=re.M | re.S):
                    edits.append((words[1], old, new))
            else:
                rule, want, place = words[:3]
                assert want in ("bad", "ok", "any"), head
                place, dot, ext = place.partition(".")
                number = numbers[rule, want] = numbers.get((rule, want), 0) + 1
                folder = OWN + place[1:] if place.startswith("@") else f"{PLACES[place]}/{FOLDER}"
                path = f"{folder}/{rule}.{want}{number}.{ext or 'ts'}"
                files[path] = with_imports(body)
                if "+crlf" in words:
                    files[path] = files[path].replace("\n", "\r\n")
                seeds.append(Seed(rule, want, path, files[path], "+types" in words))
    return seeds, files, edits


def with_imports(body):
    code = re.sub(r"//[^\n]*", "", body)
    used = [m for m in MODULES if re.search(rf"(?<![\w.]){m}\.", code) and not re.search(rf"^import .*\b{m}\b", code, flags=re.M)]
    lines = "".join(f'import * as {m} from "effect/{m}";\n' for m in used)
    # A first comment can be for the whole file: it stays at the top.
    top = body.index("\n") + 1 if body.startswith(("// @", "/* ")) else 0
    return body[:top] + lines + body[top:].rstrip("\n") + "\n"


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as file:
        file.write(text)


def change(root, edits, back=False):
    for path, old, new in reversed(edits) if back else edits:
        full = os.path.join(root, path)
        text = open(full, encoding="utf-8").read()
        old, new = (new, old) if back else (old, new)
        if old in text:
            write(full, text.replace(old, new, 1))
        elif not back:
            raise SystemExit(f"seeds.py: {path} does not have the text to change (another commit of T3 Code?)")


def add(root, with_edits=False):
    seeds, files, edits = load()
    remove(root)
    for path, text in files.items():
        write(os.path.join(root, path), text)
    if with_edits:
        change(root, edits)
    return seeds


def remove(root):
    _, files, edits = load()
    change(root, edits, back=True)
    folders = {f"{place}/{FOLDER}" for place in PLACES.values()} | {"/".join(path.split("/")[:3]) for path in files if path.startswith(OWN)}
    for folder in folders:
        for at, _, names in os.walk(os.path.join(root, folder), topdown=False):
            for name in names:
                os.remove(os.path.join(at, name))
            os.rmdir(at)
    for path in files:
        if os.path.exists(os.path.join(root, path)):
            os.remove(os.path.join(root, path))


def request(root, seeds):
    """All rules on each seed, also where T3 Code turns some off."""
    rules = [{"name": rule} for rule in remap.Configs().rules]
    return remap.request_bytes([{"file_paths": sorted(f"{root}/{seed.path}" for seed in seeds), "rules": rules}])


def run(binary, root, body):
    """(frames, what is wrong with the run or None)"""
    done = subprocess.run([binary, "--lint", "headless"], input=body, capture_output=True, cwd=root)
    try:
        frames = cmpframes.decode(done.stdout, root)
    except cmpframes.Broken as error:
        return None, f"{error} (exit code {done.returncode}) {done.stderr[-600:].decode(errors='replace')}"
    if done.returncode != 0 or done.stderr:
        return frames, f"exit code {done.returncode}, stderr: {done.stderr[-600:].decode(errors='replace')}"
    return frames, None


def try_out(root, binary, word):
    import json

    seeds = [seed for seed in add(root) if word in seed.path]
    try:
        frames, wrong = run(binary, root, request(root, seeds))
    finally:
        remove(root)
    if wrong:
        print("WRONG:", wrong)
    by_file = {}
    for text in frames or ():
        frame = json.loads(text)
        by_file.setdefault(frame["file_path"], []).append(frame)
    for seed in seeds:
        found = by_file.pop(seed.path, [])
        rules = {cmpframes.rule_of(json.dumps(frame)).split("/")[-1] for frame in found}
        types = [frame for frame in found if frame["kind"] == 1]
        good = {"bad": seed.rule in rules, "ok": seed.rule not in rules, "any": True}[seed.want]
        good = good and (seed.types or seed.want == "any" or not types)
        others = sorted(rules - {seed.rule}) if seed.want != "any" else sorted(rules)
        times = sum(frame.get("rule", "").split("/")[-1] == seed.rule for frame in found)
        print(f"{'ok ' if good else 'BAD'} {os.path.basename(seed.path)} {times} of {seed.text.count('export const')} also: {' '.join(others)}")
        if not good or seed.want == "any":
            data = seed.text.encode()
            for frame in sorted(found, key=lambda f: f.get("range", {}).get("pos", -1)):
                pos = frame.get("range", {}).get("pos", 0)
                line = data[:pos].count(b"\n") + 1
                mark = frame.get("rule", "").split("/")[-1] or frame["message"]["id"]
                if frame["kind"] == 1 or seed.want == "any":
                    print(f"      {line}: {mark} {frame['message']['description'][:260]!r}")
    for path, found in by_file.items():
        print("OTHER", path, [frame["message"] for frame in found][:4])


def main(argv):
    command = argv[0] if argv else ""
    if command == "add" and len(argv) >= 2:
        print(f"{len(add(os.path.abspath(argv[1]), '--edits' in argv))} seeds")
    elif command == "remove" and len(argv) == 2:
        remove(os.path.abspath(argv[1]))
    elif command == "try" and len(argv) >= 3:
        try_out(os.path.abspath(argv[1]), argv[2], argv[3] if len(argv) > 3 else "")
    elif command == "list":
        for seed in load()[0]:
            print(seed.want, seed.path)
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
