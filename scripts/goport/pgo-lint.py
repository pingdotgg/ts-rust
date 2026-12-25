#!/usr/bin/env python3
"""The request of a lint run in the training set (pgo-train.sh).

Usage: pgo-lint.py <dir> <out>    all .ts and .tsx files below <dir>, with each rule that T3 Code turns on
                                  (`r` lines of scripts/lint/expected/request.txt) and the type check
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REQUEST = os.path.join(HERE, "..", "lint", "expected", "request.txt")


def main() -> None:
    root, out = sys.argv[1:]
    with open(REQUEST, encoding="utf-8") as lines:
        rules = [rule for line in lines if line.startswith("r ") for rule in line.split()[1:]]
    files = []
    for folder, folders, names in os.walk(root):
        folders[:] = sorted(name for name in folders if name not in ("node_modules", ".git"))
        folder = folder.replace(os.sep, "/")
        files += [f"{folder}/{name}" for name in sorted(names) if name.endswith((".ts", ".tsx"))]
    if not files or not rules:
        sys.exit(f"pgo-lint.py: {len(files)} files, {len(rules)} rules")
    config = {"file_paths": files, "rules": [{"name": rule} for rule in rules]}
    request = {"version": 2, "configs": [config], "report_syntactic": True, "report_semantic": True}
    with open(out, "w", encoding="utf-8") as file:
        json.dump(request, file)


main()
