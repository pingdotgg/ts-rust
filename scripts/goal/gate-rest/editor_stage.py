"""The stage editor: long sessions with the language server. Items: editor/PROJECT/SESSION/answers and .../memory.

The sessions are those of scripts/goport/ls_edit_bench.py (its usage says what each one does): the client changes open
files, sends the requests of an editor after each edit, and waits for the answers. Go and each build get the same
messages. answers: each answer must be one that Go gives (GO_RUNS sessions). An auto-import of a completion list can come
from several modules, and Go takes another one from run to run: see `same_list`. So when only completion lists differ,
Go runs GO_MORE sessions more before the verdict. memory: the limits of gate.sh, for the
sessions of 1,000 edits. The growth is at most CAPS for each edit, over the edits 100 to 200 as in gate.sh, and over the
last 500. The edits add at most 2 times the memory of Go + 256 MiB.
"""
import concurrent.futures, json, queue, types, zlib
import ls_edit_bench as bench

GO_RUNS, GO_MORE = 3, 5
CPUS, SERVERS = 4, 8  # the CPUs of a server, and the servers at a time: most sessions are pauses
CAPS = {"query-core": 1.58, "hono": 1.28}  # MiB for each edit: docs/typechecker-accountability.md
SESSIONS = {  # name: scenario of ls_edit_bench.py, edits, pause in ms after the answers of an edit
    "typing": ("typing", 120, 150),
    "errors": ("errfix", 120, 150),
    "imports": ("imports", 120, 60),
    "mix": ("mix", 120, 60),
    "long": ("long", 1000, 0),
    "long-paced": ("long", 1000, 80),
}


def same_list(ours, go):
    """True when a completion list differs from Go's only in items that change between the runs of Go."""
    lists = [json.loads(zlib.decompress(answer)) for answer in (ours, *go)]
    items = [(one.get("result") or {}).pop("items", []) for one in lists]
    if lists[0] != lists[1]: return False
    by_label = [{} for _ in items]
    for one, found in zip(items, by_label):
        for item in one:
            label = bench.canon({k: v for k, v in item.items() if k not in ("data", "labelDetails")})
            found.setdefault(label, []).append(bench.canon(item))
    mine, runs = by_label[0], by_label[1:]
    return mine.keys() == runs[0].keys() and all(
        len(mine[x]) == len(runs[0][x]) and (sorted(mine[x]) == sorted(runs[0][x]) or len({str(sorted(run.get(x, []))) for run in runs}) > 1) for x in mine)


def run(g, report, builds, wanted, pool, jobs):
    for name, root in (("query-core", "query/packages/query-core"), ("hono", "hono")):
        bench.PROJECTS[name]["root"] = str(g.REPOS / root)
    cores = queue.Queue()
    for i in range(SERVERS): cores.put(",".join(str((i * g.os.cpu_count() // SERVERS + c) % g.os.cpu_count()) for c in range(CPUS)))

    def server(tool):
        """A script that runs the tsc of this folder at the path TOOL, so that the paths of the lib files are equal."""
        path = tool / "serve"
        path.write_text(f"""#!/bin/sh\nexec unshare -Urm sh -c 'mount --bind {tool} {g.TOOL} && exec {g.TOOL}/tsc "$@"' sh "$@"\n""")
        path.chmod(0o755)
        return str(path)

    serve = {tool: server(tool) for b in builds for tool in (b.dir, b.go)}

    def session(project, rounds, tool, pause, env):
        cpus = cores.get()
        try: return bench.run_session(types.SimpleNamespace(cpus=cpus, rss_cap_mib=12288, timeout=120), project, rounds, serve[tool], pause, env)
        finally: cores.put(cpus)

    def growth(rec, first, last):
        return round(bench.slope([(r["edit"], r["rss"]) for r in rec["rows"] if first <= r["edit"] <= last]) or 0, 2)

    def answers(rounds, rec, mine, go):
        """What differs from Go in the answers of a session, as `Report.item` takes it, and the examples."""
        if rec["error"]: return f"the session ended: {rec['error']}", {}
        moved, theirs = 0, []
        for r, row in enumerate(mine):
            theirs.append([])
            for i, answer in enumerate(row):
                runs = [a[r][i] for _, a in go]
                same = answer in runs
                if not same and rounds[r][1][i][0] == "textDocument/completion" and same_list(answer, runs): same, moved = True, moved + 1
                theirs[-1].append(answer if same else runs[0])
        bad = {m.split("/", 1)[-1]: c for m, c in bench.compare(rounds, theirs, mine).items() if c["differ"]}
        text = [f"{m}: {c['differ']} of {c['same'] + c['differ']} differ, first in edit {x['edit']} {x['path']}: go `{x['go'][:120]}` ours `{x['rust'][:120]}`"
                for m, c in bad.items() for x in c["examples"][:1]]
        return ", ".join(text) or (f"= {moved} completion lists have an auto-import of a module that also changes between the runs of Go" if moved else ""), bad

    def one(project, name):
        scenario, edits, pause = SESSIONS[name]
        item = f"editor/{project}/{name}"
        if not any(wanted(f"{item}/{part}") for part in ("answers", "memory")): return
        rounds, _ = bench.build_plan(project, scenario, edits)
        def start(kind, runs): return [pool.submit(session, project, rounds, kind, pause, {}) for _ in range(runs)]

        go = {kind: start(kind, GO_RUNS) for kind in {b.go for b in builds}}
        ours = {b: pool.submit(session, project, rounds, b.dir, pause, {"GOPORT_FAST": "1"} if b.fast else {}) for b in builds}
        go = {kind: [s.result() for s in runs] for kind, runs in go.items()}
        ours = {b: job.result() for b, job in ours.items()}
        differ = lambda b: answers(rounds, *ours[b], go[b.go])[1].keys() == {"completion"}
        for kind in {b.go for b in builds if differ(b)}: go[kind] += [s.result() for s in start(kind, GO_MORE)]
        if bad := [rec["error"] for runs in go.values() for rec, _ in runs if rec["error"]]: raise SystemExit(f"Go: {item}: {bad[0]}")
        same, memory, numbers = {}, {}, {}

        def note(name, rec, differences):
            """Keeps the record of a session, and its memory for the report. Returns the memory that the edits add."""
            folder = report.out / item / name
            folder.mkdir(parents=True)
            (folder / "session.json").write_text(json.dumps({"differences": differences, **rec}, indent=1))
            rss = [r["rss"] for r in rec["rows"]] or [0]
            numbers[name] = f"{name} {growth(rec, 100, 200)} and {growth(rec, 500, 1000)} MiB each edit, {rss[0]} to {rss[-1]} MiB"
            return rss[-1] - rss[0]

        added = {kind: note("go" if i == 0 else f"go-{kind.name}", runs[0][0], {}) for i, (kind, runs) in enumerate(go.items())}
        for b, (rec, mine) in ours.items():
            same[b.name], bad = answers(rounds, rec, mine, go[b.go])
            more, limit = note(b.name, rec, bad), 2 * max(added[b.go], 0) + 256
            memory[b.name] = "; ".join([f"growth of {x} MiB for each edit, limit {CAPS[project]}" for x in (growth(rec, 100, 200), growth(rec, 500, 1000)) if x > CAPS[project]]
                                       + ([f"the edits add {more} MiB, limit {limit}"] if more > limit else []))
        report.item(f"{item}/answers", same, f"{sum(len(r[1]) for r in rounds)} requests")
        if edits >= 1000: report.item(f"{item}/memory", memory, "; ".join(numbers.values()))

    work = [(p, s) for s in reversed(SESSIONS) for p in CAPS]
    list(concurrent.futures.ThreadPoolExecutor(len(work)).map(lambda w: one(*w), work))
