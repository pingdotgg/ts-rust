#!/usr/bin/env python3
"""What the Go tsc says at our TypeScript pin about the files where it differs from the reference.

Usage: pin.py ROOT [captured|seeds|whole] [--all]    (writes expected/<request>.pin.txt)

The reference tsrs follows TypeScript 7.1.0-beta, and tsc-rs follows the pin of UPSTREAM.json. For a few type errors that gives
another text or place. The npm package @effect/tsgo 0.76.2 in the checkout has the Go tsc with the same Effect rules at our pin.
This tool asks its language server for the errors of each file of the request, keeps the 7 other rules from the reference (Go
does not have them), and writes all frames of each file that is not the same. verify.py takes these frames as right too.
It asks only for the seeds and the files with a frame in the reference: --all asks for every file (2 minutes for `whole`; on
2026-12-24 that found only the two errors of NEW_ERRORS).
"""
import collections
import json
import os
import subprocess
import sys

import cmpframes
import remap
import seeds
import verify

PIN = "7.2.0-dev.20261208.1"
TSC = "node_modules/.pnpm/@effect+tsgo-linux-x64@0.76.2/node_modules/@effect/tsgo-linux-x64/artifacts/typescript/{}/tsc"


# TypeScript after 7.1.0-beta has two TS2345 here, and the reference has no frame in the file.
NEW_ERRORS = {"packages/client-runtime/testkit/story/PullRequests.ts"}

# The reference gives a finding on a relation error here only when the request has no other file. Else the check of another file finds the
# error first, and the reference loses it, as Go does (crates/ts_goport/src/effect/PORTING.md). For these files its answer for the file
# alone is right too.
LOST = {"apps/server/src/cloud/CliTokenManager.ts"}
TSRS = "node_modules/.pnpm/@effect+tsgo-linux-x64@0.76.2/node_modules/@effect/tsgo-linux-x64/artifacts/tsrs/7.1.0-beta.tsrs7/tsrs"


class Server:
    def __init__(self, root, version=PIN):
        self.root, self.next = root, 0
        self.process = subprocess.Popen(
            [os.path.join(root, TSC.format(version)), "--lsp", "--stdio"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=root
        )
        capabilities = {
            "general": {"positionEncodings": ["utf-8"]},
            "textDocument": {"diagnostic": {"relatedInformation": True}, "publishDiagnostics": {"relatedInformation": True}},
        }
        start = self.request("initialize", {"processId": os.getpid(), "rootUri": f"file://{root}", "capabilities": capabilities})
        assert start["capabilities"].get("positionEncoding") == "utf-8", start["capabilities"].get("positionEncoding")
        self.send({"method": "initialized", "params": {}})

    def send(self, message):
        body = json.dumps({"jsonrpc": "2.0", **message}).encode()
        self.process.stdin.write(b"Content-Length: %d\r\n\r\n%s" % (len(body), body))
        self.process.stdin.flush()

    def request(self, method, params):
        self.next += 1
        self.send({"id": self.next, "method": method, "params": params})
        while True:
            length = 0
            while (line := self.process.stdout.readline().strip()) != b"":
                if line.lower().startswith(b"content-length:"):
                    length = int(line.split(b":")[1])
            assert length, "the language server ended"
            message = json.loads(self.process.stdout.read(length))
            if "method" in message and "id" in message:
                items = message["params"].get("items", []) if message["method"] == "workspace/configuration" else None
                self.send({"id": message["id"], "result": [None] * len(items) if items is not None else None})
            elif message.get("id") == self.next:
                assert "error" not in message, message
                return message["result"]

    def diagnostics(self, path):
        # The ranges of a frame do not count a byte order mark.
        data = open(os.path.join(self.root, path), "rb").read().removeprefix(b"\xef\xbb\xbf")
        uri = f"file://{self.root}/{path}"
        language = "typescriptreact" if path.endswith("x") else "typescript" if "ts" in path.rsplit(".", 1)[-1] else "javascript"
        document = {"uri": uri, "languageId": language, "version": 1, "text": data.decode()}
        self.send({"method": "textDocument/didOpen", "params": {"textDocument": document}})
        items = self.request("textDocument/diagnostic", {"textDocument": {"uri": uri}})["items"]
        self.send({"method": "textDocument/didClose", "params": {"textDocument": {"uri": uri}}})
        lines = [0]
        for at, byte in enumerate(data):
            if byte == 10 or byte == 13 and data[at + 1 : at + 2] != b"\n":
                lines.append(at + 1)
        offset = lambda place: lines[place["line"]] + place["character"]
        return uri, items, lambda span: {"pos": offset(span["start"]), "end": offset(span["end"])}


def kebab(name):
    out = ""
    for at, char in enumerate(name):
        before, after = name[at - 1 : at], name[at + 1 : at + 2]
        out += "-" if at and char.isupper() and (before.islower() or after.islower()) else ""
        out += char.lower()
    return "effecttsgo/" + out


def frames_of(server, path, rules):
    uri, items, span = server.diagnostics(path)
    out = collections.Counter()
    for item in items:
        if item.get("severity", 1) != 1:
            continue
        code, text, prefix = item["code"], item["message"], server.root + "/"
        frame = {"kind": 1, "message": {"id": f"TS{code}", "description": text}, "file_path": path, "category": "error", "range": span(item["range"])}
        if str(code).startswith("377") and text.endswith(")") and " effect(" in text:
            text, _, name = text[:-1].rpartition(" effect(")
            if kebab(name) not in rules:
                continue
            frame = {"kind": 0, "message": {"id": f"TS{code}", "description": text}, "file_path": path, "range": span(item["range"]), "rule": kebab(name)}
            labels = [
                {"label": related["message"].rpartition(" effect(")[0] or related["message"], "range": span(related["location"]["range"])}
                for related in item.get("relatedInformation", [])
                if related["location"]["uri"] == uri
            ]
            if labels:
                frame["labeled_ranges"] = labels
        out[cmpframes.canonical(json.loads(json.dumps(frame, ensure_ascii=False).replace(prefix, "")))] += 1
    return out


def merge(reference, go, path):
    """The reference, with the type errors of the pin where both have one at the same place, and without repeats that the pin does not have.
    All else stays: a language server takes `@ts-expect-error` for a finding, has no findings in a config without the plugin, and so on."""
    place = lambda text: (lambda frame: (frame["kind"], *frame.get("range", {}).values()))(json.loads(text))
    out = collections.Counter({text: go[text] if text in go else count for text, count in reference.items()})
    lost, new = out - go, go - out
    for text in lost:
        others = [other for other in new if place(other) == place(text)]
        if others and place(text)[0] == 1:
            del out[text]
            out.update({other: go[other] for other in others})
    return out + new if path in NEW_ERRORS else out


def alone(root, path, rules):
    """What the reference says about one file."""
    rules = [{"name": rule} for rule in sorted(rules)]
    frames, wrong = seeds.run(os.path.join(root, TSRS), root, remap.request_bytes([{"file_paths": [f"{root}/{path}"], "rules": rules}]))
    assert not wrong, wrong
    return cmpframes.by_file(frames)[path]


def turn_on(root, schema):
    """Effect diagnostics on, each rule an error: that is what the lint mode does. Returns how to undo it."""
    path = os.path.join(root, "tsconfig.effect.json")
    before = open(path, encoding="utf-8").read()
    names = {kebab(name): name for name in schema}
    severity = {names[rule]: "error" for rule in remap.Configs().rules if rule in names}
    off = {name: "off" for name in schema if name not in severity.values()}
    after = before.replace('"diagnostics": false', f'"diagnostics": true, "diagnosticSeverity": {json.dumps({**off, **severity})}')
    assert after != before
    seeds.write(path, after)
    return lambda: seeds.write(path, before)


def main(argv):
    if not argv:
        print(__doc__)
        return 2
    every = "--all" in argv
    argv = [arg for arg in argv if arg != "--all"]
    root = os.path.realpath(argv[0])
    schema = json.load(open(os.path.join(root, "node_modules/@effect/tsgo/schema.json")))["definitions"]
    schema = schema["effectLanguageServicePluginDiagnosticSeverityDefinition"]["properties"]
    for name in argv[1:] or ["captured", "seeds", "whole"]:
        reference = cmpframes.by_file(cmpframes.load(os.path.join(verify.EXPECTED, f"{name}.txt"), "-"))
        configs = json.loads(verify.request(name, root))["configs"]
        rules = {path[len(root) + 1 :]: {rule["name"] for rule in config["rules"]} for config in configs for path in config["file_paths"]}
        lost = {path: alone(root, path, rules[path]) for path in LOST if path in rules}
        undo = turn_on(root, schema)
        try:
            server = Server(root)
            different = collections.Counter()
            files = [path for path in sorted(rules) if every or path in reference or path in NEW_ERRORS or seeds.FOLDER in path]
            for path in files:
                go = frames_of(server, path, rules[path])
                kept = {t: n for t, n in reference[path].items() if "/" not in cmpframes.rule_of(t) and cmpframes.rule_of(t).startswith("no-")}
                go += collections.Counter(kept)
                right = lost[path] if path in lost else merge(reference[path], go, path)
                if right != reference[path]:
                    different += right
                    print(f"== {path}: {'the file alone' if path in lost else 'the pin'} is right too")
                    cmpframes.report(reference[path], right, ("reference", "pin"), 6)
                if right != go:
                    print(f"== {path}: not the same in the language server, the reference stays")
                    cmpframes.report(right, go, ("reference", "pin"), 6)
            server.process.kill()
        finally:
            undo()
            seeds.remove(root)
        print(f"{name}: {len(files)} files, {len(cmpframes.by_file(different))} different")
        with open(os.path.join(verify.EXPECTED, f"{name}.pin.txt"), "w", encoding="utf-8") as file:
            file.write(cmpframes.to_text(different))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
