#!/usr/bin/env python3
"""The editor of T3 Code: the same requests to two or more language servers, and each difference between their answers.

usage: editor.py compare ROOT REFERENCE OURS [OTHER...] [--files 60] [--seed 7] [--only WORD] [--places 12] [--out DIR]
       editor.py speed ROOT SERVER... [--rounds 3] [--cpus 0-7]

ROOT is a checkout of T3 Code with its packages. It is only read: all changes of a text are in the editor.
compare: REFERENCE is the tsrs that the editor of T3 Code starts (ROOT/.vscode/tsdk/tsgo names it) and OURS is our tsc.
OTHER is one more reference: the Go tsc of @effect/tsgo for the TypeScript of our pin (@effect/tsgo-linux-x64,
artifacts/typescript/<version>/tsc), or a second REFERENCE. When OURS gives the answer of an OTHER, the difference is one between two
versions of TypeScript, or one that a reference has from run to run. The table counts these apart.
It takes files of all packages. For each file it asks
  as it is     diagnostics, symbols, semantic tokens, code actions of the file, and at some names hover, refactors with their edits,
               definition, type definition, references, highlights, rename, signature help and completions
  with changes an import is gone (diagnostics, quick fixes, completion of the name with the edit that adds the import), a word is
               typed letter by letter, an error of syntax and one of types are there and go away, and Effect code is typed at the end
               (class makers, `Effect.`, `// @`)
Completions are compared as sets, quick fixes with the same title and references in any order
(it changes from run to run), and some items with what `completionItem/resolve` adds. DIR gets differences.json.
speed: the time to the first diagnostics after the start, of a hover after a change and of a completion for 5 files, and the peak
memory after 50 changes of one file. The servers run one after the other.
Exit code: 0 = no difference that only OURS has, 1 = there is one.
"""
import argparse
import collections
import concurrent.futures
import json
import os
import queue
import random
import re
import statistics
import subprocess
import sys
import threading
import time
import urllib.parse

CAPABILITIES = {
    "general": {"positionEncodings": ["utf-16"]},
    "workspace": {"applyEdit": True, "workspaceEdit": {"documentChanges": True}, "configuration": True, "workspaceFolders": True, "symbol": {"dynamicRegistration": True}},
    "textDocument": {
        "synchronization": {"didSave": True},
        "completion": {
            "contextSupport": True,
            "insertTextMode": 2,
            "completionItem": {
                "snippetSupport": True, "commitCharactersSupport": True, "documentationFormat": ["markdown", "plaintext"], "deprecatedSupport": True,
                "preselectSupport": True, "tagSupport": {"valueSet": [1]}, "insertReplaceSupport": True, "labelDetailsSupport": True,
                "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]}, "insertTextModeSupport": {"valueSet": [1, 2]},
            },
            "completionList": {"itemDefaults": ["commitCharacters", "editRange", "insertTextFormat", "insertTextMode", "data"]},
        },
        "hover": {"contentFormat": ["markdown", "plaintext"]},
        "signatureHelp": {"contextSupport": True, "signatureInformation": {"documentationFormat": ["markdown"], "parameterInformation": {"labelOffsetSupport": True}, "activeParameterSupport": True}},
        "definition": {"linkSupport": True}, "typeDefinition": {"linkSupport": True}, "implementation": {"linkSupport": True},
        "references": {}, "documentHighlight": {}, "rename": {"prepareSupport": True, "prepareSupportDefaultBehavior": 1},
        "documentSymbol": {"hierarchicalDocumentSymbolSupport": True, "symbolKind": {"valueSet": list(range(1, 27))}},
        "codeAction": {
            "isPreferredSupport": True, "disabledSupport": True, "dataSupport": True, "resolveSupport": {"properties": ["edit"]},
            "codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports"]}},
        },
        "diagnostic": {"relatedDocumentSupport": True, "relatedInformation": True, "tagSupport": {"valueSet": [1, 2]}},
        "semanticTokens": {
            "requests": {"range": True, "full": {"delta": True}}, "formats": ["relative"],
            "tokenTypes": ["namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter", "variable", "property", "enumMember", "event", "function", "method", "macro", "keyword", "modifier", "comment", "string", "number", "regexp", "operator", "decorator"],
            "tokenModifiers": ["declaration", "definition", "readonly", "static", "deprecated", "abstract", "async", "modification", "documentation", "defaultLibrary"],
        },
        "foldingRange": {}, "selectionRange": {}, "inlayHint": {}, "codeLens": {},
    },
}
# The editor settings of T3 Code (.vscode/settings.json).
PREFERENCES = {"preferences": {"autoImportFileExcludePatterns": [".repos/**"]}}


class Server:
    """One language server on ROOT."""

    def __init__(self, exe, root, cpus=None):
        self.root, self.exe, self.id = root, exe, 0
        self.libs = urllib.parse.quote(os.path.dirname(os.path.realpath(exe)) + "/", safe="/").encode()
        command = [exe, "--lsp", "--stdio"]
        if cpus:
            command = ["taskset", "-c", cpus, *command]
        env = dict(os.environ, GOPORT_LAUNCH="0")
        self.process = subprocess.Popen(command, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env)
        self.answers = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()
        folder = {"uri": "file://" + root, "name": "t3code"}
        self.first = self.ask("initialize", {"processId": os.getpid(), "rootUri": folder["uri"], "workspaceFolders": [folder], "capabilities": CAPABILITIES})
        self.tell("initialized", {})

    def read(self):
        out = self.process.stdout
        while True:
            size = 0
            while (line := out.readline()) not in (b"\r\n", b""):
                if line.lower().startswith(b"content-length:"):
                    size = int(line.split(b":")[1])
            if not line:
                self.answers.put(None)
                return
            # The lib files are beside each server, or in it.
            message = json.loads(out.read(size).replace(self.libs, b"<lib>/").replace(b"bundled:///libs/", b"file://<lib>/"))
            if "method" not in message:
                self.answers.put(message)
            elif "id" in message:
                result = None
                if message["method"] == "workspace/configuration":
                    result = [PREFERENCES if item.get("section") in ("js/ts", "typescript", "javascript") else None for item in message["params"]["items"]]
                self.send({"id": message["id"], "result": result})

    def send(self, message):
        body = json.dumps({"jsonrpc": "2.0", **message}).encode()
        self.process.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.process.stdin.flush()

    def tell(self, method, params):
        self.send({"method": method} if params is None else {"method": method, "params": params})

    def ask(self, method, params):
        self.id += 1
        self.send({"id": self.id, "method": method} if params is None else {"id": self.id, "method": method, "params": params})
        while True:
            answer = self.answers.get(timeout=300)
            if answer is None:
                raise SystemExit(f"{self.exe} ended at {method} {json.dumps(params)[:300]}")
            if answer.get("id") == self.id:
                return {"ERROR": answer["error"]} if "error" in answer else answer.get("result")

    def peak(self):
        """The peak memory in MiB."""
        text = open(f"/proc/{self.process.pid}/status", encoding="ascii").read()
        return int(re.search(r"VmHWM:\s+(\d+)", text).group(1)) // 1024

    def stop(self):
        self.ask("shutdown", None)
        self.tell("exit", None)
        return self.process.wait(60)


def width(text):
    return len(text.encode("utf-16-le")) // 2


class Document:
    """An open file: its text as the editor has it, on all servers."""

    def __init__(self, servers, root, path):
        self.servers, self.path, self.version = servers, path, 1
        self.text = open(os.path.join(root, path), encoding="utf-8").read()
        self.id = {"uri": f"file://{root}/{path}"}
        language = "typescriptreact" if path.endswith("x") else "typescript"
        for server in servers:
            server.tell("textDocument/didOpen", {"textDocument": {**self.id, "languageId": language, "version": 1, "text": self.text}})

    def place(self, offset):
        line = self.text.count("\n", 0, offset)
        return {"line": line, "character": width(self.text[self.text.rfind("\n", 0, offset) + 1:offset])}

    def range(self, start, end):
        return {"start": self.place(start), "end": self.place(end)}

    def change(self, start, end, new):
        self.version += 1
        change = {"range": self.range(start, end), "text": new}
        for server in self.servers:
            server.tell("textDocument/didChange", {"textDocument": {**self.id, "version": self.version}, "contentChanges": [change]})
        self.text = self.text[:start] + new + self.text[end:]

    def close(self):
        for server in self.servers:
            server.tell("textDocument/didClose", {"textDocument": self.id})


def files_of(root, count, seed, only):
    """`count` files of all packages. In each package half of them use Effect, when it has such files."""
    listed = subprocess.run(["git", "ls-files", "-z", "*.ts", "*.tsx"], cwd=root, capture_output=True, text=True, check=True).stdout.split("\0")
    chooser = random.Random(seed)
    packages = collections.defaultdict(lambda: ([], []))
    for path in listed:
        if not path or path.startswith(".") or ".gen." in path or path.endswith(".d.ts") or only not in path or path.startswith("apps/marketing"):
            continue
        text = open(os.path.join(root, path), encoding="utf-8").read()
        if text.count("\n") > 4 and len(text) < 200_000:
            parts = path.split("/")
            package = "/".join(parts[:2]) if parts[0] in ("apps", "packages", "infra") else parts[0]
            packages[package][re.search(r"\b(Effect|Layer|Schema|Context)\.", text) is None].append(path)
    for lists in packages.values():
        for paths in lists:
            chooser.shuffle(paths)
    chosen, turn = [], 0
    names = sorted(packages)
    while len(chosen) < count and any(any(lists) for lists in packages.values()):
        for name in names:
            lists = packages[name]
            paths = lists[turn % 2] or lists[1 - turn % 2]
            if paths and len(chosen) < count:
                chosen.append(paths.pop())
        turn += 1
    return sorted(chosen)


def items_of(answer):
    """The items of a completion as {label, module and number: (text, item)}, with the defaults of the list put in. Items with the same
    label and module come in the order of their texts."""
    if not isinstance(answer, dict) or "items" not in answer:
        return {}
    defaults, found = answer.get("itemDefaults") or {}, collections.defaultdict(list)
    for item in answer["items"]:
        shown = {**{name: value for name, value in defaults.items() if name != "data"}, **item}
        data = shown.pop("data", None) or {}
        source = (data.get("autoImport") or {}).get("moduleSpecifier", "") if isinstance(data, dict) else ""
        found[f"{item['label']} {source}"].append((json.dumps(shown, sort_keys=True), item))
    return {f"{key} {i}": one for key, same in found.items() for i, one in enumerate(sorted(same, key=lambda one: one[0]))}


def text_of(answer):
    if isinstance(answer, list) and answer and isinstance(answer[0], dict) and "uri" in answer[0]:
        answer = sorted(answer, key=json.dumps)
    if isinstance(answer, list) and answer and isinstance(answer[0], dict) and "title" in answer[0]:
        first = {}
        for i, action in enumerate(answer):
            first.setdefault(action["title"], i)
        answer = sorted(answer, key=lambda action: (first[action["title"]], json.dumps(action, sort_keys=True)))
    return json.dumps(answer, sort_keys=True)


class Compare:
    def __init__(self, servers, names, out):
        self.servers, self.names, self.out = servers, names, out
        self.pool = concurrent.futures.ThreadPoolExecutor(len(servers))
        self.total, self.different, self.shared = collections.Counter(), collections.Counter(), collections.Counter()
        self.list = []

    def everywhere(self, method, params):
        """The answer of each server. `params` can be a list with one for each."""
        each = params if isinstance(params, list) else [params] * len(self.servers)
        return list(self.pool.map(lambda pair: pair[0].ask(method, pair[1]), zip(self.servers, each)))

    def judge(self, kind, where, answers):
        self.total[kind] += 1
        texts = [text_of(answer) for answer in answers]
        if texts[0] == texts[1]:
            return
        self.found(kind, where, texts[1] in texts[2:], dict(zip(self.names, answers)))

    def found(self, kind, where, is_shared, more):
        (self.shared if is_shared else self.different)[kind] += 1
        self.list.append({"kind": kind, "where": where, "shared": is_shared, **more})

    def ask(self, kind, where, method, params):
        answers = self.everywhere(method, params)
        self.judge(kind, where, answers)
        return answers

    def complete(self, kind, document, offset, wanted=(), trigger=None):
        """A completion, and what `resolve` adds to `wanted` labels and to 3 others."""
        where = f"{document.path}:{document.place(offset)}"
        context = {"triggerKind": 2, "triggerCharacter": trigger} if trigger else {"triggerKind": 1}
        lists = self.everywhere("textDocument/completion", {"textDocument": document.id, "position": document.place(offset), "context": context})
        found = [items_of(answer) for answer in lists]
        items = [{key: text for key, (text, _) in each.items()} for each in found]
        self.total[kind] += 1
        if items[0] != items[1]:
            keys = [key for key in {**items[0], **items[1]} if items[0].get(key) != items[1].get(key)]
            is_shared = all(any(items[1].get(key) == each.get(key) for each in items[2:]) for key in keys)
            # First the ones that no other server has.
            keys.sort(key=lambda key: any(items[1].get(key) == each.get(key) for each in items[2:]))
            some = {key: [each.get(key) for each in items] for key in keys[:20]}
            self.found(kind, where, is_shared, {"count": len(keys), "items": some})
        common = [key for key in items[0] if all(key in each for each in items)]
        chosen = [key for key in common if key.split(" ")[0] in wanted][:6]
        chosen += random.Random(offset).sample(common, min(3, len(common)))
        for key in chosen:
            params = []
            for answer, each in zip(lists, found):
                item = dict(each[key][1])
                for name, value in (answer.get("itemDefaults") or {}).items():
                    item.setdefault("data" if name == "data" else name, value)
                item.pop("editRange", None)
                params.append(item)
            answers = self.everywhere("completionItem/resolve", params)
            for answer in answers:
                if isinstance(answer, dict):
                    answer.pop("data", None)
            self.judge(kind + ", resolve", f"{where} {key}", answers)

    def actions(self, kind, document, start, end, diagnostics, only):
        params = {"textDocument": document.id, "range": document.range(start, end), "context": {"diagnostics": diagnostics, "triggerKind": 1}}
        if only:
            params["context"]["only"] = only
        return self.ask(kind, f"{document.path}:{document.place(start)}", "textDocument/codeAction", params)

    def diagnostics(self, kind, document):
        answers = self.everywhere("textDocument/diagnostic", {"textDocument": document.id})
        for answer in answers:
            answer.pop("resultId", None)
        self.judge(kind, document.path, answers)
        return (answers[1] or {}).get("items", [])

    def file(self, root, path, places):
        document = Document(self.servers, root, path)
        chooser = random.Random(path)
        here = {"textDocument": document.id}
        self.diagnostics("diagnostics", document)
        self.ask("symbols", path, "textDocument/documentSymbol", here)
        self.ask("semantic tokens", path, "textDocument/semanticTokens/full", here)
        self.ask("folding", path, "textDocument/foldingRange", here)
        self.ask("inlay hints", path, "textDocument/inlayHint", {**here, "range": document.range(0, len(document.text))})
        self.actions("source actions", document, 0, 0, [], ["source"])
        text = document.text
        comments = [match.span() for match in re.finditer(r"//[^\n]*|/\*.*?\*/", text, re.S)]
        in_code = lambda at: not any(start <= at < end for start, end in comments)
        names = [match.start() for match in re.finditer(r"\b[A-Za-z_$][\w$]+\b", text) if in_code(match.start())]
        for at in sorted(chooser.sample(names, min(places, len(names)))):
            place = {**here, "position": document.place(at)}
            where = f"{path}:{place['position']} {re.match(r'[\w$]+', text[at:]).group()}"
            self.ask("hover", where, "textDocument/hover", place)
            self.actions("refactors", document, at, at, [], ["refactor"])
        for at in sorted(chooser.sample(names, min(places // 3, len(names)))):
            place = {**here, "position": document.place(at)}
            where = f"{path}:{place['position']} {re.match(r'[\w$]+', text[at:]).group()}"
            self.ask("definition", where, "textDocument/definition", place)
            self.ask("type definition", where, "textDocument/typeDefinition", place)
            self.ask("references", where, "textDocument/references", {**place, "context": {"includeDeclaration": True}})
            self.ask("highlights", where, "textDocument/documentHighlight", place)
            self.ask("prepare rename", where, "textDocument/prepareRename", place)
            self.ask("rename", where, "textDocument/rename", {**place, "newName": "renamed"})
        calls = [match.end() for match in re.finditer(r"[\w$]\(", text) if in_code(match.start())]
        for at in chooser.sample(calls, min(places // 3, len(calls))):
            place = {**here, "position": document.place(at), "context": {"triggerKind": 1, "isRetrigger": False}}
            self.ask("signature help", f"{path}:{place['position']}", "textDocument/signatureHelp", place)
        dots = [match.end() for match in re.finditer(r"[\w$)]\.(?=[A-Za-z])", text) if in_code(match.start())]
        for at in chooser.sample(dots, min(places // 3, len(dots))):
            self.complete("completions, member", document, at, trigger=".")
        for at in chooser.sample(names, min(2, len(names))):
            self.complete("completions, name", document, at)
        self.changes(document, chooser, in_code)
        document.close()

    def changes(self, document, chooser, in_code):
        text, path = document.text, document.path
        ends = [match.end() for match in re.finditer(r"^(?:import [^;]*;|\}\)?;?)\n", text, re.M)]
        # An import is gone.
        imports = [match for match in re.finditer(r'^import [^;"]*?from "[^"]+";\n', text, re.M)]
        for match in chooser.sample(imports, min(2, len(imports))):
            document.change(match.start(), match.end(), "")
            errors = self.diagnostics("diagnostics, import gone", document)
            missing = [error for error in errors if error.get("code") in (2304, 2503, 2552, 18004)]
            for error in missing[:3]:
                name = re.search(r"'([\w$]+)'", error["message"])
                start = document.text.split("\n")[:error["range"]["start"]["line"]]
                at = sum(len(line) + 1 for line in start) + error["range"]["start"]["character"]
                self.actions("quick fixes, import", document, at, at, [error], ["quickfix"])
                if name and document.text[at:].startswith(name[1]):
                    self.complete("completions, auto import", document, at + len(name[1]), wanted=(name[1],))
            document.change(match.start(), match.start(), match.group())
        # A word is typed.
        at = ends[len(ends) // 2] if ends else len(text)
        typed = chooser.choice(["Effect.", "const next = Option", "Layer.succ", "document.que", "export const made = Schema.St", "NodeP"])
        document.change(at, at, "\n")
        for i, letter in enumerate(typed):
            document.change(at + i, at + i, letter)
        self.complete("completions, typed", document, at + len(typed), wanted=("Effect", "Option", "NodePath"))
        self.diagnostics("diagnostics, typed", document)
        names = [match.start() for match in re.finditer(r"\b[A-Za-z_$][\w$]+\b", text) if in_code(match.start())]
        for name in chooser.sample(names, min(3, len(names))):
            place = name if name < at else name + len(typed) + 1
            self.ask("hover, typed", f"{path}:{document.place(place)}", "textDocument/hover", {"textDocument": document.id, "position": document.place(place)})
        document.change(at, at + len(typed) + 1, "")
        # Errors.
        for error in ("const broken: number = 'text';\nmissing.call(;\n", "export const twice = (value: string) => value * 2;\nfunction (\n"):
            document.change(at, at, error)
            found = self.diagnostics("diagnostics, errors", document)
            self.ask("symbols, errors", path, "textDocument/documentSymbol", {"textDocument": document.id})
            for one in found[:2]:
                params = {"textDocument": document.id, "range": one["range"], "context": {"diagnostics": [one], "triggerKind": 1}}
                self.ask("quick fixes, errors", path, "textDocument/codeAction", params)
            for name in chooser.sample(names, min(3, len(names))):
                place = name if name < at else name + len(error)
                self.ask("hover, errors", f"{path}:{document.place(place)}", "textDocument/hover", {"textDocument": document.id, "position": document.place(place)})
                self.actions("refactors, errors", document, place, place, [], ["refactor"])
            document.change(at, at + len(error), "")
        # Effect code at the end.
        end = len(text)
        codes = ["\nclass Made extends Schema.", "\nclass Made extends Context.", "\nclass Made extends Data.", "\nconst made = Effect.", '\nconst made = Effect.sleep("1 "']
        if not self.total["completions, Effect"]:
            codes.append("\n// @")
        for code in codes:
            document.change(end, end, code)
            offset = end + len(code) - code.endswith('"')
            self.complete("completions, Effect", document, offset, wanted=("Class<Made>", "Service<Made,", "Opaque<Made>"), trigger="." if code.endswith(".") else None)
            document.change(end, end + len(code), "")
        self.diagnostics("diagnostics, all undone", document)

    def report(self):
        kinds = list(self.total)
        print(f"{'':28}{'asked':>8}{'different':>11}{'as another':>12}")
        for kind in kinds:
            print(f"{kind:28}{self.total[kind]:8}{self.different[kind]:11}{self.shared[kind]:12}")
        print(f"{'all':28}{self.total.total():8}{self.different.total():11}{self.shared.total():12}")
        if self.out:
            os.makedirs(self.out, exist_ok=True)
            with open(os.path.join(self.out, "differences.json"), "w", encoding="utf-8") as file:
                json.dump(self.list, file, indent=1)


def compare(args):
    root = os.path.realpath(args.root)
    names = ["reference", "ours", *(f"other {i + 1}" for i in range(len(args.servers) - 2))]
    with concurrent.futures.ThreadPoolExecutor() as pool:
        servers = list(pool.map(lambda exe: Server(os.path.abspath(exe), root), args.servers))
    runner = Compare(servers, names, args.out)
    paths = files_of(root, args.files, args.seed, args.only)
    for i, path in enumerate(paths):
        started = time.time()
        runner.file(root, path, args.places)
        print(f"{i + 1}/{len(paths)} {path} {time.time() - started:.1f} s, different: {runner.different.total()} + {runner.shared.total()}", file=sys.stderr, flush=True)
    print("peak memory (MiB):", dict(zip(names, (server.peak() for server in servers))))
    for server in servers:
        server.stop()
    runner.report()
    return 1 if runner.different else 0


SPEED = ["apps/server/src/ws.ts", "apps/web/src/components/ChatView.tsx", "packages/client-runtime/src/state/pullRequestRouting.ts", "packages/shared/src/DrainableWorker.ts", "scripts/dev-runner.ts"]


def speed(args):
    root = os.path.realpath(args.root)
    paths = [path for path in SPEED if os.path.exists(os.path.join(root, path))]
    rows = collections.defaultdict(lambda: collections.defaultdict(list))
    for _ in range(args.rounds):
        for exe in args.servers:
            for path in paths:
                session(rows, exe, root, path, args.cpus)
    names = [os.path.basename(os.path.dirname(os.path.abspath(exe))) + "/" + os.path.basename(exe) for exe in args.servers]
    print(f"{'median of ' + str(args.rounds):76}" + "".join(f"{name[-18:]:>20}" for name in names))
    for row, values in rows.items():
        print(f"{row:76}" + "".join(f"{statistics.median(values[exe]):20.1f}" for exe in args.servers))
    return 0


def session(rows, exe, root, path, cpus):
    def timed(what, method, params):
        started = time.perf_counter()
        answer = server.ask(method, params)
        rows[f"{path}: {what}"][exe].append((time.perf_counter() - started) * 1000)
        return answer

    started = time.perf_counter()
    server = Server(os.path.abspath(exe), root, cpus)
    document = Document([server], root, path)
    here = {"textDocument": document.id}
    server.ask("textDocument/diagnostic", here)
    rows[f"{path}: start to diagnostics (ms)"][exe].append((time.perf_counter() - started) * 1000)
    end = document.text.rfind("\n", 0, len(document.text) // 2) + 1
    names = [match.start() for match in re.finditer(r"\bEffect\.\w+", document.text)] or [match.start() for match in re.finditer(r"\bconst \w+", document.text)]
    name = names[len(names) // 2]
    for i in range(50):
        at = len(document.text)
        document.change(at, at, f"const added{i} = {i};\n")
        if i in (10, 20, 30, 40):
            timed("hover after a change (ms)", "textDocument/hover", {**here, "position": document.place(name + 7)})
        elif i in (15, 25, 35, 45):
            at = len(document.text)
            document.change(at, at, "Eff")
            timed("completion with auto imports (ms)", "textDocument/completion", {**here, "position": document.place(at + 3), "context": {"triggerKind": 1}})
            document.change(at, at + 3, "")
        else:
            timed("diagnostics after a change (ms)", "textDocument/diagnostic", here)
    rows[f"{path}: peak memory after 50 changes (MiB)"][exe].append(server.peak())
    del end
    server.stop()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("compare")
    one.add_argument("root")
    one.add_argument("servers", nargs="+")
    one.add_argument("--files", type=int, default=60)
    one.add_argument("--places", type=int, default=12)
    one.add_argument("--seed", type=int, default=7)
    one.add_argument("--only", default="")
    one.add_argument("--out")
    two = commands.add_parser("speed")
    two.add_argument("root")
    two.add_argument("servers", nargs="+")
    two.add_argument("--rounds", type=int, default=3)
    two.add_argument("--cpus", default="0-7")
    args = parser.parse_args()
    return compare(args) if args.command == "compare" else speed(args)


if __name__ == "__main__":
    sys.exit(main())
