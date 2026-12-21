#!/usr/bin/env python3
"""The differences from Go that main has at the last version (typescript@7.1.0-beta), for the checks at the new version.

usage (on the box): known.py save     with the traces and the 3 base runs of main of the old snapshot, before `setup-box.sh lsp`
                    known.py match    after `setup-box.sh lsp api`: writes baseline/known.json for run.py

A request counts when main gave Go's answer in none of its 3 runs and Go itself is steady there. It stays known at the new version
when the new trace has the same request at the same place. run.py lists these requests, but does not judge them.
"""
import gzip
import json
import os
import re
import sys

ROOT = "/home/theo/Code/sandbox/ts-rust/target/continuation-r97-goport"
OUT = {"lsp": f"{ROOT}/ls-oracle/battery", "api": f"{ROOT}/tests2/api"}
DATA = "/home/theo/lsp-api"
RUNS = {"embedded": "main-r", "files": "main-files-r"}
OPEN = ("diff", "oracle_error_diff", "id_only", "goport_error", "crash", "timeout", "oracle_crash", "fs")


def request(kind, name, event):
    """The method and the params of an event of a trace. The syntax kind in a node handle can change with the version."""
    if not event.isdigit():
        return event
    with open(f"{OUT[kind]}/traces/{name}.jsonl", encoding="utf-8") as f:
        for i, line in enumerate(f):
            if i == int(event) + 1:
                ev = json.loads(line)
                return re.sub(r'"(\d+)\.\d+\.(/[^"]*)"', r'"\1.\2"', json.dumps([ev.get("method"), ev.get("params"), ev.get("paramsFrom")], sort_keys=True))
    return None


def save():
    found = {}
    for libs, prefix in RUNS.items():
        for kind, out in OUT.items():
            rows = found.setdefault(libs, {}).setdefault(kind, {})
            runs = [f"{out}/results/{prefix}{n}/traces" for n in (1, 2, 3)]
            for d, _, files in os.walk(runs[0]):
                for f in files:
                    name = os.path.relpath(os.path.join(d, f), runs[0])
                    seen = []
                    for r in runs:
                        with open(f"{r}/{name}", encoding="utf-8") as g:
                            seen.append({str(e.get("i", e.get("event"))): e["class"] for e in json.load(g)["events"]})
                    for event, cls in seen[0].items():
                        if all(s.get(event) in OPEN for s in seen):
                            rows.setdefault(name[:-len(".json")], {})[event] = [cls, request(kind, name[:-len(".json")], event)]
            print(f"{libs} {kind}: {sum(map(len, rows.values()))} requests in {len(rows)} traces")
    with gzip.open(f"{DATA}/old-known.json.gz", "wt", encoding="utf-8") as f:
        json.dump(found, f)


def match():
    with gzip.open(f"{DATA}/old-known.json.gz", "rt", encoding="utf-8") as f:
        old = json.load(f)
    known, gone = {}, []
    for libs, kinds in old.items():
        for kind, traces in kinds.items():
            rows = known.setdefault(libs, {}).setdefault(kind, {})
            for name, events in traces.items():
                for event, (cls, text) in events.items():
                    if os.path.exists(f"{OUT[kind]}/traces/{name}.jsonl") and request(kind, name, event) == text:
                        rows.setdefault(name, {})[event] = cls
                    else:
                        gone.append(f"{libs} {kind} {name}#{event}")
            print(f"{libs} {kind}: {sum(map(len, rows.values()))} requests are still there")
    print(f"{len(gone)} have no equal request in the new traces: {' '.join(gone[:20])}")
    os.makedirs(f"{DATA}/baseline", exist_ok=True)
    with open(f"{DATA}/baseline/known.json", "w", encoding="utf-8") as f:
        json.dump(known, f, indent=1)


{"save": save, "match": match}[sys.argv[1]]()
