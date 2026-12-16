#!/usr/bin/env python3
"""Writes the LSP battery `recover`: requests that make Go panic, with normal requests after each of them.

usage: recover_traces.py <traces dir of lsp_oracle.py>      (needs the battery b4-inline there, for its initialize)

Go recovers a panic of a request handler, answers InternalError and goes on (lsp/server.go `recover`). No other LSP
battery holds such a request. A server that dies, or that does not give back a checker or a lock after a panic, loses
the requests that follow. Two panics that a request can cause at the pin 3e9236361fa9:
  trigger   completion with an unknown trigger character (ls/completions.go isValidTrigger). No checker is in use
  checker   organize imports with a call as an import attribute value (ls/organizeimports.go). It holds a checker
Traces: trigger, checker, burst (many of both in a row, then edits), odd-input (positions out of the file, files that
do not exist: no panic). codeLens/resolve with bad data is left out: Go picks one of two error texts at random.
"""
import json
import os
import sys

URI = "@PROJECT_ROOT_URI@/"
A = """interface Shape { id: string; area(): number }
export function twice(s: Shape) {
  return s.area() * 2;
}
export const r = twice({ id: 'a', area: () => 3 });
r.toFixed(1);
"""
B = 'import { twice } from "./a.js";\nexport const b = twice;\n'
BAD = 'import { b } from "./b.js" with { type: f() };\nimport { twice } from "./a.js" with { type: f() };\nb; twice;\n'
FILES = {"tsconfig.json": '{ "compilerOptions": { "strict": true }, "include": ["src"] }\n', "package.json": '{ "type": "module" }\n',
         "src/a.ts": A, "src/b.ts": B, "src/bad.ts": BAD, "src/data.json": "{}\n", "other/out.ts": "export const out = 1;\n", "readme.md": "# x\n"}


def doc(file):
    return {"textDocument": {"uri": URI + file}}


def at(file, line, character, **more):
    return {**doc(file), "position": {"line": line, "character": character}, **more}


def span(line1, char1, line2, char2):
    return {"start": {"line": line1, "character": char1}, "end": {"line": line2, "character": char2}}


def request(method, params):
    return {"kind": "request", "method": method, "params": params}


def notify(method, params):
    return {"kind": "notification", "method": method, "params": params}


def opened(file):
    return notify("textDocument/didOpen", {"textDocument": {"uri": URI + file, "languageId": "typescript", "version": 1, "text": FILES[file]}})


def edit(file, version, text):
    return notify("textDocument/didChange", {"textDocument": {"uri": URI + file, "version": version}, "contentChanges": [{"text": text}]})


def trigger(char="?"):
    return request("textDocument/completion", at("src/a.ts", 5, 2, context={"triggerKind": 2, "triggerCharacter": char}))


def checker(file="src/bad.ts", only="source.organizeImports"):
    return request("textDocument/codeAction", {**doc(file), "range": span(0, 0, 0, 0), "context": {"diagnostics": [], "only": [only]}})


# Every one of these needs a program, and most of them a checker.
NORMAL = [
    request("textDocument/hover", at("src/a.ts", 1, 17)),
    request("textDocument/completion", at("src/a.ts", 5, 2, context={"triggerKind": 2, "triggerCharacter": "."})),
    request("textDocument/diagnostic", doc("src/bad.ts")),
    request("textDocument/references", at("src/a.ts", 1, 17, context={"includeDeclaration": True})),
    request("textDocument/definition", at("src/b.ts", 1, 18)),
    request("textDocument/signatureHelp", at("src/a.ts", 4, 24)),
    request("textDocument/documentSymbol", doc("src/bad.ts")),
    request("workspace/symbol", {"query": "twice"}),
]


def rounds(panic, count):
    """A panic, then one or two normal requests; an edit after every fourth round makes a new program."""
    out = []
    for n in range(count):
        out += [panic, NORMAL[n % len(NORMAL)], NORMAL[(n + 3) % len(NORMAL)]]
        if n % 4 == 3:
            out.append(edit("src/a.ts", n + 2, A + f"export const v{n} = r + {n};\n"))
    return out + NORMAL


def burst():
    out = [p for n in range(12) for p in (checker(), trigger("!"))] + NORMAL
    out += [edit("src/bad.ts", 2, BAD.replace("f()", '"json"')), checker(), edit("src/bad.ts", 3, BAD), checker(), checker(only="source.sortImports")]
    return out + NORMAL


def odd_input():
    options = {"tabSize": 2, "insertSpaces": True}
    item = {"name": "twice", "kind": 12, "uri": URI + "src/a.ts", "range": span(1, 0, 3, 1), "selectionRange": span(1, 16, 1, 21)}
    far, line = span(99999, 0, 99999, 1), 99999
    return [
        *(request("textDocument/hover", at(*p)) for p in (("src/nope.ts", 0, 0), ("readme.md", 0, 0), ("src/data.json", 0, 0), ("other/out.ts", 0, 14),
                                                          ("src/a.ts", line, 0), ("src/a.ts", 1, 99999))),
        *(request(f"textDocument/{m}", at("src/a.ts", line, 0)) for m in ("completion", "definition", "signatureHelp", "documentHighlight",
                                                                           "prepareCallHierarchy", "linkedEditingRange", "implementation")),
        request("textDocument/references", at("src/a.ts", line, 0, context={"includeDeclaration": True})),
        request("textDocument/rename", at("src/a.ts", line, 0, newName="x")),
        request("textDocument/rename", at("src/a.ts", 1, 17, newName="")),
        *(request("textDocument/inlayHint", {**doc("src/a.ts"), "range": r}) for r in (span(0, 0, line, 0), span(4, 0, 1, 0))),
        *(request("textDocument/rangeFormatting", {**doc("src/a.ts"), "range": r, "options": options}) for r in (span(0, 0, line, 3), span(4, 0, 1, 0))),
        request("textDocument/semanticTokens/range", {**doc("src/a.ts"), "range": span(4, 0, 1, 0)}),
        *(request("textDocument/onTypeFormatting", at("src/a.ts", n, 3, ch=c, options=options)) for n, c in ((2, "?"), (line, ";"))),
        request("textDocument/selectionRange", {**doc("src/a.ts"), "positions": [{"line": line, "character": 0}]}),
        request("callHierarchy/incomingCalls", {"item": {**item, "range": far, "selectionRange": far}}),
        *(request(f"callHierarchy/{m}", {"item": {**item, "uri": URI + "src/nope.ts"}}) for m in ("incomingCalls", "outgoingCalls")),
        request("textDocument/codeAction", {**doc("src/a.ts"), "range": far, "context": {"diagnostics": [{"range": far, "message": "x", "code": 2304}]}}),
        request("completionItem/resolve", {"label": "x"}),
        request("completionItem/resolve", {"label": "x", "data": {"fileName": "/nope/nope.ts", "position": 5, "name": "x"}}),
        request("textDocument/_vs_onAutoInsert", {"_vs_textDocument": {"uri": URI + "src/a.ts"}, "_vs_position": {"line": line, "character": 0}, "_vs_ch": ">"}),
        request("textDocument/foldingRange", doc("readme.md")),
        request("custom/textDocument/multiDocumentHighlight", at("src/a.ts", 1, 17, filesToSearch=[URI + "src/nope.ts"])),
        *NORMAL,
    ]


def main():
    if len(sys.argv) != 2 or sys.argv[1] in ("-h", "--help"):
        sys.exit(__doc__)
    root = sys.argv[1]
    with open(f"{root}/b4-inline/implement-interface.jsonl", encoding="utf-8") as f:
        header, initialize = json.loads(f.readline()), json.loads(f.readline())
    os.makedirs(f"{root}/recover", exist_ok=True)
    start = [opened(f) for f in ("src/a.ts", "src/b.ts", "src/bad.ts")]
    for name, events in (("trigger", rounds(trigger(), 12)), ("checker", rounds(checker(), 12)), ("burst", burst()), ("odd-input", odd_input())):
        head = {**header, "name": f"recover/{name}", "source": {"kind": "inline", "part": "recover", "case": name}, "root": {"kind": "materialize", "files": FILES}}
        with open(f"{root}/recover/{name}.jsonl", "w", encoding="utf-8") as f:
            for row in (head, initialize, *start, *events):
                f.write(json.dumps(row) + "\n")
        print(f"recover/{name}: {sum(e['kind'] == 'request' for e in events)} requests")


if __name__ == "__main__":
    main()
