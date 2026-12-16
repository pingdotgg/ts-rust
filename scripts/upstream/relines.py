#!/usr/bin/env python3
"""relines.py: brings the Go line numbers in our comments to a new Go version, by the name of the declaration.

usage: scripts/upstream/relines.py [options] [PATH...]
  PATH            files or folders (default: crates). In a .rs file only the comments count
  --old KEY|DIR   the Go version before (default: 3e9236361fa9). KEY: a pin of UPSTREAM.json. DIR: a Go tree `tsc`
  --new KEY|DIR   the Go version that the comments must name (default: `target` of UPSTREAM.json)
  --write         change the files. Without it the tool only prints what it would do
  --list KIND     print each comment of this kind (`all`: each kind but `same`)

A comment such as `// Go: build/orchestrator.go:812 (*Orchestrator).DoCycle` names a file, a line and a declaration.
The tool finds the declaration in the new version and writes its line. The old line is not used as a place: it can be
of a version before --old. It only helps when two declarations have the same name. Kinds:
  same       the line is right
  moved      the declaration has another line now
  file       the declaration is in another file of its package now: the tool changes the file name too
  gone       the declaration was in --old and is not in --new: renamed or removed. A person must look
  ambiguous  more than one declaration can be meant
  note       the words after the line are not only a name (`loop body`), or no declaration has the name
  noname     a line without a name. The tool cannot know the version of such a line
  dated      the comment names the version of its line (`at fed0bf24149f`)
  other      the file is not in the Go trees (the Go library, @effect/tsgo)
Only `moved` and `file` change text. A second run with the same versions changes nothing.
"""
import argparse
import collections
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

NAME = r"\(\*?\w+(?:\[[^\]]*\])?\)\.\w+|\w+(?:\.\w+)*"
# `path.go:12`, `path.go:12-30`, and `:20 name` after it for a second place in the same file.
REF = re.compile(r"(?P<path>\w[\w./-]*\.go):(?P<line>\d+)(?:-(?P<end>\d+))?(?![\d:])|(?<=, ):(?P<more>\d+)(?= )")
AFTER = re.compile(rf"\s+(?:`(?P<code>[^`]+)`|(?P<name>{NAME}))(?P<rest>.*)")
# What can follow a name when the comment is about the whole declaration.
WHOLE = re.compile(r"$|[,.;:)/]|\s*[(\[]|\s+(?:and|with|in|as|at|of)\b")
DATED = re.compile(r"\bat [0-9a-f]{7,40}\b")

FUNC = re.compile(r"func (?:\((?:\w+ )?\*?(?P<recv>\w+)(?:\[[^\]]*\])?\) )?(?P<name>\w+)")
SINGLE = re.compile(r"(?P<kind>type|var|const) (?P<name>\w+)")
GROUP = re.compile(r"(?:type|var|const) \($")
MEMBER = re.compile(r"\t(?P<names>\w+(?:, \w+)*)")
# A function in a function: `name := func(` and `var name func(`.
LOCAL = re.compile(r"\t+(?:(?P<name>\w+)(?:, \w+)* :?= func\(|var (?P<var>\w+) func\()")


class GoFile:
    """The declarations of one Go file: name -> [(owner, first line, last line)].

    The owner of a method is its type. The owner of a field is its type with `.` before it, and that of a function in
    a function is the outer function with `:` before it, because a plain name means these last.
    """

    def __init__(self, path):
        self.lines = path.read_text("utf8", "replace").split("\n")
        self.decls = collections.defaultdict(list)
        owner = None  # the type whose fields or methods the lines name
        group = False
        outer = None  # the function that the lines are in
        for number, line in enumerate(self.lines, 1):
            if line.startswith("\t"):
                if (owner or group) and (m := MEMBER.match(line)):
                    for name in m["names"].split(", "):
                        self.decls[name].append((owner, number, number))
                elif outer and (m := LOCAL.match(line)):
                    self.decls[m["name"] or m["var"]].append((":" + outer, number, number))
                continue
            if not line or line[0] in "/ ":
                continue
            if line[0] in "})":
                owner, group, outer = None, False, None
            elif m := FUNC.match(line):
                self.decls[m["name"]].append((m["recv"], number, self.end(number)))
                outer = m["name"]
            elif GROUP.match(line):
                group = True
            elif m := SINGLE.match(line):
                self.decls[m["name"]].append((None, number, self.end(number)))
                if m["kind"] == "type" and re.search(r"\b(?:struct|interface) \{$", line):
                    owner = "." + m["name"]

    def end(self, first):
        """The last line of the declaration that starts at this line."""
        if not self.lines[first - 1].endswith(("{", "(")):
            return first
        for number in range(first + 1, len(self.lines) + 1):
            if self.lines[number - 1].startswith(("}", ")")):
                return number
        return first

    def all(self, name):
        """The declarations that `Name`, `Type.Name` or `(*Type).Name` can mean."""
        owner, _, last = name.rpartition(".")
        owner = re.sub(r"\[.*|[()*]", "", owner).rpartition(".")[2]
        return [d for d in self.decls.get(last, []) if not owner or (d[0] or "").lstrip(".:") == owner]

    def find(self, name):
        """As `all`, but a plain name is first a function or a type, then a method, a field and a local function."""
        found = self.all(name)
        ranks = [0 if d[0] is None else ".:".find(d[0][0]) + 2 for d in found]
        return [d for d, rank in zip(found, ranks) if rank == min(ranks)]


class GoTree:
    def __init__(self, root):
        self.root = root
        self.files = {}
        self.by_base = collections.defaultdict(list)
        for path in sorted(root.rglob("*.go")):
            rel = path.relative_to(root).as_posix()
            if "/node_modules/" not in rel and not rel.startswith("testdata/"):
                self.by_base[path.name].append(rel)

    def file(self, rel):
        if rel not in self.files:
            self.files[rel] = GoFile(self.root / rel)
        return self.files[rel]

    def candidates(self, path):
        """The files whose path ends with this path."""
        return [rel for rel in self.by_base.get(path.rpartition("/")[2], []) if f"/{rel}".endswith(f"/{path}")]

    def package(self, rel):
        folder = rel.rpartition("/")[0]
        return [p.relative_to(self.root).as_posix() for p in sorted((self.root / folder).glob("*.go"))]


class Relines:
    def __init__(self, old, new):
        self.old, self.new = old, new
        self.chosen = None  # base name of a Go file -> how often each file was meant in this file

    def choose(self, path, line, name):
        """The (file, declaration) in the new tree, or a kind that says why there is none."""
        old_files, new_files = self.old.candidates(path), self.new.candidates(path)
        if not old_files and not new_files:
            return "other"
        # The declaration with this name at the new line, or at the old line: then its file, owner and place count.
        for rel in new_files:
            for decl in self.new.file(rel).all(name):
                if decl[1] == line:
                    return rel, decl
        for rel in old_files:
            for decl in self.old.file(rel).all(name):
                if decl[1] == line and rel in new_files:
                    same = [d for d in self.old.file(rel).all(name) if d[0] == decl[0]]
                    there = [d for d in self.new.file(rel).all(name) if d[0] == decl[0]]
                    if len(same) == len(there):
                        return rel, there[same.index(decl)]
        old = [(rel, d) for rel in old_files for d in self.old.file(rel).find(name)]
        new = [(rel, d) for rel in new_files for d in self.new.file(rel).find(name)]
        if len({rel for rel, _ in new}) > 1 and (counts := self.chosen[path.rpartition("/")[2]]):
            best = counts.most_common(1)[0][0]
            new = [n for n in new if n[0] == best] or new
        if len(new) > 1 and len({rel for rel, _ in new}) == 1:
            # The nearest one, when no other is near.
            near = sorted(new, key=lambda n: abs(n[1][1] - line))
            if 4 * abs(near[0][1][1] - line) < abs(near[1][1][1] - line):
                new = near[:1]
        if len(new) == 1:
            return new[0]
        if new:
            return "ambiguous"
        # The declaration can be in another file of the package now.
        moved = [
            (rel, d)
            for home in {rel for rel, _ in old}
            for rel in self.new.package(home)
            for d in self.new.file(rel).find(name)
        ]
        if len(moved) == 1:
            return moved[0]
        return "ambiguous" if moved else "gone" if old else "note"

    def name_before(self, path, line, text):
        """The declaration at this old or new line, when the words before the place name it: `Name` (file.go:12)."""
        words = re.findall(NAME, text[-80:])
        for tree in (self.new, self.old):
            for rel in tree.candidates(path):
                for word in reversed(words[-3:]):
                    if any(d[1] == line for d in tree.file(rel).all(word)):
                        return self.choose(path, line, word)
        return "noname"

    def by_code(self, path, code):
        """The line that has this text, when exactly one line of one file has it."""
        found = [
            (rel, (None, number, number))
            for rel in self.new.candidates(path)
            for number, line in enumerate(self.new.file(rel).lines, 1)
            if code in line
        ]
        return found[0] if len(found) == 1 else "note"

    def comment(self, text, start, first_pass):
        """The new text of a line whose comment starts at `start`, and the kind of each place in it."""
        kinds, out, last, path = [], [], 0, None
        for m in REF.finditer(text, start):
            if m["more"] and path is None:
                continue
            path = m["path"] or path
            line = int(m["line"] or m["more"])
            after = AFTER.match(text, m.end())
            if DATED.search(text, start):
                found = "dated"
            elif not self.old.candidates(path) and not self.new.candidates(path):
                found = "other"
            elif not after:
                found = self.name_before(path, line, text[start : m.start()])
            elif after["code"] and not re.fullmatch(NAME, after["code"]):
                found = self.by_code(path, after["code"])
            else:
                name = after["name"] or after["code"]
                found = self.choose(path, line, name)
                if not isinstance(found, str) and not WHOLE.match(after["rest"]):
                    known = {found[1][1]} | {d[1] for r in self.old.candidates(path) for d in self.old.file(r).all(name)}
                    if line not in known:
                        found = "note"
                if found in ("note", "ambiguous"):
                    before = self.name_before(path, line, text[start : m.start()])
                    found = found if before == "noname" else before
            if isinstance(found, str):
                kinds.append((found, line, m.start()))
                continue
            rel, (_, new_line, new_end) = found
            if first_pass:
                self.chosen[rel.rpartition("/")[2]][rel] += 1
            old_name, new_name = path.rpartition("/")[2], rel.rpartition("/")[2]
            new_path = path if old_name == new_name else path[: -len(old_name)] + new_name
            place = f"{new_path if m['path'] else ''}:{new_line}"
            if m["end"]:
                # The end of a range is known only for a whole declaration.
                name = after["name"] if after else ""
                ends = [d[2] for r in self.old.candidates(path) for d in self.old.file(r).all(name or "") if d[1] == line]
                if int(m["end"]) not in ends and (line, int(m["end"])) != (new_line, new_end):
                    kinds.append(("note", line, m.start()))
                    continue
                place += f"-{new_end}"
            kinds.append(("same" if place == m[0] else "moved" if old_name == new_name else "file", line, m.start()))
            out += [text[last : m.start()], place]
            last = m.end()
        return "".join(out) + text[last:], kinds

    def text(self, text, is_rust):
        """The new text of a file, and (kind, line in our file, our line) for each place."""
        lines, report = text.split("\n"), []
        starts = [line.find("//") if is_rust else 0 for line in lines]
        self.chosen = collections.defaultdict(collections.Counter)
        # The first pass finds which `utilities.go` this file is about.
        for first_pass in (True, False):
            for index, (line, start) in enumerate(zip(lines, starts)):
                if start < 0 or ".go:" not in line:
                    continue
                new, kinds = self.comment(line, start, first_pass)
                if not first_pass:
                    report += [(kind, index + 1, line.strip(), new.strip()) for kind, _, _ in kinds]
                    lines[index] = new
        return "\n".join(lines), report


def go_tree(value):
    path = Path(value)
    if not path.is_dir():
        pins = json.loads((ROOT / "UPSTREAM.json").read_text())
        key = pins["target"] if value == "target" else value
        path = Path(pins["pins"][key]["goCheckout"].replace("~", str(Path.home()), 1))
    if not (path / "internal").is_dir():
        sys.exit(f"relines.py: {path} is not a Go tree (no `internal` folder). Give the `tsc` folder of a checkout")
    return GoTree(path)


def main():
    parser = argparse.ArgumentParser(usage=__doc__, add_help=False)
    parser.add_argument("paths", nargs="*", type=Path)
    parser.add_argument("--old", default="3e9236361fa9")
    parser.add_argument("--new", default="target")
    parser.add_argument("--write", action="store_true")
    parser.add_argument("--list", default="")
    if set(sys.argv[1:]) & {"-h", "--help", "help"}:
        sys.exit(print(__doc__))
    opts = parser.parse_args()
    relines = Relines(go_tree(opts.old), go_tree(opts.new))
    files = []
    for path in opts.paths or [ROOT / "crates"]:
        found = [path] if path.is_file() else sorted(path.rglob("*.rs"))
        files += [f for f in found if "target" not in f.relative_to(path if path.is_dir() else path.parent).parts]
    counts, changed = collections.Counter(), 0
    for file in files:
        text = file.read_text("utf8")
        new, report = relines.text(text, file.suffix == ".rs")
        for kind, number, before, after in report:
            counts[kind] += 1
            if opts.list == kind or (opts.list == "all" and kind != "same"):
                print(f"{kind}\t{file}:{number}\t{before}" + (f"\t-> {after}" if before != after else ""))
        if new != text:
            changed += 1
            if opts.write:
                file.write_text(new, "utf8")
    print(" ".join(f"{kind}={counts[kind]}" for kind in ("same", "moved", "file", "gone", "ambiguous", "note", "noname", "dated", "other")))
    print(f"{changed} of {len(files)} files {'changed' if opts.write else 'would change (--write does it)'}")


if __name__ == "__main__":
    main()
