#!/usr/bin/env python3
"""The long-running part of the PGO training set (pgo-train.sh run): a watch run and editor sessions.

usage: pgo-sessions.py <train-dir> <tsc>
  train-dir  the dir of pgo-train.sh setup; the runs write to <train-dir>/out
  tsc        the tsc to train, with its lib files next to it
PGO_PROFILE_DIR: each process writes its profile to a file of its own there.

watch: `tsc --watch` on a copy of the hono sources. After the first build it gets three file changes, one at a time. Only on
       Linux: a signal ends the tsc before it writes its profile, but not with pgo-train-rt.c.
lsp:   `tsc --lsp --stdio` on query-core and hono, two sessions for each. The long session of ls_edit_bench.py: typing, errors
       with a quick fix, imports in two files, and the request burst of VS Code after each edit. Then `look`: the user
       reads two files and asks for what a name is and where it is. Each run sends the same messages.
Exits 1 when a run ends early or an answer is missing.
"""

import os
import re
import shutil
import signal
import subprocess
import sys
import time
import types

import ls_edit_bench as bench

SESSIONS = (("query-core", "query/packages/query-core", 40), ("hono", "hono", 20))
WINDOWS = os.name == "nt"
if WINDOWS:  # ls_edit_bench.py puts "file://" in front, and the URI of C:/x is file:///C%3A/x
    quote = bench.urllib.parse.quote
    bench.urllib = types.SimpleNamespace(parse=types.SimpleNamespace(quote=lambda path: "/" + quote(path)))


def env(name):
    profiles = os.environ.get("PGO_PROFILE_DIR")
    return {"LLVM_PROFILE_FILE": f"{profiles}/{name}.profraw"} if profiles else {}


def watch(train, out, tsc):
    work = f"{out}/watch"
    shutil.copytree(f"{train}/projects/hono/src", f"{work}/src")
    for name in ("tsconfig.base.json", "tsconfig.build.json", "package.json"):
        shutil.copy(f"{train}/projects/hono/{name}", work)
    types_dir = f"{train}/deps/hono/node_modules/@types"
    args = [tsc, "--watch", "-p", "tsconfig.build.json", "--typeRoots", types_dir, "--noEmit", "--pretty", "false"]
    signal.alarm(600)  # ends this script when the tsc does not see a change
    p = subprocess.Popen(args, cwd=work, env={**os.environ, **env("watch")}, stdout=subprocess.PIPE, text=True)

    def built():
        while line := p.stdout.readline():
            if "Watching for file changes." in line:
                return
        sys.exit(f"pgo-sessions: the watch run ended early (exit {p.wait()})")

    built()
    edited = f"{work}/src/utils/url.ts"
    with open(edited, encoding="utf-8", newline="") as f:
        text = f.read()
    for added in ("export const trainA: number = 1\n", "export const trainB: number = 'x'\n", ""):
        with open(edited, "w", encoding="utf-8", newline="") as f:
            f.write(text + added)
        built()
    p.send_signal(signal.SIGINT)
    p.wait(60)
    signal.alarm(0)


def look(project):
    """The rounds of a session without edits: opens two files, and moves the cursor to some 60 names in each."""
    plan, rounds = bench.Plan(project), []

    def ask(doc, methods, **params):
        return [[f"textDocument/{m}", {"textDocument": {"uri": doc.uri}, **params}] for m in methods.split()]

    for doc in (plan.main, plan.dep):
        of_file = ask(doc, "diagnostic documentSymbol foldingRange semanticTokens/full codeLens")
        rounds.append(([doc.open()], of_file + ask(doc, "formatting", options={"tabSize": 2, "insertSpaces": True})))
        names = [name.start() + 1 for name in re.finditer(r"[A-Za-z_]\w{3,}", doc.text)]
        for n, offset in enumerate(names[:: len(names) // 60 or 1]):
            at = {"position": doc.pos(offset)}
            rounds.append(([], ask(doc, "hover definition documentHighlight signatureHelp", **at)))
            if n % 3 == 0:
                rounds.append(([], ask(doc, "completion typeDefinition", **at)))
            if n % 10 == 0:
                rename = ask(doc, "rename", **at, newName="other")
                rounds.append(([], ask(doc, "references implementation", **at) + rename))
    return [*rounds, ([], [["workspace/symbol", {"query": "create"}]])]


def lsp(train, out, tsc):
    # The home dir of the server: a fixed path, so that two trainings of one source give the same counts.
    home = f"{out}/lsp-home"
    bench.tempfile = types.SimpleNamespace(mkdtemp=lambda prefix: os.makedirs(home) or home)
    cpus = ",".join(map(str, sorted(os.sched_getaffinity(0)))) if hasattr(os, "sched_getaffinity") else ""
    args = types.SimpleNamespace(cpus=cpus, rss_cap_mib=12288, timeout=600.0)
    for project, root, edits in SESSIONS:
        bench.PROJECTS[project]["root"] = f"{train}/projects/{root}"
        for name, rounds in (("edit", bench.build_plan(project, "long", edits)[0]), ("look", look(project))):
            rec, _ = bench.run_session(args, project, rounds, tsc, 0, env(f"lsp-{name}-{project}"))
            if rec["error"] or rec["exit"] or len(rec["rows"]) != len(rounds):
                done = f"{len(rec['rows'])} of {len(rounds)} rounds, exit {rec['exit']}, {rec['error']}"
                sys.exit(f"pgo-sessions: {name} {project}: {done}")


def main():
    train, tsc = (os.path.abspath(a).replace("\\", "/") for a in sys.argv[1:])
    for name, run in (("watch", watch), ("lsp", lsp)) if sys.platform == "linux" else (("lsp", lsp),):
        start = time.monotonic()
        run(train, f"{train}/out", tsc)
        print(f"train {name} {time.monotonic() - start:.0f}s", flush=True)


if __name__ == "__main__":
    main()
