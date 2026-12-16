"""The stage build: `tsc -b` on real repos with a sequence of edits. An item is build/REPO/NN-STEP.

Each step starts from the state that Go left after the step before it: an edit, then one run of Go and of each build in
its own copy. A build must give the same exit code, text, files (every byte, also the build info) and must write the same
files. When an answer differs, Go runs up to AGAIN times more from the same state: an answer that Go gives too is a match.
"""
import concurrent.futures, json, re, threading, time

AGAIN = 6
V = "-b -v"
TS6, TS702 = "node $HOME/gate/ts/6.0.3/package/bin/tsc", "$HOME/gate/ts/7.0.2/package/lib/tsc"
# args: the projects. leaf: a source file of the project that the others need, with a function that they use. cfg, info:
# the config and the build info of this project. out: one of its outputs. top: a source file that needs the leaf project.
REPOS = {
    "mini": dict(args="", leaf="core/src/shapes.ts", cfg="core/tsconfig.json", info="core/tsconfig.tsbuildinfo", out="core/out/shapes.d.ts",
                 top="app/src/main.ts"),
    "hono": dict(args="tsconfig.json", leaf="src/utils/url.ts", cfg="tsconfig.build.json", info="dist/tsconfig.build.tsbuildinfo",
                 out="dist/types/utils/url.d.ts", top="runtime-tests/node/index.test.ts"),
    "query": dict(args="tsconfig.json packages/query-sync-storage-persister packages/query-async-storage-persister packages/query-broadcast-client-experimental "
                       "packages/react-query-persist-client packages/vue-query packages/solid-query-devtools packages/angular-query-persist-client",
                  leaf="packages/query-core/src/utils.ts", cfg="packages/query-core/tsconfig.json",
                  info="packages/query-core/dist-ts/tsconfig.tsbuildinfo", out="packages/query-core/dist-ts/src/utils.d.ts",
                  top="packages/query-sync-storage-persister/src/index.ts"),
    "eslint": dict(args="tsconfig.json", leaf="packages/visitor-keys/src/visitor-keys.ts", cfg="packages/visitor-keys/tsconfig.build.json",
                   info="packages/visitor-keys/dist/tsconfig.build.tsbuildinfo", out="packages/visitor-keys/dist/visitor-keys.js",
                   top="packages/typescript-eslint/src/index.ts"),
    "effect": dict(args="tsconfig.packages.json", leaf="packages/effect/src/Option.ts", cfg="packages/effect/tsconfig.json",
                   info="packages/effect/tsconfig.tsbuildinfo", out="packages/effect/dist/Option.d.ts", top="packages/sql/pg/src/PgClient.ts"),
}
SHORT = {"effect"}  # large: only the steps with a `*`


def steps(r):
    """[(name, edit, options)]. An edit is a list of functions that change the Box."""
    leaf, top, cfg, info, out = (r[k] for k in ("leaf", "top", "cfg", "info", "out"))
    beside = lambda file, name: f"{file.rpartition('/')[0]}/{name}".lstrip("/")
    new, base = beside(leaf, "gate-new.ts"), beside(cfg, "gate-base.json")
    add = lambda file, text: lambda box: box.write(file, f"{box.read(file)}\n{text}\n")
    cut = lambda file, word: lambda box: box.write(file, "".join(l for l in box.read(file).splitlines(True) if word not in l))
    write = lambda file, text: lambda box: box.write(file, text)
    remove = lambda file: lambda box: box.remove(file)
    change = lambda file, old, to: lambda box: box.write(file, re.sub(old, to, box.read(file)))
    other = lambda tsc: lambda box: box.run(box.go, ["bash", "-c", f"{tsc} -b {r['args']}"])

    def options(**values):  # a config between the config of the project and the one that it extends
        def edit(box):
            text = box.read(cfg)
            if "gate-base" not in text:
                box.write(base, json.dumps({"extends": re.search(r'"extends": *"([^"]*)"', text)[1], "compilerOptions": {}}))
                box.write(cfg, re.sub(r'"extends": *"[^"]*"', '"extends": "./gate-base.json"', text))
            made = json.loads(box.read(base))
            made["compilerOptions"].update(values)
            box.write(base, json.dumps(made))
        return edit

    def options_back(box):
        box.write(cfg, box.read(cfg).replace("./gate-base.json", json.loads(box.read(base))["extends"]))
        box.remove(base)

    error = 'export const gateError: number = "x"'
    return [
        ("cold*", [], V),
        ("again*", [], V),
        ("leaf-touch", [lambda box: box.write(leaf, box.read(leaf))], V),
        ("leaf-body*", [add(leaf, "void 1;")], V),
        ("leaf-api*", [add(leaf, 'export const gateApi: { a: 1 | "b"; c?: string } = { a: 1 }')], V),
        ("leaf-error*", [add(leaf, error)], V),
        ("error-again*", [], V),
        ("error-stop", [add(leaf, "void 2;")], f"{V} --stopBuildOnErrors"),
        ("error-pretty", [], "-b --pretty"),
        ("leaf-repair*", [cut(leaf, "gateError")], V),
        ("dts-error", [add(leaf, "export const gateHidden = () => { class Hidden { private x = 1; y = 2 } return Hidden }")], V),
        ("dts-repair", [cut(leaf, "gateHidden")], V),
        ("syntax-error", [add(leaf, "export const gateSyntax = ;")], V),
        ("syntax-repair", [cut(leaf, "gateSyntax")], V),
        ("top-body", [add(top, "void 3;")], V),
        ("top-error*", [add(top, 'const gateTop: number = "x"; void gateTop')], V),
        ("top-repair*", [cut(top, "gateTop")], V),
        ("both-error", [add(leaf, error), add(top, "const gateTop: number = true; void gateTop")], f"{V} --stopBuildOnErrors"),
        ("both-repair", [cut(leaf, "gateError"), cut(top, "gateTop")], V),
        ("new-file", [write(new, "export interface GateNew { n: number }\n"), add(leaf, 'export type { GateNew } from "./gate-new"')], V),
        ("no-file*", [remove(new)], V),
        ("file-repair", [cut(leaf, "GateNew")], V),
        ("option-emit", [options(removeComments=True, declarationMap=False)], V),
        ("option-check*", [options(strict=False, noImplicitAny=True)], V),
        ("option-target", [options(target="es2017")], V),
        ("option-back*", [options_back], V),
        ("no-output", [remove(out)], V),
        ("no-info*", [remove(info)], V),
        ("info-version*", [change(info, r'"version":"[^"]*"', '"version":"7.0.2"')], V),
        ("info-half", [lambda box: box.write(info, box.read(info)[:len(box.read(info)) // 2])], V),
        ("info-empty", [write(info, "")], V),
        ("no-emit", [add(leaf, "void 4;")], f"{V} --noEmit"),
        ("no-emit-error", [add(leaf, error)], f"{V} --noEmit"),
        ("emit-after", [], V),
        ("repair-after", [cut(leaf, "gateError")], V),
        ("only-dts", [add(leaf, "void 5;")], f"{V} --emitDeclarationOnly"),
        ("maps", [], f"{V} --declarationMap --sourceMap"),
        ("lists", [add(leaf, "void 6;")], "-b --force --listEmittedFiles --listFiles --explainFiles --singleThreaded"),
        ("dry-new*", [add(leaf, "void 7;")], "-b --dry"),
        ("dry-force", [], "-b --dry --force -v"),
        ("force*", [], f"{V} --force"),
        ("dry-clean", [], "-b --clean --dry"),
        ("clean*", [], "-b --clean"),
        ("one-thread*", [], f"{V} --singleThreaded"),
        ("one-builder", [], f"{V} --force --builders 1 --checkers 1"),
        ("clean-error", [add(leaf, error)], "-b --clean"),
        ("cold-stop*", [], f"{V} --stopBuildOnErrors"),
        ("clean-again", [cut(leaf, "gateError")], "-b --clean"),
        ("info-of-6.0.3*", [other(TS6)], V),
        ("clean-6.0.3", [], "-b --clean"),
        ("info-of-7.0.2*", [other(TS702)], V),
        ("after-7.0.2", [add(leaf, "void 8;")], V),
    ]


def normal(result):
    """Takes out the clock, and the name of the oldest output (outputs of one moment: any of them can be the oldest)."""
    result.text = re.sub(r"^\d\d?:\d\d:\d\d [AP]M", "TIME", result.text, flags=re.M)
    result.text = re.sub(r"(is up to date because .* is older than output) '.*'", r"\1 FILE", result.text)
    result.text = re.sub(r"\x1b\[90m\d\d?:\d\d:\d\d [AP]M\x1b\[0m", "TIME", result.text)
    return result


def unsigned(box, names):
    """These files without the signatures in the build info of a noEmit project: after an edit our build info has the
    version of a file in their place (docs/t3-code-dropin.md)."""
    def clean(data):
        if b'"fileInfos"' not in data or b'"affectedFilesPendingEmit"' not in data: return data
        return re.sub(rb'\{"version":("\w+"),"impliedNodeFormat":1\}', rb"\1", re.sub(rb',"signature":(?:"\w+"|false)', b"", data))
    return [clean((box.up / n).read_bytes()) if (box.up / n).is_file() else None for n in names]


def run(g, report, builds, wanted, pool, jobs):
    slots = threading.Semaphore(jobs)

    def tsc(state, tool, argv):
        """One run in a copy of the state. Returns the result and the copy."""
        with slots:
            box = g.Box(state.repo.name, state.go, state)
            rc, text = box.run(tool, [g.TOOL / "tsc", *argv])
            after = box.files()
        touched = sorted(f for f in after if after[f][1] != state.seen.get(f, (0, 0))[1])
        return normal(g.Result(rc, text, {f: digest for f, (digest, _) in after.items()}, touched)), box

    def step(state, item, options, mine):
        """One step for Go and for the builds. Returns the state that Go left."""
        start = time.time()
        projects = REPOS[state.repo.name]["args"].split()
        argv = [options.split()[0], *projects, *options.split()[1:]]
        state.files()
        ours = {b.name: pool.submit(tsc, state, b.dir, [*argv, "--fast"] if b.fast else argv) for b in mine if wanted(item)}
        go, new = tsc(state, state.go, argv)
        answers, results, tries = [go], {}, 1 if "--singleThreaded" in options else AGAIN
        for name, future in ours.items():
            r, box = future.result()
            what, names = g.difference(go, r, new, box)
            known = what and (r.rc, r.text, r.touched) == (go.rc, go.text, go.touched) and unsigned(box, names) == unsigned(new, names)
            while r not in answers and not known and tries:
                more, other = tsc(state, state.go, argv)
                other.drop()
                answers, tries = answers + [more] * (more not in answers), tries - 1
            if not what: results[name] = ""
            elif r in answers: results[name] = "= Go gives this answer too, but not each time"
            elif known: results[name] = "= known: signatures of a noEmit project"
            else:
                results[name] = what + (f" (Go has {len(answers)} answers)" if len(answers) > 1 else "")
                report.save(item, "go", go, new, names)
                report.save(item, name, r, box, names)
            box.drop()
        if ours:
            if not (report.out / item).exists(): report.save(item, "go", go)
            report.item(item, results, f"{time.time() - start:.0f} s")
        return new

    def repo(name, go):
        mine, state = [b for b in builds if b.go == go], g.Box(name, go)
        prefix = f"build/{name}" + (f"-{go.name}" if len(kinds) > 1 else "")
        todo = [s for s in steps(REPOS[name]) if name not in SHORT or s[0].endswith("*")]
        items = [f"{prefix}/{i + 1:02}-{s[0].strip('*')}" for i, s in enumerate(todo)]
        last = max((i for i, item in enumerate(items) if wanted(item)), default=-1)
        for item, (_, edit, options) in list(zip(items, todo))[:last + 1]:
            for change in edit: change(state)
            new = step(state, item, options, mine)
            state.drop()
            state = new
        state.drop()

    kinds = sorted({b.go for b in builds})
    work = [(r, go) for r in REPOS if (g.REPOS / r).is_dir() for go in kinds]
    list(concurrent.futures.ThreadPoolExecutor(len(work)).map(lambda w: repo(*w), work))
