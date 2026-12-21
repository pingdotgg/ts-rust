#!/usr/bin/env python3
"""diff-corpus.py: compares a tsc build with the Go tsc (npm package typescript, linux-x64) on a large corpus.

Each run compares stdout, stderr, the exit code and every written file (path, mode, bytes) with the stored
output of the Go tsc. So a run needs only your binary. The data is in a Boat snapshot (~/diff), with this script:
`<prefix>-diff72` for the target pin of UPSTREAM.json (typescript@7.2.0-dev.20261208.1), `<prefix>-diff2` for 7.1.0-beta.
~/diff/pin.json names the version of the data. (`<prefix>-diff` is 7.1.0-beta without `strict` and `extra`.)

  diff-corpus.py run --bin TSC [--quick]     compare a build; exit 0 = no new difference, else 1
  diff-corpus.py show ID                     print the differences of one run of the last `run` (--out DIR)
  diff-corpus.py exec ID --bin TSC           run one ID now with TSC and with the Go tsc and print both
  diff-corpus.py extract ID DIR              write the input files of one ID to DIR, print its commands
  diff-corpus.py list [--quick]              print the run IDs
  diff-corpus.py baseline OUT_DIR...         write known.json from the results of one or more `run`s
  diff-corpus.py setup                       make files.sqfs and edits/ from public sources, in 15 minutes. Run it from
                                             a checkout of the repo, on a box of the snapshot <prefix>-bench. The version
                                             is the pin GOPORT_PIN of UPSTREAM.json, else its target
  diff-corpus.py oracle [--rounds N]         run the Go tsc and store its output (after setup; 3 rounds: 36 minutes)

From a worktree to a result, on one box (16 vCPU: 1 minute for the box and the copy, 2 for the build, then 3 to 5 for
--quick or 14 to 20 for all; Boat hosts differ in speed, and a host that is busy with other boxes takes longer):
  id=$(boat new --name diff-LANE --type xlarge --from <prefix>-diff72 --ttl 14400 --json | jq -r 'select(.event=="ready").id')
  boat push $id WORKTREE --to /home/user/src
  boat exec $id --timeout 0 --cwd src -- 'cargo +1.95.0 build --release --locked -p ts_goport --features noembed --bin tsgo'
  boat exec $id --timeout 0 -- 'python3 ~/diff/diff-corpus.py run --quick --bin ~/src/target/release/tsgo'
  boat delete $id --yes
Or copy a linux-x64 binary to the box. Each build is good: static or not, with or without PGO. But it must have
--features noembed, as the shipped tsc. With a lane box of box.sh (30 s for the build):
  scripts/goal/box.sh -l LANE build --features noembed
  scripts/goal/box.sh -l LANE get target/goport-tests/release/tsgo /tmp/LANE-tsgo
  boat scp /tmp/LANE-tsgo $id:/home/user/tsgo

`run` options:
  --bin TSC      a tsc binary, or a directory that holds `tsc` (or `tsgo`). When the directory of the binary holds
                 lib.d.ts, all its files are used as they are. Else the lib files of the snapshot go next to it.
  --out DIR      results (default ~/diff/out/<first 12 digits of the binary's sha256>[-quick]). The same command
                 continues a stopped run. --fresh starts again.
  --quick        a fixed subset of all areas: 20,532 of the 104,431 runs. It missed 3 of 15 deliberate bugs that the full
                 form caught, so make the full run before a commit that changes the checker, the emitter or the threads
  --area A,B     only these areas (see below); --only REGEX: only run IDs that match
  --known FILE   the known differences of main (default ~/diff/known.json)
  --env KEY=VAL  a variable for each run of TSC, for example --env GOPORT_FAST=1 (also for `exec`). Give --out too
  -j N           worker processes for small runs (default: the core count)
  --stop N       stop after N new differences (default 1000, 0 = never)

Areas and run IDs (<area>/<name>#<mode>):
  corpus  every compiler, conformance and transpile case of the TypeScript repo at the pin, one project per case and
          variant (the variants of Go's test runner). Modes: check (--noEmit, flags on the command line), check1
          (--checkers 1 --pretty --noErrorTruncation), strict (all optional checks: --noUnusedLocals, --checkJs,
          --exactOptionalPropertyTypes, ...), emit (tsconfig; js, d.ts and maps), emit1 (--checkers 1, and by
          case: a lower target, CommonJS, CRLF, --incremental, inline maps) and fast (our --fast against Go's check).
          Options that TypeScript 7 removed are in `check` only: they stop the type check.
  icase   the multi-file cases on a case-insensitive file system
  locale  a small set of cases that covers each error code of the corpus, in each of the 13 locales
  scen    the build, incremental, showConfig and other command line scenarios of Go's tsctests, with their edits
  watch   the watch mode scenarios of Go's tsctests: one running tsc, with the edits on disk
  cli     help, init, version, wrong options, a terminal as stdout, color variables, every --lib and --target
  real    18 real projects: check, emit, listFiles, explainFiles, traceResolution, build, incremental with an edit,
          singleThreaded, checkers 8, pretty, showConfig and fast
  err     copies of 5 real projects with 200 seeded type errors each
  extra   our own cases, for deliberate bugs that no other area showed: each rule of the union order, deep nesting (needs
          up to 512 MB of stack), a new global file in the tsbuildinfo of a --noCheck project

A difference that a second try does not show is `flaky`, and it is also a new difference. One flake is known, only in
main 91f3d021c: exit code -11 with the right output, about once in 500,000 runs. It is a bug of that build, not of this
tool: pthread_detach of glibc reads the stack of a thread that has just ended (glibc bug 19951; `dmesg` says
libc.so.6[9dd70). core2 at eed1fd17d does not have it, so an exit code -11 of a later build is a new bug.
IDs whose Go output changes from run to run keep every Go output that `oracle` saw. The result must be one of them, or have the same
stdout lines in another order (`reordered`). A --traceResolution run with threads also counts as `reordered` when only
the "earlier cached lookups" words differ: in Go they depend on the thread order. The single-threaded trace runs are
exact. A watch run is also `reordered` when only the number of rebuilds after an edit differs, or when a second or third
try is equal (file event timing).

Our --fast uses up to 16 checkers, by the core count. Its known differences are for 16 vCPU (Boat --type xlarge).

Masked before the comparison: the clock time of build mode, the output that "is up to date" names (the oldest one, by
a clock of a few ms), the times and memory of --diagnostics, the times and the sampled events in a --generateTrace file,
the number of an internal symbol name, and the thread id in the crash message of our binary.
"""
import argparse
import collections
import copy
import ctypes
import difflib
import fcntl
import hashlib
import itertools
import json
import lzma
import multiprocessing as mp
import os
import pickle
import posixpath
import queue
import re
import select
import shutil
import signal
import sqlite3
import stat
import struct
import subprocess
import sys
import termios
import threading
import time
import traceback
import warnings
from concurrent.futures import ThreadPoolExecutor
from multiprocessing.connection import wait as conn_wait
from pathlib import Path

DATA = Path(os.environ.get("DIFF_DATA", str(Path.home() / "diff")))
IMAGE, FILES = DATA / "files.sqfs", Path("/var/tmp/diff-files")  # all input files and where they are mounted
BENCH = Path(os.environ.get("BENCH_DATA", str(Path.home() / "bench")))
REPO = Path(__file__).resolve().parents[2] if len(Path(__file__).resolve().parents) > 2 else Path("/")
T0 = 1_600_000_000 * 10**9  # the mtime of every input file (build mode compares mtimes)
RESERVED = {".tsc", ".lib", ".io", ".up", "proc", "dev", "lib64"}
SMALL_TIMEOUT, BIG_TIMEOUT = 60, 300  # seconds for one command, but at least 30 times the time of the Go tsc

# ---------------------------------------------------------------------------------------------------------------
# Options (tsc/internal/tsoptions/declarations_generated.go)

OPTIONS = {n.lower(): n for n in """
help watch preserveWatchOutput listFiles explainFiles listEmittedFiles pretty traceResolution diagnostics
extendedDiagnostics incremental declaration declarationMap emitDeclarationOnly sourceMap inlineSourceMap noCheck
deduplicatePackages noEmit assumeChangesOnlyAffectDirectDependencies quiet singleThreaded runExternalCode all version
init showConfig listFilesOnly ignoreConfig allowJs checkJs composite removeComments importHelpers downlevelIteration
isolatedModules verbatimModuleSyntax isolatedDeclarations erasableSyntaxOnly libReplacement strict noImplicitAny
strictNullChecks strictFunctionTypes strictBindCallApply strictPropertyInitialization strictBuiltinIteratorReturn
noImplicitThis useUnknownInCatchVariables alwaysStrict stableTypeOrdering noUnusedLocals noUnusedParameters
exactOptionalPropertyTypes noImplicitReturns noFallthroughCasesInSwitch noUncheckedIndexedAccess noImplicitOverride
noPropertyAccessFromIndexSignature allowSyntheticDefaultImports esModuleInterop preserveSymlinks allowUmdGlobalAccess
allowImportingTsExtensions rewriteRelativeImportExtensions resolvePackageJsonExports resolvePackageJsonImports
noUncheckedSideEffectImports inlineSources experimentalDecorators emitDecoratorMetadata resolveJsonModule
allowArbitraryExtensions skipDefaultLibCheck emitBOM noErrorTruncation noLib noResolve stripInternal disableSizeLimit
disableSourceOfProjectReferenceRedirect disableSolutionSearching disableReferencedProjectLoad noEmitHelpers
disableDynamicImportExtensionRewriting
noEmitOnError preserveConstEnums skipLibCheck allowUnusedLabels allowUnreachableCode forceConsistentCasingInFileNames
useDefineForClassFields
locale project outFile outDir rootDir tsBuildInfoFile baseUrl sourceRoot mapRoot jsxFactory jsxFragmentFactory
jsxImportSource reactNamespace declarationDir ignoreDeprecations
checkers maxNodeModuleJsDepth target module jsx moduleResolution newLine moduleDetection
lib rootDirs typeRoots types moduleSuffixes customConditions""".split()}
STRINGS = set("""locale project outfile outdir rootdir tsbuildinfofile baseurl sourceroot maproot jsxfactory
jsxfragmentfactory jsximportsource reactnamespace declarationdir ignoredeprecations""".split())
NUMBERS = {"checkers", "maxnodemodulejsdepth"}
LISTS = {"lib", "rootdirs", "typeroots", "types", "modulesuffixes", "customconditions"}
CONFIG_ONLY = {"composite", "rootdirs", "disablesourceofprojectreferenceredirect", "disablesolutionsearching",
               "disablereferencedprojectload"}
ENUMS = {
    "target": ["es5", "es6", "es2015", "es2016", "es2017", "es2018", "es2019", "es2020", "es2021", "es2022", "es2023",
               "es2024", "es2025", "es2026", "esnext"],
    "module": ["commonjs", "amd", "system", "umd", "es6", "es2015", "es2020", "es2022", "esnext", "node16", "node18",
               "node20", "nodenext", "preserve"],
    "moduleresolution": ["node16", "nodenext", "bundler", "classic", "node", "node10"],
    "jsx": ["preserve", "react-native", "react-jsx", "react-jsxdev", "react"],
    "moduledetection": ["auto", "legacy", "force"],
    "newline": ["crlf", "lf"],
}
SAME_VALUE = {"es6": "es2015", "node": "node10"}
BOOLS = set(OPTIONS) - STRINGS - NUMBERS - LISTS - set(ENUMS)
VARY = (BOOLS - {"help", "watch", "runexternalcode", "showconfig", "listfilesonly", "ignoreconfig"}) | set(ENUMS)
# Options of Go's test harness that are not tsc options (or that tsc does not know).
HARNESS = set("""usecasesensitivefilenames baselinefile includebuiltfile filename libfiles noimplicitreferences
currentdirectory symlink link notypesandsymbols fullemitpaths reportdiagnostics capturesuggestions typescriptversion
allownontsextensions suppressoutputpathcheck checkorder""".split())
LOCALES = "cs de es fr it ja ko pl pt-br ru tr zh-cn zh-tw".split()


def removed(name, value):
    """True for an option that TypeScript 7 rejects with a program diagnostic, so it checks no types."""
    v = value.lower()
    if name not in OPTIONS or name in ("baseurl", "outfile", "downleveliteration"):
        return True
    if name in ("alwaysstrict", "esmoduleinterop", "allowsyntheticdefaultimports"):
        return v == "false"
    if name in ENUMS and v not in ENUMS[name]:
        return True
    return (name, v) in {("target", "es5"), ("module", "amd"), ("module", "system"), ("module", "umd"),
                         ("moduleresolution", "classic"), ("moduleresolution", "node"), ("moduleresolution", "node10")}


# ---------------------------------------------------------------------------------------------------------------
# Test cases: the parsing rules of tsc/internal/testrunner/test_case_parser.go and testutil/harnessutil

OPTION_RE = re.compile(rb"^/{2}\s*@(\w+)\s*:\s*([^\r\n]*)", re.M)
LINK_RE = re.compile(rb"^/{2}\s*@link\s*:\s*([^\r\n]*)\s*->\s*([^\r\n]*)")


def b2s(b):
    return b.decode("utf-8", "surrogateescape")


def s2b(s):
    return s.encode("utf-8", "surrogateescape")


def absolute(name, cwd):
    """The path on disk of a unit. A DOS path (c:/x) is a relative path for Linux."""
    return posixpath.normpath(posixpath.join(cwd, name.replace("\\", "/")))


class Case:
    def __init__(self, path, rel):
        self.rel = rel
        raw = path.read_bytes()
        text = raw
        if raw[:2] in (b"\xff\xfe", b"\xfe\xff"):
            text = raw.decode("utf-16").encode()
        text = text.removeprefix(b"\xef\xbb\xbf")
        self.settings = {}
        for m in OPTION_RE.finditer(text):
            self.settings[b2s(m[1]).lower()] = b2s(m[2]).strip().removesuffix(";")
        nl = b"\r\n" if b"\r\n" in text else b"\n"
        self.links, self.units, self.cwd = {}, [], "/.src"
        name, content, linked = None, [], []
        for line in re.split(rb"\r?\n", text):
            if m := LINK_RE.match(line):
                self.links[b2s(m[2]).strip()] = b2s(m[1]).strip()
                continue
            m = OPTION_RE.match(line)
            if not m:
                if content or line:
                    content.append(line)
                continue
            key, value = b2s(m[1]).lower(), b2s(m[2]).strip()
            if key == "currentdirectory":
                self.cwd = value
            if key == "symlink" and name is not None:
                linked += [(x.strip(), name) for x in value.split(",") if x.strip()]
            if key == "filename":
                if name is not None:
                    self.units.append((name, nl.join(content)))
                name, content = value, []
        if name is None:
            self.units.append((posixpath.basename(rel), raw))
        else:
            self.units.append((name, nl.join(content)))
        self.cwd = absolute(self.cwd, "/.src")
        self.links.update(linked)

    def variants(self):
        """[(description, options)] as GetFileBasedTestConfigurations."""
        fixed, vary = {}, []
        for k, v in self.settings.items():
            if k not in VARY:
                fixed[k] = v
                continue
            values = split_values(k, v)
            if len(values) > 1:
                vary.append((k, values))
            elif values:
                fixed[k] = values[0]
        vary.sort()
        if not vary:
            return [("", fixed)]
        out = []
        for combo in itertools.product(*(vals for _, vals in vary)):
            opts = {k: v for (k, _), v in zip(vary, combo)}
            out.append((",".join(f"{k}={v.lower()}" for k, v in opts.items()), {**fixed, **opts}))
        return out


def split_values(name, value):
    star, include, exclude = False, [], []
    for s in value.split(","):
        s = s.strip()
        if s == "*":
            star = True
        elif s[:1] in ("-", "!"):
            exclude.append(s[1:])
        elif s:
            include.append(s)
    norm = lambda s: SAME_VALUE.get(s.lower(), s.lower())
    if star:
        include += ENUMS.get(name, ["true", "false"])
    values = {}
    for s in include:
        values.setdefault(norm(s), s)
    for s in exclude:
        values.pop(norm(s), None)
    return list(values.values())


def cli_args(opts):
    out = []
    for k, v in opts.items():
        out += ["--" + OPTIONS.get(k, k), ",".join(x.strip() for x in v.split(",")) if k in LISTS else v]
    return out


def json_options(opts):
    out = {}
    for k, v in opts.items():
        if k in LISTS:
            out[OPTIONS[k]] = [x.strip() for x in v.split(",") if x.strip()]
        elif k in NUMBERS:
            out[OPTIONS[k]] = int(v)
        elif k in BOOLS and v.lower() in ("true", "false"):
            out[OPTIONS[k]] = v.lower() == "true"
        else:
            out[OPTIONS[k]] = v
    return out


def pick(key, n):
    """A stable number 0..n-1 for a key."""
    return int.from_bytes(hashlib.blake2b(key.encode("utf-8", "surrogateescape"), digest_size=4).digest(), "big") % n


JS_EXT = (".js", ".jsx", ".mjs", ".cjs")
# The mode `strict`: all optional checks. Few cases turn them on, so a lost check of an option did not show.
STRICT = dict.fromkeys("""strict nounusedlocals nounusedparameters noimplicitreturns nofallthroughcasesinswitch allowjs checkjs
nouncheckedindexedaccess exactoptionalpropertytypes noimplicitoverride nopropertyaccessfromindexsignature""".split(), "true")
STRICT.update(allowunusedlabels="false", allowunreachablecode="false")


def case_tasks(case, area="corpus"):
    """One task per variant: the files, and the runs on them."""
    seen = set()
    for desc, opts in case.variants():
        cwd = case.cwd
        base = f"{area}/{case.rel}" + (f"({desc})" if desc else "")
        opts = {k: v for k, v in opts.items() if k not in ("filename", "symlink", "link", "currentdirectory")}
        harness = {k: v for k, v in opts.items() if k in HARNESS}
        raw = {k: v for k, v in opts.items() if k not in HARNESS}
        clean = {k: v for k, v in raw.items() if not removed(k, v)}
        files = {absolute(n, cwd): c for n, c in case.units}
        config = next((n for n, _ in case.units if posixpath.basename(n).lower() in ("tsconfig.json", "jsconfig.json")),
                      None)
        units = [(n, c) for n, c in case.units if n != config]
        if not units:
            units = case.units
        # Go's rule: when the last file uses require or a reference path, only it is a root file.
        last = units[-1]
        if "noimplicitreferences" in harness or b"require(" in last[1] or re.search(rb"reference\spath", last[1]):
            roots = [last[0]]
        else:
            roots = [n for n, _ in units]
        roots = [n for n in roots if not n.endswith((".json", ".tsbuildinfo"))]
        for lib in harness.get("libfiles", "").split(","):
            lib = lib.strip()
            if lib and not (lib == "lib.d.ts" and clean.get("nolib", "").lower() != "true"):
                roots.append("/.lib/" + lib)
        for o in (raw, clean):
            o.setdefault("skipdefaultlibcheck", "true")
        cfg_text = b""
        if config:
            cfg_text = files[absolute(config, cwd)]
            target = ["-p", config]
            for k in CONFIG_ONLY & set(clean):
                del clean[k]
        else:
            target = roots
        links = {absolute(k, cwd): absolute(v, cwd) for k, v in case.links.items()}
        runs = []

        def run(mode, args, add=None, **more):
            runs.append({"id": f"{base}#{mode}", "args": args, "add": add or {}, "cwd": cwd, **more})

        # check: the options as flags, also the removed ones.
        noemit = {k: v for k, v in raw.items() if k != "noemit"}
        check = [*target, "--noEmit", *cli_args(noemit)]
        run("check", check)
        run("fast", [*check, "--fast"], like=f"{base}#check")
        # check1: one checker, pretty output, long types. A resolution trace is only stable in one thread.
        traced = clean.get("traceresolution", "").lower() == "true" or b"traceResolution" in cfg_text
        single = ["--singleThreaded"] if traced else ["--checkers", "1"]
        one = {k: v for k, v in clean.items() if k not in ("noemit", "checkers", "pretty", "noerrortruncation")}
        extra = ["--noEmit", *single, "--pretty", "--noErrorTruncation", *(["--explainFiles"] if pick(base, 8) == 0 else [])]

        def with_config(o):
            """The options in a tsconfig.json next to the files."""
            text = json.dumps({"compilerOptions": json_options(o), "files": roots}, indent=2)
            return {posixpath.join(cwd, "tsconfig.json"): text.encode()}

        if config or not CONFIG_ONLY & set(one):
            run("check1", [*target, *extra, *cli_args(one)])
        else:
            run("check1", extra, with_config(one))
        strict = {k: v for k, v in one.items() if k not in CONFIG_ONLY} | STRICT
        run("strict", [*target, "--noEmit", *single, "--noErrorTruncation", *cli_args(strict)])
        # emit: js, d.ts and maps, with the options in a tsconfig.
        emit = {k: v for k, v in clean.items() if k not in ("noemit", "checkers")}
        emit.update(declaration="true", declarationmap="true")
        inline = emit.get("inlinesourcemap", "").lower() == "true"
        if not inline:
            emit["sourcemap"] = "true"
        if (emit.get("allowimportingtsextensions", "").lower() == "true" or b"allowImportingTsExtensions" in cfg_text) and \
                emit.get("emitdeclarationonly", "").lower() != "true":
            emit.setdefault("rewriterelativeimportextensions", "true")
        if any(n.endswith(JS_EXT) for n, _ in units) and "outdir" not in emit and b'"outDir"' not in cfg_text:
            emit["outdir"] = "__out"
        # emit1: the same with one checker, and by case with other output options.
        emit1, kind = dict(emit), pick(base, 6)
        if kind == 0:
            emit1["newline"] = "crlf"
        elif kind == 1:
            emit1["incremental"] = "true"
        elif kind == 2:
            emit1.pop("sourcemap", None)
            emit1.update(inlinesourcemap="true", inlinesources="true")
        elif kind == 3:
            emit1["listemittedfiles"] = "true"
        if not config:
            if kind not in (1, 3):
                emit1.setdefault("target", {0: "es2015", 2: "es2017", 4: "es2020", 5: "es2022"}[kind])
            if kind in (0, 2, 4) and not {"module", "moduleresolution"} & set(emit1):
                emit1["module"] = "commonjs"
        if config:
            run("emit", [*target, "--noEmit", "false", *cli_args(emit)])
            run("emit1", [*target, "--noEmit", "false", *single, *cli_args(emit1)])
        else:
            run("emit", [], with_config(emit))
            run("emit1", single, with_config(emit1))
        # Variants that differ only in a removed option give the same clean runs.
        keep = []
        for r in runs:
            key = json.dumps([r["args"], {k: b2s(v) for k, v in r["add"].items()}, r.get("like") and "fast"])
            if key not in seen:
                seen.add(key)
                keep.append(r)
        ids = {r["id"] for r in keep}
        keep = [r for r in keep if r.get("like", r["id"]) in ids]
        yield {"files": files, "links": links, "dirs": [cwd], "runs": keep}


def corpus_cases(ids=None):
    """(path, name) of the cases. ids: only the cases of these runs, because it takes seconds to parse all."""
    names = {re.sub(r"(\.[cm]?[tj]sx?)\(.*", r"\1", i.split("/", 1)[1].split("#")[0]) for i in ids or ()}
    root = FILES / "src/TypeScript/tsc/testdata/tests/cases"
    for suite in ("compiler", "conformance", "transpile"):
        pattern = re.compile(r"\.[cm]?[tj]sx?$" if suite == "transpile" else r"\.tsx?$")
        for path in sorted((root / suite).rglob("*")):
            rel = str(path.relative_to(root))
            if (ids is None or rel in names) and pattern.search(path.name) and path.is_file():
                yield path, rel


def corpus_tasks(ids):
    for path, rel in corpus_cases(ids):
        case = Case(path, rel)
        for task in case_tasks(case):
            if rel.startswith("transpile/"):
                for r in task["runs"]:  # transpile cases are for --isolatedModules without a type check
                    if r["add"]:
                        name, text = next(iter(r["add"].items()))
                        cfg = json.loads(text)
                        cfg["compilerOptions"].update(isolatedModules=True, noCheck=True)
                        r["add"] = {name: json.dumps(cfg, indent=2).encode()}
            yield task


def icase_tasks(ids):
    """The multi-file cases with relative names again, on a case-insensitive file system."""
    for path, rel in corpus_cases(ids):
        text = path.read_bytes()
        insensitive = re.search(rb"@useCaseSensitiveFileNames\s*:\s*false", text, re.I)
        if not insensitive and (len(re.findall(rb"^//\s*@filename", text, re.M | re.I)) < 2 or pick(rel, 4)):
            continue
        for task in case_tasks(Case(path, rel), "icase"):
            task["runs"] = [r for r in task["runs"] if r["id"].endswith(("#check", "#emit"))]
            task["casefold"] = True
            if task["runs"]:
                yield task


def locale_tasks(store):
    """Cases that together have each error code of the corpus, with --locale."""
    ids = set(store.meta("locale_cases") or [])
    wanted = {i.split("#")[0] for i in ids}
    names = {re.sub(r"\([^()]*=[^()]*\)$", "", w).removeprefix("corpus/") for w in wanted}
    for path, rel in corpus_cases():
        if rel not in names:
            continue
        for task in case_tasks(Case(path, rel)):
            check = [r for r in task["runs"] if r["id"] in ids]
            if check:
                base = check[0]["id"].removeprefix("corpus/").split("#")[0]
                args = [*check[0]["args"], *(["--singleThreaded"] if is_loose(check[0]) else [])]
                task["runs"] = [{**check[0], "id": f"locale/{base}#{loc}", "args": [*args, "--locale", loc,
                                 *(["--pretty"] if n % 2 else [])]} for n, loc in enumerate(LOCALES)]
                yield task


# ---------------------------------------------------------------------------------------------------------------
# Scenarios: the inputs, commands and edits in the baselines of Go's tsctests


def scenario_tasks(watch=False):
    root = FILES / "src/TypeScript/tsc/testdata/baselines/reference"
    for kind in ("tsbuildWatch", "tscWatch") if watch else ("tsbuild", "tsc"):
        for path in sorted((root / kind).rglob("*.js")):
            rel = f"{kind}/{path.relative_to(root / kind)}".removesuffix(".js")
            task = scenario(b2s(path.read_bytes()), rel, watch)
            if task:
                yield task


def scenario(text, rel, watch):
    # The line of a command starts with `tsc`, in the baselines up to 7.1 with `tsgo`.
    m = re.match(r"currentDirectory::(.*)\nuseCaseSensitiveFileNames::(\w+)\nInput::\n", text)
    if not m or not m[1].startswith("/"):
        return None  # a Windows root
    cwd = m[1]
    # The input files, then for each command its line and output. An edit writes its files before its command.
    parts = re.split(r"^Edit \[\d+\]:: .*\n", text[m.end():], flags=re.M)
    steps, files, links = [], {}, {}
    for n, part in enumerate(parts):
        c = re.search(r"^\nOutput::()$" if watch and n else r"^ts(?:c|go)( .*)?$", part, re.M)
        if not c:
            return None
        edit = {}
        head = part[:c.start()].removesuffix("\n")  # the list ends with an empty line
        for e in re.finditer(r"^//// \[([^\]\n]+)\] (?:-> ([^\n]*) )?\*([\w ]+)\* ?\n(.*?)(?=^//// \[|\Z)", head,
                             re.M | re.S):
            name, target, what, body = e[1], e[2], e[3], e[4]
            if not name.startswith("/"):
                return None
            if target:
                (links if n == 0 else edit)[name] = target if n == 0 else ["link", target]
            elif what in ("new", "modified"):
                body = body.removesuffix("\n")
                (files if n == 0 else edit)[name] = s2b(body)
            elif what == "deleted":
                edit[name] = None
            elif what in ("mTime changed", "rewrite with same content"):
                edit[name] = ["touch"]
        args = (c[1] or "").split()
        if pick(rel, 2) and not (watch and n):
            args.append("--pretty")
        steps.append({"args": args, "edit": edit})
        if watch:  # does Go print something after this edit?
            steps[-1]["prints"] = bool(re.search(r"^Output::\n(?!\n*(\Z|////|[\w. ]+::))", part, re.M))
    if not watch and any({"--w", "-w", "--watch"} & set(s["args"]) for s in steps):
        return None
    if any(a in ("--generateTrace", "--generateCpuProfile", "--pprofDir") for s in steps for a in s["args"]):
        return None
    return {"files": files, "links": links, "dirs": [cwd], "casefold": m[2] == "false",
            "runs": [{"id": f"{'watch' if watch else 'scen'}/{rel}#run", "cwd": cwd, "steps": steps,
                      **({"watch": True} if watch else {})}]}


# ---------------------------------------------------------------------------------------------------------------
# Command line runs without a project

def cli_tasks():
    files = {
        "/.src/a.ts": b"import { b } from './b';\nexport const a: string = b;\ninterface Window { document: number }\n"
                      b"declare global { interface Array<T> { length: string } var Promise: number; }\n",
        "/.src/b.ts": b"export const b = 1;\n[1].at(0).toFixed(); new Map([[1, 'x']]).get('y');\n",
        "/.src/flags.txt": b"--strict false\n--target es2020 b.ts",
        "/.src/proj/tsconfig.json": b'{ "compilerOptions": { "outDir": "out", "noSuchOption": 1, "target": "es3" } }',
        "/.src/proj/x.ts": b"export let x: number = '';\n",
        "/.src/bad/tsconfig.json": b'{ "compilerOptions": { "strict": "yes", }, "files": [ "missing.ts" ], }}',
    }
    runs = []

    def run(name, *args, **more):  # tty: the columns of a terminal as stdout; env: more variables
        runs.append({"id": f"cli/{name}", "args": list(args), "add": {}, "cwd": "/.src", **more})

    run("none")
    run("help", "--help")
    run("help-short", "-h")
    run("help-pretty", "--help", "--pretty")
    run("all", "--all")
    run("all-pretty", "--all", "--pretty")
    run("help-build", "--build", "--help")
    run("version", "--version")
    run("version-short", "-v")
    run("init", "--init")
    run("init-options", "--init", "--strict", "false", "--target", "es2020", "--lib", "es2020,dom", "--outDir", "x")
    run("init-exists", "--init", "-p", "proj")
    run("unknown-option", "a.ts", "--noSuchOption", "--strct", "true")
    run("missing-value", "a.ts", "--target")
    run("bad-value", "a.ts", "--target", "es4", "--module", "x", "--jsx", "no", "--lib", "es9,dom")
    run("bad-number", "a.ts", "--checkers", "x")
    run("missing-file", "nope.ts")
    run("missing-project", "-p", "nope")
    run("project-and-files", "-p", "proj", "a.ts")
    run("project-options", "-p", "proj")
    run("project-bad", "-p", "bad")
    run("project-list", "-p", "proj", "--listFilesOnly")
    run("project-show", "-p", "proj", "--showConfig")
    run("show-files", "a.ts", "--showConfig", "--strict", "--module", "nodenext")
    run("response-file", "@flags.txt", "--listFiles")
    run("response-missing", "@none.txt")
    run("build-options", "--build", "--strict", "--outDir", "x")
    run("build-last", "a.ts", "--build")
    run("build-dry-clean", "-b", "proj", "--dry", "--clean")
    run("list", "a.ts", "--listFiles", "--listEmittedFiles", "--outDir", "o", "--declaration")
    run("explain", "a.ts", "--explainFiles", "--noEmit")
    run("explain-pretty", "a.ts", "--explainFiles", "--noEmit", "--pretty")
    run("trace", "a.ts", "--traceResolution", "--noEmit", "--singleThreaded")
    run("quiet", "a.ts", "--quiet", "--noEmit")
    run("diagnostics", "b.ts", "--diagnostics", "--noEmit", "--singleThreaded")
    run("extended-diagnostics", "b.ts", "--extendedDiagnostics", "--noEmit", "--singleThreaded")
    run("locale-bad", "a.ts", "--locale", "xx-yy", "--noEmit")
    run("trace-files", "b.ts", "--generateTrace", "t", "--noEmit", "--singleThreaded")
    for columns in (60, 100, 200):
        run(f"tty-{columns}-help", "--help", tty=columns)
        run(f"tty-{columns}-all", "--all", tty=columns)
    run("tty-help-build", "--build", "--help", tty=100)
    run("tty-help-de", "--all", "--locale", "de", tty=100)
    run("tty-help-ja", "--all", "--locale", "ja", tty=100)
    run("tty-check", "a.ts", "--noEmit", tty=100)
    run("tty-check-plain", "a.ts", "--noEmit", "--pretty", "false", tty=100)
    run("tty-build", "-b", "proj", "--verbose", tty=100)
    run("tty-init", "--init", tty=100)
    run("tty-version", "--version", tty=100)
    run("tty-none", tty=100)
    run("tty-no-color", "a.ts", "--noEmit", tty=100, env={"NO_COLOR": "1"})
    run("tty-dumb", "a.ts", "--noEmit", tty=100, env={"TERM": "dumb"})
    run("tty-rich-help", "--help", tty=100, env={"COLORTERM": "truecolor"})
    run("tty-256-help", "--help", tty=100, env={"TERM": "xterm-256color"})
    run("tty-vscode-help", "--help", tty=100, env={"TERM_PROGRAM": "vscode"})
    run("tty-windows-help", "--help", tty=100, env={"OS": "Windows_NT"})
    run("force-color", "a.ts", "--noEmit", env={"FORCE_COLOR": "1"})
    run("force-color-help", "--help", env={"FORCE_COLOR": "3"})
    run("force-no-color", "a.ts", "--noEmit", tty=100, env={"FORCE_COLOR": "0"})
    for loc in LOCALES:
        run(f"locale-{loc}-help", "--all", "--locale", loc)
        run(f"locale-{loc}-build-help", "--build", "--help", "--locale", loc)
        run(f"locale-{loc}-explain", "a.ts", "--explainFiles", "--noEmit", "--locale", loc)
        run(f"locale-{loc}-init", "--init", "--locale", loc)
    # Every lib file is parsed, bound, checked and reported (related places in the libs).
    for t in ENUMS["target"]:
        run(f"target-{t}", "a.ts", "--target", t, "--noEmit", "--pretty")
        run(f"target-{t}-files", "b.ts", "--target", t, "--listFiles", "--explainFiles", "--noEmit", "--skipLibCheck")
    lib_dir = oracle_lib()
    for f in sorted(p.name for p in lib_dir.glob("lib.*.d.ts")):
        name = f[4:-5]
        run(f"lib-{name}", "a.ts", "--lib", name, "--noEmit", "--pretty", "--listFiles")
    task = {"files": files, "links": {}, "dirs": ["/.src"], "runs": []}
    for i in range(0, len(runs), 12):
        yield {**task, "runs": runs[i:i + 12]}


def extra_tasks():
    """Our own cases, for deliberate bugs that no other area showed."""
    # Each needs a deep stack, as Go has it (up to 1 GB): `chain` fails with 256 MB, `parens` with 64 MB.
    sources = {"chain": "declare const s: any; s" + ".a()" * 200_000 + ";",
               "parens": "export const v = " + "(" * 200_000 + "1" + ")" * 200_000 + ";",
               "calls": "export function g(x: any): any { return " + "g(" * 12_000 + "1" + ")" * 12_000 + "; }",
               "tuples": "export type T = " + "[" * 12_000 + "1" + "]" * 12_000 + ";",
               "blocks": "declare const c: boolean; " + "if (c) { " * 10_000 + "}" * 10_000,
               "sum": "export const v = " + "+".join("1" * 25_000) + ";"}
    for name, text in sources.items():
        runs = [("check", ["--noEmit"]), ("fast", ["--noEmit", "--fast"])]
        if name in ("parens", "calls", "tuples", "sum"):
            runs.append(("emit", ["--declaration", "--outDir", "out"]))
        yield {"files": {"/.src/a.ts": text.encode()}, "links": {}, "dirs": ["/.src"], "runs": [
            {"id": f"extra/deep-{name}#{mode}", "args": ["a.ts", "--skipLibCheck", *args], "add": {}, "cwd": "/.src",
             **({"like": f"extra/deep-{name}#check"} if mode == "fast" else {})} for mode, args in runs]}

    # Each rule of the type order (compareTypes): unions with their parts in the reverse order, printed in errors.
    unions = """3 | 2 | 1; "c" | "b" | "a"; 3n | 2n | -1n; F.X | E.C | E.A | E.B; typeof s2 | typeof s1; { b: 1 } | { a: 1 }
        (() => 2) | (() => 1) | (new () => 2) | (new () => 1); readonly [1] | [2] | [1, 1] | [1?] | [...1[]] | [b: 1] | [a: 1] | [1]
        Set<1> | Promise<2> | Promise<1> | 2[] | 1[]; Pair<2, 1> | Pair<1, 2> | Pair<1, 1> | Box<V> | Box<U>; W | V | U | T
        keyof V | keyof U; U[keyof U] | T[K2] | T[K1]; `b${string}` | `a${string}` | `${number}a`; Tree<V> | Tree<U> | Tree<1>
        Uppercase<`${string}x`> | Lowercase<`${string}x`> | Capitalize<V & string> | Capitalize<U & string>
        (V extends string ? 1 : 2) | (U extends string ? 1 : 2) | (U extends number ? 1 : 2); Cond<V> | Cond<U> | Cond<T>
        { [P in keyof V]: 1 } | { [P in keyof U]: 1 }; Readonly<U> | Partial<V> | Partial<U>; (V & { x: 1 }) | (U & { x: 1 })
        typeof id<2> | typeof id<1>; undefined | null | void | string | symbol | object | bigint | number | boolean
        ReturnType<typeof unbox<{ b: 1 }>> | ReturnType<typeof unbox<{ a: 1 }>>; Later[] | [Later] | Later""".replace("\n", ";").split(";")
    text = """enum E { A, B, C } enum F { X } declare const s1: unique symbol, s2: unique symbol; interface Box<T> { box: T }
type Pair<A, B> = { a: A; b: B }; type Tree<T> = { t: T; next: Tree<T>[] }; type Cond<T> = T extends string ? { c: T } : [T];
type Later = { l: Later[] | [Later] }; declare function id<T>(x: T): T; declare function box<T>(x: T): Box<T>;
declare function unbox<T>(o: { [K in keyof T]: Box<T[K]> }): T;
function f<T, K1 extends keyof T, K2 extends keyof T, U, V, W>() {
  const back: never = Math.random() ? unbox({ b: box(1) }) : unbox({ a: box(1) });
""" + "".join(f"  let v{i}!: {u.strip()}; const n{i}: never = v{i};\n" for i, u in enumerate(unions)) + "}\n"
    check = ["a.ts", "--noEmit", "--noErrorTruncation", "--target", "esnext"]
    yield {"files": {"/.src/a.ts": text.encode()}, "links": {}, "dirs": ["/.src"], "runs": [
        {"id": "extra/union-order#check", "args": check, "add": {}, "cwd": "/.src"},
        {"id": "extra/union-order#fast", "args": [*check, "--fast"], "add": {}, "cwd": "/.src", "like": "extra/union-order#check"}]}

    # A global file that comes into a project without a check: the tsbuildinfo has it without a signature.
    def config(**options):
        return json.dumps({"compilerOptions": {"incremental": True, "types": [], **options}}).encode()
    steps = [{}, {"/.src/b.ts": b"var q = 1;\ninterface Array<T> { extra: T }\n"},
             {"/.src/tsconfig.json": config(outDir="out", declaration=True)}, {"/.src/b.ts": b"var q = '';\n"},
             {"/.src/b.ts": None}]
    yield {"files": {"/.src/a.ts": b"export const a = [1];\n", "/.src/tsconfig.json": config(noCheck=True, noEmit=True)},
           "links": {}, "dirs": ["/.src"], "runs": [{"id": "extra/global-file-unchecked#run", "cwd": "/.src",
                                                     "steps": [{"args": [], "edit": e} for e in steps]}]}


# ---------------------------------------------------------------------------------------------------------------
# Real projects


def oracle_lib():
    return FILES / "npm/node_modules/@typescript/typescript-linux-x64/lib"


class Project:
    """A real project. flags: for each run. emit, build: more flags for these modes. add: files that the runs need.
    more: {mode: arguments} of extra runs. weight and ram: the cores and the GB that the Go tsc needs."""

    def __init__(self, name, repo, config, flags="", emit="", build="", cwd=".", weight=1.0, ram=1.5, add=None, more=None):
        self.name, self.repo, self.config, self.cwd = name, repo, config, cwd
        self.flags, self.emit, self.build = flags.split(), emit.split(), build.split()
        self.weight, self.ram, self.add, self.more = weight, ram, add or {}, more or {}
        self.train = repo.startswith("train/")

    def lower(self):
        return FILES / self.repo.replace("bench/", "repos/")

    def mount(self):
        return "/w/" + self.repo


NOINC = "--incremental false"
EMIT = "--noEmit false --declaration --sourceMap --declarationMap"
OUT = EMIT + " --outDir __out"
REWRITE = OUT + " --rewriteRelativeImportExtensions"
T3 = "--incremental false --composite false"
T3_CONFIG = "tsconfig.noeffect.json"
T3_PARTS = ["packages/shared", "packages/client-runtime", "apps/mobile", "apps/web", "apps/server"]


def solution(*configs):
    return json.dumps({"files": [], "references": [{"path": c} for c in configs]}, indent=2)


PROJECTS = [
    Project("vscode", "bench/vscode", "src/tsconfig.json", NOINC, EMIT, weight=9, ram=6.5),
    # --quiet: the Go tsc panics when it prints a declaration error of Sentry (TS4032).
    Project("sentry", "bench/sentry", "tsconfig.json", NOINC, REWRITE + " --quiet", weight=8, ram=5.5),
    Project("playwright", "bench/playwright", "tsconfig.json", NOINC, OUT),
    Project("typeorm", "bench/typeorm", "packages/typeorm/tsconfig.bench.json", NOINC, EMIT),
    Project("excalidraw", "bench/excalidraw", "tsconfig.bench.json", NOINC, OUT, weight=2, ram=2),
    Project("trpc-server", "bench/trpc", "packages/server/tsconfig.json", NOINC, REWRITE, "--noEmit"),
    Project("t3-server", "bench/t3code", T3_CONFIG, T3, REWRITE + " --rootDir ../..", cwd="apps/server", weight=7, ram=5),
    Project("t3-web", "bench/t3code", T3_CONFIG, T3, REWRITE + " --rootDir ../..", cwd="apps/web", weight=4, ram=3.5),
    Project("t3-mobile", "bench/t3code", T3_CONFIG, T3, REWRITE + " --rootDir ../..", cwd="apps/mobile", weight=3, ram=2.5),
    Project("t3-client-runtime", "bench/t3code", T3_CONFIG, T3, REWRITE + " --rootDir src", cwd="packages/client-runtime",
            weight=2, ram=1.6),
    Project("t3-shared", "bench/t3code", T3_CONFIG, T3, REWRITE + " --rootDir src", cwd="packages/shared"),
    Project("query", "train/projects/query", "packages/query-core/tsconfig.prod.json", "", OUT),
    Project("hono", "train/projects/hono", "tsconfig.build.json", "", EMIT,
            add={"tsconfig.dc.json": solution("tsconfig.build.json", "tsconfig.spec.json")},
            more={"solution": "-b tsconfig.dc.json --verbose"}),
    Project("zod", "train/projects/zod", "packages/zod/tsconfig.json", "", OUT + " --rootDir ."),
    # Our tsc has the rules of the Effect plugin and Go has none, so this is the copy without the plugin.
    Project("effect", "train/projects/effect-noplugin", "packages/effect/tsconfig.json", "", OUT,
            more={"solution": "-b tsconfig.packages.json --verbose"}),
    Project("playcanvas", "train/projects/playcanvas", "tsconfig.build.json", "", EMIT + " --rootDir src"),
    Project("umami", "train/projects/umami", "tsconfig.json", "", OUT),
    Project("nestjs-cqrs", "train/projects/nestjs-cqrs", "test/tsconfig.json", "", OUT),
    Project("t3-all", "bench/t3code", "tsconfig.dc.json", weight=8, ram=9,
            add={"tsconfig.dc.json": solution(*(f"{x}/{T3_CONFIG}" for x in T3_PARTS))},
            more={"solution": "-b tsconfig.dc.json --verbose --builders 4 --checkers 2"}),
]
ERROR_PROJECTS = ["vscode", "sentry", "typeorm", "excalidraw", "t3-web"]


def edits_of(name):
    f = DATA / "edits" / f"{name}.json"
    return json.loads(f.read_text()) if f.exists() else None


def real_tasks():
    for p in PROJECTS:
        root = posixpath.normpath(posixpath.join(p.mount(), p.cwd))
        base = ["-p", p.config, *p.flags]
        edits = edits_of(p.name) or {"few": {}, "many": {}}
        change = lambda files: {posixpath.join(p.mount(), f): s2b(t) for f, t in files.items()}
        few, add = change(edits["few"]), change(p.add)

        def task(mode, *steps, area="real", weight=1.0, ram=1.0, **more):
            steps = [{"args": s, "edit": {}} if isinstance(s, list) else s for s in steps]
            return {"real": p.name, "weight": p.weight * weight, "ram": p.ram * ram, "links": {}, "files": {},
                    "runs": [{"id": f"{area}/{p.name}#{mode}", "cwd": root, "steps": steps, **more}]}

        for mode, args in p.more.items():
            yield task(mode, {"args": args.split(), "edit": add}, args.split())
        if p.name == "t3-all":
            continue
        check = [*base, "--noEmit"]
        yield task("check", check)
        yield task("fast", [*check, "--fast"], like=f"real/{p.name}#check")
        yield task("pretty", [*check, "--pretty", "--noErrorTruncation", "--strict", "--strictNullChecks", "--noUnusedLocals",
                              "--noUnusedParameters", "--noUncheckedIndexedAccess", "--exactOptionalPropertyTypes",
                              "--noPropertyAccessFromIndexSignature"])
        yield task("single", [*check, "--singleThreaded"], weight=0.3)
        yield task("checkers8", [*check, "--checkers", "8"])
        yield task("emit", [*base, *p.emit])
        fast = [*check, "--noCheck"]
        yield task("list", [*fast, "--listFiles"], [*fast, "--explainFiles"], [*fast, "--listFilesOnly"],
                   [*base, "--showConfig"], weight=0.6, ram=0.7)
        yield task("trace", [*fast, "--traceResolution"], weight=0.6, ram=0.8)
        yield task("trace1", [*fast, "--traceResolution", "--singleThreaded"], weight=0.2, ram=0.8)
        original = {f: ["restore"] for f in few}
        inc = ["-p", p.config, *drop_flag(p.flags, "--incremental"), "--noEmit", "--incremental", "--tsBuildInfoFile",
               ".dc.tsbuildinfo"]
        yield task("incremental", inc, {"args": inc, "edit": few}, {"args": inc, "edit": original}, inc)
        b = ["-b", p.config, *p.build]
        yield task("build", [*b, "--verbose"], [*b, "--verbose"], {"args": [*b, "--verbose"], "edit": few},
                   {"args": [*b, "--verbose"], "edit": original}, ["-b", p.config, "--clean"])
        if p.name in ERROR_PROJECTS:
            many = change(edits["many"])
            for mode, args, more in (
                    ("check", check, {}), ("fast", [*check, "--fast"], {"like": f"err/{p.name}#check"}),
                    ("pretty1", [*check, "--pretty", "--checkers", "1"], {"weight": 0.4}),
                    ("checkers8", [*check, "--checkers", "8", "--noErrorTruncation"], {}),
                    ("emit", [*base, *p.emit], {})):
                yield task(mode, {"args": args, "edit": many}, area="err", **more)


def drop_flag(flags, name):
    out, skip = [], False
    for f in flags:
        if skip:
            skip = False
        elif f == name:
            skip = True
        else:
            out.append(f)
    return out


AREAS = {"corpus": lambda s, ids: corpus_tasks(ids), "icase": lambda s, ids: icase_tasks(ids),
         "locale": lambda s, ids: locale_tasks(s), "scen": lambda s, ids: scenario_tasks(),
         "watch": lambda s, ids: scenario_tasks(True), "cli": lambda s, ids: cli_tasks(), "extra": lambda s, ids: extra_tasks(),
         "real": lambda s, ids: real_tasks(), "err": lambda s, ids: real_tasks()}


def all_tasks(store, areas=None, ids=None):
    """The tasks of the areas. ids: the caller needs these runs only (there can be more)."""
    for name, make in AREAS.items():
        if areas and name not in areas:
            continue
        for task in make(store, ids):
            task["runs"] = [r for r in task["runs"] if r["id"].startswith(name + "/")]
            if task["runs"]:
                yield task


# ---------------------------------------------------------------------------------------------------------------
# Hashes and records


def h(data):
    return hashlib.blake2b(data, digest_size=16).hexdigest()


def spec_of(task, r):
    """The identity of a run's input. The Go answer is only valid for the same input."""
    def enc(files):
        return sorted((k, h(v) if isinstance(v, bytes) else v) for k, v in files.items())
    steps = r.get("steps") or [{"args": r["args"], "edit": {}}]
    return h(json.dumps([enc(task["files"]), sorted(task["links"].items()), enc(r.get("add", {})), r["cwd"],
                         [[s["args"], enc(s["edit"])] for s in steps], bool(task.get("casefold")),
                         task.get("real"), r.get("env"), r.get("tty"), r.get("watch")]).encode())[:16]


TIME_RE = re.compile(rb"\d{1,2}:\d\d:\d\d [AP]M")
FRESH_RE = re.compile(rb"(is up to date because newest input '[^'\n]*' is older than output ')[^'\n]*")
SYMBOL_RE = re.compile(rb"(\xef\xbf\xbd@[^@\n]+@)\d+")
LAST_CYCLE_RE = re.compile(rb"\A.*File change detected\. Starting incremental compilation\.\.\.", re.S)
TRACE_RE = re.compile(rb'"(ts|dur)":[\d.e+-]+')
SAMPLED_RE = re.compile(rb'^.*"ph":"(?:X"|M".*"name":"thread_name").*\n', re.M)  # only events over a time limit are written
CACHED_RE = re.compile(rb"^(?:Found 'package\.json' at '(.*)'\.|File '(.*)' exists according to earlier cached lookups\.)$")
STAT_RE = re.compile(rb"^([A-Z][A-Za-z/ -]*?):?\s+([\d.]+)(K|s)?$", re.M)
CRASH_RE = re.compile(rb"^(thread '[^'\n]*') \(\d+\) ", re.M)  # a panic or a stack overflow of our binary


def normalize(out, args):
    """Masks the clock time of build mode, the times and memory of --diagnostics and the thread id of a crash."""
    if args and args[0].lower() in ("-b", "--b", "-build", "--build", "-w", "--w", "--watch") or b" in watch mode..." in out:
        out = FRESH_RE.sub(rb"\1<output>", TIME_RE.sub(b"HH:MM:SS AM", out))
    out = CRASH_RE.sub(rb"\1 ", symbols(out))
    if any(a.lower() in ("--diagnostics", "--extendeddiagnostics") for a in args):
        def mask(m):
            if m[3] or b"Memory" in m[1]:
                return m[1] + b": <n>"
            return m[1] + b": " + m[2]
        out = STAT_RE.sub(mask, out)
    return out


def symbols(data):
    return SYMBOL_RE.sub(rb"\1<id>", data) if b"\xef\xbf\xbd@" in data else data


def loose(out):
    """The stdout lines without their order and without the cache words of a resolution trace."""
    lines = out.split(b"\n")
    if b"earlier cached lookups" in out or b"Found 'package.json' at" in out:
        lines = [CACHED_RE.sub(lambda m: b"File '" + (m[1] or m[2]) + b"' exists.",
                               x.replace(b"' does not exist according to earlier cached lookups.", b"' does not exist."))
                 for x in lines]
    return b"\n".join(sorted(lines))


def is_loose(r):
    """True when the output can depend on the thread order (a trace of a run with threads) or on the timing (watch mode)."""
    if r.get("watch"):
        return True
    text = json.dumps([r.get("steps", r.get("args")), [b2s(v) for v in r.get("add", {}).values()]], default=str)
    return "traceresolution" in text.lower() and "singlethreaded" not in text.lower()


def rec_key(rec):
    return h(json.dumps(rec).encode())[:20]


def same_lines(rec):
    """The record with each stdout as a set of lines."""
    return json.dumps([[s[0], s[4], s[2], s[3]] for s in rec])


# ---------------------------------------------------------------------------------------------------------------
# The store of the Go answers (SQLite: the records, and the outputs in xz chunks)


class Store:
    CHUNK = 4 << 20

    def __init__(self, path, write=False):
        self.db = sqlite3.connect(path if write else f"file:{path}?mode=ro", uri=not write, timeout=900)
        self.write = write
        if write:
            self.db.executescript("""
                pragma journal_mode=wal; pragma synchronous=off;
                create table if not exists meta(k text primary key, v text);
                create table if not exists chunk(id integer primary key, data blob);
                create table if not exists blob(h text primary key, chunk int, off int, len int) without rowid;
                create table if not exists answer(id text, spec text, rec text, n int, ms int, primary key(id, spec, rec));
            """)
            self.have = {r[0] for r in self.db.execute("select h from blob")}
            self.next = (self.db.execute("select max(id) from chunk").fetchone()[0] or 0) + 1
            self.buf, self.size, self.waiting, self.pending = [], 0, [], collections.deque()
            self.pool = ThreadPoolExecutor(8)
        self.cache = {}

    def meta(self, k, v=None):
        if v is not None:
            self.db.execute("insert or replace into meta values(?,?)", (k, json.dumps(v)))
            self.db.commit()
            return v
        row = self.db.execute("select v from meta where k=?", (k,)).fetchone()
        return json.loads(row[0]) if row else None

    def put(self, key, data):
        if key in self.have:
            return
        self.have.add(key)
        self.buf.append((key, data))
        self.size += len(data)
        if self.size >= self.CHUNK:
            self.flush()

    def flush(self):
        if self.buf:
            cid, off, rows, parts = self.next, 0, [], []
            for key, data in self.buf:
                rows.append((key, cid, off, len(data)))
                parts.append(data)
                off += len(data)
            self.next += 1
            self.pending.append((cid, rows, self.pool.submit(lzma.compress, b"".join(parts), lzma.FORMAT_XZ, -1, 6)))
            self.buf, self.size = [], 0
        self.pending.extend(self.waiting)
        self.waiting = []

    def answer(self, rid, spec, rec, ms):
        """A record is written after the chunks that hold its outputs."""
        self.waiting.append((None, (rid, spec, json.dumps(rec), ms), None))

    def commit(self, wait=False):
        """Writes the records whose outputs are written. With wait, all of them."""
        if wait:
            self.flush()
        ready = lambda future: wait or future is None or future.done() or len(self.pending) > 40000
        while self.pending and ready(self.pending[0][2]):
            cid, rows, fut = self.pending.popleft()
            if fut:
                self.db.execute("insert into chunk values(?,?)", (cid, fut.result()))
                self.db.executemany("insert or ignore into blob values(?,?,?,?)", rows)
            else:
                self.db.execute("""insert into answer values(?,?,?,1,?) on conflict(id,spec,rec)
                                   do update set n=n+1""", rows)
        self.db.commit()

    def get(self, key):
        row = self.db.execute("select chunk, off, len from blob where h=?", (key,)).fetchone()
        if not row:
            return None
        if row[0] not in self.cache:
            if len(self.cache) > 8:
                self.cache.clear()
            self.cache[row[0]] = lzma.decompress(self.db.execute("select data from chunk where id=?", (row[0],)).fetchone()[0])
        return self.cache[row[0]][row[1]:row[1] + row[2]]

    def answers(self):
        """{(id, spec): [records, rounds, longest time in ms]}"""
        out = {}
        for rid, spec, rec, n, ms in self.db.execute("select id, spec, rec, n, ms from answer"):
            a = out.setdefault((rid, spec), [[], 0, 0])
            a[0].append(rec)
            a[1] += n
            a[2] = max(a[2], ms or 0)
        return out


# ---------------------------------------------------------------------------------------------------------------
# The private root of a worker: a tmpfs with the compiler at /.tsc/lib. The worker changes its root to it, so all
# runs see the same absolute paths, and the kernel removes everything when the worker ends.

libc = ctypes.CDLL(None, use_errno=True)
MS_BIND, MS_REC, MS_PRIVATE = 4096, 16384, 1 << 18
WORK = "/media" if os.path.isdir("/media") else "/mnt"  # a private tmpfs of each run hides this directory
CI = WORK + "/ci"  # a case-insensitive ext4 for a kernel before 6.13
SUDO = [] if os.getuid() == 0 else ["sudo", "-n"]


def mount(src, dst, fs=None, flags=0, data=None):
    e = lambda x: None if x is None else os.fsencode(x)
    if libc.mount(e(src), e(dst), e(fs), flags, e(data)):
        n = ctypes.get_errno()
        raise OSError(n, os.strerror(n), f"mount {src} on {dst}")


def enter_namespace():
    """Root in new user, mount and PID namespaces: new files belong to the caller, and when this program ends in any
    way, the kernel stops all processes and removes all mounts that it made."""
    uid, gid = os.getuid(), os.getgid()
    helper = None
    if tuple(map(int, os.uname().release.split(".")[:2])) < (6, 13):
        # This tmpfs has no casefold option (Boat hosts have Linux 6.8 or 7.0). Use an ext4 image. Only the real root can
        # mount it, so this process starts before the namespaces. It mounts the image inside them.
        helper = subprocess.Popen([*SUDO, "sh", "-c", 'read go && exec nsenter -t "$0" -m mount -t ext4 -o loop,noatime "$@"',
                                   str(os.getpid()), CI + ".img", CI], stdin=subprocess.PIPE)
    try:
        os.unshare(os.CLONE_NEWNS | (os.CLONE_NEWUSER if uid else 0))
    except PermissionError:
        sys.exit("this host does not permit user namespaces. Use a Boat box, or run this as root.")
    if uid:
        Path("/proc/self/setgroups").write_text("deny")
        Path("/proc/self/uid_map").write_text(f"0 {uid} 1")
        Path("/proc/self/gid_map").write_text(f"0 {gid} 1")
    mount("none", "/", None, MS_REC | MS_PRIVATE)
    mount("tmpfs", WORK, "tmpfs", 0, "mode=755")
    if helper:
        os.mkdir(CI)
        subprocess.run(["truncate", "-s", "4G", CI + ".img"], check=True)
        subprocess.run(["mkfs.ext4", "-q", "-O", "casefold,^has_journal", "-E", f"encoding=utf8,root_owner={uid}:{gid}",
                        CI + ".img"], check=True)
        helper.communicate(b"go\n")
        if helper.returncode:
            sys.exit("cannot mount a case-insensitive file system")
    os.unshare(os.CLONE_NEWPID)  # for the next child
    if pid := os.fork():
        while True:
            try:
                os._exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) & 255)
            except KeyboardInterrupt:
                pass
    libc.prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG: stop with the parent


class Root:
    def __init__(self, lib, base, casefold=False, overlay=None):
        os.unshare(os.CLONE_NEWNS)
        if casefold and os.path.ismount(CI):
            os.mkdir(f"{CI}/{os.path.basename(base)}")
            mount(f"{CI}/{os.path.basename(base)}", base, None, MS_BIND)
        else:
            mount("tmpfs", base, "tmpfs", 0, "mode=755,size=90%" + (",casefold" if casefold else ""))
        if casefold:
            subprocess.run(["chattr", "+F", base], check=True, stderr=subprocess.DEVNULL)
        for d in (".tsc/lib", ".lib", ".io", ".up/u", ".up/w", "proc/self"):
            os.makedirs(f"{base}/{d}")
        testlib = FILES / "src/TypeScript/tsc/testdata/tests/lib"
        if casefold:  # tsc looks at the directory of its binary to find out if names are case-sensitive
            shutil.copytree(lib, f"{base}/.tsc/lib", dirs_exist_ok=True)
            shutil.copytree(testlib, f"{base}/.lib", dirs_exist_ok=True)
        else:
            mount(lib, f"{base}/.tsc/lib", None, MS_BIND)
            mount(testlib, f"{base}/.lib", None, MS_BIND)
        self.env = {"TZ": "UTC", "PATH": "/.tsc/lib", "HOME": "/.home"}
        for loader in Path(lib).glob("ld-linux-*"):  # the binary is not static
            os.mkdir(f"{base}/lib64")
            os.symlink(f"/.tsc/lib/{loader.name}", f"{base}/lib64/{loader.name}")
            self.env["LD_LIBRARY_PATH"] = "/.tsc/lib"
        self.up = None
        if overlay:
            lower, target, binds = overlay
            mount("/proc", f"{base}/proc", None, MS_BIND | MS_REC)
            for src, dst in binds:
                os.makedirs(base + dst)
                mount(src, base + dst, None, MS_BIND)
            os.makedirs(base + target)
            mount("overlay", base + target, "overlay", 0,
                  f"lowerdir={lower},upperdir={base}/.up/u,workdir={base}/.up/w,userxattr")
            self.up = target
        else:
            # Only this link: a test with a tsconfig in / must not read the real /proc.
            os.symlink("/.tsc/lib/tsc", f"{base}/proc/self/exe")
        self.out = os.open(f"{base}/.io/out", os.O_RDWR | os.O_CREAT | os.O_CLOEXEC, 0o600)
        self.err = os.open(f"{base}/.io/err", os.O_RDWR | os.O_CREAT | os.O_CLOEXEC, 0o600)
        self.null = os.open("/dev/null", os.O_RDWR | os.O_CLOEXEC)
        self.pty = None if overlay else os.openpty()
        os.chroot(base)
        os.chdir("/")
        self.proc = None
        self.expired = False
        signal.signal(signal.SIGALRM, self.on_alarm)
        self.inputs, self.data, self.dirs = {}, {}, set()

    def kill(self):
        try:
            os.killpg(self.proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass

    def on_alarm(self, *_):
        self.expired = True
        if self.proc:
            self.kill()

    # Files

    def mkdirs(self, d):
        todo = []
        while d not in self.dirs and d != "/":
            todo.append(d)
            d = posixpath.dirname(d)
        for d in reversed(todo):
            try:
                os.mkdir(d)
            except FileExistsError:
                pass
            self.dirs.add(d)

    def put(self, path, data, mtime=T0):
        self.mkdirs(posixpath.dirname(path))
        with open(path, "wb") as f:
            f.write(data)
        if mtime:
            os.utime(path, ns=(mtime, mtime))

    def clear(self):
        for e in os.listdir("/"):
            if e not in RESERVED:
                remove("/" + e)
        self.inputs, self.dirs = {}, set()

    def fill(self, task):
        self.clear()
        for d in task.get("dirs", ()):
            self.mkdirs(d)
        # A link goes in before the files below it: they then go into its target.
        links = sorted(task["links"].items())
        for path, data in task["files"].items():
            if not any(path.startswith(k + "/") for k, _ in links):
                self.put(path, data)
        for link, target in links:
            self.mkdirs(posixpath.dirname(link))
            os.symlink(target, link)
        self.data = dict(task["files"])
        for path, data in task["files"].items():
            if any(path.startswith(k + "/") for k, _ in links):
                self.put(path, data)
                del self.data[path]
                self.data[os.path.realpath(path)] = data
        self.inputs = {p: len(d) for p, d in self.data.items()}

    def edit(self, edits, files, now):
        """Applies the edits of a step."""
        for path, what in edits.items():
            if isinstance(what, bytes):
                self.put(path, what, now)
                self.inputs.pop(path, None)
            elif what is None:
                remove(path)
            elif what[0] == "touch":  # write the same bytes: watch mode does not see a new mtime alone
                if os.path.exists(path):
                    with open(path, "rb") as f:
                        data = f.read()
                    self.put(path, data, now)
                    self.inputs.pop(path, None)
            elif what[0] == "link":
                self.mkdirs(posixpath.dirname(path))
                remove(path)
                os.symlink(what[1], path)
            elif what[0] == "restore":
                self.put(path, files[path], now)

    def changes(self, blobs):
        """The listing of all files that are not unchanged inputs: `mode hash path` lines. And the new paths."""
        rows, new, start = [], [], "/.up/u" if self.up else ""
        stack = [""]
        while stack:
            rel = stack.pop()
            with os.scandir(f"{start}{rel}" or "/") as it:
                entries = list(it)
            for e in entries:
                path = f"{rel}/{e.name}"
                if not rel and not self.up and e.name in RESERVED:
                    continue
                st = e.stat(follow_symlinks=False)
                shown = self.up + path if self.up else path
                if stat.S_ISDIR(st.st_mode):
                    stack.append(path)
                    if self.up or path not in self.dirs:
                        new.append(path)
                        with os.scandir(f"{start}{path}") as inside:
                            if next(inside, None) is None:
                                rows.append((shown, "empty-dir -"))
                elif stat.S_ISREG(st.st_mode):
                    if self.inputs.get(path) == st.st_size and st.st_mtime_ns == T0:
                        continue
                    with open(f"{start}{path}", "rb") as f:
                        data = f.read()
                    if path.endswith(".tsbuildinfo"):
                        data = symbols(data)
                    elif data.startswith(b'[\n{"pid":1,'):
                        data = TRACE_RE.sub(rb'"\1":0', SAMPLED_RE.sub(b"", data))
                    key = h(data)
                    blobs[key] = data
                    rows.append((shown, f"{st.st_mode & 0o7777:o} {key}"))
                    new.append(path)
                elif stat.S_ISCHR(st.st_mode):
                    rows.append((shown, "deleted -"))
                elif stat.S_ISLNK(st.st_mode) and self.up:
                    rows.append((shown, "link " + h(s2b(os.readlink(f"{start}{path}")))))
        if not self.up:
            for path in self.inputs:
                if not os.path.lexists(path):
                    rows.append((path, "deleted -"))
        rows.sort()
        return "".join(f"{m} {p}\n" for p, m in rows), new

    # Runs

    def screen(self):
        """What the running tsc writes to the terminal."""
        out = b""
        while True:
            done = self.proc.poll() is not None
            if select.select([self.pty[0]], [], [], 0 if done else 0.02)[0]:
                out += os.read(self.pty[0], 1 << 16)
            elif done:
                return out

    def tsc_start(self, command, cwd, env, stdout):
        for fd in (self.out, self.err):
            os.ftruncate(fd, 0)
            os.lseek(fd, 0, 0)
        self.expired = False
        self.proc = subprocess.Popen(command, cwd=cwd, stdin=self.null, stdout=stdout, stderr=self.err, env=env,
                                     start_new_session=True)

    def tsc(self, args, cwd, timeout, env, tty=None):
        if tty:
            fcntl.ioctl(self.pty[1], termios.TIOCSWINSZ, struct.pack("4H", 40, tty, 0, 0))
        self.tsc_start(["/.tsc/lib/tsc", *args], cwd, env, self.pty[1] if tty else self.out)
        signal.setitimer(signal.ITIMER_REAL, timeout)
        shown = self.screen() if tty else None
        code = self.proc.wait()
        signal.setitimer(signal.ITIMER_REAL, 0)
        if self.expired:
            code = "timeout"
        read = lambda fd: os.pread(fd, os.fstat(fd).st_size, 0) if os.fstat(fd).st_size < 1 << 30 else b"<over 1 GB>"
        return code, shown if tty else read(self.out), read(self.err)

    def watching(self, r, timeout, env):
        """Starts a tsc --watch. Then each call of the returned function gives what the next step printed."""
        self.tsc_start(["/.tsc/lib/tsc", *r["steps"][0]["args"]], r["cwd"], env, self.out)
        at = 0

        def step(prints):
            nonlocal at
            start = last = time.monotonic()
            size = at
            while True:
                time.sleep(0.01)
                now, ended = time.monotonic(), self.proc.poll() is not None
                if os.fstat(self.out).st_size != size:
                    size, last = os.fstat(self.out).st_size, now
                    continue
                text = os.pread(self.out, size - at, at)
                ready = b"atching for file changes" in text[-200:]
                if ended or now - last > (0.25 if ready else 4 if prints else 0.7) or now - start > timeout:
                    at = size
                    return self.proc.returncode if ended else "watching", text, os.pread(self.err, 1 << 20, 0)

        return step

    def run(self, task, r, env=None, timeout=SMALL_TIMEOUT):
        """One run on the filled root. Returns (record, blobs)."""
        timeout = max(timeout, r.get("limit", 0))
        blobs, rec = {}, []
        env = {**self.env, **(env or {}), **r.get("env", {})}
        for path, data in r.get("add", {}).items():
            self.put(path, data)
            self.inputs[path] = len(data)
        steps = r.get("steps") or [{"args": r["args"], "edit": {}}]
        originals = task["files"]
        watch = self.watching(r, timeout, env) if r.get("watch") else None
        for step in steps:
            edits = step["edit"]
            if edits:
                if self.up:
                    for p, v in edits.items():
                        if isinstance(v, bytes) and p not in originals and os.path.exists(p):
                            with open(p, "rb") as f:
                                originals[p] = f.read()
                self.edit(edits, originals, time.time_ns())
            code, out, err = watch(step["prints"]) if watch else self.tsc(step["args"], r["cwd"], timeout, env, r.get("tty"))
            args = steps[0]["args"] if watch else step["args"]
            out, err = normalize(out, args), normalize(err, args)
            listing, new = self.changes(blobs)
            keys = []
            for data in (out, err, s2b(listing)):
                keys.append(h(data))
                blobs[keys[-1]] = data
            rec.append([code, *keys, h(loose(LAST_CYCLE_RE.sub(b"", out) if watch else out))])
        if watch:
            self.kill()
            self.proc.wait()
        if not self.up:
            self.restore(task, r, new, len(steps) > 1)
        return rec, blobs

    def restore(self, task, r, new, many):
        """Puts the root back to the input of the task."""
        for path in r.get("add", {}):
            remove(path)
            self.inputs.pop(path, None)
        if many:
            self.fill(task)
            return
        for path in new:
            if os.path.lexists(path):
                remove(path)
            if path in self.data:
                self.put(path, self.data[path])
        for path, data in self.data.items():
            if path not in self.inputs or not os.path.lexists(path):
                self.put(path, data)
                self.inputs[path] = len(data)


def remove(path):
    try:
        if os.path.isdir(path) and not os.path.islink(path):
            shutil.rmtree(path, ignore_errors=True)
        else:
            os.unlink(path)
    except FileNotFoundError:
        pass


# ---------------------------------------------------------------------------------------------------------------
# Workers and the schedule


def judge(rec, answers, known, unordered):
    """same | reordered | known | None"""
    text = json.dumps(rec)
    if text in answers:
        return "same"
    if len(answers) > 1 or unordered:
        key = same_lines(rec)
        if any(same_lines(json.loads(a)) == key for a in answers):
            return "reordered"
    if rec_key(rec) in known:
        return "known"
    return None


def attempt(root, task, r, job, env, timeout):
    """Runs r. With job["expect"] it compares, and on a new difference it tries two more times."""
    t = time.perf_counter()
    rec, blobs = root.run(task, r, env, timeout)
    ms = int((time.perf_counter() - t) * 1000)
    expect = job["expect"].get(r["id"]) if job["expect"] is not None else None
    if expect is None:
        return {"id": r["id"], "rec": rec, "ms": ms, "blobs": blobs}
    answers, known = expect
    verdict = judge(rec, answers, known, is_loose(r))
    if verdict == "same":
        return {"id": r["id"], "v": verdict, "ms": ms}
    if verdict == "reordered":
        return {"id": r["id"], "v": verdict, "rec": rec, "ms": ms}
    return {"id": r["id"], "v": verdict or "new", "rec": rec, "ms": ms, "blobs": blobs}


def small_worker(conn, lib, base, env, casefold):
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    os.nice(5)
    inbox = queue.SimpleQueue()

    def receive():  # a thread, so that the parent never waits for a worker that waits for the parent
        try:
            while True:
                inbox.put(conn.recv())
        except EOFError:
            inbox.put(None)

    root = Root(lib, base, casefold=casefold)
    threading.Thread(target=receive, daemon=True).start()
    retries = 40  # a build with many differences does not need a second try of each
    while (jobs := inbox.get()) is not None:
        out = []
        for job in jobs:
            task = job["task"]
            try:
                root.fill(task)
            except OSError as e:
                out += [{"id": r["id"], "v": "skip", "why": f"cannot write the files: {e}"} for r in task["runs"]]
                continue
            for r in task["runs"]:
                try:
                    res = attempt(root, task, r, job, env, SMALL_TIMEOUT)
                    if res.get("v") == "new" and retries:
                        retries -= 1
                        root.fill(task)
                        retry(root, task, r, job, env, SMALL_TIMEOUT, res)
                    out.append(res)
                except Exception:
                    out.append({"id": r["id"], "v": "error", "why": traceback.format_exc()[-1500:]})
                    try:
                        root.fill(task)
                    except OSError:
                        pass
        conn.send(out)
    conn.close()


def timed_out(rec):
    return any(step[0] == "timeout" for step in rec)


def retry(root, task, r, job, env, timeout, res):
    """Two more tries tell a flaky difference from a stable one."""
    tries = []
    for _ in range(0 if timed_out(res["rec"]) else 2):
        rec, blobs = root.run(task, r, env, timeout)
        tries.append(rec)
        verdict = judge(rec, *job["expect"][r["id"]], is_loose(r))
        if verdict and r.get("watch"):
            res["v"] = "reordered"
            break
        if verdict or rec != res["rec"]:
            res["v"] = "flaky"
    res["tries"] = tries


def in_child(func):
    """func() in a forked process: its mounts go away with it."""
    r, w = os.pipe()
    pid = os.fork()
    if not pid:
        code = 1
        try:
            os.close(r)
            with os.fdopen(w, "wb") as f:
                pickle.dump(func(), f, protocol=5)
            code = 0
        except BaseException:
            traceback.print_exc()
        finally:
            os._exit(code)
    os.close(w)
    with os.fdopen(r, "rb") as f:
        try:
            out = pickle.load(f)
        except EOFError:
            out = None
    os.waitpid(pid, 0)
    return out


def big_worker(conn, lib, base, env, job):
    """A run of a real project. Each try has its own process, root and overlay."""
    task = job["task"]
    r = task["runs"][0]
    p = next(p for p in PROJECTS if p.name == task["real"])
    binds = [(FILES / "train/deps" / p.lower().name, "/w/train/deps/" + p.lower().name)] if p.train else []

    def once():
        try:
            root = Root(lib, base, overlay=(p.lower(), p.mount(), binds))
            res = attempt(root, task, r, job, env, BIG_TIMEOUT)
            if res.get("v") in ("new", "known"):
                keep_differing(res, job)
            return res
        except Exception:
            return {"id": r["id"], "v": "error", "why": traceback.format_exc()[-1500:]}

    res = in_child(once) or {"id": r["id"], "v": "error", "why": "the worker died"}
    if res.get("v") == "new" and not timed_out(res["rec"]):
        tries = [in_child(once) for _ in range(2)]
        res["tries"] = [t["rec"] for t in tries if t and "rec" in t]
        if any(not t or t["v"] != "new" or t["rec"] != res["rec"] for t in tries):
            res["v"] = "flaky"
    conn.send([res])
    conn.close()


def keep_differing(res, job):
    """Drops the outputs that equal the stored ones of the first Go answer."""
    trees = job.get("trees", {}).get(res["id"])
    if not trees:
        return
    keep = {}
    for step, tree in zip(res["rec"], trees):
        for key in step[1:4]:
            keep[key] = res["blobs"][key]
        old = set(tree.split("\n"))
        for line in b2s(res["blobs"][step[3]]).split("\n"):
            if line and line not in old:
                key = line.split(" ", 2)[1]
                if key in res["blobs"]:
                    keep[key] = res["blobs"][key]
    res["blobs"] = keep


class Schedule:
    """Runs small tasks on N workers and big tasks (real projects) next to them, by core and RAM weight."""

    def __init__(self, lib, jobs, env, work):
        self.lib, self.jobs, self.env, self.work = str(lib), jobs, env, work
        self.ram = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30 - 6
        self.cores = os.cpu_count()
        self.n = 0
        self.ctx = mp.get_context("fork")

    def base(self):
        self.n += 1
        d = f"{self.work}/{self.n}"
        os.makedirs(d, exist_ok=True)
        return d

    def start(self, target, *args):
        here, there = self.ctx.Pipe()
        p = self.ctx.Process(target=target, args=(there, self.lib, self.base(), self.env, *args), daemon=True)
        p.start()
        there.close()
        return here, p

    def run(self, small, big, handle, jobs=None):
        """small: an iterator of jobs. big: a list of jobs. handle(results) gets each list of results."""
        big = sorted(big, key=lambda j: -j["task"]["weight"])
        workers, active, chunks = {}, {}, {}
        first = list(itertools.islice(small, 1))
        small = itertools.chain(first, small)
        casefold = bool(first and first[0]["task"].get("casefold"))
        size = 1 if first and first[0]["task"]["runs"][0].get("watch") else 6

        def feed(conn, n=1):
            for _ in range(n):
                chunk = list(itertools.islice(small, size))
                if not chunk:
                    return
                conn.send(chunk)
                chunks[conn].append(chunk)

        def worker():
            conn, process = self.start(small_worker, casefold)
            workers[conn] = process
            chunks[conn] = collections.deque()
            feed(conn, 2)

        for _ in range((jobs or self.jobs) if first else 0):
            worker()
        while True:
            cpu = sum(j["task"]["weight"] for j, _ in active.values())
            ram = sum(j["task"]["ram"] for j, _ in active.values())
            for j in list(big):
                t = j["task"]
                if not active or (cpu + t["weight"] <= self.cores * 1.3 and ram + t["ram"] <= self.ram):
                    conn, p = self.start(big_worker, j)
                    active[conn] = (j, p)
                    big.remove(j)
                    cpu += t["weight"]
                    ram += t["ram"]
            for conn in [c for c, q in chunks.items() if not q]:
                conn.send(None)
                workers.pop(conn).join()
                del chunks[conn]
            conns = [*active, *chunks]
            if not conns:
                return
            for conn in conn_wait(conns):
                try:
                    res = conn.recv()
                except EOFError:
                    if conn in active:
                        j, p = active.pop(conn)
                        p.join()
                        handle([{"id": j["task"]["runs"][0]["id"], "v": "error", "why": f"worker died ({p.exitcode})"}])
                        continue
                    lost = chunks.pop(conn)
                    p = workers.pop(conn)
                    p.join()
                    handle([{"id": r["id"], "v": "error", "why": f"worker died ({p.exitcode})"}
                            for c in lost for j in c for r in j["task"]["runs"]])
                    worker()
                    continue
                handle(res)
                if conn in active:
                    active.pop(conn)[1].join()
                else:
                    chunks[conn].popleft()
                    feed(conn)


# ---------------------------------------------------------------------------------------------------------------
# Commands


def make_lib(binary, work):
    """The directory for /.tsc/lib: the binary as `tsc`, and the lib files."""
    binary = Path(binary).resolve()
    if binary.is_dir():
        binary = next((binary / n for n in ("tsc", "tsgo") if (binary / n).is_file()), None) or sys.exit(f"no tsc in {binary}")
    if not binary.is_file():
        sys.exit(f"no such binary: {binary}")
    lib = Path(work) / "lib"
    lib.mkdir(parents=True)
    src = binary.parent if (binary.parent / "lib.d.ts").exists() else FILES / "lib"
    for f in src.iterdir():
        if f.is_dir():
            shutil.copytree(f, lib / f.name)
        elif f.resolve() != binary and f.name not in ("tsc", "tsgo", "tsc.sig"):
            shutil.copy2(f, lib / f.name)
    shutil.copy2(binary, lib / "tsc")
    os.chmod(lib / "tsc", 0o755)
    # A binary that is not static gets its shared libraries and its loader (see Root).
    needs = subprocess.run(["ldd", binary], capture_output=True, text=True).stdout
    for path in re.findall(r"=> (/\S+)|^\s*(/\S+)", needs, re.M):
        shutil.copy2("".join(path), lib)
    return lib, hashlib.sha256(binary.read_bytes()).hexdigest()


def refuse_embedded(lib):
    """A build without `noembed` names its lib files bundled:///libs/..., so each output with a lib path would differ."""
    Path(WORK, "x.ts").write_text("export {}\n")
    out = subprocess.run([lib / "tsc", "x.ts", "--listFilesOnly"], cwd=WORK, capture_output=True).stdout
    if b"bundled:///" in out:
        sys.exit("this binary has the lib files in it. Build it with --features noembed, as the shipped tsc.")


def group(tasks):
    """Splits the tasks: small, on a case-insensitive root, watch mode (these wait most of the time), real projects."""
    out = ([], [], [], [])
    for t in tasks:
        out[3 if t.get("real") else 1 if t.get("casefold") else 2 if t["runs"][0].get("watch") else 0].append(t)
    return out


def cmd_oracle(a):
    store = Store(DATA / "oracle.db", write=True)
    lib, sha = make_lib(oracle_lib(), WORK)
    store.meta("oracle", {"sha256": sha, "npm": f"typescript@{pin()['npm']}", "commit": pin()["commit"]})
    areas = a.area.split(",") if a.area else None
    for phase in ("main", "locale"):
        if phase == "locale":
            if areas and "locale" not in areas:
                continue
            if not store.meta("locale_cases") or a.relocale:
                choose_locale_cases(store)
        want = [x for x in (areas or AREAS) if (x == "locale") == (phase == "locale")]
        if not want:
            continue
        for rnd in range(1, a.rounds + 1):
            answers = store.answers()
            tasks, specs = [], {}
            for t in all_tasks(store, want):
                for r in t["runs"]:
                    specs[r["id"]] = spec_of(t, r)
                t["runs"] = [r for r in t["runs"] if "like" not in r and (not a.only or re.search(a.only, r["id"])) and
                             answers.get((r["id"], specs[r["id"]]), [0, 0])[1] < rnd]
                if t["runs"]:
                    tasks.append(t)
            small, fold, watch, big = group(tasks)
            total = sum(len(t["runs"]) for t in tasks)
            print(f"round {rnd} {phase}: {total} runs", flush=True)
            # A different number of threads in each round shows output that depends on the thread order.
            env = {"GOMAXPROCS": str(max(2, os.cpu_count() // (2 * rnd)))} if rnd > 1 else {}
            state = {"n": 0, "t": time.time(), "bad": []}

            def handle(results):
                for res in results:
                    state["n"] += 1
                    if "rec" not in res:
                        state["bad"].append(res)
                        continue
                    for k, v in res["blobs"].items():
                        store.put(k, v)
                    store.answer(res["id"], specs[res["id"]], res["rec"], res["ms"])
                if time.time() - state["t"] > 5:
                    store.commit()
                    print(f"  {state['n']}/{total}", end="\r", file=sys.stderr, flush=True)
                    state["t"] = time.time()

            s = Schedule(lib, a.jobs, env, WORK)
            jobs = lambda ts: [{"task": t, "expect": None} for t in ts]
            s.run(iter(jobs(small)), jobs(big), handle)
            s.run(iter(jobs(fold)), [], handle)
            s.run(iter(jobs(watch)), [], handle, a.jobs * 2)
            store.commit(wait=True)
            skipped = store.meta("skipped") or {}
            skipped.update({b["id"]: b["why"] for b in state["bad"] if b["v"] == "skip"})
            store.meta("skipped", skipped)
            for b in state["bad"][:20]:
                print("  not run:", b["id"], b["why"].strip().split("\n")[-1][:200])
            print(f"round {rnd} {phase}: {state['n']} done, {len(state['bad'])} not run", flush=True)
    choose_quick(store)
    store.db.execute("pragma wal_checkpoint(truncate)")
    store.db.execute("pragma journal_mode=delete")


def error_codes(store, answers, prefix, mode):
    """{id: codes} of the runs of one mode."""
    out = {}
    for (rid, _), (recs, *_) in answers.items():
        if rid.startswith(prefix) and rid.endswith(mode):
            codes = set()
            for step in json.loads(recs[0]):
                codes |= set(re.findall(rb"\bTS(\d+)", store.get(step[1]) or b""))
            out[rid] = codes
    return out


def cover(sets, times=1):
    """A small set of keys whose sets hold each element `times` times (greedy)."""
    need = collections.Counter()
    for s in sets.values():
        for c in s:
            need[c] = min(times, need[c] + 1)
    left = {k: set(v) for k, v in sets.items() if v}
    chosen = []
    while +need:
        best = max(left, key=lambda k: (sum(1 for c in left[k] if need[c] > 0), -len(left[k]), k))
        if not any(need[c] > 0 for c in left[best]):
            break
        for c in left.pop(best):
            need[c] -= need[c] > 0
        chosen.append(best)
    return chosen


def choose_locale_cases(store):
    codes = error_codes(store, store.answers(), "corpus/", "#check")
    chosen = cover(codes)
    print(f"locale: {len(chosen)} cases cover {len(set().union(*codes.values()))} error codes")
    store.meta("locale_cases", sorted(chosen))


# The modes of the big projects in --quick. The projects that are not here run all modes.
QUICK_REAL = {"vscode": "check fast emit", "sentry": "check", "t3-server": "check", "t3-web": "check fast emit",
              "t3-mobile": "check", "t3-client-runtime": "check", "umami": "check emit", "effect": "check emit",
              "playwright": "check emit", "excalidraw": "check fast emit incremental", "t3-all": "", "typeorm": "check emit build"}
QUICK_ERR = {"vscode": "", "sentry": "", "t3-web": "check fast"}


def choose_quick(store):
    """The fixed --quick subset: a part of every area. The corpus part has each error code at least two times."""
    answers = store.answers()
    ids = {rid for rid, _ in answers}
    codes = error_codes(store, answers, "corpus/", "#check")
    chosen = {i.split("#")[0] for i in cover(codes, 2)}
    strict = set(cover(error_codes(store, answers, "corpus/", "#strict"), 2))
    parts = {"corpus": 7, "icase": 3, "locale": 12, "scen": 2, "watch": 2, "cli": 1, "extra": 1}
    quick = set()
    for i in ids:
        base, _, mode = i.partition("#")
        area, name = base.split("/", 1)
        if area in ("real", "err"):
            modes = (QUICK_REAL if area == "real" else QUICK_ERR).get(name)
            wanted = lambda m: modes is None or m in modes.split()
        else:
            part = pick(i if area == "locale" else base, parts[area]) == 0 or base in chosen or name.startswith("transpile/")
            wanted = lambda m: part
        if wanted(mode) or i in strict:
            quick.add(i)
        if mode == "check" and area != "icase" and wanted("fast"):
            quick.add(f"{base}#fast")
    store.meta("quick", sorted(quick))
    print(f"quick: {len(quick)} runs")


def read_journal(path):
    """The lines of a journal: the head, then the results. A line that a stopped run did not finish is left out."""
    out = []
    for line in path.read_text().split("\n"):
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


class TooMany(Exception):
    """The run has more new differences than --stop."""


def cmd_run(a):
    store = Store(DATA / "oracle.db")
    t_start = time.time()
    lib, sha = make_lib(a.bin, WORK)
    refuse_embedded(lib)
    out = Path(a.out) if a.out else DATA / "out" / (sha[:12] + ("-quick" if a.quick else ""))
    if a.fresh and out.exists():
        shutil.rmtree(out)
    (out / "blobs").mkdir(parents=True, exist_ok=True)
    known = {}
    known_file = Path(a.known) if a.known else DATA / "known.json"
    if known_file.exists():
        known = json.loads(known_file.read_text())["runs"]
    journal = out / "journal.jsonl"
    head = {"bin": sha, "oracle": store.meta("oracle"), "known": h(json.dumps(known, sort_keys=True).encode()),
            **({"env": sorted(a.env)} if a.env else {})}
    results, log = {}, open(journal, "a")
    if journal.stat().st_size:
        old_head, *rows = read_journal(journal)
        if old_head != head:
            sys.exit(f"{out} holds the results of another binary, known list or --env. Use --fresh or another --out.")
        results = {r["id"]: r for r in rows if r["v"] not in ("error", "skip")}
        log.write("\n")  # ends a line that a stopped run did not finish
    else:
        log.write(json.dumps(head) + "\n")
    log.flush()
    areas = a.area.split(",") if a.area else None
    if areas and set(areas) - set(AREAS):
        sys.exit(f"areas: {' '.join(AREAS)}")
    ids = set(store.meta("quick")) if a.quick else None
    answers = store.answers()
    stale, tasks, expect, skipped = [], [], {}, store.meta("skipped") or {}
    kind = lambda i: i.split("/")[0] + "#" + i.partition("#")[2]  # area and mode (cli has no mode)
    have, seen = {kind(i) for i, _ in answers}, set()
    for t in all_tasks(store, areas, ids):
        t["runs"] = [r for r in t["runs"] if (ids is None or r["id"] in ids)]
        seen.update(r["id"] for r in t["runs"])
        t["runs"] = [r for r in t["runs"] if not a.only or re.search(a.only, r["id"])]
        keep = []
        for r in t["runs"]:
            if "like" in r:
                like = {**r, "id": r["like"], **strip_fast(r)}
                key = (r["like"], spec_of(t, like))
            else:
                key = (r["id"], spec_of(t, r))
            got = answers.get(key)
            if not got and kind(key[0]) not in have:  # see the note below
                continue
            if not got:
                if r.get("like", r["id"]) not in skipped:
                    stale.append(r["id"])
                continue
            if r["id"] in results:
                continue
            expect[r["id"]] = (got[0], known.get(r["id"], {}).get("results", []))
            r["limit"] = 30 * got[2] / 1000
            keep.append(r)
        t["runs"] = keep
        if keep:
            tasks.append(t)
    # Each stored answer needs its run: a case file that this box cannot read must not make the run smaller.
    lost = sorted(i for i in (ids or {i for i, _ in answers}) if (not areas or i.split("/")[0] in areas) and i not in seen)
    if lost:
        sys.exit(f"NO VERDICT: {len(lost)} runs of the store have no input, first: {lost[0]}. Take a new box. If the "
                 "input files changed: `oracle`")
    if older := {"corpus#strict", "extra#check"} - have:
        print(f"NOT RUN: {' '.join(sorted(older))}: this box has older answers than this script. Use a newer snapshot")
    small, fold, watch, big = group(tasks)
    total = sum(len(t["runs"]) for t in tasks)
    if not total and not results and not stale:
        sys.exit("no run matches")
    if results:
        print(f"continues: {len(results)} runs are done, {total} are left")
    if os.cpu_count() != 16:
        print(f"this box has {os.cpu_count()} cores: the known differences of --fast are for 16")
    state = {"n": 0, "t": time.time(), "bad": 0}

    def handle(batch):
        for res in batch:
            if res["v"] == "skip":  # Go had these files, so this is a fault of the box and not a run to leave out
                res["v"] = "error"
            state["n"] += 1
            state["bad"] += res["v"] in ("new", "flaky", "error")
            for k, v in (res.pop("blobs", None) or {}).items():
                f = out / "blobs" / k
                if not f.exists():
                    f.write_bytes(v)
            results[res["id"]] = res
            log.write(json.dumps(res) + "\n")
        log.flush()
        if a.stop and state["bad"] >= a.stop:
            raise TooMany
        if time.time() - state["t"] > 10 and sys.stderr.isatty():
            print(f"  {state['n']}/{total}", end="\r", file=sys.stderr, flush=True)
            state["t"] = time.time()

    def jobs(ts):
        for t in ts:
            job = {"task": t, "expect": {r["id"]: expect[r["id"]] for r in t["runs"]}}
            if t.get("real"):  # one run
                rid = t["runs"][0]["id"]
                job["trees"] = {rid: [b2s(store.get(step[3])) for step in json.loads(expect[rid][0][0])]}
            yield job

    s = Schedule(lib, a.jobs, dict(e.split("=", 1) for e in a.env), WORK)
    try:
        s.run(jobs(small), list(jobs(big)), handle)
        s.run(jobs(fold), [], handle)
        s.run(jobs(watch), [], handle, a.jobs * 2)
        for rid in expect.keys() - results.keys():
            results[rid] = {"id": rid, "v": "error", "why": "the run has no result"}
    except TooMany:
        print(f"STOPPED after {state['bad']} new differences: {total - state['n']} runs are not done (--stop 0 runs all)")
    log.close()
    return report(store, out, results, known, stale, sha, time.time() - t_start, a)


def strip_fast(r):
    out = {}
    if "args" in r:
        out["args"] = [x for x in r["args"] if x != "--fast"]
    if "steps" in r:
        out["steps"] = [{**s, "args": [x for x in s["args"] if x != "--fast"]} for s in r["steps"]]
    return out


def report(store, out, results, known, stale, sha, secs, a):
    kinds = ("same", "reordered", "known", "new", "flaky", "error")
    table = collections.defaultdict(collections.Counter)
    ms = collections.Counter()
    for rid, r in results.items():
        area = rid.split("/")[0]
        key = f"{area}#{rid.split('#')[1]}" if area in ("corpus", "real", "err") else area
        table[key][r["v"]] += 1
        ms[key] += r.get("ms", 0)
    fixed = [i for i in known if results.get(i, {}).get("v") in ("same", "reordered")]
    order = lambda k: (list(AREAS).index(k.split("#")[0]), k)
    print(f"{'area':<18}{'runs':>7}" + "".join(f"{k:>10}" for k in kinds) + f"{'run time':>10}")
    for key in sorted(table, key=order):
        row = table[key]
        print(f"{key:<18}{sum(row.values()):>7}" + "".join(f"{row[k] or '-':>10}" for k in kinds) + f"{ms[key] / 1000:>9.0f}s")
    tot = sum(table.values(), collections.Counter())
    print(f"{'total':<18}{sum(tot.values()):>7}" + "".join(f"{tot[k] or '-':>10}" for k in kinds))
    bad = sorted(i for i, r in results.items() if r["v"] in ("new", "flaky", "error"))
    for i in bad[:a.lines]:
        r = results[i]
        why = first_difference(store, out, r) if "rec" in r else r.get("why", "").strip().splitlines()[-1][:200]
        print(f"{r['v'].upper()} {i}\n    {why}")
    if len(bad) > a.lines:
        print(f"... and {len(bad) - a.lines} more in {out}/bad.txt")
    (out / "bad.txt").write_text("".join(f"{results[i]['v']} {i}\n" for i in bad))
    if stale:
        print(f"{len(stale)} runs have no Go answer for their input (run `oracle`), first: {stale[0]}")
    summary = {"bin": sha, "total": dict(tot), "bad": len(bad), "stale": len(stale), "fixed": fixed, "seconds": round(secs),
               "areas": {k: dict(v) for k, v in table.items()}}
    (out / "summary.json").write_text(json.dumps(summary, indent=1))
    ok = not bad and not stale
    part = " ".join(f"--{k} {v}" for k, v in (("area", a.area), ("only", a.only)) if v)
    print(f"{'PASS' if ok else 'FAIL'}: {len(bad)} new differences, {tot['known']} known, {len(fixed)} known differences are gone. "
          f"{sum(tot.values()):,} runs ({'quick' if a.quick else 'full'}{', ONLY ' + part if part else ''}), "
          f"{secs:.0f} s, tsc {sha[:12]}, results in {out}")
    if bad:
        print(f"show one: python3 {sys.argv[0]} show '{bad[0]}' --out {out}")
    return 0 if ok else 1


def first_answer(store, rid, rec):
    """The Go record to compare with: the one that has the most in common."""
    like = rid.replace("#fast", "#check") if rid.endswith("#fast") else rid
    rows = [json.loads(r[0]) for r in store.db.execute("select rec from answer where id=? order by n desc", (like,))]
    if not rows:
        return None
    return max(rows, key=lambda x: sum(p == q for s, t in zip(x, rec) for p, q in zip(s, t)))


def differences(store, out, rid, rec):
    """Yields (step, what, Go bytes, our bytes)."""
    go = first_answer(store, rid, rec)
    read = lambda k: (out / "blobs" / k).read_bytes() if (out / "blobs" / k).exists() else store.get(k)
    for n, (g, o) in enumerate(zip(go or [], rec)):
        if g[0] != o[0]:
            yield n, "exit code", str(g[0]).encode(), str(o[0]).encode()
        for k, what in ((1, "stdout"), (2, "stderr")):
            if g[k] != o[k]:
                yield n, what, store.get(g[k]), read(o[k])
        if g[3] != o[3]:
            row = lambda t: {l.split(" ", 2)[2]: l.split(" ", 2)[:2] for l in b2s(t).split("\n") if l}
            old, new = row(store.get(g[3])), row(read(o[3]) or b"")
            for path in sorted(old.keys() | new.keys()):
                x, y = old.get(path), new.get(path)
                if x == y:
                    continue
                if x and y and x[1] == y[1]:
                    yield n, f"mode of {path}", x[0].encode(), y[0].encode()
                else:
                    def side(e, get):
                        return b"<no file>" if not e else b"<deleted>" if e[0] == "deleted" else get(e[1]) or b"<not saved>"

                    yield n, f"file {path}", side(x, store.get), side(y, read)


def first_difference(store, out, res):
    for n, what, go, ours in differences(store, out, res["id"], res["rec"]):
        x, y = (go or b"").split(b"\n"), (ours or b"").split(b"\n")
        i = next((i for i, (p, q) in enumerate(itertools.zip_longest(x, y)) if p != q), 0)
        at = len(os.path.commonprefix([x[i], y[i]])) if i < min(len(x), len(y)) else 0
        at = max(0, at - 30) if at > 60 else 0  # a long line: from the place where they differ
        get = lambda l: ("..." if at else "") + b2s(l[i][at:at + 110]) if i < len(l) else "<end>"
        step = f"step {n + 1} " if len(res["rec"]) > 1 else ""
        return f"{step}{what} line {i + 1}: go {get(x)!r}, ours {get(y)!r}"
    return "no difference with the closest Go answer"


def clip(x, y, most=4000):
    """Large outputs: only the lines around the first difference, so that the diff is fast."""
    if max(len(x), len(y)) <= most:
        return x, y
    i = next((i for i, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
    start = max(0, i - 2)
    note = [f"(from line {start + 1})"]
    return note + x[start:start + most], note + y[start:start + most]


def cmd_show(a):
    store = Store(DATA / "oracle.db")
    out = Path(a.out) if a.out else max((DATA / "out").iterdir(), key=lambda p: (p / "journal.jsonl").stat().st_mtime)
    res = next((r for r in read_journal(out / "journal.jsonl")[:0:-1] if r["id"] == a.id), None)
    if not res:
        sys.exit(f"{a.id} is not in {out}")
    print(f"{a.id}: {res['v']}" + (f", {res['why']}" if "why" in res else ""))
    if "rec" not in res:
        return 0
    left = a.lines
    for n, what, go, ours in differences(store, out, a.id, res["rec"]):
        print(f"--- step {n + 1}: {what}")
        go, ours = b2s(go or b""), b2s(ours or b"")
        if max(map(len, (go + "\n" + ours).split("\n"))) > 1000:  # JSON in one line
            go, ours = go.replace(",", ",\n"), ours.replace(",", ",\n")
        x, y = clip(go.split("\n"), ours.split("\n"))
        for line in difflib.unified_diff(x, y, "go", "ours", lineterm="", n=2):
            if left <= 0:
                print("... (--lines N shows more)")
                return 0
            print(line[:300])
            left -= 1
    return 0


def find_task(rid, store):
    area = rid.split("/")[0]
    if area not in AREAS:
        sys.exit(f"areas: {' '.join(AREAS)}")
    for t in all_tasks(store, [area], {rid}):
        for r in t["runs"]:
            if r["id"] == rid:
                return {**t, "runs": [r]}
    sys.exit(f"no run {rid}")


def cmd_exec(a):
    store = Store(DATA / "oracle.db")
    task = find_task(a.id, store)
    for name, binary in (("go", oracle_lib()), ("ours", a.bin)):
        if not binary:
            continue
        w = Path(WORK) / name
        w.mkdir()
        lib, _ = make_lib(binary, w)
        t = copy.deepcopy(task)
        if name == "go":
            t["runs"] = [{**t["runs"][0], **strip_fast(t["runs"][0])}]
        got = []
        s = Schedule(lib, 1, dict(e.split("=", 1) for e in a.env) if name == "ours" else {}, str(w))
        job = {"task": t, "expect": None}
        s.run(iter([] if t.get("real") else [job]), [job] if t.get("real") else [], got.extend)
        res = got[0]
        if "rec" not in res:
            print(f"=== {name}: {res['why']}")
            continue
        for n, (step, src) in enumerate(zip(res["rec"], t["runs"][0].get("steps") or [t["runs"][0]])):
            print(f"=== {name} step {n + 1}: tsc {' '.join(src['args'])}\n    exit {step[0]}, {res['ms']} ms")
            for k, what in ((1, "stdout"), (2, "stderr"), (3, "files")):
                text = b2s(res["blobs"][step[k]])
                if text:
                    lines = text.rstrip("\n").split("\n")
                    print(f"--- {what}: {len(lines)} lines")
                    print("\n".join(l[:300] for l in lines[:a.lines]))
    return 0


def cmd_extract(a):
    task = find_task(a.id, Store(DATA / "oracle.db"))
    r = task["runs"][0]
    root = Path(a.dir)
    for path, data in {**task["files"], **r.get("add", {})}.items():
        f = root / path.lstrip("/")
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_bytes(data)
    for link, target in task["links"].items():
        f = root / link.lstrip("/")
        f.parent.mkdir(parents=True, exist_ok=True)
        f.symlink_to(root.resolve() / target.lstrip("/"))
    if task.get("real"):
        p = next(p for p in PROJECTS if p.name == task["real"])
        print(f"the project is {p.lower()} (mounted at {p.mount()})")
    for n, s in enumerate(r.get("steps") or [r]):
        if s.get("edit"):
            print(f"step {n + 1} edits: {' '.join(s['edit'])}")
        print(f"cd {r['cwd']} && {''.join(f'{k}={v} ' for k, v in r.get('env', {}).items())}tsc {' '.join(s['args'])}")
    return 0


def cmd_list(a):
    store = Store(DATA / "oracle.db")
    quick = set(store.meta("quick") or []) if a.quick else None
    for t in all_tasks(store, a.area.split(",") if a.area else None):
        for r in t["runs"]:
            if quick is None or r["id"] in quick:
                print(r["id"])
    return 0


def cmd_baseline(a):
    """known.json: each run that differs in any of the given results, with each result seen."""
    store = Store(DATA / "oracle.db")
    runs, heads = {}, []
    for d in map(Path, a.dirs):
        head, *rows = read_journal(d / "journal.jsonl")
        heads.append(head)
        for res in rows:
            if res["v"] in ("known", "new", "flaky") and "rec" in res:
                e = runs.setdefault(res["id"], {"what": "", "results": []})
                for rec in [res["rec"], *res.get("tries", [])]:
                    if rec_key(rec) not in e["results"]:
                        e["results"].append(rec_key(rec))
                if res["v"] == "flaky":
                    e["flaky"] = True
                e["what"] = e["what"] or first_difference(store, d, res)
    if len({x["bin"] for x in heads}) != 1:
        sys.exit("the results are of different binaries")
    # A run that keeps a Go answer in some tries: its known results must not hold that answer.
    known = {"about": "Differences between the main build and the Go tsc on the diff-corpus. Made by `diff-corpus.py baseline`.",
             "bin": heads[0]["bin"], "source": a.source, "oracle": heads[0]["oracle"], "count": len(runs),
             "runs": dict(sorted(runs.items()))}
    text = json.dumps(known, indent=1)
    Path(a.to or DATA / "known.json").write_text(text + "\n")
    by = collections.Counter(re.sub(r"/.*#", "#", i) if "#" in i else i.split("/")[0] for i in runs)
    print(f"{len(runs)} known differences: " + ", ".join(f"{k} {v}" for k, v in sorted(by.items())))
    return 0


# ---------------------------------------------------------------------------------------------------------------
# Setup

# Makes small type errors in the files of a project (TypeScript 6 finds the places; no edit gives a syntax error).
EDIT_JS = r"""
const fs = require("fs"), [,, tsPath, root, seedText, countText, perFileText] = process.argv
const ts = require(tsPath), files = fs.readFileSync(0, "utf8").split("\n").filter(Boolean)
let seed = Number(seedText)
const rnd = n => { seed = (Math.imul(seed ^ (seed >>> 15), 2246822519) + 0x6d2b79f5) >>> 0; let t = seed
  t = Math.imul(t ^ (t >>> 13), 3266489917) >>> 0; return ((t ^ (t >>> 16)) >>> 0) % n }
for (let i = files.length - 1; i > 0; i--) { const j = rnd(i + 1); [files[i], files[j]] = [files[j], files[i]] }
const K = ts.SyntaxKind, swap = { [K.StringKeyword]: "number", [K.NumberKeyword]: "boolean", [K.BooleanKeyword]: "string" }
const parse = (f, text) => ts.createSourceFile(f, text, ts.ScriptTarget.Latest, true)
const kinds = ["rename", "rename-use", "type", "import", "argument", "optional", "literal"]
const candidates = sf => {
  const out = Object.fromEntries(kinds.map(k => [k, []]))
  const visit = n => {
    if ((ts.isPropertySignature(n) || ts.isPropertyDeclaration(n) || ts.isMethodSignature(n)) && ts.isIdentifier(n.name))
      out.rename.push([n.name.getStart(), n.name.end, n.name.text + "Renamed"])
    if (ts.isPropertyAccessExpression(n) && ts.isIdentifier(n.name)) {
      out["rename-use"].push([n.name.getStart(), n.name.end, n.name.text + "2"])
      if (n.questionDotToken) out.optional.push([n.questionDotToken.getStart(), n.questionDotToken.end, "."])
    }
    if (swap[n.kind] && !ts.isTypeOperatorNode(n.parent)) out.type.push([n.getStart(), n.end, swap[n.kind]])
    if (ts.isImportDeclaration(n)) out.import.push([n.getStart(), n.end, ""])
    if (ts.isImportSpecifier(n) && n.parent.elements.length > 1) {
      const next = n.parent.elements[n.parent.elements.indexOf(n) + 1], prev = n.parent.elements[n.parent.elements.indexOf(n) - 1]
      out.import.push(next ? [n.getStart(), next.getStart(), ""] : [prev.end, n.end, ""])
    }
    if (ts.isCallExpression(n) && n.arguments.length) {
      const last = n.arguments[n.arguments.length - 1], prev = n.arguments[n.arguments.length - 2]
      if (!ts.isArrowFunction(last)) out.argument.push([prev ? prev.end : last.getFullStart(), n.arguments.end, ""])
    }
    if (ts.isNumericLiteral(n) && !ts.isPropertyAssignment(n.parent) && !ts.isEnumMember(n.parent) && !ts.isLiteralTypeNode(n.parent))
      out.literal.push([n.getStart(), n.end, '"' + n.text + '"'])
    ts.forEachChild(n, visit)
  }
  visit(sf); return out
}
const result = {}, log = []; let count = Number(countText), perFile = Number(perFileText)
for (const f of files) {
  if (count <= 0) break
  const text = fs.readFileSync(root + "/" + f, "utf8"), sf = parse(f, text)
  if (sf.parseDiagnostics.length || text.length > 400000) continue
  const c = candidates(sf), edits = []
  for (let k = 0; k < Math.min(perFile, count) * 3 && edits.length < Math.min(perFile, count); k++) {
    // The first three kinds of edits come most often.
    const kind = kinds[[0, 0, 1, 1, 2, 2, 2, 3, 3, 4, 5, 6][rnd(12)]], list = c[kind]
    if (!list.length) continue
    const e = list[rnd(list.length)]
    if (edits.some(x => x[0] < e[1] + 1 && e[0] < x[1] + 1)) continue
    const all = [...edits, e].sort((a, b) => b[0] - a[0])
    let next = text; for (const [s, t, r] of all) next = next.slice(0, s) + r + next.slice(t)
    if (parse(f, next).parseDiagnostics.length) continue
    edits.push(e); log.push(`${f}:${sf.getLineAndCharacterOfPosition(e[0]).line + 1} ${kind}`); result[f] = next
  }
  count -= edits.length
}
console.log(JSON.stringify({ files: result, log }))
"""


def sh(cmd, **kw):
    print("+", cmd if isinstance(cmd, str) else " ".join(map(str, cmd)), flush=True)
    return subprocess.run(cmd, shell=isinstance(cmd, str), check=True, **kw)


def mount_files():
    """Mounts the image of the input files. It is one file because a new Boat box loads each file of its snapshot when it
    is read for the first time: with 870,000 files the first run took more than twice the time."""
    if os.path.ismount(FILES):
        return
    if not IMAGE.exists():
        sys.exit(f"no {IMAGE}: start the box from the snapshot <prefix>-diff72, or run `setup` and `oracle`")
    FILES.mkdir(parents=True, exist_ok=True)
    subprocess.run([*SUDO, "mount", "-t", "squashfs", "-o", "loop,ro,threads=multi", IMAGE, FILES], check=True)


def pin():
    """The version of the data: ~/diff/pin.json. `setup` copies it from UPSTREAM.json of the checkout."""
    f = DATA / "pin.json"
    if not f.exists():
        key = os.environ.get("GOPORT_PIN") or "target"
        got = json.loads(subprocess.run([sys.executable, REPO / "scripts/upstream/pin.py", "show", key], check=True,
                                        capture_output=True, text=True).stdout)
        f.write_text(json.dumps({k: got[k] for k in ("key", "commit", "npm")}, indent=2) + "\n")
    return json.loads(f.read_text())


def make_image():
    """Fetches the input files and packs them."""
    build = DATA / "build"
    npm, src, train = build / "npm", build / "src/TypeScript", build / "train"
    if not (npm / "node_modules/ts6").exists():
        npm.mkdir(parents=True, exist_ok=True)
        (npm / "package.json").write_text('{ "private": true }\n')
        sh(["npm", "i", "-q", "--no-audit", "--no-fund", "--ignore-scripts", f"typescript@{pin()['npm']}",
            "ts6@npm:typescript@6.0.3"],
           cwd=npm)
    if not (src / "tsc/testdata/tests/cases").exists():
        shutil.rmtree(src, ignore_errors=True)
        src.mkdir(parents=True)
        sh("git init -q . && git remote add origin https://github.com/microsoft/TypeScript.git && "
           "git sparse-checkout set --no-cone '/tsc/testdata/tests/' '/tsc/testdata/baselines/reference/tsbuild/' "
           "'/tsc/testdata/baselines/reference/tsc/' '/tsc/testdata/baselines/reference/tsbuildWatch/' "
           "'/tsc/testdata/baselines/reference/tscWatch/' && "
           f"git fetch -q --depth 1 --filter=blob:none origin {pin()['commit']} && "
           "git -c advice.detachedHead=false checkout -q FETCH_HEAD", cwd=src)
    # The lib files and the message catalogs for a build without its own.
    if not (build / "lib/lib.d.ts").exists():
        sh([REPO / "crates/ts_goport/scripts/copy-libs.sh", build / "lib"])
    if not (BENCH / "repos/t3code/apps/web/tsconfig.noeffect.json").exists():
        sh([REPO / "scripts/bench-apps/setup.sh", BENCH])
        sh([REPO / "scripts/bench-apps/t3code.sh", BENCH], env={**os.environ, "PREPARE_ONLY": "1"})
    sh([REPO / "scripts/goport/pgo-train.sh", "setup", train])
    for link in train.glob("projects/*/node_modules"):  # relative, so that they work at /w/train
        link.unlink()
        link.symlink_to(f"../../deps/{link.parent.name}/node_modules")
    part = IMAGE.with_suffix(".part")
    part.unlink(missing_ok=True)
    # One owner, because the overlay cannot copy a file of a user that its namespace does not know. One time for all
    # files, because --build prints the name of the newest input. No fragments: many threads read small files at once.
    sh(["mksquashfs", npm, build / "src", build / "lib", train, BENCH / "repos", part, "-comp", "zstd", "-Xcompression-level",
        "6", "-no-fragments", "-no-xattrs", "-force-uid", str(os.getuid()), "-force-gid", str(os.getgid()), "-all-time",
        str(T0 // 10**9), "-mkfs-time", str(T0 // 10**9), "-no-progress", "-quiet", "-wildcards", "-e", "... .git"])
    part.rename(IMAGE)
    shutil.rmtree(build)


def cmd_setup(a):
    if not IMAGE.exists():
        make_image()
    mount_files()
    edits = DATA / "edits"
    edits.mkdir(exist_ok=True)
    for n, p in enumerate(PROJECTS):
        f = edits / f"{p.name}.json"
        if f.exists():
            continue
        root = p.lower()
        if p.name == "t3-all":
            continue
        files = subprocess.run([oracle_lib() / "tsc", "-p", p.config, *p.flags, "--noEmit", "--noCheck", "--listFilesOnly"],
                               cwd=root / p.cwd, capture_output=True, text=True).stdout.split("\n")
        own = [os.path.relpath(x, root) for x in files if x.startswith(f"{root}/") and "/node_modules/" not in x
               and not re.search(r"\.d\.[cm]?ts$", x)]
        own = [x for x in own if re.search(r"\.[cm]?tsx?$", x)] or [x for x in own if x.endswith(".js")]
        make = lambda count, per: json.loads(subprocess.run(
            ["node", "-e", EDIT_JS, "x", FILES / "npm/node_modules/ts6/lib/typescript.js", root, str(1000 + n), str(count), str(per)],
            input="\n".join(own), capture_output=True, text=True, check=True).stdout)
        few, many = make(5, 1), make(200, 3) if p.name in ERROR_PROJECTS else {"files": {}, "log": []}
        f.write_text(json.dumps({"few": few["files"], "many": many["files"], "log": few["log"] + many["log"]}))
        print(f"edits {p.name}: {len(own)} files, {len(few['log'])} and {len(many['log'])} edits")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True, metavar="command")
    cores = os.cpu_count()

    def add(name, func, *args):
        p = sub.add_parser(name, formatter_class=argparse.RawDescriptionHelpFormatter, description=__doc__)
        p.set_defaults(func=func)
        for flags, kw in args:
            p.add_argument(*flags, **kw)

    out = (("--out",), {})
    area, only = (("--area",), {}), (("--only",), {})
    jobs = (("-j", "--jobs"), {"type": int, "default": cores})
    rid = (("id",), {})
    lines = lambda n: (("--lines",), {"type": int, "default": n})
    env = (("--env",), {"action": "append", "default": []})
    add("run", cmd_run, (("--bin",), {"required": True}), out, (("--quick",), {"action": "store_true"}), area, only,
        (("--known",), {}), jobs, (("--fresh",), {"action": "store_true"}), (("--stop",), {"type": int, "default": 1000}),
        lines(12), env)
    add("show", cmd_show, rid, out, lines(60))
    add("exec", cmd_exec, rid, (("--bin",), {}), lines(40), env)
    add("extract", cmd_extract, rid, (("dir",), {}))
    add("list", cmd_list, (("--quick",), {"action": "store_true"}), area)
    add("baseline", cmd_baseline, (("dirs",), {"nargs": "+"}), (("--to",), {}), (("--source",), {"default": ""}))
    add("setup", cmd_setup)
    add("oracle", cmd_oracle, (("--rounds",), {"type": int, "default": 3}), area, only, jobs,
        (("--relocale",), {"action": "store_true"}))
    a = ap.parse_args()
    warnings.filterwarnings("ignore", category=DeprecationWarning)  # fork next to the compression threads
    if a.cmd in ("list", "show"):
        signal.signal(signal.SIGPIPE, signal.SIG_DFL)  # for `| head`
    if a.cmd not in ("setup", "show", "baseline"):
        mount_files()
    if a.cmd in ("run", "oracle", "exec"):
        os.umask(0o022)  # the modes of the written files are compared
        enter_namespace()
    sys.exit(a.func(a) or 0)


if __name__ == "__main__":
    main()
