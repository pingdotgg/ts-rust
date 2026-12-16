#!/usr/bin/env python3
"""Makes the `fourslash` battery of lsp_oracle.py from Go's own fourslash tests (public source, at the pin).

The Go tests in tsc/internal/fourslash/tests drive an LSP server through a test client. `record` builds that
test binary with `go test -overlay`: the overlay adds a recorder (RECORDER_GO below) that writes the files, the
options and each client message of a session as JSON. No Go file on disk changes. `convert` writes one
goport-lsp-trace/1 trace per session:

  - the test's virtual files become a materialized root; "/x" paths and file:///x URIs in the params become
    @PROJECT_ROOT@/x and @PROJECT_ROOT_URI@/x. The text of a file stays as it is (its positions are recorded),
    except absolute paths in .json files that the session never opens
  - compiler options that the Go harness sets in-process (// @strict: true) go in a tsconfig.json at the root,
    when the test has no config of its own: a real client cannot set them another way
  - the settings that the harness answers to workspace/configuration are the header config
  - writes and removes in the virtual file system become fs events

Skipped: sessions with a content mapper or runExternalCode (they start other processes), Windows paths, and
text that is not UTF-8. `convert` prints the counts and writes index.json.

usage: fourslash_import.py record  --go DIR --out REC   [--jobs N]     DIR = the tsc/ dir of the Go checkout
       fourslash_import.py convert --rec REC --out TRACES/fourslash
"""
import argparse
import collections
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import zlib

RECORDER_GO = r'''package fourslash

import (
	stdjson "encoding/json"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/fstest"
	"unicode/utf8"

	"github.com/microsoft/TypeScript/tsc/internal/core"
	"github.com/microsoft/TypeScript/tsc/internal/json"
	"github.com/microsoft/TypeScript/tsc/internal/jsonrpc"
	"github.com/microsoft/TypeScript/tsc/internal/ls/lsutil"
	"github.com/microsoft/TypeScript/tsc/internal/lsp/lsproto"
	"github.com/microsoft/TypeScript/tsc/internal/tspath"
	"github.com/microsoft/TypeScript/tsc/internal/vfs"
)

type traceRecorder struct {
	mu     sync.Mutex
	doc    map[string]any
	events []any
	file   string
}

var traceNames sync.Map

func newTraceRecorder(t *testing.T, testPath string, data *TestData, testfs map[string]any, compilerOptions *core.CompilerOptions, prefs lsutil.UserPreferences, caseSensitive bool, options *FourslashOptions) *traceRecorder {
	dir := os.Getenv("LSP_TRACE_DIR")
	if dir == "" {
		return nil
	}
	files, links, dynamic, badText := map[string]string{}, map[string]string{}, []string{}, false
	for path, content := range testfs {
		text := ""
		switch c := content.(type) {
		case string:
			text = c
		case []byte:
			text = string(c)
		case *fstest.MapFile:
			if c.Mode&fs.ModeSymlink != 0 {
				links[path] = string(c.Data)
				continue
			}
			text = string(c.Data)
		default:
			t.Fatalf("trace recorder: file type %T", content)
		}
		badText = badText || !utf8.ValidString(text)
		files[path] = text
	}
	for _, file := range data.Files {
		if file.fileName.IsDynamic() {
			dynamic = append(dynamic, file.fileName.AsString())
		}
	}
	marshal := func(v any) stdjson.RawMessage {
		raw, err := json.Marshal(v)
		if err != nil {
			t.Fatalf("trace recorder: %v", err)
		}
		return raw
	}
	name := t.Name()
	n, _ := traceNames.LoadOrStore(name, new(atomic.Int32))
	if k := n.(*atomic.Int32).Add(1); k > 1 {
		name = fmt.Sprintf("%s#%d", name, k)
	}
	skip := ""
	if options.ContentMapperSpawner != nil || options.RunExternalCode {
		skip = "external code"
	} else if badText {
		skip = "invalid UTF-8"
	}
	return &traceRecorder{
		file: filepath.Join(dir, strings.ReplaceAll(name, "/", "__")+".json"),
		doc: map[string]any{
			"name": name, "test": filepath.Base(testPath), "files": files, "symlinks": links, "dynamic": dynamic,
			"options": data.GlobalOptions, "compilerOptions": marshal(compilerOptions), "prefs": marshal(prefs),
			"caseSensitive": caseSensitive, "skip": skip,
		},
	}
}

func (r *traceRecorder) event(ev map[string]any) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.events = append(r.events, ev)
}

func (r *traceRecorder) message(msg *lsproto.Message) {
	if msg.Kind == jsonrpc.MessageKindResponse {
		return
	}
	req := msg.AsRequest()
	raw, err := json.Marshal(req.Params)
	if err != nil {
		panic(err)
	}
	ev := map[string]any{"kind": "request", "method": string(req.Method)}
	if msg.Kind == jsonrpc.MessageKindNotification {
		ev["kind"] = "notification"
	}
	if s := string(raw); s != "null" {
		ev["params"] = stdjson.RawMessage(raw)
	}
	r.event(ev)
}

func (r *traceRecorder) finish(failed bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.doc["events"], r.doc["failed"] = r.events, failed
	raw, err := stdjson.Marshal(r.doc)
	if err != nil {
		panic(err)
	}
	if err := os.WriteFile(r.file, raw, 0o644); err != nil {
		panic(err)
	}
}

type recordingFS struct {
	vfs.FS
	rec *traceRecorder
}

func (r *recordingFS) WriteFile(path tspath.RootedFilePath, data string) error {
	r.rec.event(map[string]any{"kind": "fs", "op": "write", "path": path.AsString(), "content": data})
	return r.FS.WriteFile(path, data)
}

func (r *recordingFS) AppendFile(path tspath.RootedFilePath, data string) error {
	r.rec.event(map[string]any{"kind": "fs", "op": "append", "path": path.AsString(), "content": data})
	return r.FS.AppendFile(path, data)
}

func (r *recordingFS) Remove(path tspath.RootedPath) error {
	r.rec.event(map[string]any{"kind": "fs", "op": "remove", "path": path.AsString()})
	return r.FS.Remove(path)
}
'''

# (file, text, replacement): each text must be in the file once.
PATCHES = [
    ("internal/testutil/lsptestutil/lspclient.go", "type LSPClient struct {\n",
     "type LSPClient struct {\n\t// OnWrite sees every message that the client sends, in order.\n\tOnWrite func(msg *lsproto.Message)\n\n"),
    ("internal/testutil/lsptestutil/lspclient.go", "\tdefer c.inputWriterMu.Unlock()\n\treturn c.inputWriter.Write(msg)\n",
     "\tdefer c.inputWriterMu.Unlock()\n\tif c.OnWrite != nil {\n\t\tc.OnWrite(msg)\n\t}\n\treturn c.inputWriter.Write(msg)\n"),
    ("internal/fourslash/fourslash.go", "\tf.client = client\n",
     "\tf.client = client\n"
     "\trec := newTraceRecorder(t, testPath, &testData, testfs, compilerOptions, f.userPreferences, "
     "harnessOptions.CaseSensitivity == tspath.CaseSensitive, options)\n"
     "\tif rec != nil {\n\t\tclient.OnWrite = rec.message\n\t\tf.vfs = &recordingFS{FS: fs, rec: rec}\n\t}\n"),
    ("internal/fourslash/fourslash.go", "\treturn f, func() {\n\t\tt.Helper()\n\t\terr := closeClient()\n",
     "\treturn f, func() {\n\t\tt.Helper()\n\t\tif rec != nil {\n\t\t\trec.finish(t.Failed())\n\t\t}\n\t\terr := closeClient()\n"),
]


def cmd_record(args):
    go, out = os.path.realpath(args.go), os.path.realpath(args.out)
    os.makedirs(out, exist_ok=True)
    if os.listdir(out):
        sys.exit(f"{out} is not empty")
    tmp = tempfile.mkdtemp(prefix="fourslash-rec-")
    replace, texts = {}, {}
    for rel, old, new in PATCHES:
        text = texts.get(rel) or open(os.path.join(go, rel), encoding="utf-8").read()
        if text.count(old) != 1:
            sys.exit(f"{rel}: patch text found {text.count(old)} times: {old!r}")
        texts[rel] = text.replace(old, new)
    texts["internal/fourslash/trace_recorder.go"] = RECORDER_GO
    for i, (rel, text) in enumerate(texts.items()):
        path = os.path.join(tmp, f"{i}.go")
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
        replace[os.path.join(go, rel)] = path
    overlay = os.path.join(tmp, "overlay.json")
    with open(overlay, "w", encoding="utf-8") as f:
        json.dump({"Replace": replace}, f)
    binary = os.path.join(tmp, "fourslash.test")
    subprocess.run(["go", "test", "-overlay", overlay, "-c", "-o", binary, "./internal/fourslash/tests"],
                   cwd=go, check=True)
    # A test failure does not matter here (the client messages count, not the Go baselines).
    run = subprocess.run([binary, "-test.parallel", str(args.jobs)], cwd=os.path.join(go, "internal/fourslash/tests"),
                         env={**os.environ, "LSP_TRACE_DIR": out}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                         text=True, errors="replace")
    failed = re.findall(r"^\s*--- FAIL: (\S+)", run.stdout, re.M)
    print(f"recorded {len(os.listdir(out))} sessions in {out}; Go test exit {run.returncode}, {len(failed)} failed")
    for name in failed[:20]:
        print("  failed", name)
    if not os.listdir(out):
        print(run.stdout[-3000:])
        return 1
    return 0


CONFIG_NAMES = re.compile(r"(^|/)(ts|js)config[^/]*\.json$")
TEXT_KEYS = {"text", "newText", "newName", "query", "content"}
LIST_OPTIONS = {"lib", "types", "typeRoots", "rootDirs", "customConditions", "moduleSuffixes"}


def option_value(name, text):
    low = text.strip().lower()
    if name in LIST_OPTIONS:
        return [p.strip() for p in text.split(",") if p.strip()]
    if low in ("true", "false"):
        return low == "true"
    if re.fullmatch(r"-?[0-9]+", low) and name in ("maxNodeModuleJsDepth",):
        return int(low)
    return text.strip()


def make_config(doc):
    """tsconfig.json text for the options that the Go harness sets in-process, or None."""
    if any(CONFIG_NAMES.search(p) for p in [*doc["files"], *doc["symlinks"]]):
        return None
    names = {k.lower(): k for k in doc["compilerOptions"]}
    options = {}
    for key, text in sorted((doc["options"] or {}).items()):
        name = names.get(key.lower())
        # A value with several entries is a matrix of test runs for a compiler test, not one option value.
        if name and not (name not in LIST_OPTIONS and "," in text):
            options[name] = option_value(name, text)
    if not options:
        return None
    if "jsx" not in options and any(p.endswith((".tsx", ".jsx")) for p in doc["files"]):
        options["jsx"] = "preserve"
    return json.dumps({"compilerOptions": options}, indent=2) + "\n"


def convert(doc):
    """(header, events), or a skip reason."""
    if doc["skip"]:
        return doc["skip"]
    paths = [*doc["files"], *doc["symlinks"]]
    if any(not p.startswith("/") for p in paths):
        return "not a POSIX root"
    known = set(paths)
    for p in paths:
        while p != "/":
            p = os.path.dirname(p)
            known.add(p)
    known.discard("/")

    def text_value(s):
        if s.startswith("file:///"):
            return "@PROJECT_ROOT_URI@/" + s[len("file:///"):]
        if s in known or (s.startswith("/") and s.count("/") > 1 and os.path.dirname(s) in known):
            return "@PROJECT_ROOT@" + s
        return s

    def mapped(v, key=None):
        if isinstance(v, str):
            return v if key in TEXT_KEYS else text_value(v)
        if isinstance(v, list):
            return [mapped(x, key) for x in v]
        if isinstance(v, dict):
            return {text_value(k): mapped(x, k) for k, x in v.items()}
        return v

    opened = {ev["params"]["textDocument"]["uri"] for ev in doc["events"] if ev.get("method") == "textDocument/didOpen"}
    tops = sorted({"/" + p.split("/")[1] for p in paths}, key=len, reverse=True)
    absolute = re.compile('"(?=(?:' + "|".join(re.escape(t) for t in tops) + ')(?:["/*]))') if tops else None

    files = {}
    for p, text in doc["files"].items():
        if p.endswith(".json") and "file://" + p not in opened and absolute:
            text = absolute.sub('"@PROJECT_ROOT@', text)
        files[p[1:]] = text
    for p, target in doc["symlinks"].items():
        files[p[1:]] = {"symlink": "@PROJECT_ROOT@" + target if target.startswith("/") else target}
    config = make_config(doc)
    if config is not None:
        files["tsconfig.json"] = config

    events = []
    for ev in doc["events"]:
        if ev["kind"] == "fs":
            if ev["path"].startswith("/"):
                events.append({**ev, "path": ev["path"][1:]})
            continue
        if ev["method"] == "initialized":
            continue  # lsp_oracle.py sends it
        out = {"kind": ev["kind"], "method": ev["method"]}
        if "params" in ev:
            out["params"] = mapped(ev["params"])
        events.append(out)
    if not events or events[0].get("method") != "initialize":
        return "no initialize request"
    header = {
        "format": "goport-lsp-trace/1",
        "name": "fourslash/" + doc["name"].replace("/", "__"),
        "source": {"kind": "fourslash", "test": doc["test"], "generatedConfig": config is not None,
                   "goTestFailed": doc.get("failed", False)},
        "root": {"kind": "materialize", "files": files},
        "cwd": "",
        "config": {"js/ts": doc["prefs"]},
        "compilerOptionsForInferredProjects": doc["compilerOptions"],
    }
    return header, events


def part(name):
    """fourslash-1, -2 or -3: lsp_oracle.py is one Python process for each battery folder, so three of them run faster."""
    return zlib.crc32(name.encode()) % 3 + 1


def cmd_convert(args):
    for n in (1, 2, 3):
        os.makedirs(f"{args.out}-{n}", exist_ok=True)
    skipped, methods, configs, digest = collections.Counter(), collections.Counter(), 0, hashlib.sha256()
    traces = 0
    for fn in sorted(os.listdir(args.rec)):
        with open(os.path.join(args.rec, fn), encoding="utf-8") as f:
            doc = json.load(f)
        got = convert(doc)
        if isinstance(got, str):
            skipped[got] += 1
            continue
        header, events = got
        name = header["name"].split("/", 1)[1]
        body = "".join(json.dumps(x, ensure_ascii=False, separators=(",", ":")) + "\n" for x in [header, *events])
        raw = body.encode("utf-8", "surrogatepass")
        try:
            raw.decode("utf-8")
        except UnicodeDecodeError:
            skipped["lone surrogate"] += 1
            continue
        with open(f"{args.out}-{part(name)}/{name}.jsonl", "wb") as f:
            f.write(raw)
        digest.update(f"{name} {hashlib.sha256(raw).hexdigest()}\n".encode())
        traces += 1
        configs += header["source"]["generatedConfig"]
        methods.update(ev["method"] for ev in events if ev["kind"] == "request")
    index = {"battery": "fourslash", "traces": traces, "requests": sum(methods.values()), "generatedConfigs": configs,
             "skipped": dict(skipped), "methods": dict(methods.most_common()), "traceSetSha256": digest.hexdigest()}
    with open(os.path.join(os.path.dirname(os.path.realpath(args.out)), "fourslash.index.json"), "w") as f:
        json.dump(index, f, indent=1)
        f.write("\n")
    print(json.dumps(index, indent=1))
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("record")
    p.add_argument("--go", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--jobs", type=int, default=os.cpu_count())
    p = sub.add_parser("convert")
    p.add_argument("--rec", required=True)
    p.add_argument("--out", required=True)
    args = ap.parse_args()
    return {"record": cmd_record, "convert": cmd_convert}[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())
