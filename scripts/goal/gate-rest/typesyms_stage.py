"""The stage typesyms: the type and the symbol of each node of each file. An item is typesyms/PROJECT/MODE.

goport_typesyms writes them as text; Go's side is typesymdump.go. The ids of types depend on the files that a checker
got before, and some texts depend on the ids, also in Go. So each mode fixes the number of checkers for both sides: 4
(the default), 1 and 8. The builds in fast mode run with 8. The answers of Go are in ~/gate/golden (run.py --golden):
GO_RUNS runs for each mode, because symbol ids can differ from run to run. A file of ours must be equal to the same file
of one of these runs. Differences are kept as go/FILE and BUILD/FILE.
"""
import concurrent.futures, filecmp, json, shutil, subprocess, threading

GO_RUNS = 3
PROJECTS = {  # name: repo, folder, config
    "query": ("query", "packages/query-core", "tsconfig.prod.json"),
    "hono": ("hono", "", "tsconfig.build.json"),
    "effect": ("effect", "packages/effect", "tsconfig.json"),
    "zod": ("zod", "packages/zod", "tsconfig.json"),
    "ts-pattern": ("ts-pattern", "", "tsconfig.json"),
}
MODES = {"default": {}, "one": {"singleThreaded": True}, "eight": {"checkers": 8}}
slots = threading.Semaphore(5)  # a run on Effect takes up to 5 GB of memory


def dump(g, project, mode, tool, program, env, out):
    """Writes the texts to the folder `out`. Returns "" or what went wrong."""
    repo, cwd, config = PROJECTS[project]
    with slots:
        box = g.Box(repo, tool)
        if MODES[mode]:
            box.write(f"{cwd}/gate.json".lstrip("/"), json.dumps({"extends": f"./{config}", "compilerOptions": MODES[mode]}))
            config = "gate.json"
        rc, text = box.run(tool, [program, "-p", config, "-o", out], cwd, env)
        box.drop()
    return "" if rc == 0 else f"exit code {rc}: {text[-300:]}"


def differing(a, b):
    """The names of the files that differ between two folders."""
    names = {f.name for d in (a, b) for f in d.iterdir()}
    return sorted(n for n in names if not ((a / n).exists() and (b / n).exists() and filecmp.cmp(a / n, b / n, shallow=False)))


def golden(g, pool):
    """Runs Go and writes one archive for each project and mode, with the runs that differ from each other."""
    def one(project, mode):
        folder = g.WORK / "tmp/golden" / f"{project}-{mode}"
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
        runs = [pool.submit(dump, g, project, mode, g.WORK / "go/embed", g.WORK / "typesymdump", {}, folder / str(i)) for i in range(GO_RUNS)]
        if bad := [e for e in (r.result() for r in runs) if e]: raise SystemExit(f"Go: {project} {mode}: {bad[0]}")
        kept = []
        for i in range(GO_RUNS):
            if any(not differing(k, folder / str(i)) for k in kept): shutil.rmtree(folder / str(i))
            else: kept.append(folder / str(i))
        subprocess.run(["tar", "-czf", g.WORK / "golden" / f"{project}-{mode}.tgz", "-C", folder, "."], check=True)
        print(f"golden {project} {mode}: {len(list(kept[0].iterdir()))} files, {len(kept)} different answers in {GO_RUNS} runs", flush=True)
        shutil.rmtree(folder)
    (g.WORK / "golden").mkdir(exist_ok=True)
    list(concurrent.futures.ThreadPoolExecutor(5).map(lambda w: one(*w), [(p, m) for p in PROJECTS for m in MODES]))


def run(g, report, builds, wanted, pool, jobs):
    def item(project, mode):
        name = f"typesyms/{project}/{mode}"
        mine = [b for b in builds if b.fast == (mode == "eight") and (b.dir / "goport_typesyms").exists()]
        if not mine or not wanted(name): return
        folders = {b: report.out / name / b.name for b in mine}
        runs = {b: pool.submit(dump, g, project, mode, b.dir, g.TOOL / "goport_typesyms", {"GOPORT_FAST": "1"} if b.fast else {}, folders[b]) for b in mine}
        folder = g.WORK / "tmp/typesyms" / f"{project}-{mode}"
        folder.mkdir(parents=True, exist_ok=True)
        subprocess.run(["tar", "-xzf", g.WORK / "golden" / f"{project}-{mode}.tgz", "-C", folder], check=True)
        answers, results = sorted(folder.iterdir()), {}
        for b, job in runs.items():
            error = job.result()
            bad = [] if error else sorted(set.intersection(*(set(differing(a, folders[b])) for a in answers)))
            results[b.name] = error
            if bad:
                texts = [(d / bad[0]).read_text() if (d / bad[0]).exists() else "(no file)" for d in (answers[0], folders[b])]
                results[b.name] = f"{len(bad)} of {len(list(answers[0].iterdir()))} files, {bad[0]}, {g.first_difference(*texts)}"
            for f in list(folders[b].iterdir()) if folders[b].exists() else []:
                if f.name not in bad: f.unlink()
            for n in bad:
                (report.out / name / "go").mkdir(exist_ok=True)
                if (answers[0] / n).exists(): shutil.copy(answers[0] / n, report.out / name / "go" / n)
        report.item(name, results, f"{len(list(answers[0].iterdir()))} files")
        shutil.rmtree(folder)

    list(concurrent.futures.ThreadPoolExecutor(5).map(lambda w: item(*w), [(p, m) for p in PROJECTS for m in MODES]))
