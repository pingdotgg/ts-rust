#!/usr/bin/env python3
"""The captured request of T3 Code, for a checkout at any place.

Usage: remap.py ROOT OUT                (writes the request with the paths of the checkout ROOT)
       remap.py --capture REQUEST ROOT  (writes expected/request.txt from a request that Oxlint sent in ROOT)

expected/request.txt: one line for each config (`c <n> <rules>`), then for each directory `<dir>/` and lines
`  <n> <file> <file> ..`. A rule list is `all` or `-<rule>,<rule>`: all rules without these. `r` lines name all rules.
The order of the configs and files means nothing to a checker, so it is not kept.
"""
import collections
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REQUEST = os.path.join(HERE, "expected", "request.txt")


class Configs:
    """The rule lists of the request, and which file has which one."""

    def __init__(self):
        self.rules, self.lists, self.files = [], {}, {}
        folder = None
        for line in open(REQUEST, encoding="utf-8"):
            line = line.rstrip("\n")
            if line.startswith("r "):
                self.rules.append(line[2:])
            elif line.startswith("c "):
                _, number, rules = line.split(" ", 2)
                without = set(rules[1:].split(",")) if rules != "all" else set()
                self.lists[number] = [rule for rule in self.rules if rule not in without]
            elif line.startswith("  "):
                number, *names = line.split()
                self.files.update({folder + name: number for name in names})
            else:
                folder = line if line != "./" else ""

    def neighbour(self, path):
        """The config that a new file gets: the one that most files of the same kind have in the nearest directory."""
        kind = kind_of(path)
        folder = os.path.dirname(path)
        while True:
            found = collections.Counter(n for p, n in self.files.items() if p.startswith(folder + "/") and kind_of(p) == kind)
            if found or not folder:
                return found.most_common(1)[0][0]
            folder = os.path.dirname(folder)

    def request(self, root, files):
        """The bytes for stdin. files: relative path -> number of the config."""
        by_config = collections.defaultdict(list)
        for path, number in files.items():
            by_config[number].append(f"{root}/{path}")
        configs = [
            {"file_paths": sorted(paths), "rules": [{"name": rule} for rule in self.lists[number]]}
            for number, paths in sorted(by_config.items())
        ]
        return request_bytes(configs)


def request_bytes(configs):
    body = {"version": 2, "configs": configs, "source_overrides": None, "report_syntactic": True, "report_semantic": True}
    return json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode()


def kind_of(path):
    return ".test." in os.path.basename(path), path.rsplit(".", 1)[-1] in ("ts", "tsx", "mts", "cts")


def capture(source, root):
    request = json.load(open(source, encoding="utf-8"))
    prefix = root.rstrip("/") + "/"
    lists = [[rule["name"] for rule in config["rules"]] for config in request["configs"]]
    every = sorted({rule for rules in lists for rule in rules})
    folders = collections.defaultdict(lambda: collections.defaultdict(list))
    for number, config in enumerate(request["configs"]):
        for path in config["file_paths"]:
            assert path.startswith(prefix) and " " not in path, path
            folder, name = os.path.split(path[len(prefix) :])
            folders[folder][number].append(name)
    out = [f"r {rule}" for rule in every]
    for number, rules in enumerate(lists):
        without = [rule for rule in every if rule not in rules]
        out.append(f"c {number} " + ("-" + ",".join(without) if without else "all"))
    for folder in sorted(folders):
        out.append(folder + "/" if folder else "./")
        out += [f"  {number} " + " ".join(sorted(names)) for number, names in sorted(folders[folder].items())]
    with open(REQUEST, "w", encoding="utf-8") as file:
        file.write("\n".join(out) + "\n")


def main(argv):
    if len(argv) == 3 and argv[0] == "--capture":
        capture(argv[1], argv[2])
    elif len(argv) == 2:
        configs = Configs()
        with open(argv[1], "wb") as file:
            file.write(configs.request(os.path.abspath(argv[0]), configs.files))
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
