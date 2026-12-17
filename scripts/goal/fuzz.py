#!/usr/bin/env python3
"""fuzz.py: finds programs for which our tsc and the Go tsc (npm package typescript, linux-x64) give another output.
The version of Go is the one of the box: ~/diff/pin.json (<prefix>-diff72: 7.2.0-dev.20261208.1; <prefix>-diff2: 7.1.0-beta).

The input is the test cases of TypeScript with random changes, random code (kind `gen`) and small random projects
with packages (kind `project`). Each program runs in Go and in our tsc with the same tsconfig. The exit code, all
diagnostics and all written files must be equal. A part of the runs also compares the counts of --extendedDiagnostics
and the type files of --generateTrace. A program that differs is cut down to a few lines, without help.

  fuzz.py run --ours TSC [--main TSC] [--seed S] [--hours H]   the fuzz run. The same command continues a stopped run
  fuzz.py run --ours TSC --seed S --block N                    makes and compares one block of a run again (with its --kinds)
  fuzz.py status [OUT]                                         the counts of a run
  fuzz.py report [OUT...]                                      the differences by signature, with a small program for each
  fuzz.py check FILE|DIR... --ours TSC [--mode M]              runs stored programs in all modes; exit 1 = a difference
  fuzz.py shrink FILE --ours TSC [--mode M]                    cuts one program down and prints it
  fuzz.py why FILE|DIR... --ours TSC --probe TSC --switches A,B=0,..   the switches that make each difference go away
  fuzz.py unpack FILE DIR                                      writes the files of a stored program, prints the commands

Start it on a box of the snapshot <prefix>-diff72 (16 vCPU): it has the test cases, the Go tsc and diff-corpus.py, which this
tool uses to read the test cases. The binary must have `--features noembed`, as the shipped tsc.
  id=$(boat new --name fuzz-1 --type xlarge --from <prefix>-diff72 --ttl 28800 --json | jq -r 'select(.event=="ready").id')
  boat scp scripts/goal/fuzz.py $id:/home/user/diff/fuzz.py; boat scp TSC $id:/home/user/ours
  boat exec $id --detach -- 'python3 ~/diff/fuzz.py run --ours ~/ours --main ~/diff/bins/main/tsc --seed box1 --hours 3'

`run` options:
  --out DIR       results (default ~/fuzz/<seed>)
  --kinds K=N,..  the share of each kind of block: batch (30 changed cases in one program), case (one case with its own
                  options and files), gen (random typed code), emit (random syntax, js emit only), project (random
                  packages and imports), big (long lists of types, members, cases and overloads), names (members whose names
                  are nearly the same: 1, "+1", [+1], 0x1), jsx (typed components and elements), more (merged
                  declarations, class members, circular declarations, inference, operators and JavaScript), clean (gen and batch
                  without the statements that have an error: valid code, mostly for the fast modes), config (config files
                  with extends, patterns, references and wrong values, and all kinds of command lines), edits (small files that
                  use each other, with an edit between two incremental runs: only with --modes again,build), print (all syntax with
                  comments and odd line ends: js, d.ts and map files), dts (small modules for the declaration emit)
  -j N            worker processes (default: the core count)
  --modes M,..    only these modes
  --probe TSC --switches NAME,NAME=VALUE,..
                  finds the cause of each difference: a build of our tsc in which an environment variable turns one
                  suspect part off. The signature is then the first switch without the difference, and only 3 programs
                  of it are cut down, so a known cause does not hide the others. NAME+ keeps the kind of difference in
                  the signature. A switch with FAST in its name is only for the fast modes

Modes (Go's flags, our flags): default, single (--singleThreaded), two (--checkers 2), fast (Go's default against our
--fast with the shared store, 1 to 16 threads and a random order of the files: FUZZ_THREADS=1,2 and FUZZ_ORDERS=-,rev,1
name others) and split (--fast with one thread, and an order of the files that the seed gives).
`--modes order` runs only Go: with the files of the program in their order and in the reverse order. Its report is the list
of the error codes that depend on the order of the files, and so on the checker that a fast mode gives a file to.
`--modes again,build` runs each compiler two times in one directory: `tsc -p .` with --incremental, or `tsc -b .`. Between
the two runs the program gets its second state: files `x.ts (then)`, and options in `tsconfig.json (then)`.

Results: diffs.jsonl has one line for each difference. raw/<id>.ts is the program and small/<id>.ts the program after the
reduction, both as one file in the format of TypeScript's test cases (// @option: value, // @filename: name) with the mode
in the first line. `check` runs such files again, so a directory of them is a regression test.
A difference is `new` when the main compiler gives Go's answer, `old` when main has the difference too.
`one-thread`: ours is the answer of Go with --singleThreaded, but not that of Go's threads. Right only for the order in which
files load. `none-of-go`: Go gives more than one answer, and a line of ours is in none of 100 runs, or a pair of lines in none of 300.
When Go crashes, ours must crash with the same panic lines and exit code, and with one thread the output before the crash
must be equal. The name of such a difference is `go crash`, the panic and the line of Go's source.
Counted apart, not as a difference: programs for which Go gives two answers (up to 60 runs when no switch explains the
difference), or crashes, or needs more than 20 seconds, and in the fast modes those where the answer of Go itself depends on
the number of checkers.
"""
import argparse
import bisect
import collections
import copy
import hashlib
import importlib.util
import itertools
import json
import os
import posixpath
import random
import re
import resource
import select
import shutil
import signal
import subprocess
import sys
import time
import traceback
from pathlib import Path


def neighbor():
    """diff-corpus.py: the reader of test cases and the rules of the options."""
    for path in (Path(__file__).resolve().parent / "diff-corpus.py", Path.home() / "diff/diff-corpus.py"):
        if path.exists():
            spec = importlib.util.spec_from_file_location("diff_corpus", path)
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
            return mod
    sys.exit("diff-corpus.py is not next to fuzz.py and not in ~/diff")


DC = neighbor()

# ---------------------------------------------------------------------------------------------------------------
# Tokens. Rough: a wrong bracket or statement only makes a change useless.

TOKEN = re.compile(r"""
   (?P<space>(?:\s+|//[^\n]*|/\*.*?(?:\*/|\Z))+)
 | (?P<text>"(?:[^"\\\n]|\\.)*"?|'(?:[^'\\\n]|\\.)*'?|`(?:[^`\\]|\\.)*`?)
 | (?P<number>\.?\d(?:[eE][+-]|[\w.])*)
 | (?P<name>\#?[^\W\d][\w$]*|\#?\$[\w$]*)
 | (?P<sign>=>|\?\?=|\?\?|\?\.(?!\d)|\.\.\.|===|!==|==|!=|<=|&&=|\|\|=|&&|\|\||\+\+|--|\*\*=?|[-+*/%&|^]=|<<=?|.)
""", re.X | re.S)
REGEX = re.compile(r"/(?![*/])(?:[^/\\\n\[]|\\.|\[(?:[^\]\\\n]|\\.)*\])+/\w*")
PAIR = {"(": ")", "[": "]", "{": "}"}
ENDS = {"}", ")", "]", ">", "++", "--", "!"}  # with names and literals: what can end a statement
NOT_AN_END = set("extends implements keyof typeof readonly return throw new case in of as is satisfies infer".split())
NOT_A_START = set(""") ] } , . ?. ? : ; = => && || ?? | & === == !== != <= > + - * / % ^ ** else catch finally extends
implements instanceof in of as satisfies is""".split())
MODIFIERS = set("""export default declare abstract async const static readonly public private protected override accessor
in out""".split())
TYPE_WORDS = "string number boolean any unknown never void object symbol bigint undefined null".split()
WORDS = set("""abstract accessor any as asserts async await bigint boolean break case catch class const continue debugger
declare default delete do else enum export extends false finally for from function get global if implements import in infer
instanceof interface is keyof let module namespace never new null number object of out override package private protected
public readonly require return satisfies set static string super switch symbol this throw true try type typeof undefined
unique unknown using var void while with yield""".split())


class Source:
    """The tokens of a text. lead[i] is the white space and the comments before token i."""

    def __init__(self, text):
        self.lead, self.text, self.kind = [], [], []
        pos, lead, last = 0, "", ""
        while pos < len(text):
            m = TOKEN.match(text, pos)
            kind = m.lastgroup
            if kind == "space":
                lead, pos = lead + m[0], m.end()
                continue
            if m[0][0] == "/" and (not last or last in "([{};,=:?!&|=>&&||??" or last in ("return", "typeof", "case")):
                if r := REGEX.match(text, pos):
                    m, kind = r, "text"
            last, pos = m[0], m.end()
            self.lead.append(lead)
            self.text.append(last)
            self.kind.append(kind)
            lead = ""
        self.tail = lead
        self.close, stack = {}, []
        for i, t in enumerate(self.text):
            if t in PAIR:
                stack.append(i)
            elif t in (")", "]", "}") and stack and PAIR[self.text[stack[-1]]] == t:
                self.close[stack.pop()] = i
        for i, t in enumerate(self.text):
            if t == "<":
                self.angle(i)

    def __len__(self):
        return len(self.text)

    def angle(self, i):
        j, depth = i + 1, 1
        while j < min(len(self), i + 300):
            t = self.text[j]
            if t in PAIR:
                j = self.close.get(j, 1 << 30)
            elif t == "<":
                depth += 1
            elif t == ">":
                depth -= 1
                if not depth:
                    self.close[i] = j
                    return
            elif t in (";", ")", "]", "}", "&&", "||", "===", "=="):
                return
            j += 1

    def span(self, i, j):
        return "".join([x for k in range(i, min(j, len(self))) for x in (self.lead[k], self.text[k])])

    def words(self, i, j):
        """The tokens without the white space before the first."""
        return self.span(i, j)[len(self.lead[i]):] if i < min(j, len(self)) else ""

    def edit(self, *changes):
        """The text with the tokens i..j replaced by the new text, for each (i, j, new)."""
        out, at = [], 0
        for i, j, new in sorted(changes, key=lambda c: c[:2]):
            if i < at:
                continue
            out += [self.span(at, i), self.lead[i] if i < len(self) else "", new]
            at = max(i, j)
            if i == j and i < len(self):  # an insertion: the white space is already there
                out += [" ", self.text[i]]
                at = i + 1
        return "".join(out) + self.span(at, len(self)) + self.tail

    def parts(self, i=-1):
        """The elements in the bracket i, or the statements of the file, as [start, end) with their separators."""
        start, end = i + 1, self.close[i] if i >= 0 else len(self)
        lines = i < 0 or self.text[i] == "{"
        cuts, commas, ends, j = [], [], False, start
        while j < end:
            t = self.text[j]
            after = min(self.close.get(j, j), end) + 1 if t in PAIR or t == "<" and not lines else j + 1
            if t == ",":
                commas.append(after)
            elif lines and t == ";":
                cuts.append(after)
                ends = True
            elif lines and after < end and self.breaks(after - 1, after):
                cuts.append(after)
            j = after
        if not ends:
            cuts = sorted({*cuts, *commas})
        out, a = [], start
        for c in [*cuts, end]:
            if c > a:
                out.append((a, c))
                a = c
        return out

    def breaks(self, i, j):
        """True when a new statement or member starts at the token j."""
        if "\n" not in self.lead[j] or self.text[j] in NOT_A_START:
            return False
        return self.text[i] in ENDS or self.kind[i] != "sign" and self.text[i] not in NOT_AN_END

    def groups(self, signs="({[<"):
        return [i for i in self.close if self.text[i] in signs and self.close[i] > i + 1]

    def type_end(self, i, stop=1 << 30):
        """The index after the type that starts at i, or None."""
        text, n = self.text, min(stop, len(self))
        while True:
            while i < n and text[i] in ("|", "&", "keyof", "typeof", "readonly", "unique", "infer", "asserts", "new",
                                        "abstract", "..."):
                i += 1
            if i < n and text[i] == "<" and i in self.close:
                i = self.close[i] + 1
            if i >= n:
                return None
            if text[i] in PAIR:
                if i not in self.close:
                    return None
                function = text[i] == "("
                i = self.close[i] + 1
                if function and i < n and text[i] == "=>":
                    i += 1
                    continue
            elif text[i] == "-":
                i += 2
            elif self.kind[i] != "sign":
                i += 1
                while i + 1 < n and text[i] == "." and self.kind[i + 1] == "name":
                    i += 2
                if i < n and text[i] == "<" and i in self.close:
                    i = self.close[i] + 1
            else:
                return None
            while i < n and text[i] == "[" and i in self.close and "\n" not in self.lead[i]:
                i = self.close[i] + 1
            if i < n and text[i] in ("is", "|", "&"):
                i += 1
                continue
            if i < n and text[i] == "extends":
                a = self.type_end(i + 1, n)
                b = self.type_end(a + 1, n) if a and a < n and text[a] == "?" else None
                if b and b < n and text[b] == ":":
                    i = b + 1
                    continue
            return min(i, n)

    def types(self):
        """The spans that are types. Some values are in it too, for example of an object literal."""
        out, text = set(), self.text
        for i, t in enumerate(text):
            start = None
            if t in (":", "as", "satisfies", "extends", "implements", "is", "keyof"):
                start = i + 1
            elif t == "type" and i + 2 < len(self) and self.kind[i + 1] == "name":
                j = self.close.get(i + 2, i + 1) + 1 if text[i + 2] == "<" else i + 2
                start = j + 1 if j < len(self) and text[j] == "=" else None
            elif t == "<" and i in self.close:
                for a, b in self.parts(i):
                    if e := self.type_end(a, b):
                        out.add((a, e))
            elif t in TYPE_WORDS and (not i or text[i - 1] != "."):
                out.add((i, i + 1))
            elif t in ("|", "&") and i and self.kind[i - 1] != "sign":
                out.add((i - 1, i))
            if start is not None and (e := self.type_end(start)):
                out.add((start, e))
        return sorted((a, b) for a, b in out if b > a)

    def declared(self):
        """The statements that declare a name: [(start, end, keyword, name, index of the name, type parameters)]."""
        out = []
        for a, b in self.parts():
            i = a
            while i < b and self.text[i] in MODIFIERS and not (
                    self.text[i] == "const" and i + 1 < b and self.text[i + 1] != "enum"):
                i += 1
            word = self.text[i] if i < b else ""
            if word not in ("class", "interface", "enum", "type", "namespace", "module", "function", "const", "let", "var"):
                continue
            i += 1
            if i < b and self.text[i] == "*":
                i += 1
            if i < b and self.kind[i] == "name" and self.text[i] not in ("extends", "enum"):
                count = 0
                if i + 1 < b and self.text[i + 1] == "<" and i + 1 in self.close:
                    count = len(self.parts(i + 1))
                out.append((a, b, word, self.text[i], i, count))
        return out

    def names(self):
        return [i for i, k in enumerate(self.kind) if k == "name" and self.text[i] not in WORDS]


# ---------------------------------------------------------------------------------------------------------------
# Changes. Each function gets a random generator, the Source and the Pool, and returns the new text or None.

LITERALS = """0 1 -1 1n 2.5 "" "a" "b" 'x' `t` null undefined true false {} [] [1,"a"] {a:1} (()=>1) NaN /x/g""".split()
OPERATORS = [["+", "-", "*", "/", "%", "**", "<<", "&", "|", "^"], ["===", "!==", "==", "!=", "<", ">", "<="],
             ["&&", "||", "??"], ["=", "+=", "-=", "??=", "||=", "&&="], ["in", "instanceof"], [".", "?."],
             ["|", "&"], ["extends", "implements"], ["const", "let", "var"], ["class", "interface"], ["of", "in"],
             ["public", "private", "protected"], ["as", "satisfies"], ["true", "false"], ["break", "continue"],
             ["keyof", "typeof", "readonly"], ["if", "while"], ["return", "throw", "yield", "await"]]
SAME = {}
for row in OPERATORS:
    for word in row:
        SAME.setdefault(word, []).append(row)


def choose(rng, items):
    return items[rng.randrange(len(items))] if items else None


def other(rng, items, than):
    return choose(rng, [x for x in items if x != than])


def change_name(rng, s, pool):
    names = s.names()
    i = choose(rng, names)
    new = i is not None and other(rng, sorted({s.text[k] for k in names}), s.text[i])
    return new and s.edit((i, i + 1, new))


def change_literal(rng, s, pool):
    at = [i for i, k in enumerate(s.kind) if k in ("text", "number") or s.text[i] in ("null", "true", "false", "undefined")]
    i = choose(rng, at)
    if i is None:
        return None
    return s.edit((i, i + 1, other(rng, LITERALS + [s.text[k] for k in at[:20]], s.text[i])))


def change_word(rng, s, pool):
    i = choose(rng, [i for i, t in enumerate(s.text) if t in SAME])
    return None if i is None else s.edit((i, i + 1, other(rng, choose(rng, SAME[s.text[i]]), s.text[i])))


def change_type_word(rng, s, pool):
    i = choose(rng, [i for i, t in enumerate(s.text) if t in TYPE_WORDS])
    return None if i is None else s.edit((i, i + 1, other(rng, TYPE_WORDS, s.text[i])))


def some_parts(rng, s, signs="{([<"):
    """A bracket or the file, and its elements."""
    i = choose(rng, [-1, -1, *s.groups(signs)])
    return i, s.parts(i)


def delete(rng, s, pool):
    _, parts = some_parts(rng, s)
    if not parts:
        return None
    k = rng.randrange(len(parts))
    m = min(len(parts), k + (1 if rng.random() < 0.8 else rng.randint(2, 4)))
    return s.edit((parts[k][0], parts[m - 1][1], ""))


def glue(s, i, a, b):
    """The element a..b with a separator at its end, for the bracket i."""
    text = s.words(a, b)
    if s.text[b - 1] in (",", ";"):
        return text + " "
    return text + ("\n" if i < 0 or s.text[i] == "{" else ", ")


def double(rng, s, pool):
    i, parts = some_parts(rng, s)
    if not parts:
        return None
    a, b = choose(rng, parts)
    at = choose(rng, parts)[0] if rng.random() < 0.4 else a
    return s.edit((at, at, glue(s, i, a, b)))


def move(rng, s, pool):
    i, parts = some_parts(rng, s)
    if not parts:
        return None
    a, b = choose(rng, parts)
    k = i
    if rng.random() < 0.4:
        k = choose(rng, [g for g in [-1, *s.groups()] if (g < 0 or i >= 0 and s.text[g] == s.text[i]) and not a <= g < b])
        if k is None:
            return None
    to = choose(rng, [p for p, _ in s.parts(k) if not a <= p < b])
    return None if to is None else s.edit((a, b, ""), (to, to, glue(s, k, a, b)))


MEMBER_WORDS = "readonly static abstract private protected public override declare async accessor get set * @dec #".split()


def change_modifier(rng, s, pool):
    if rng.random() < 0.35:
        i = choose(rng, [i for i, t in enumerate(s.text) if t in MODIFIERS or t in ("?", "!", "await", "*", "async", "...")])
        return None if i is None else s.edit((i, i + 1, ""))
    i = choose(rng, [-1, -1, *[g for g in s.groups("({<[")]])
    part = choose(rng, s.parts(i))
    if not part:
        return None
    a, b = part
    if i < 0:
        return s.edit((a, a, choose(rng, ["export", "declare", "abstract", "async", "export default", "const", "@dec",
                                          "export declare", "await", "default"])))
    if s.text[i] == "<":
        return s.edit((a, a, choose(rng, ["const", "in", "out", "in out", "readonly", "keyof", "typeof", "infer"])))
    j = a
    while j < b and s.text[j] in MODIFIERS:
        j += 1
    if rng.random() < 0.5 and j < b and s.kind[j] == "name":
        return s.edit((j, j + 1, s.text[j] + choose(rng, ["?", "?", "?", "!", "?.", "??"])))
    return s.edit((a, a, choose(rng, MEMBER_WORDS if s.text[i] == "{" else ["readonly", "public", "...", "private", "this:",
                                                                         "@dec", "await", "async"])))


def wrap_value(rng, s, pool):
    names = [i for i in s.names() if not i or s.text[i - 1] not in (".", "?.", "class", "interface", "function", "enum",
                                                                    "type", "namespace", "const", "let", "var")]
    i = choose(rng, names)
    if i is None:
        return None
    j = i + 1
    while j < len(s) and rng.random() < 0.6:
        if s.text[j] in (".", "?.") and j + 1 < len(s):
            j += 2
        elif s.text[j] in ("(", "[", "<") and j in s.close:
            j = s.close[j] + 1
        else:
            break
    x, y, t = s.words(i, j), s.text[choose(rng, names)], some_type(rng, s)
    return s.edit((i, j, choose(rng, [
        f"({x})", f"{x}!", f"({x} as any)", f"({x} satisfies {t})", f"({x} as {t})", f"[{x}]", f"{{ {y}: {x} }}", f"{x}?.{y}",
        f"(await {x})", f"(() => {x})", f"(typeof {x})", f"({x} ?? {y})", f"({x} && {y})", f"({x} ? {y} : {x})", f"{x}[{y}]",
        f"{x}({y})", f"[...{x}]", f"{{ ...{x}, {y} }}", f"new {x}({y})", f"{x}<{t}>", f"({x} = {y})", f"(<{t}>{x})",
        f"`${{{x}}}`", f"({x} as const)", f"(function () {{ return {x} }})()", f"(class extends {x} {{}})", f"void {x}",
        f"({x}, {y})", f"{x}`${{{y}}}`", f"{x}?.()", f"!{x}", f"delete {x}.{y}", f"({y} in {x})", f"{x}++", f"(yield {x})",
        f"import({x})", f"({{ {y}() {{ return {x} }} }})", f"((x: {t}) => {x})", f"[{x}, {y}] as const"])))


def some_type(rng, s):
    spans = s.types()
    if not spans or rng.random() < 0.25:
        return choose(rng, TYPE_WORDS + ['"a"', "0", "{ a: string }", "Function", "{}", "readonly any[]", "PropertyKey"])
    return s.words(*choose(rng, spans))


def wrapped(rng, t, u):
    """A new type made from the types t and u."""
    return choose(rng, [
        f"({t} | {u})", f"({t} & {u})", f"[{t}, {u}]", f"[{t}, ...({u})[]]", f"[a: {t}, b?: {u}]", f"({t})[]",
        f"readonly ({t})[]", f"Partial<{t}>", f"Required<{t}>", f"Readonly<{t}>", f"Pick<{t}, keyof ({t})>",
        f"Record<string, {t}>", f"Omit<{t}, \"a\">", f"{{ [K in keyof ({t})]: ({t})[K] }}",
        f"{{ [K in keyof ({t})]?: {u} }}", f"{{ -readonly [K in keyof ({t}) as K]-?: ({t})[K] }}",
        f"{{ [K in keyof ({t}) & string as `x${{K}}`]: [K, {u}] }}", f"(({t}) extends infer X ? X : never)",
        f"(({t}) extends ({u}) ? {t} : {u})", f"(({t}) extends (infer X)[] ? X : {u})", f"keyof ({t})",
        f"({t})[keyof ({t})]", f"(() => {t})", f"((x: {t}) => {u})", f"(new (x: {t}) => {u})", f"Promise<{t}>",
        f"Awaited<{t}>", f"NonNullable<{t}>", f"Exclude<{t}, {u}>", f"Extract<{t}, {u}>", f"`${{{t} & string}}`",
        f"({t} | undefined)", f"{{ a: {t} }}", f"{{ a?: {t}; [k: string]: any }}", f"{{ (x: {t}): {u}; b: {t} }}",
        f"(<X extends {t}>(x: X) => {u})", f"(({t}) extends {{ a: infer X extends {u} }} ? X : never)",
        f"((x: {t}) => x is {u} & {t})", f"[...({t})[], {u}]", f"ReturnType<() => {t}>", f"Parameters<(x: {t}) => 0>[0]",
        f"{{ readonly a: {t} }} | {{ b: {u} }}", f"NoInfer<{t}>", f"({t})[\"a\"]", f"({t})[number]", f"Iterable<{t}>",
        f"ThisType<{t}>", f"Uppercase<{t} & string>", f"{{ get a(): {t}; set a(x: {u}) }}", f"Array<{t}>"])


def wrap_type(rng, s, pool):
    span = choose(rng, s.types())
    return span and s.edit((*span, wrapped(rng, s.words(*span), some_type(rng, s))))


def swap_type(rng, s, pool):
    span = choose(rng, s.types())
    return span and s.edit((*span, some_type(rng, s)))


def add_type_parameter(rng, s, pool):
    at = [i for i, t in enumerate(s.text) if t in ("function", "class", "interface", "type") and i + 1 < len(s)
          and s.kind[i + 1] == "name" and s.text[i + 1] not in WORDS]
    i = choose(rng, at)
    if i is None:
        return None
    name = choose(rng, ["T", "U", "T9"])
    param = choose(rng, ["", "const "] if s.text[i] == "function" else ["", "", "in ", "out ", "in out "]) + name
    if rng.random() < 0.7:
        param += f" extends {some_type(rng, s)}"
    if rng.random() < 0.4:
        param += f" = {some_type(rng, s)}"
    j = i + 2
    end = s.close.get(j) if j < len(s) and s.text[j] == "<" else None
    changes = [(end, end, ", " + param)] if end else [(i + 1, i + 2, f"{s.text[i + 1]}<{param}>")]
    inside = [t for t in s.types() if i + 2 < t[0] < i + 80 and (not end or t[0] > end)]
    if inside:
        changes.append((*choose(rng, inside), choose(rng, [name, name, f"{name}[]", f"keyof {name}", f"{{ a: {name} }}"])))
    return s.edit(*changes)


def make_recursive(rng, s, pool):
    d = choose(rng, [d for d in s.declared() if d[2] in ("class", "interface", "type")])
    if not d:
        return None
    a, b, word, name, i, count = d
    own = name
    if count:
        own += "<" + ", ".join(some_type(rng, s) if rng.random() < 0.3 else s.text[p] for p, _ in s.parts(i + 1)) + ">"
    if word == "type":
        span = choose(rng, [t for t in s.types() if i < t[0] < b])
        return span and s.edit((*span, choose(rng, [own, own, f"{own}[]", f"{{ next: {own} }}", f"[{own}]", f"(() => {own})"])))
    body = next((k for k in range(i, b) if s.text[k] == "{" and k in s.close), None)
    if body is None:
        return None
    return s.edit((body, body + 1, "{ " + choose(rng, [f"self: {own};", f"next?: {own}[];", f"m(x: {own}): {own};",
                                                      f"g<X extends {own}>(x: X): X;", f"[k: string]: {own};"])))


def change_heritage(rng, s, pool):
    names = [d for d in s.declared() if d[2] in ("class", "interface", "const", "type", "var")]
    d = choose(rng, [d for d in names if d[2] in ("class", "interface")])
    if not d:
        return None
    base, i = choose(rng, names), d[4]
    text = base[3] + (f"<{', '.join(some_type(rng, s) for _ in range(base[5]))}>" if base[5] else "")
    at = s.close[i + 1] if i + 1 < len(s) and s.text[i + 1] == "<" and i + 1 in s.close else i
    word = choose(rng, ["extends", "extends", "implements"]) if d[2] == "class" else "extends"
    j = at + 1
    if j < len(s) and s.text[j] == "extends" and rng.random() < 0.7:
        end = next((k for k in range(j, d[1]) if s.text[k] in ("{", "implements")), None)
        return end and s.edit((j, end, f"{word} {text}"))
    return s.edit((at, at + 1, f"{s.text[at]} {word} {text}"))


def change_annotation(rng, s, pool):
    if rng.random() < 0.5:
        at = [i for i, t in enumerate(s.text) if t == ":" and i]
        i = choose(rng, at)
        end = i is not None and s.type_end(i + 1)
        return end and s.edit((i, end, ""))
    at = [i for i in s.names() if i + 1 < len(s) and s.text[i + 1] in ("=", ",", ")") and
          (not i or s.text[i - 1] in ("const", "let", "var", "(", ","))]
    i = choose(rng, at)
    return None if i is None else s.edit((i, i + 1, f"{s.text[i]}: {some_type(rng, s)}"))


def wrap_statement(rng, s, pool):
    i = choose(rng, [-1, -1, *s.groups("{")])
    parts = s.parts(i)
    if not parts:
        return None
    k = rng.randrange(len(parts))
    a, b = parts[k][0], parts[min(len(parts) - 1, k + rng.choice([0, 0, 1, 2]))][1]
    x, names = s.words(a, b), s.names()
    v = s.text[choose(rng, names)] if names else "0"
    return s.edit((a, b, choose(rng, [
        f"if ({v}) {{ {x} }}", f"if ({v}) {{ {x} }} else {{ {x} }}", f"while ({v}) {{ {x} }}", f"for (;;) {{ {x} break; }}",
        f"try {{ {x} }} catch (e) {{ {v}; }}", f"try {{ {v}; }} finally {{ {x} }}", f"switch ({v}) {{ case {v}: {x} default: }}",
        f"do {{ {x} }} while ({v})", f"{{ {x} }}", f"function w1() {{ {x} }}", f"namespace N1 {{ {x} }}", f"L: {{ {x} break L; }}",
        f"class W1 {{ static {{ {x} }} }}", f"for (const {v} of [{v}]) {{ {x} }}", f"const w2 = () => {{ {x} }};",
        f"async function* w3() {{ {x} }}", f"if (typeof {v} === \"string\") {{ {x} }}", f"for (const k in {v}) {{ {x} }}",
        f"class W4<T> {{ m(this: T) {{ {x} }} }}", f"declare namespace N2 {{ {x} }}", f"declare module \"m\" {{ {x} }}",
        f"declare global {{ {x} }}", f"if (!{v}) throw 0; {x}", f"switch (true) {{ case !{v}: break; default: {x} }}"])))


def add_uses(rng, s, pool):
    """Statements that use the declared types and values with each other."""
    types, values = [], []
    for _, _, word, name, i, count in s.declared():
        if word in ("class", "interface", "type", "enum"):
            types.append(name + (f"<{', '.join(some_type(rng, s) for _ in range(count))}>" if count else ""))
        if word in ("const", "let", "var", "function", "class", "enum", "namespace"):
            values.append(name)
    if not types:
        types = [some_type(rng, s) for _ in range(3)]
    values = values or ["undefined"]
    out = []
    for n in range(rng.choice([1, 1, 2, 3, 5])):
        q = f"{rng.randrange(1000)}"
        t, u, v, w = choose(rng, types), choose(rng, types), choose(rng, values), choose(rng, values)
        if rng.random() < 0.2:
            u = wrapped(rng, t, u)
        names = [s.text[k] for k in s.names()]
        m = choose(rng, names) if names else "a"
        out.append(choose(rng, [
            f"declare let p{q}: {t}; declare let q{q}: {u}; p{q} = q{q}; q{q} = p{q};",
            f"declare let p{q}: {t}; {v} = p{q}; p{q} = {v}; p{q}.{m}; p{q}[\"{m}\"];",
            f"const p{q} = {v}; let q{q}: typeof {v} = {w}; p{q}.{m} = {w}.{m};",
            f"function p{q}<K extends keyof ({t})>(t: {t}, k: K): {u} {{ return t[k]; }} p{q}({v}, \"{m}\");",
            f"function p{q}<X extends {t}>(x: X) {{ const y: {u} = x; return {{ ...x, y }}; }} const q{q} = p{q}({v});",
            f"type P{q} = {{ [K in keyof ({t})]: ({t})[K] extends {u} ? K : never }}[keyof ({t})]; const p{q}: P{q} = 0;",
            f"type P{q}<X> = X extends {t} ? {u} : X extends {u} ? [X] : never; let p{q}: P{q}<{t} | {u}> = {v};",
            f"const p{q} = [{v}, {w}]; const q{q} = {{ a: {v}, b: {w}, ...{v} }}; q{q}.a = {w}; p{q}[0] = {w};",
            f"declare const p{q}: (x: {t}) => {u}; const q{q}: (x: {u}) => {t} = p{q}; p{q}({v}); q{q}({w});",
            f"class P{q} extends {v} {{ {m} = {w}; }} const p{q}: {t} = new P{q}();",
            f"class P{q} implements {t} {{ {m}: {u}; }} interface Q{q} extends {t}, {u} {{ {m}: {u} }}",
            f"const p{q} = {v}({w}); const q{q} = new {v}({w}); {v}`${{{w}}}`; {v}?.({w});",
            f"for (const x of {v}) {{ const y: {t} = x; }} for (const [x, y = {w}] of {v}) x;",
            f"if ({v}) {{ {v}.{m}; }} else {{ const x: never = {v}; }} {v}?.{m}; {v} ?? {w};",
            f"declare let p{q}: {t} | {u}; if (\"{m}\" in p{q}) {{ p{q}; const x: {t} = p{q}; }} else {{ const x: {u} = p{q}; }}",
            f"declare let p{q}: {t} | {u}; switch (p{q}) {{ case {v}: p{q} = {w}; break; default: const x: {u} = p{q}; }}",
            f"const {{ {m}: p{q}, ...q{q} }} = {v}; const x{q}: {t} = q{q};",
            f"let p{q} = {v} as {u}; let q{q} = <{t}>{w}; {v} satisfies {t}; p{q} === q{q};",
            f"type P{q} = Parameters<typeof {v}>; type Q{q} = ReturnType<typeof {w}>; let p{q}: P{q}[0] = {v}, q{q}: Q{q} = {w};",
            f"async function p{q}() {{ const x = await {v}; const y: {t} = x; for await (const z of {w}) z; return x; }}",
            f"function* p{q}() {{ const x: {t} = yield {v}; return yield* {w}; }} const q{q}: Iterable<{u}> = p{q}();",
            f"declare let p{q}: {t}; p{q} instanceof {v} && p{q}; typeof p{q} === \"object\" && p{q}; p{q} = {{}}; p{q} = [];",
            f"function p{q}(x: {t}): asserts x is {t} & {u}; function p{q}(x: any) {{}} let q{q}: {t} = {v}; p{q}(q{q}); q{q};",
            f"declare function p{q}<X, Y extends X[]>(f: (x: X, ...r: Y) => {t}, x: X): [X, Y]; const q{q} = p{q}({v}, {w});",
            f"declare function p{q}<X>(x: X, y: NoInfer<X>, f: (x: X) => X): X; p{q}({v}, {w}, x => x); p{q}({v}, {v}, x => {w});",
            f"enum E{q} {{ a, b = {v}, c = \"{m}\" }} const p{q}: E{q} = {w}; const q{q}: {t} = E{q}.a;",
            f"const p{q}: {t} = {{ {m}: {v}, get a() {{ return {w}; }}, b() {{ return this; }} }};",
            f"export const p{q} = {v}, q{q} = {{ {m}: {w} }}; export function r{q}(x: {t}) {{ return x; }}",
            f"export default class {{ {m}: {t} = {v}; private y{q}!: {u}; }}", f"export default {v};", f"export {{ {v} as p{q} }};",
            f"declare let p{q}: {t}; const {{ ...q{q} }} = p{q}; export {{ q{q} }};",
            f"namespace {v} {{ export const x{q}: {t} = {w}; }} interface {t.split('<')[0]} {{ x{q}: {u} }}"]))
    return s.edit() + "\n" + "\n".join(out) + "\n"


def cross(rng, s, pool):
    """Statements or members of another case in a place of this one."""
    o = pool.source(rng)
    mine = [-1, *s.groups("{")]
    i, k = choose(rng, mine), choose(rng, [-1, *o.groups("{")])
    from_, to = o.parts(k), s.parts(i)
    if not from_ or not to:
        return None
    n = rng.randrange(len(from_))
    text = o.words(from_[n][0], from_[min(len(from_) - 1, n + rng.choice([0, 0, 1, 2]))][1])
    at = choose(rng, to)[0]
    return s.edit((at, at, text + "\n"))


def garbage(rng, s, pool):
    """Raw token changes. Most of them give a syntax error."""
    if len(s) < 3:
        return None
    i, j = rng.randrange(len(s)), rng.randrange(len(s))
    k = rng.randrange(8)
    if k == 0:
        return s.edit((i, i + 1, ""))
    if k == 1:
        return s.edit((i, i, s.text[j]))
    if k == 2:
        return s.edit((i, i + 1, s.text[j]))
    if k == 3:
        return s.span(0, i)
    if k == 4:
        return s.edit((i, min(len(s), i + rng.randint(2, 6)), ""))
    if k == 5:
        text = s.text[i]
        at = rng.randrange(len(text) + 1)
        return s.edit((i, i + 1, text[:at] + choose(rng, list("\"'`/\\*{}()[]<>$#@!~\0 é") + ["\\u{41}", "/*", "${"]) + text[at:]))
    if k == 6:
        return s.edit((i, i, choose(rng, sorted(WORDS))))
    return s.edit((i, i, choose(rng, ["{", "}", "(", ")", "[", "]", "<", ">", ";", ",", "=>", "=", ":", "?", "...", "@", "`"])))


def deepen(rng, s, pool):
    """A deep or a long form of a type or a value."""
    n = rng.choice([5, 20, 60, 120])
    if rng.random() < 0.5:
        span = choose(rng, s.types())
        t = span and s.words(*span)
        return span and s.edit((*span, choose(rng, [
            "(" * n + t + ")" * n, f"{t}" + "[]" * n, "[" * n + t + "]" * n, " | ".join(f"[{t}, {k}]" for k in range(n)),
            "{ a: " * n + t + " }" * n, " & ".join(f"{{ a{k}: {t} }}" for k in range(n)), "(() => " * n + t + ")" * n])))
    names = s.names()
    i = choose(rng, names)
    if i is None:
        return None
    x = s.text[i]
    return s.edit((i, i + 1, choose(rng, [
        "(" * n + x + ")" * n, x + f".{x}" * n, x + "()" * n, " + ".join([x] * n), "[" * n + x + "]" * n,
        "{ a: " * n + x + " }" * n, " ?? ".join([x] * n), f"{x} ? " * n + x + f" : {x}" * n, "(() => " * n + x + ")" * n])))


COMMENTS = ["/* c1 */", "// c2\n", "/** doc */", "/*! keep */", "/*\n * c3\n */", "//#region r\n", "/** @internal */", "// @ts-ignore\n",
            "// @ts-expect-error\n", "/* @__PURE__ */", "/**\n * @deprecated x\n * @param a b\n */", "/// <reference path=\"x.ts\" />\n",
            "// @ts-nocheck\n", "\n\n", "/** @internal */", "// c4 é\U0001f600\n", "/* a */ /* b */", "/** @type {string} */"]


def add_comments(rng, s, pool):
    """Comments and empty lines between the tokens."""
    at = sorted({rng.randrange(len(s)) for _ in range(rng.choice([1, 2, 4, 8]))}) if len(s) else []
    return s.edit(*[(i, i, " " + choose(rng, COMMENTS)) for i in at]) if at else None


def change_text(rng, s, pool):
    """Other line ends and characters outside of ASCII."""
    text, r = s.edit(), rng.randrange(6)
    if r == 0:
        return text.replace("\r\n", "\n").replace("\n", "\r\n")
    if r == 1:
        lines = text.split("\n")
        return "".join(x + choose(rng, ["\n", "\r\n", "\r", " ", "\n\t", "\n\f"]) for x in lines)
    if r == 2:
        return "﻿" + text
    names = s.names()
    i = choose(rng, names)
    if i is None:
        return None
    if r == 3:  # rename it everywhere
        new = s.text[i] + choose(rng, ["é", "\\u0061", "\U00020bb7", "$", "_", "\\u{62}", "́"])
        return s.edit(*[(k, k + 1, new) for k in names if s.text[k] == s.text[i]])
    new = choose(rng, ["\U0001f600", "é", "\\u{1F600}", " ", "\\\n", "\ud83d", "\0", "\\0"])
    at = [k for k, t in enumerate(s.text) if s.kind[k] == "text"]
    k = choose(rng, at)
    return None if k is None else s.edit((k, k + 1, s.text[k][:1] + new + s.text[k][1:]))


CHANGES = [(change_name, 14), (change_literal, 6), (change_word, 8), (change_type_word, 6), (delete, 12), (double, 7), (move, 7),
           (change_modifier, 12), (wrap_value, 12), (wrap_type, 16), (swap_type, 10), (add_type_parameter, 8),
           (make_recursive, 6), (change_heritage, 5), (change_annotation, 8), (wrap_statement, 7), (add_uses, 26), (cross, 5),
           (garbage, 2), (deepen, 1), (add_comments, 5), (change_text, 2)]


DOC_TYPE = re.compile(r"@\w+\s*\{((?:[^{}\n]|\{(?:[^{}\n]|\{[^{}\n]*\})*\})*)\}")


def doc_type(rng, s):
    text = s.edit()
    found = [m[1] for m in DOC_TYPE.finditer(text) if m[1]]
    classes = [d[3] for d in s.declared() if d[2] in ("class", "function", "const")]
    t = choose(rng, found + classes + TYPE_WORDS + ['"a"', "{a: string}", "Object", "Array", "Function", "?", "*", "?number", "...string",
                                                    "function(string): number", "Array.<string>", "Object.<string, number>", "string=", "!Object"])
    return wrapped(rng, t, choose(rng, found + TYPE_WORDS)) if rng.random() < 0.3 else t


def change_doc(rng, s, pool):
    """Another type in a JSDoc tag."""
    text = s.edit()
    m = choose(rng, list(DOC_TYPE.finditer(text)))
    return m and text[:m.start(1)] + doc_type(rng, s) + text[m.end(1):]


def add_doc(rng, s, pool):
    """A JSDoc comment before a statement, a member or a parameter."""
    part = choose(rng, some_parts(rng, s, "{(")[1])
    if not part:
        return None
    t, u = doc_type(rng, s), doc_type(rng, s)
    names = [s.text[i] for i in s.names() if part[0] <= i < part[1]] or ["x"]
    x, y = choose(rng, names), choose(rng, names)
    tags = [f"@type {{{t}}}", f"@param {{{t}}} {x}", f"@param {{{t}}} [{x}]", f"@param {{{t}}} {x}\n * @returns {{{u}}}", f"@returns {{{t}}}",
            f"@template T\n * @param {{T}} {x}\n * @returns {{T}}", f"@template {{{t}}} T\n * @type {{T}}", f"@typedef {{{t}}} TD1", "@type {TD1}",
            f"@typedef {{Object}} TD2\n * @property {{{t}}} {x}\n * @property {{{u}}} [{y}]", f"@callback CB\n * @param {{{t}}} {x}\n * @returns {{{u}}}",
            "@type {CB}", f"@this {{{t}}}", f"@satisfies {{{t}}}", f"@enum {{{t}}}", f"@extends {{{t}}}", f"@implements {{{t}}}", "@private",
            "@readonly", "@override", "@class", "@constructor", f"@overload\n * @param {{{t}}} {x}\n * @returns {{{u}}}\n */\n/**\n * @param {{any}} {x}",
            f"@import {{ {x} }} from \"./{x}\"", f"@type {{import(\"./{x}\").{y}}}", "@deprecated", f"@param {{Object}} {x}\n * @param {{{t}}} {x}.{y}",
            f"@type {{typeof {x}}}", f"@const {{{t}}}", f"@augments {{{t}}}", f"@template T,U\n * @typedef {{{{a: T, b: U}}}} TD3", f"@type {{TD3<{t}, {u}>}}"]
    return s.edit((part[0], part[0], "\n/** " + "\n * ".join(rng.sample(tags, rng.choice([1, 1, 2]))) + " */\n"))


def add_js_uses(rng, s, pool):
    names = sorted({s.text[i] for i in s.names()}) or ["a"]
    values = [d[3] for d in s.declared()] or names
    out = []
    for _ in range(rng.choice([1, 2, 3])):
        q, v, w, m = rng.randrange(1000), choose(rng, values), choose(rng, values), choose(rng, names)
        out.append(choose(rng, [
            f"module.exports.{m} = {v};", f"exports.{m} = {v};", f"module.exports = {v};", f"module.exports = {{ {v}, {m}: {w} }};",
            f"{v}.prototype.{m} = function (x) {{ this.{m} = x; return this.a; }};", f"{v}.{m} = {w};", f"{v}.{m} = {v}.{m} || {{}};",
            f"{v}.prototype = {{ {m}() {{ return this; }}, a: {w} }};", f"Object.defineProperty({v}, \"{m}\", {{ value: {w}, writable: false }});",
            f"Object.defineProperty(exports, \"{m}\", {{ get() {{ return {v}; }} }});", f"const p{q} = new {v}({w}); p{q}.{m} = 1; p{q}.{m}();",
            f"const {{ {m}: p{q} }} = require(\"./{v}\");", f"var p{q} = {v}; p{q} = {w}; p{q}.{m};", f"{v}[\"{m}\"] = {w}; {v}[{m}];",
            f"function P{q}(x) {{ this.{m} = x; this.b = {v}; }} P{q}.prototype.c = {w}; new P{q}(1).{m};",
            f"class P{q} extends {v} {{ constructor() {{ super(); this.{m} = {w}; }} {m} = 1 }}", f"{v}({w}); {v}(); new {v}();",
            f"/** @type {{{doc_type(rng, s)}}} */ const p{q} = {v};", f"const p{q} = /** @type {{{doc_type(rng, s)}}} */ ({v});",
            f"/** @param {{{doc_type(rng, s)}}} x */ function p{q}(x) {{ return x; }} p{q}({v});", f"export {{ {v} as p{q} }};", f"export default {v};",
            f"var {v} = {v} || {{}}; {v}.{m} = {{}}; {v}.{m}.a = {w};", f"(function (x) {{ x.{m} = {v}; }})({w});", f"let p{q} = null; p{q} = {v}; let q{q} = []; q{q}.push({w}); q{q};"]))
    return s.edit() + "\n" + "\n".join(out) + "\n"


JS_CHANGES = [(change_name, 14), (change_literal, 5), (change_word, 6), (delete, 12), (double, 6), (move, 7), (change_doc, 22), (add_doc, 18),
              (add_js_uses, 18), (wrap_statement, 3), (wrap_value, 5), (cross, 1), (garbage, 1),
              (add_comments, 3), (change_text, 1)]


def weighted(rng, table):
    return rng.choices([x for x, _ in table], [w for _, w in table])[0]


def change(rng, text, pool, times=None, table=CHANGES):
    """The text after some random changes."""
    if times is None:
        times = rng.choice([0, 1, 1, 1, 2, 2, 3, 4, 6])
    done = []
    for _ in range(times * 3):
        if len(done) == times:
            break
        f = weighted(rng, table)
        new = f(rng, Source(text), pool)
        if new and new != text and len(new) < 60_000:
            text = new
            done.append(f)
    return text


def split_modules(rng, text, stem, ext):
    """The statements of a case in two or three modules that import each other."""
    s = Source(text)
    parts, declared = s.parts(), {d[0]: d for d in s.declared()}
    if len(declared) < 2:
        return {stem + ext: text}
    count = rng.choice([2, 2, 3])
    bodies, names = [[] for _ in range(count)], [{} for _ in range(count)]
    for a, b in parts:
        k, d = rng.randrange(count), declared.get(a)
        body = s.span(a, b)
        if d and d[2] not in ("module",) and "declare global" not in body[:40]:
            old = next((m for m in range(count) if d[3] in names[m]), None)  # overloads and merges stay together
            k = k if old is None else old
            names[k][d[3]] = d[2]
            if s.text[a] not in ("export", "default"):
                body = s.lead[a] + "export " + s.words(a, b)
        elif s.text[a] == "import":
            for m in range(count):
                bodies[m].append(body)
            continue
        elif d is None and s.text[a] in ("export",):
            k = 0
        bodies[k].append(body)
    out = {}
    for k in range(count):
        head = []
        for m in range(count):
            use = [n for n in names[m] if n not in names[k] and re.search(rf"\b{re.escape(n)}\b", "".join(bodies[k]))]
            if m == k or not use and rng.random() < 0.7:
                continue
            word = "import type" if use and all(names[m][n] in ("type", "interface") for n in use) and rng.random() < 0.5 else "import"
            spec = f'"./{posixpath.basename(stem)}_{m}{choose(rng, ["", ".js"]) if ext != ".mts" else ".mjs"}"'
            head.append(f"{word} {{ {', '.join(use)} }} from {spec};" if use else f"export * from {spec};")
        rng.shuffle(head)
        out[f"{stem}_{k}{ext}"] = "\n".join(head) + "\n" + "".join(bodies[k]) + "\nexport {};\n"
    return out


# ---------------------------------------------------------------------------------------------------------------
# Random code. In a template «t» is a type, «e» a value and so on (the methods of Gen). «t:K» is a type that can use the
# type parameter K, and «1» is the first filled part again.

TYPE_FORMS = """
(«t» | «t»)
(«t» | «t» | «t»)
(«t» & «t»)
(«t»)[]
readonly («t»)[]
[«t», «t»]
[«t», ...(«t»)[]]
[...(«t»)[], «t»]
[x: «t», y?: «t»]
readonly [«t», «t»]
{ «m»; «m» }
{ «m»; «m»; «m» }
{ kind: «s»; «m» } | { kind: «s»; «m» }
{ readonly «k»: «t»; «k»?: «t» }
{ [K in «keys»]: «t:K» }
{ [K in «keys»]?: K }
{ [K in keyof («t»)]: («1»)[K] }
{ [K in keyof («t»)]?: («1»)[K] }
{ -readonly [K in keyof («t»)]-?: («1»)[K] | «t:K» }
{ [K in keyof («t») as K extends string ? `${K}x` : never]: («1»)[K] }
{ [K in keyof («t») as («1»)[K] extends «t» ? K : never]: K }
{ [K in keyof («t»)]: («1»)[K] extends (infer X)[] ? «t:X» : «t:K» }
((«t») extends («t») ? «t» : «t»)
((«p») extends («t») ? «t» : «t»)
((«p») extends («t») ? «p» : never)
((«t») extends infer X ? «t:X» : never)
((«t») extends (infer X)[] ? «t:X» : «t»)
((«t») extends { a: infer X; b: infer X } ? X : «t»)
((«t») extends [infer X, ...infer Y] ? [«t:X,Y», X] : [])
((«t») extends (x: infer X) => infer Y ? [X, Y] : «t»)
((«t») extends { «k»: infer X extends «t» } ? «t:X» : never)
((«t») extends `${infer X}${infer Y}` ? [X, Y] : never)
((«t») extends Promise<infer X> ? X : «t»)
keyof («t»)
(«t»)[keyof («1»)]
(«t»)["a"]
(«t»)[number]
(() => «t»)
((x: «t») => «t»)
((x: «t», y?: «t») => «t»)
((...x: («t»)[]) => «t»)
(<X>(x: X) => «t:X»)
(<X extends «t»>(x: X, y: «t:X») => «t:X»)
(new (x: «t») => «t»)
(abstract new () => «t»)
((x: unknown) => x is «t»)
`${«s»}-${«ks»}`
`${«t» & string}`
Partial<«t»>
Required<«t»>
Readonly<«t»>
Record<«keys», «t»>
Pick<«t», keyof («1») & «keys»>
Omit<«t», «keys»>
Exclude<«t», «t»>
Extract<«t», «t»>
NonNullable<«t»>
ReturnType<(x: «t») => «t»>
Promise<«t»>
Awaited<«t»>
Map<«t», «t»>
Set<«t»>
Array<«t»>
Iterable<«t»>
Generator<«t», «t», «t»>
NoInfer<«t»>
typeof «v»
typeof «v».«k»
{ [k: string]: «t» }
{ [k: string]: «t»; a: «t» }
{ [k: number]: «t»; length: number }
{ [k: `a${string}`]: «t» }
{ («k»: «t»): «t»; «m» }
{ get «k»(): «t»; set «k»(x: «1») }
{ «k»(this: «t», x: «t»): «t» }
Capitalize<«ks»>
""".strip().split("\n")
MEMBER_FORMS = """
«k»: «t»
«k»: «t»
«k»: «t»
«k»?: «t»
readonly «k»: «t»
«k»(x: «t»): «t»
«k»(x: «t», y?: «t»): «t»
«k»<X>(x: X): «t:X»
«k»<X extends «t»>(x: X): «t:X»
«k»?(): «t»
[k: string]: «t»
[k: number]: «t»
[Symbol.iterator](): Iterator<«t»>
(x: «t»): «t»
new (x: «t»): «t»
get «k»(): «t»
""".strip().split("\n")
VALUE_FORMS = """
{ «k»: «e», «k»: «e» }
{ kind: «s», «k»: «e» }
{ ...«e», «k»: «e» }
{ «k»: «e», get «k»() { return «e»; } }
{ «k»(x) { return x; }, «k»: «e» }
{ «k»: x => «e», «k»: (x) => x.«k» }
{ [«s»]: «e», ["x" + «e»]: «e» }
[«e», «e»]
[«e», ...«e»]
[...«e», «e»]
(x => «e»)
(x => x.«k»)
((x, y) => [y, x])
((x: «t») => «e»)
((x: «t»): «t» => «e»)
(<X,>(x: X) => «e»)
(<X extends «t»>(x: X, y: X[]) => [x, y] as const)
(function (this: «t», x: «t») { return this; })
(async (x: «t») => «e»)
(function* () { const x: «t» = yield «e»; return «e»; })
«v»(«e»)
«v»(«e», «e»)
«v»<«t»>(«e»)
«v»(x => x, «e»)
«v»(«e», x => «e»)
new «c»(«e»)
new «c»<«t»>()
«e».«k»
«e»?.«k»
«e»[«ks»]
«e»?.[«s»]
(«e» as «t»)
(«e» satisfies «t»)
(«e» as const)
«v»!
(«e» ? «e» : «e»)
(«e» ?? «e»)
(«e» || «e»)
(«e» && «e»)
(«e» === «e»)
(typeof «v» === "string" ? «v» : «e»)
(«v» instanceof «c» ? «v» : «e»)
(«s» in «v» ? «v» : «e»)
`a${«e»}`
(«e», «e»)
!«e»
«e».map(x => «e»)
«e».filter(x => typeof x === "string")
Object.assign(«e», «e»)
Promise.all([«e», «e»])
""".strip().split("\n")
LEAF_VALUES = """0 1 "a" "b" "x" true false null undefined [] {} 1n Symbol() /a/ (()=>{}) ({}as(any)) (null!)""".split()
BODY_FORMS = """
if (typeof x === "string") { «u» } else { «u» }
if (typeof x === "object" && x) { «u» }
if ("«k»" in x) { «u» } else { «u» }
if (x.«k» === «s») { «u» } else { «u» }
if (x.kind === «s») { «u» }
if (x instanceof «c») { «u» }
if (Array.isArray(x)) { «u» } else { «u» }
if (x) { «u» } else { «u» }
if (!x || x === «s») return «r»;
if (x == null) { x = «e»; }
switch (x.kind) { case «s»: «u» break; case «s»: «u» default: «u» }
switch (typeof x) { case "string": «u» break; case "function": «u» break; default: «u» }
switch (x) { case «s»: case 1: «u» break; case null: return «r»; }
switch (true) { case typeof x === "number": «u» break; case x === «s»: «u» }
while (x) { «u» x = y; }
for (const k in x) { const z = x[k]; }
for (const z of x) { y = z; if (z) continue; else break; }
for (let i = 0; i < 3; i++) { y = x; x = «e»; }
do { «u» if (y) break; } while (x);
try { «u» x = «e»; } catch (e) { y = e; } finally { «u» }
L: for (;;) { if (y) continue L; «u» break L; }
const { «k»: z, ...rest } = x; y = rest; y = z;
const { «k»: z = «e» } = x; y = z;
const [z, ...rest] = x; y = rest;
const f = () => { «u» }; f();
const z = x; const isA = typeof z === "string"; if (isA) { const w: string = z; }
x = y; «u»
y = x satisfies «t»;
[x, y] = [y, x];
return «r»;
const z: «t» = x; y = z;
function g(z: typeof x) { return z; } y = g(x);
""".strip().split("\n")
USE_FORMS = """
y = x;
x = y;
const u: «t» = x;
const u: never = x;
const u = x; y = u;
x.«k»;
x?.«k»;
x.«k» = y;
x();
x(y);
return x;
y = [x];
y = { ...x, «k»: x };
y = x as «t»;
x = «e»;
({ «k»: y } = x);
y ??= x;
""".strip().split("\n")
STATEMENTS = """
6 type «T» = «t»;
5 type «T»<A> = «t:A»;
4 type «T»<A extends «t», B = A> = «t:A,B»;
2 type «T»<A> = A extends «t» ? «t:A» : A extends [infer X, ...infer Y] ? [«t:X», ...«T1»<Y>] : «t:A»;
2 type «T»<A> = { [K in keyof A]: A[K] extends object ? «T1»<A[K]> : «t:A,K» };
2 type «T» = «t» | «T1»[] | { [k: string]: «T1» };
5 interface «T» { «m»; «m»; «m» }
4 interface «T»<A> { «m:A»; «m:A»; «m» }
3 interface «T»<A extends «t»> extends «h» { «m:A»; «m» }
2 interface «T»<in out A, B> { «m:A»; «m:B» }
2 interface «T» extends «h», «h» { «m» }
2 interface «T» { next: «T1» | null; «m»; self(): this }
4 class «C»<A> { «k»: «t:A» = «e»; constructor(readonly x: «t:A», private y?: «t») {} «k»(z: A): «t:A» { return «e»; } }
3 class «C» extends «c» { «k» = «e»; static «k»: «t» = «e»; #p = «e»; get «k»() { return this.#p; } }
3 class «C»<A extends «t» = «t»> extends «c»<A> implements «h» { «k»: «t:A»; «k»<X>(x: X): X { return x; } }
2 abstract class «C» { abstract «k»: «t»; protected «k»(): this { return this; } static make(): «t» { return «e»; } }
1 class «C» { static { «v»; } accessor «k»: «t» = «e»; declare «k»: «t»; }
2 enum «E» { a, b = 3, c = "x", d = a }
1 const enum «E» { a = 1, b = a << 2, c = "y" }
5 function «f»(x: «t», y?: «t») { «b» «b» return «r»; }
5 function «f»<A>(x: A, y: «t:A»): «t:A» { «b» return «r»; }
4 function «f»<A extends «t»>(x: A, y: any) { «b» «b» return x; }
3 function «f»<A, K extends keyof A>(x: A, k: K, y: A[K]) { «b» return x[k]; }
3 declare function «f»<A>(f: (x: A) => «t:A», x: A): «t:A»;
3 declare function «f»<A, B>(x: «t:A», f: (x: A) => B): «t:A,B»;
2 declare function «f»<A extends «t», B extends A[]>(...x: B): «t:A,B»;
2 declare function «f»<const A extends readonly unknown[]>(x: A, y?: A[number]): A;
2 declare function «f»(x: «t»): «t»; declare function «f»<A>(x: «t:A», y: A): «t:A»; declare function «f»(...x: any[]): «t»;
2 function «f»(x: «t»): x is «t» { return true; }
2 function «f»(x: unknown): asserts x is «t» {}
2 async function «f»(x: «t», y: any) { «b» const z = await x; return z; }
2 function* «f»(x: «t», y: any) { «b» const z = yield x; yield* [«e»]; return z; }
7 const «n» = «e»;
6 const «n»: «t» = «e»;
5 let «n»: «t»;
3 declare const «n»: «t»;
2 const «n» = «e» as const;
3 const { «k»: «n», ...«n» } = «e»;
2 const [«n» = «e», «n»] = «e»;
4 let «n» = «v»(«e»);
2 const «n» = {} as «t»;
4 «v» = «e»;
4 «v» = «v»;
3 «v».«k» = «e»;
2 «v».«k»;
2 «v»(«e», «e»);
2 for (const x of «v») { let y: any = x; «b» }
2 { let x: «t» = «e»; let y: any; «b» «b» }
2 { let x = «v», y = «e»; «b» «b» «b» }
1 namespace «N» { export type T = «t»; export const a: T = «e»; export namespace M { export interface I { «m» } } }
1 «e» satisfies «t»;
""".strip().split("\n")
STATEMENTS = [(s.split(" ", 1)[1], int(s.split(" ", 1)[0])) for s in STATEMENTS]
KEYS = ["a", "a", "b", "b", "c", "d", "kind", "x"]
STRINGS = ['"a"', '"a"', '"b"', '"c"', '"x"', '"ab"']


class Gen:
    """Random code in which the names exist and many types fit, so that the checker has much to do."""
    ext, types_of, values_of, members_of, statements_of = "ts", TYPE_FORMS, VALUE_FORMS, MEMBER_FORMS, STATEMENTS
    leaves = LEAF_VALUES

    def __init__(self, rng):
        self.rng, self.n = rng, 0
        self.types, self.values, self.classes, self.arity = [], [], [], {}

    def fill(self, template, d, scope=()):
        done = []

        def part(m):
            what, _, more = m[1].partition(":")
            if what == "1":
                return done[0]
            if what == "T1":
                return self.types[-1]
            text = getattr(self, "g_" + what)(d - 1, (*scope, *more.split(",")) if more else scope)
            done.append(text)
            return text
        return re.sub(r"«([\w:,]+)»", part, template)

    # Types

    def g_t(self, d, scope):
        if d > 0 and self.rng.random() < 0.72:
            return self.fill(choose(self.rng, self.types_of), d, scope)
        r = self.rng.random()
        if scope and r < 0.4:
            return choose(self.rng, scope)
        if self.types and r < 0.75 and d > -2:
            return self.named(choose(self.rng, self.types), d, scope)
        return choose(self.rng, TYPE_WORDS[:11] + STRINGS + ["0", "1", "true", "1n", "object", "{}", "string", "number"])

    def named(self, name, d, scope):
        n = self.arity[name]
        return name + (f"<{', '.join(self.g_t(d - 1, scope) for _ in range(n))}>" if n else "")

    def g_p(self, d, scope):
        return choose(self.rng, scope) if scope else self.g_t(d, scope)

    def g_m(self, d, scope):
        return self.fill(choose(self.rng, self.members_of), d + 1, scope)

    def g_h(self, d, scope):  # what a class or an interface can extend
        return self.named(choose(self.rng, self.types), 1, scope) if self.types else "Object"

    def g_k(self, d, scope):
        return choose(self.rng, KEYS)

    def g_s(self, d, scope):
        return choose(self.rng, STRINGS)

    def g_ks(self, d, scope):
        return " | ".join(self.rng.sample(STRINGS[1:], self.rng.choice([1, 1, 2, 3])))

    g_keys = g_ks

    # Values

    def g_e(self, d, scope):
        if d > 0 and self.rng.random() < 0.65:
            return self.fill(choose(self.rng, self.values_of), d, scope)
        if self.values and self.rng.random() < 0.6:
            return choose(self.rng, self.values)
        return choose(self.rng, self.leaves)

    def g_v(self, d, scope):
        return choose(self.rng, self.values) or "undefined"

    def g_c(self, d, scope):
        return choose(self.rng, self.classes) or "Object"

    def g_b(self, d, scope):
        return self.fill(choose(self.rng, BODY_FORMS), 2, scope)

    def g_u(self, d, scope):
        return self.fill(choose(self.rng, USE_FORMS), 2, scope)

    def g_r(self, d, scope):
        return choose(self.rng, ["x", "y", "[x, y]", "{ a: x, b: y }", self.g_e(1, scope)])

    # New names

    def new(self, prefix, *lists):
        self.n += 1
        name = f"{prefix}{self.n}"
        for x in lists:
            x.append(name)
        self.arity[name] = 0
        return name

    def g_T(self, d, scope):
        return self.new("T", self.types)

    def g_C(self, d, scope):
        return self.new("C", self.types, self.values, self.classes)

    def g_E(self, d, scope):
        return self.new("E", self.types, self.values)

    def g_N(self, d, scope):
        return self.new("N", self.values)

    def g_f(self, d, scope):
        return self.new("f", self.values)

    g_n = lambda self, d, scope: self.new("v", self.values)

    def statement(self):
        return self.declaration(weighted(self.rng, self.statements_of))

    def declaration(self, s):
        m = re.search(r"«[TC]»<([^>]*)>", s)
        old, before = self.n, list(self.types)
        first = [None]
        if m:  # the arity must be known inside of the declaration
            count = len(re.findall(r"\b[AB]\b(?! = A)", m[1])) if "=" not in m[1] else 1
            real = self.new
            def new(prefix, *lists):
                name = real(prefix, *lists)
                if first[0] is None and prefix in "TC":
                    first[0] = name
                    self.arity[name] = count
                return name
            self.new = new
        try:
            scope = tuple(re.findall(r"\b[AB]\b", m[1])) if m else tuple(re.findall(r"«f»<(?:const )?(A)\b", s)[:1])
            return self.fill(s, self.rng.choice([2, 3, 3, 4]), scope if self.rng.random() < 0.9 else ())
        finally:
            if m:
                del self.new

    def module(self, count):
        out = []
        for _ in range(count):
            s = self.statement()
            if self.rng.random() < 0.5 and not s.startswith(("{", "for", "v", "f")) and " satisfies" not in s[:9]:
                s = "export " + s.replace("; declare function", "; export declare function")
            out.append(s)
        return "\n".join(out) + "\nexport {};\n"


# ---------------------------------------------------------------------------------------------------------------
# Random code of the kind `more`: merged declarations, members of classes, late bound names, circular declarations,
# inference and operators.

MORE_TYPES = TYPE_FORMS + """
{ [«lb»]: «t»; «m» }
{ [«lb»]?: «t»; «k»: «t» }
«o».T
«o».I
typeof «o»
typeof «v»
(typeof «v»)["«k»"]
InstanceType<typeof «c»>
Parameters<typeof «v»>
ReturnType<typeof «v»>
ConstructorParameters<typeof «c»>
ThisType<«t»> & { «m» }
{ «m»; «m» } & { «m» }
(«t»)["«k»"]
(«t»)[«s» | «s»]
{ [K in «t» & string]: K }
{ [K in «t» as `${K & string}x`]: K }
{ readonly [K in keyof («t»)]-?: ((x: («1»)[K]) => void) | null }
((x: «t») => asserts x is «t»)
(new <X>(x: X) => { a: X; b: «t:X» })
(<const X extends readonly unknown[]>(...x: X) => X)
{ (x: «t»): «t»; (x: «t», y: «t»): «t»; <X>(x: X): «t:X» }
{ «k»(x: «t»): «t»; «k»(): «t» }
[a: «t», b?: «t», ...c: («t»)[]]
readonly [...(«t»)[], «t», «t»]
((«t») extends («t») ? keyof («t») : («t»)[])
((<X>() => X extends «t» ? 1 : 2) extends (<X>() => X extends «t» ? 1 : 2) ? «t» : «t»)
((«t») extends («t») ? «t» : «t»)
Uncapitalize<`${«ks»}${«ks»}`>
`${«t»}`
`${«t»}-${«s»}`
`x${«t»}${«t»}`
((«t») extends `${string}-${infer X extends «t»}` ? `${X}x` : never)
((«t») extends `${infer X extends «t»}${infer Y}` ? `${Y}${X}` : «t:X»)
{ [K in «keys» as «t:K»]: K }
{ [K in «keys» as `${K}-${«s» | «s»}`]: «t:K» }
{ [K in «t»]: «t:K» }
{ [K in «t» as «t:K»]?: K }
(«t»)[«t»]
Lowercase<(«t») & string>
keyof { [K in keyof («t») as `${K & string}1`]: («1»)[K] }
""".strip().split("\n")
MORE_MEMBERS = MEMBER_FORMS + """
[«lb»]: «t»
[«lb»]?: «t»
[«lb»](x: «t»): «t»
get «k»(): «t»; set «k»(x: «t»)
readonly [k: string]: «t»
«k»(x: «t»): «t»; «k»(x: «t», y: «t»): «t»
«k»(x: this): this
«k»: this | «t»
""".strip().split("\n")
CLASS_MEMBERS = """
«k» = «e»;
«k» = «e»;
«k»: «t» = «e»;
«k»: «t»;
«k»?: «t»;
«k»!: «t»;
readonly «k» = «e»;
private «k» = «e»;
protected «k»: «t» = «e»;
public readonly «k»: «t»;
static «k» = «e»;
static readonly «k»: «t» = «e»;
private static «k»?: «t»;
declare «k»: «t»;
override «k» = «e»;
override «k»(x: «t»): «t» { return super.«k»(x); }
«k»(x: «t»): «t» { return «e»; }
«k»(x, y) { return this.«k»; }
«k»(x: «t»): «t»; «k1»(x: «t», y: «t»): «t»; «k1»(x: any, y?: any): any { return «e»; }
get «k»() { return «e»; } set «k1»(v) { this.«k» = v; }
get «k»(): «t» { return «e»; }
set «k»(v: «t») { }
get «k»(): «t» { return «e»; } set «k1»(v: «t») { }
static get «k»() { return this.«k»; }
accessor «k» = «e»;
#«k» = «e»; «k»() { return this.#«k1»; }
[k: string]: «t»;
[k: number]: «t»;
static [k: string]: «t»;
[«lb»] = «e»;
[«lb»]: «t» = «e»;
[«lb»](x: «t») { return x; }
constructor(public «k»: «t», private «k»2 = «e») { super(); this.«k»; }
constructor(x: «t»); constructor(x: any, y = «e») { this.«k» = x; }
constructor(protected readonly «k»: «t») { }
private constructor(x: «t») { }
static { this.«k» = «e»; }
«k» = () => this.«k»;
«k» = this.«k»;
«k»<X extends keyof this>(x: X): this[X] { return this[x]; }
«k»(x: this): this is «t» { return true; }
async «k»() { return await «e»; }
*«k»() { yield «e»; return this.«k»; }
abstract «k»: «t»;
abstract «k»(x: «t»): «t»;
«k»(x: any) { «b» «b» return «r»; }
«k» = (x: «t») => { «u» return «r»; };
""".strip().split("\n")
FUNCTIONS = """
x => «e»
x => x
x => x.«k»
(x, y) => [y, x]
(x, y) => { «u» return y; }
(x = «e») => x
({ «k»: x }) => x
({ «k»: x = «e», ...y }) => [x, y]
([x, y]) => x
(...x) => x
() => «e»
(x: «t») => «e»
(x: «t»): «t» => «e»
<X,>(x: X) => x
<X,>(x: X) => [x, «e»]
<X extends «t»,>(x: X, y: X[]) => ({ x, y })
function (x) { return [this, x]; }
function* (x) { yield x; return «e»; }
async x => { «u» return x; }
x => y => [x, y]
x => ({ «k»: x, «k»: y => x })
«v»
«v»
«c»
""".strip().split("\n")
MORE_VALUES = VALUE_FORMS + """
(«fn»)
(«fn»)
(«fn»)(«e»)
«v»(«fn»)
«v»(«fn», «fn»)
«v»(«e», «fn», «fn»)
«v»({ «k»: «e», «k»: «fn» })
«v»({ «k»: «fn», «k»: «e», «k»: «fn» })
«v»({ «k»: { «k»: «e» }, «k»: { «k»: «fn» } })
«v»([«e», «fn»])
«v»(...«e»)
«v»(«e», ...«e»)
«v»<«t»>
new («e»)(«e»)
(«e» + «e»)
(«e» - «e»)
(«e» < «e»)
(«e» == «e»)
(«e» !== «e»)
(«e» in «e»)
(«e» instanceof «e»)
(«v»++)
-(«e»)
typeof «e»
void «e»
delete «v».«k»
(«v» = «e»)
(«v».«k» = «e»)
(«v» ||= «e»)
(«v».«k» ??= «e»)
(«v» += «e»)
([«v», «v»] = «e»)
({ «k»: «v» = «e», ...«v» } = «e»)
{ [«lb»]: «e», «k»: «e» }
{ [«lb»]: «e», [«lb»]: «fn» }
{ ...«e», ...«e» }
{ «k»: «e», ...«e», «k»: «e» }
{ get «k»() { return «e»; }, set «k1»(x) { } }
{ «k»() { return this.«k»; }, «k»: «e» }
«e»[0]
«e»[«lb»]
«v».«k».«k»
«v».«k»(«e»)
«v».«k»?.(«e»)
«v».call(«e», «e»)
«v».bind(«e»)
«v».apply(«e», [«e»])
«v»`a${«e»}b${«e»}`
(class { «cm» })
(class extends «c» { «cm» })
(«e» satisfies «t» as «t»)
[«e», «e»].map(«fn»)
Object.entries(«e»)
Object.keys(«e»)[0]
(await «e»)
""".strip().split("\n")
MORE_STATEMENTS = """
6 «x»interface «T» { «m»; «m» } «x»interface «1» { «m»; «m» }
3 «x»interface «T»<A> { «m:A»; «m» } «x»interface «1»<A> { «m:A»; «m:A» }
2 «x»interface «T»<A> { «m:A» } «x»interface «1»<B> { «m:B» }
2 «x»interface «T»<A extends «t»> { «m:A» } «x»interface «1»<A> { «m:A» }
4 interface «o» { «m»; «m» }
2 interface «o»<A> { «m:A» }
2 namespace «o» { export const a = «e»; export type T = «t»; }
2 «x»namespace «N» { export interface I { «m»; «m» } export type T = «t»; export const a: I = «e»; } «x»namespace «1» { export interface I { «m» } export const b = a.«k»; const c: T = b; }
2 «x»namespace «N» { namespace M { export type T = «t»; export const q = «e»; } export import Q = M; export type T = Q.T; export const r = Q.q; type Z = M.T; } let «n»: «1».T = «1».r;
3 «x»class «C» { «cm» «cm» } «x»interface «1» { «m»; «m» }
2 «x»class «C» { #p = «e»; #q: «t» = «e»; static #s = «e»; «cm» m(x: «1» | «t») { x.#p; return #p in x ? x.#q : x; } } { let u: «1» | «t» = «e»; u.«k»; «v»(u); let w: «t» = u; }
2 «x»class «C» { #p = «e»; «k»: «t» = «e»; } { type M<A> = { [K in keyof A]: «t:A,K» }; function g<A>(x: M<A>, y?: «t:A»): A { return «e»; } let y = g(new «1»), z: «t» = g(«e»); y.«k»; «v»(y); const w: «1» | «t» = g(y); }
2 «x»class «C» { «cm» } «x»namespace «1» { export const «k» = «e»; export type T = «1»; export interface I extends «1» { «m» } }
3 «x»function «f»(x: «t») { return «e»; } «x»namespace «1» { export let «k» = «e»; export type T = «t»; export function «k»(x: T) { return x; } }
2 «x»function «f»(x: «t») { return «e»; } «1».«k» = «e»; «1».«k» = «fn»; «1».«k»;
2 «x»const «n» = «fn»; «1».«k» = «e»; «1».«k»;
2 «x»enum «E» { a = 1, b } «x»enum «1» { c = 4, d = «1».a | b, e = c } let «n»: «1».c = «1».d;
2 «x»enum «E» { a, b = "x" } «x»namespace «1» { export function g(x: «1»): «1»[] { return [«1».a, x]; } }
2 «x»enum «E» { a = "x".length, b = «e», c, d = 1 / 0, e = -1, f = ~e, g = "a" + 1, h = `${g}b` }
3 var «n»: «t»; var «1»: «t»; var «1» = «e»;
1 let «n» = «e»; var «1»: «t»; function «1»() { }
4 «x»function «f»(x: «t»): «t»; «x»function «1»(x: «t», y: «t»): «t»; «x»function «1»(x: any, y?: any): any { return «e»; }
3 «x»function «f»<A>(x: A): «t:A»; «x»function «1»(x: «t»): «t»; «x»function «1»(x: «t»): «t» { «u» return «e»; }
3 «x»declare function «f»(x: «t»): «t»; «x»declare function «1»<A>(x: «t:A», y: A): «t:A»; «x»declare function «1»(f: (x: «t») => «t»): «t»; «x»declare function «1»(...x: any[]): «t»;
2 «x»abstract class «C» { «cm» «cm» «cm» «cm» }
7 «x»class «C» extends «c» { «cm» «cm» «cm» }
4 «x»class «C» { «cm» «cm» «cm» «cm» }
3 «x»class «C»<A> extends «c»<«t:A»> implements «h», «h» { «cm:A» «cm:A» «cm:A» }
3 «x»class «C» implements «h» { «cm» «cm» «cm» }
2 «x»class «C»<A extends «t»> extends «h» { «cm:A» «cm:A» }
2 «x»abstract class «C»<A> extends «c» { «cm:A» «cm:A» }
3 «x»interface «T» extends «c», «h» { «m»; «m» }
2 «x»interface «T»<A> extends Array<«t:A»>, «h» { «m:A»; length: 3 }
2 «x»interface «T»<A = «t»> extends Partial<«h»>, Pick<«h», «keys»> { «m:A» }
2 «x»class «C» extends («e») { «cm» «cm» }
2 function «f»<A extends new (...a: any[]) => «t»>(B: A) { return class extends B { «cm» «cm» }; } const «n» = «1»(«c»); class «C» extends «1»(«c») { «cm» }
2 «x»class «C» { «k» = new «1»().«k»; «k» = this.«k»; static «k» = «1».«k»; static «k» = «1».«k»; }
2 «x»class «C»<A extends «1»<any>> { «k»!: A; «cm:A» } class «C» extends «1»<«c»> { «cm» }
3 «x»const «n» = { «k»: () => «1», «k»: «1».«k», «k»: «e» };
2 «x»const «n» = «1».«k» ?? «e»;
2 «x»let «n» = [«1», «e»];
3 «x»function «f»(x: any) { «b» return x ? «1»(x) : «e»; }
2 «x»function «f»(x = «1»()) { return [x]; }
2 «x»const «n»: typeof «1» = «e»; const «n»: { a: typeof «1»; b: «t» } = «e»;
2 «x»const «n» = (x: typeof «1») => x;
2 «x»type «T» = «1» | «t»;
2 «x»type «T» = { a: «1»["b"]; b: «1»["a"] };
2 «x»type «T» = { [K in keyof «1»]: «t» };
2 «x»type «T»<A> = A extends «t» ? «1»<A> : «t:A»;
2 «x»interface «T» extends «1» { «m» }
2 «x»interface «T» { a: «1»["b"]; b: «1»["a"]; «m» }
2 «x»type «T» = «1»[] | [«1», ...«1»[]] | { [k: string]: «1» } | «t»;
4 «x»declare function «f»<A, B, C>(f: (x: A) => B, g: (x: B) => C): (x: A) => C; let «n» = «1»(«fn», «fn»);
4 «x»declare function «f»<A>(x: { a: A; b: (x: A) => «t:A»; c?: (x: «t:A») => A }): A; let «n» = «1»({ a: «e», b: «fn», c: «fn» });
3 «x»declare function «f»<A, B = «t»>(x: A, ...f: ((x: A) => B)[]): [A, B]; let «n» = «1»(«e», «fn», «fn»);
2 «x»declare function «f»<A extends any[]>(...x: A): A; let «n» = «1»(...«e», «e»);
3 «x»declare function «f»<A extends any[], B>(f: (...x: A) => B, ...x: A): B; let «n» = «1»(«fn», «e»), «n» = «1»(«v», «e», «e»);
2 «x»declare function «f»<A extends Record<string, B>, B extends «t»>(x: A, y?: B): A; let «n» = «1»({ «k»: «e», «k»: «e» });
2 «x»declare function «f»<A>(x: A | A[] | (() => A), y: NoInfer<A>): A; let «n» = «1»(«e», «e»);
2 «x»declare function «f»<K extends string, V>(o: { [P in K]: V }): [K, V]; let «n» = «1»(«e»);
3 «x»declare function «f»<A>(x: { [K in keyof A]: { v: A[K]; f?: (x: A[K]) => void } }): A; let «n» = «1»({ «k»: { v: «e», f: «fn» }, «k»: { v: «e» } });
2 «x»declare function «f»<A>(x: { [K in keyof A]: (y: A[K]) => A[K] } & «t»): A; let «n» = «1»({ «k»: «fn», «k»: «fn» });
2 «x»declare function «f»<A extends unknown[]>(x: [...{ [K in keyof A]: () => A[K] }]): A; let «n» = «1»([«fn», «fn»]);
2 «x»declare function «f»<A extends string, B extends A>(x: `a${A}`, y: B | A): B; let «n» = «1»("ab", «s»);
2 «x»declare function «f»<A>(x: Promise<A> | PromiseLike<A> | A): Promise<A>; let «n» = «1»(«e»);
2 «x»declare function «f»<A extends «t», B extends A>(x: (y: B) => A, y: Iterable<B>): B; let «n» = «1»(«fn», «e»);
2 «x»declare function «f»<const A>(x: A, y?: (x: A) => «t:A»): A; let «n» = «1»(«e», «fn»);
2 «x»declare function «f»(x: «t», ...y: any[]): <A>(x: A) => «t:A»; let «n» = «1»`a${«e»}b`(«e»);
4 let «n» = «v»(«fn», «e»), «n» = «v»(«e», «fn»);
5 «x»const «n» = «e»;
4 «x»const «n»: «t» = «e»;
3 «x»let «n» = «e» as «t»;
3 («e»);
3 «v».«k» = «fn»;
2 const { «k»: «n» = «e», ...«n» } = «e», [«n», ...«n»] = «e»;
2 for (const { «k»: x, ...y } of «e») { «u» }
2 for (const [x, y] of Object.entries(«e»)) { «b» }
2 «x»function «f»({ «k»: x = «e», ...y }: «t», [z]: «t» = «e», ...w: «t») { «b» «b» return «r»; }
2 { const x = «e»; let y: any = x; switch (x) { case «e»: «u» case «s»: «u» break; default: «u» } }
2 «x»type «T»<A> = { [K in keyof A as A[K] extends «t» ? K : never]: A[K] } & { [K in keyof A as A[K] extends «t» ? never : K]?: «t:A» };
2 «x»type «T»<A, B extends keyof A = keyof A> = { [K in B]-?: {} extends Pick<A, K> ? K : never }[B];
2 «x»type «T»<A extends string> = A extends `${infer X}.${infer Y}` ? [X, ...«1»<Y>] : [A]; type «T» = «1»<"a.b.c"> | «1»<«ks»>;
2 «x»type «T»<A extends unknown[]> = A extends [infer X, ...infer Y] ? X extends «t» ? [X, ...«1»<Y>] : «1»<Y> : []; type «T» = «1»<[«t», «t», «t»]>;
2 «x»declare const «n»: { «m»; «m»; «m» }; «1».«k»(«e»); «1»(«e»); new «1»(«e»); «1»[«lb»];
1 declare global { interface Array<T> { «k»x: «t» } interface Glob { «m» } var glob: Glob; } let «n» = glob.«k»;
""".strip().split("\n")
MORE_VALUES, FUNCTIONS, MORE_STATEMENTS = ([re.sub(r"=> «e»", "=> («e»)", re.sub(r"(?<![(\[]) *«e»(?=\??[.!\[])|^«e»(?=\??[.!\[])", "(«e»)", x)) for x in t]
                                           for t in (MORE_VALUES, FUNCTIONS, MORE_STATEMENTS))
MORE_HEAD = """const k0 = "a"; const k1 = "zz" as const; declare const s0: unique symbol; declare const n0: number, t0: string; enum K0 { a = "b", b = 1 }"""


class MoreGen(Gen):
    """Random code with the forms above."""
    types_of, values_of, members_of = MORE_TYPES, MORE_VALUES, MORE_MEMBERS
    statements_of = [(s.split(" ", 1)[1], int(s.split(" ", 1)[0])) for s in MORE_STATEMENTS]

    def fill(self, template, d, scope=()):
        if "«x»" in template:  # all declarations of a statement are exported, or none
            template = template.replace("«x»", choose(self.rng, ["export ", "export ", "", ""]))
        if "«k1»" in template:
            k = self.g_k(d, scope)  # the first «k» again
            template = template.replace("«k»", k, 1).replace("«k1»", k)
        return super().fill(template, d, scope)

    g_cm = lambda self, d, scope: self.fill(choose(self.rng, CLASS_MEMBERS), 2, scope)
    g_fn = lambda self, d, scope: self.fill(choose(self.rng, FUNCTIONS), d, scope)
    g_lb = lambda self, d, scope: choose(self.rng, ["k0", "k1", "s0", "K0.a", "K0.b", "Symbol.iterator", "n0", "t0", '"a"', "1", '"a" + "b"', "`b`"])
    g_o = lambda self, d, scope: choose(self.rng, self.types + self.values) or "Object"

    def g_c(self, d, scope):  # not often the class that is written now
        return choose(self.rng, self.classes[:-1] if self.rng.random() < 0.9 else self.classes) or "Object"

    def g_h(self, d, scope):
        types = self.types[:-1] if self.rng.random() < 0.9 else self.types
        return self.named(choose(self.rng, types), 1, scope) if types else "Object"

    def module(self, count):
        return MORE_HEAD + "\n" + "\n".join(self.statement() for _ in range(count)) + "\nexport {};\n"


# The same for JavaScript: assignment declarations, CommonJS and JSDoc. A «/» is a new line of the comment.
JS_STATEMENTS = """
4 function «f»(x, y) { this.«k» = x; this.«k» = «e»; if (y) this.«k» = y; }
2 function «f»(x) { if (!(this instanceof «1»)) return new «1»(x); this.«k» = x; } «1».prototype.«k» = function (y) { return this.«k»; }; «1».«k» = «e»; const «n» = new «1»(«e»); «1».«k»;
3 «f0».prototype.«k» = function (x) { return this.«k»; };
2 «f0».prototype.«k» = «e»;
2 «f0».prototype = { «k»: «e», «k»(x) { return this.«k»; } };
5 «v».«k» = «e»;
3 «v».«k» = «fn»;
2 «v».«k».«k» = «e»;
2 «v»[«lb»] = «e»;
2 «v».«k» = «v».«k» || {}; «v».«k».«k» = «e»;
3 exports.«k» = «e»;
2 module.exports.«k» = «fn»;
1 exports.«k» = exports.«k» = «e»;
1 module.exports = «v»;
1 module.exports = { «k»: «e», «k»: «fn» };
2 module.exports.«k».«k» = «e»; exports.«k»;
4 /** @type {«t»} */ const «n» = «e»;
3 /** @type {«t»} */ let «n»;
3 /** @type {«t»} */ «v».«k» = «e»;
4 /** «/»@param {«t»} x «/»@param {«t»} [y] «/»@returns {«t»} */ function «f»(x, y) { «b» return «r»; }
2 /** «/»@param {«t»} x «/»@param {...«t»} y */ function «f»(x, y) { «b» return «r»; }
2 /** «/»@param {Object} x «/»@param {«t»} x.«k» «/»@param {«t»} [x.«k»] «/»@param {«t»} [y=1] */ const «n» = function (x, y) { «b» return «r»; };
3 /** «/»@template A «/»@param {A} x «/»@param {(x: A) => «t:A»} [y] «/»@returns {«t:A»} */ function «f»(x, y) { return «e»; }
2 /** «/»@template {«t»} A «/»@template [B=A] «/»@param {A} x «/»@param {B} y */ function «f»(x, y) { «b» return [x, y]; }
2 /** @type {<A>(x: A, y?: «t:A») => «t:A»} */ const «n» = «fn»;
3 /** @typedef {«t»} «T» */
2 /** «/»@typedef {Object} «T» «/»@property {«t»} «k» «/»@property {«t»} [«k»] */
2 /** «/»@template A «/»@typedef {«t:A»} «J» */
2 /** «/»@callback «T» «/»@param {«t»} x «/»@param {«t»} [y] «/»@returns {«t»} */
1 /** @enum {«t»} */ const «n» = { a: «e», b: «e» };
3 class «C» { /** @param {«t»} x */ constructor(x) { this.«k» = x; /** @type {«t»} */ this.«k» = «e»; } «k»() { return this.«k»; } static «k» = «e»; }
3 class «C» extends «c» { constructor() { super(«e»); this.«k» = «e»; } «k»(x) { this.«k» = x; return super.«k»; } }
2 class «C» { /** @type {«t»} */ «k»; /** @private */ «k» = «e»; /** «/»@param {«t»} x «/»@returns {«t»} */ «k»(x) { return «e»; } get «k»() { return «e»; } set «k»(x) { } }
2 /** @extends {«c»<«t»>} */ class «C» extends «c» { «k» = «e»; }
2 /** @implements {«h»} */ class «C» { «k» = «e»; «k»() { } }
2 /** «/»@overload «/»@param {«t»} x «/»@returns {«t»} «/» «/»@overload «/»@param {«t»} x «/»@param {«t»} y «/»@returns {«t»} */ function «f»(x, y) { return «e»; }
2 /** @satisfies {«t»} */ const «n» = «e»;
2 const «n» = /** @type {«t»} */ («e»);
2 const «n» = /** @type {const} */ («e»);
2 Object.defineProperty(«v», "«k»", { value: «e», writable: false }); «v».«k»;
1 Object.defineProperty(exports, "«k»", { get() { return «e»; }, set(/** @type {«t»} */ x) { } });
1 (function () { «v».«k» = «e»; this.«k» = «e»; })();
1 (function (x) { x.«k» = «e»; })(«v» || («v» = {}));
2 /** @this {«t»} */ function «f»() { return this.«k»; }
2 const «n» = { «k»: «e», «k»: function () { return this.«k»; }, /** @type {«t»} */ «k»: «e» }; «1».«k» = «e»;
2 const «n» = {}; «1».«k» = «e»; «1».«k» = function () { this.«k» = «e»; }; «1».«k».«k»;
2 var «n» = class { constructor() { this.«k» = «e»; } }; «1».«k» = «e»; «1».prototype.«k» = «fn»;
1 /** @type {import("./g01").«1n»} */ let «n» = «e»;
1 const { «k»: «n», ...«n» } = require("./g0«n1»");
1 /** @import { «1n» } from "./g01" */ /** @type {«1n»} */ let «n»;
3 let «n» = «v»(«e»);
3 let «n» = «v»(«fn», «e»);
4 const «n» = «e»;
2 const { «k»: «n» = «e», ...«n» } = «e»;
2 for (const x of «v») { let y = x; «b» }
2 { let x = «v», y = «e»; «b» «b» }
""".strip().split("\n")
plain = lambda table: [x for x in table if not re.search(r"«[tcm]»(?! *=)|<X|\bas\b|satisfies|\bthis:|!$|<«t»>|: «t»|: string", x)]
JS_VALUES = plain(MORE_VALUES) + """
new «f0»(«e»)
new «c»(«e»)
/** @type {«t»} */ («e»)
/** @type {(x: «t») => «t»} */ («fn»)
(function () { return this; })
(function (x) { this.«k» = x; })
arguments
module.exports
exports.«k»
require("./g0«n1»").«k»
{ «k»: «fn», /** @type {«t»} */ «k»: «e» }
""".strip().split("\n")


class JsGen(MoreGen):
    """Random JavaScript with types in JSDoc."""
    ext, values_of, leaves = "js", JS_VALUES, LEAF_VALUES[:-2]
    statements_of = [(s.split(" ", 1)[1], int(s.split(" ", 1)[0])) for s in JS_STATEMENTS]

    def fill(self, template, d, scope=()):
        return super().fill(template.replace("«/»", "\n * "), d, scope)

    def g_J(self, d, scope):
        name = self.new("T", self.types)
        self.arity[name] = 1
        return name

    g_f0 = lambda self, d, scope: choose(self.rng, [v for v in self.values if v[0] in "fC"]) or "Object"
    g_1n = lambda self, d, scope: choose(self.rng, ["T1", "T2", "f1", "C3", "v2", "a", "default"])
    g_n1 = lambda self, d, scope: str(self.rng.randrange(10))
    g_fn = lambda self, d, scope: self.fill(choose(self.rng, JS_FUNCTIONS), d, scope)
    g_b = lambda self, d, scope: self.fill(choose(self.rng, JS_BODIES), 2, scope)
    g_u = lambda self, d, scope: self.fill(choose(self.rng, JS_USES), 2, scope)

    def module(self, count):
        esm = self.rng.random() < 0.5
        lines = [self.statement() for _ in range(count)]
        if esm:
            lines = ["export " + s if self.rng.random() < 0.5 and re.match(r"(?:const|let|var|function|class) ", s) else s for s in lines]
        head = 'const k0 = "a"; const s0 = Symbol(); let n0 = 0, t0 = ""; const k1 = "zz", K0 = { a: "b", b: 1 };'
        return "\n".join([head, *lines]) + ("\nexport {};\n" if esm else "\n")


JS_FUNCTIONS, JS_BODIES, JS_USES = plain(FUNCTIONS) + ["function (x, y) { this.«k» = x; return this; }"], plain(BODY_FORMS), plain(USE_FORMS)

# ---------------------------------------------------------------------------------------------------------------
# Random code for the emit: all syntax that a target or an option changes, nested in all ways.

EMIT_VALUES = """
«v»
«v».«k»
«v»?.«k»
«v»?.[«e»]
«v»?.(«e»)
«v».«k»?.(«e»).«k»
«v»?.«k».«k»(«e», ...«e»)
(«v»?.«k»)!.«k»
delete «v»?.«k»
(«e» ?? «e»)
(«v» ??= «e»)
(«v».«k» ??= «e»)
(«v»[«e»] ||= «e»)
(«v» &&= «e»)
(«v».«k» **= «e»)
(«v» ** 2)
(«e»)**(«e»)
«v»`a${«e»}b${«e»}`
«v».«k»`\\u{41} ${«e»}`
`x${«e»}y${`${«e»}`}`
await «e»
(yield «e»)
(yield* «e»)
(await «e»)?.«k»
async () => { «s» }
async (x, ...y) => await x
async x => { await x; return () => this; }
() => this
() => ({ «k»: this, ...«e» })
(({ «k»: x = «e», ...r }) => [x, r])
(([x = «e», , ...r]) => r)
function* () { yield «e»; «s» }
async function* () { yield «e»; for await (const x of «e») { yield* x; } }
function () { return arguments.length + new.target; }
async function (x = «e») { return arguments[0]; }
{ «k»: «e», ...«e», «k»: «e» }
{ ...«e» }
{ «k»() { «s» }, get «k»() { return «e»; }, set «k»(x) { «s» }, async *«k»() { yield 1; } }
{ [«e»]: «e», "a-b": «e», «k»: 1, async «k»() { return super.«k»; } }
[«e», ...«e», , «e»]
new «v»(«e», ...«e»)
new «v»
«v»(...«e», «e»)
super.«k»
super.«k»(«e»)
(class { «m» «m» })
(class X extends «v» { «m» «m» «m» })
(class extends («e») { static x = this; #p = 1; m() { return #p in this; } })
import("./e«1n»")
import.meta.url
(«e» as any)
<any>«e»
(«e»)!
(«e» satisfies any)
«v»<string>(«e»)
«v»<number>
typeof «e» === "x" ? «e» : «e»
(«e», «e»)
void «e»
!«e»
-(-«e»)
+ +«v»
«v»++ + ++«v»
«v».«k»--
[«v», «v».«k»] = «e»
({ «k»: «v», ...«v» } = «e»)
({ «v», «k»: [«v».«k», ...«v»] } = «e»)
1_000n
0b101 + 0o17
"\\u{1F600}\\x41"
/a(?<n>b)\\k<n>/su
/[\\p{L}--[a-z]]/v
E1.a
E1["b-c"]
C2.D
<div «k»={«e»} {...«e»} k-«k»="x&amp;y">text {«e»} <b/>{...«e»}</div>
<><«v».«k» /> {/* c */} &nbsp; a
  b {" "}</>
<a.b.c key="1" {...«e»} key="2" />
""".strip("\n").split("\n")
EMIT_VALUES = [x for x in "\n".join(EMIT_VALUES).replace("a\n  b {", "a@@  b {").split("\n")]
EMIT_MEMBERS = """
«k» = «e»;
static «k» = «e»;
#«k» = «e»;
static #«k»s = «e»;
declare «k»: any;
readonly «k»?: number = 1;
«k»: string;
[«e»] = «e»;
static [«e»] = «e»;
accessor «k» = «e»;
static accessor #«k»a = «e»;
«k»() { «s» «s» }
async «k»(x = «e») { «s» return super.«k»; }
async *«k»() { yield* super.«k»(); }
*[Symbol.iterator]() { yield this.«k»; }
get «k»() { return this.#q ?? «e»; }
set «k»(x) { this.#q = x; }
#q = 1; m() { this.#q++; this.#q ||= 2; [this.#q] = [1]; ({ a: this.#q } = «v»); return this?.#q; }
#w() { «s» } n() { this.#w(); this.#w?.(); #w in this; }
get #g() { return 1; } set #g(x) { } o() { this.#g += 1; this.#g = this.#g; }
static #sm() { return this.#sm; } static p() { C«0».#sm(); }
static { «s» this.«k» = «e»; }
static { await; }
constructor(public a, private readonly b = «e», c?: string) { super(); «s» }
constructor() { «s» super(«e»); «s» this.«k» = 1; }
@«v» «k» = 1;
@«v»(«e») @«v».«k» «k»() {}
@«v» static «k»(@«v» x, @«v»() y: string): void {}
@«v» get «k»(): number { return 1; }
@«v» accessor «k» = «e»;
@(«e») static #«k»d() {}
private «k»?(): void;
protected static override «k» = 1;
""".strip().split("\n")
EMIT_STATEMENTS = """
9 «v» = «e»;
8 «e2»;
6 const «n» = «e»;
4 let «n» = «e», «n»;
4 var «n» = «e»;
4 const { «k»: «n», «k»: { «k»: «n» = «e» } = «e», ...«n» } = «e»;
3 let [«n», [«n» = «e»], ...«n»] = «e»;
3 const { [«e»]: «n», "x-y": «n» } = «e»;
4 if («e») { «s» } else if («e») «v»; else { «s» }
4 for (const «n» of «e») { «s» }
3 for (let i = 0, «n» = «e»; i < 3; i++) { «v» = () => i; if (i) continue; «s» }
3 for (const { «k»: «n» = «e», ...«n» } of «e») «v»();
2 for («v» in «e») { «s» break; }
2 for (var [«n», «n»] of «e») { «s» }
3 for await (const «n» of «e») { «s» }
2 L«0»: for (let x of «e») { for (;;) { if (x) continue L«0»; «s» break L«0»; } }
2 while («e») { let «n» = «e»; (() => «v»)(); «s» }
2 do { «s» } while («e»);
3 switch («e») { case «e»: «s» break; case 1: let «n» = 1; default: «s» }
4 try { «s» } catch { «s» } finally { «s» }
3 try { «s» } catch ({ «k»: «n», ...«n» }) { «s» }
3 { using «n» = «e»; «s» }
2 { await using «n» = «e», «n» = «v»; «s» }
2 for (using «n» of «e») { «s» }
2 for (await using «n» of «e») { «s» }
5 function «f»(x, { «k»: y = «e», ...z } = «e», ...w) { «s» return y; }
3 async function «f»(x = await0, [y] = «e») { «s» await x; return arguments; }
3 function* «f»({ ...x }) { «s» const y = yield x; return y; }
2 async function* «f»() { «s» yield* «e»; await using x = «e»; return 1; }
2 function «f»(this: any, a?: string, ...b: any[]): void;
5 class «C» { «m» «m» «m» }
5 class «C» extends «v» { «m» «m» «m» «m» }
2 abstract class «C»<T> extends («e») implements I { abstract x: T; «m» abstract y(): void; «m» }
3 @«v» class «C» { «m» «m» static self = «C1»; }
2 @«v»(«e») @(«e») class «C» extends «v» { «m» @«v» «k»; constructor(@«v» x) { super(); } }
3 enum «E» { a, b = 1 << 2, c = "x", d = a | b, "e-f" = 5, g = "x".length, h = `t${c}` }
2 const enum «E» { a = 1, b = a + 1, "b-c" = "s" }
2 declare enum «E» { a }
3 namespace «N» { export const a = «e»; export let { b, c: [d] } = «e»; «s» export function f() { return a; } a; b = 1; }
2 namespace «N».B.C { export class D { x = 1 } export namespace F { «s» export import G = «v».B; } «s» }
2 namespace «N» { export type T = 1; } 
2 namespace «N» { export enum E { a } export const x = E.a; } namespace «N1» { export var y = x + a; E.a; }
1 import «N» = «v».B.C; «N1»;
1 export import «N» = «v».B;
1 type «T» = string; interface I«0» { a: 1 }
1 declare const «n»: number; declare function «f»(): void; declare class «C» {}
1 "use strict";
1 debugger;
1 ;
2 return «e»;
2 throw «e»;
1 with («v») { «s» }
1 export default «e»;
1 export default class { «m» }
1 export default function () { «s» }
2 export { «v» as «n», «v» as "a b" };
1 export * as «n» from "./e0";
1 export * from "./e«0»";
1 import * as «n» from "./e0"; «v»;
1 import «n», { a as «n», type b } from "./e1"; «v»;
1 import type { c } from "./e1";
1 import «n» = require("./e0");
1 export = «v»;
1 (function () { «s» this; }).call(«v»);
1 (() => { «s» })();
""".strip("\n").split("\n")
EMIT_STATEMENTS = [(s.split(" ", 1)[1], int(s.split(" ", 1)[0])) for s in EMIT_STATEMENTS]
class EmitGen(Gen):
    VALUES, MEMBERS, STATEMENTS = EMIT_VALUES, EMIT_MEMBERS, EMIT_STATEMENTS

    def __init__(self, rng, tsx):
        super().__init__(rng)
        self.tsx = tsx
        self.values = ["a", "b", "ns", "dec"]
        self.classes = ["Base"]

    def fill(self, template, d, scope=()):
        if template.startswith("<") and self.tsx != ("<any>" not in template):
            return "0"
        return super().fill(template.replace("«0»", str(self.n)).replace("«1n»", str(self.rng.randrange(6))).replace("«C1»", "C1").replace("@@", "\n"), d, scope)

    def g_e(self, d, scope):
        if d > 0 and self.rng.random() < 0.7:
            return self.fill(choose(self.rng, self.VALUES), d, scope)
        return choose(self.rng, self.values) if self.rng.random() < 0.6 else choose(self.rng, LEAF_VALUES)

    def g_e2(self, d, scope):  # as a statement
        x = self.g_e(d, scope)
        return f"({x})" if x.startswith(("{", "function", "class", "async function", "let")) else x

    def g_m(self, d, scope):
        return self.fill(choose(self.rng, self.MEMBERS), d, scope)

    def g_s(self, d, scope):
        if d <= -1:
            return choose(self.rng, ["", "a();", "b = 1;"])
        return self.fill(weighted(self.rng, self.STATEMENTS), d, scope)

    def g_N(self, d, scope):
        self.last = self.new("N", self.values)
        return self.last

    def g_N1(self, d, scope):
        return self.last

    def module(self, count):
        head = "declare let a: any, b: any, ns: any, dec: any, await0: any; declare class Base { [k: string]: any }\n"
        out = []
        for _ in range(count):
            s = self.fill(weighted(self.rng, self.STATEMENTS), self.rng.choice([2, 3, 4, 5]))
            if self.rng.random() < 0.3 and re.match(r"(const|let|var|function|async function|class|abstract|enum|namespace|@)", s):
                s = "export " + s
            out.append(s)
        return head + "\n".join(out) + "\nexport {};\n"


# The kind `print`: more forms for the emit, comments and line ends at many places, and maps and d.ts files of all of it.

PRINT_VALUES = [x for x in r"""
«v»?.#q
«v»?.«k».#w(«e»)
(«v»?.«k»).«k»(«e»)
super["«k»"]
super[«e»](«e»)
(super.«k» ??= «e»)
super.«k»++
(this.#q &&= «e»)
this.#q++
new this.#q(«e»)
«v»[«e»] **= «e»
«v»`\u{zz}${«e»}\x4`
«v»`a
  ${«e»}
b`
"a\
b"
'\'" '
"\0\x7fé\uD83D"
`\``
0B11
0O17
0xAF_ff
1_0.0_1e1_0
1..«k»
1.5.«k»
1 .«k»
-1n
010
«v» - -«e»
«v» + +«e» + ++«v»
«v»-- > «e»
(«e», «e»).«k»
(() => { })()
(function () { })()
(async () => await «e»)()
new («v»())(«e»)
new («v».«k»(«e»))
new («e» as any)
(«e» as any).«k»
((«v» as any)!)[«e»]
(«v» = «e») as any
(«v» as any) = «e»
(<any>«v»).«k» = «e»
«v» satisfies any as any
[ , ]
[ , , «e»]
[«e», ]
{ }
({ «k»: «e», })
({ «v», «k»: { «k»: [«e»] } })
({ __proto__: «e», "__proto__"() { } })
({ async: 1, await: «e», get: 2, set: 3, static: 4 })
({ "«k»": «e», 1: «e», 1n: «e», [`x`]: «e» })
({ get ["«k»"]() { return «e» }, set 1(x) { } })
«e» ? «e» : «e» ? «e» : «e»
(«e» ? «v» : «e»).«k»
!(«e» && «e» || «e»)
(«e» || «e») ?? «e»
«e» in «v»
«e» instanceof «v»
(yield) + (yield «e»)
(await «v»).«k»(await «e»)
async function «f»() { «s» }
(function «f»() { return «f1»; })
function* «f»() { «s» }
(class «C» { static «k» = «C1»; static { «s» } })
@«v» class { «m» }
(@«v»(«e») class «C» extends «v» { «m» «m» })
{ «k»: @«v» class { «m» } }
«v» = class { static «k» = this; «m» }
(class { static [«e»] = class { static #q = «e»; static m() { return this.#q } } })
import("./e1", { with: { type: "json" } })
import(«e»)
require("./e1").«k»
import.meta.«k»?.(«e»)
import.meta
new.target
arguments[0]
((a, b) => { «s» })
(async ({ «k»: [x = «e»], ...y }, ...[z]) => x)
(<T,>(x: T) => x)
(x?: string, ...y): any => x
/[/\]]+/giu
/\p{L}(?<a>x)|(?<a>y)/v
/(?i:a)/
<div>&«ent»;&#«num»;&#x«hex»; &«ent» &;</div>
<div title="&«ent»;&#«num»; 'a'" alt='"&«ent»;"' />
<div a b="
 x	y
" c={"d"} e={«e»}></div>
<a:b c:d="1" />
<this.«k» />
<«v».«k» {...«v»} «k»={«e»} />
<div {...{ «k»: «e» }} {...«v»} key={«e»}>{...«e»}</div>
<>

  a {/* c */}
  {«e»}{" "}

  b&nbsp;
</>
<div>{ }{«e»}<><i/></></div>
<«C2» «k» />
""".strip("\n").replace("\nb`", "@@b`").replace("\n  ${«e»}\nb", "@@  ${«e»}@@b").replace("a\\\nb", "a\\@@b").replace('"\n x', '"@@ x').replace('y\n"', 'y@@"')
    .replace("<>\n\n  a", "<>@@@@  a").replace("*/}\n  {", "*/}@@  {").replace('{" "}\n\n  b&nbsp;\n<', '{" "}@@@@  b&nbsp;@@<').split("\n") if x]
PRINT_MEMBERS = """
static «k»;
"«k»-x" = «e»;
1 = «e»;
"constructor" = «e»;
'constructor'() { «s» }
static async *#«k»g() { «s» }
static get #g«k»() { return «e» } static { this.#g«k»; «v» = () => this.#g«k»; }
#q; static s(o) { return #q in o ? o.#q : o?.#q ?? delete o?.«k»; }
«k» = () => { this.#q = super.«k»; }; #q = this;
static «k» = () => super.«k»;
static accessor «k»;
accessor [«e»] = «e»;
@«v» accessor #«k»z = «e»;
@«v» static accessor [«e»];
@«v» [«e»]() { «s» }
@«v» @«v»(«e») static async *[«e»]() { }
@«v» #«k»y() { «s» }
@«v» get #«k»x() { return 1 } @«v» set #«k»x(x) { }
@«v» declare «k»: any;
«k»(this: any, x?, ...y): asserts x { }
«k»<T>(x: T): T;
constructor(private x, y) { if (y) { super(x); } else super(y); «s» }
constructor(readonly x = «e», { y }, protected override z?) { "use strict"; try { super(); } finally { «s» } }
constructor(x) { const y = () => super(x); y(); }
constructor() { return «e»; }
[x: string]: any;
static [x: number]: any;
static static;
async;
get;
'use strict';
;
""".strip().split("\n")
PRINT_STATEMENTS = """
6 enum «E» { a, b = "x", c = a, "d e" = 1 } enum «E1» { f = 10, g = f | 1, h = E1.a, [`i`] = -1 } «v» = «E1».g + «E1»["d e"];
4 const enum «E» { a = 1 / 3, b = "x\\n\\"", c = -a, d = ~1, e = `y${b}` } «v» = [«E1».a, «E1».b, «E1»["c"], «E1».d.«k», «E1»?.e];
4 function «f»() { «s» } namespace «f1» { export let a = «e»; export const { «k»: b = «e» } = a; } «f1».a;
4 class «C» { «m» } namespace «C1» { export let a = «e»; export function b() { return a; } «s» } namespace «C1» { a++; [a] = [1]; ({ a } = «v»); export class D extends «C1» { } }
4 namespace «N» { namespace P { export let x = «e»; } export namespace P { x; export namespace R.S { export let y = x; } } P.R.S.y; import Q = P.R; Q; } namespace «N1» { P.x; }
3 namespace «N» { export type T = 1; export interface I { a: 1 } } «v»;
3 namespace «N» { export declare const x: 1; export declare namespace Q { let y; } x; Q.y; }
3 var «n» = «e», «n»; var { «k»: «n», ...«n» } = «v», [«n»] = «v»;
3 let «n», «n» = () => «v»; { let «n» = «v»; const «n» = 1; { var «n» = «v»; } }
3 for (let «n» = 0, x = «e»; ; ) { «v» = () => «v» + x; { let «n» = x; } break; }
3 for (let { «k»: «n», ...r } of «e») { () => r; if (r) continue; «s» }
2 for (const x of []) for (const x in {}) for (;;) break;
2 for (var i = 0; i < 1; i++) («v»), «e2»;
2 for (async of «e») ;
2 for («v».«k» of «e») { «s» } for ([«v», ...«v»] of «e») ; for ({ «k»: «v», ...«v» } of «e») ;
2 async function «f»() { for await (var { x, ...y } of «e») { «s» if (x) break; } L: for await (x of y) { continue L; } }
3 a: b: for (;;) { switch («e») { case 1: { break a; } case 2: continue b; default: break; } }
2 c: { «s» break c; } d: if («e») break d; else { }
2 if («e») ; else ; if («e») if («e») «e2»; else «e2»;
2 if («e») return; else throw «e»;
2 while («e») ; do ; while («e») do «e2»; while («e»); «e2»;
2 switch («e») { } switch («e») { default: } switch («e») { case 1: case 2: «s» case «e»: { using x = «e»; } }
2 try { } catch { } try { } finally { } try { «s» } catch (e: unknown) { throw e } finally { }
2 try { «s» } catch ({ «k»: [x = «e»], ...y }) { y; } try { } catch ([x, ...{ length }]) { }
4 function «f»({ «k»: a = «e», ...b }, [c, ...d] = «e», ...{ length }) { "use strict"; "x"; «s» return [a, b, c, d, length]; }
3 async function «f»(x, y = () => arguments) { «s» const z = async () => { arguments; this; await x; }; return super.x; }
3 async function* «f»(a, { b } = «e») { for (const x of «e») yield await x; yield* «e»; return yield; }
2 function «f»(a?: number, b: string = "x", ...c: any[]): asserts a is 1 { }
2 function «f»(x: string): void; function «f1»(x: any) { «s» }
3 { using «n» = «e», «n» = «v»; await using «n» = «v»; «s» } 
2 using «n» = «e»;
2 await using «n» = «e»;
2 function «f»() { using x = «e»; return () => x; } async function* «f»() { await using x = «e»; yield x; }
2 for (using x of «e») { using y = x; «s» continue; } for (using x = «e»; ;) { break; }
4 @«v» @«v».«k»(«e») class «C» extends («e») { constructor(@«v» private x: string, @«v»() y?: number) { super(x); } «m» «m» @«v» «k»: Date; @«v»() m(@«v» a: Base, b: any[]): Promise<void> { return null!; } }
3 @«v» class «C» { static «k» = «C1»; static #p = new «C1»; static m() { return «C1».#p; } #x = «C1»; [«e»] = «C1».name; }
2 export @«v» class «C» { «m» }
2 @«v» export class «C» { «m» }
2 export default @«v» class { «m» }
2 @«v» export default class «C» { «m» }
2 export default abstract class «C» { abstract x; «m» }
1 export default interface «C» { a: 1 }
2 export default async function* «f»() { «s» }
1 export default async () => { «s» };
1 export default [«e», «e»];
1 export default «v»;
2 export const { «k»: «n», «k»: [«n» = «e»], ...«n» } = «e»; [«v», «v»] = [«v», «e»]; ({ «k»: «v» } = «v»); «v»++; for («v» of «e») ;
2 export let «n» = «e», «n»; «v» = «v» += 1; «v»?.(); (0, «v»)(); «v»`x`; new «v»;
2 export function «f»() { «f1»++; } export { «f1» as default, «f1» as "x-y", «f1» as if };
2 export { «v», type «v» as t }; export type { «v» as u }; export { };
2 export { a as "p q", default as b, type c } from "./e«0»";
1 export * from "./e«0»" with { type: "json" }; export * as default from "./e1"; export * as "s t" from "./e2";
1 export type * from "./e1"; export type * as «N» from "./e1";
2 import «n», * as «n» from "./e1"; «v»; [«v»]; export { «v» as i«0» };
2 import { default as «n», "x y" as «n», type Z as «n» } from "./e2"; «v»(«v»); «v».«k»++; export { «v» };
1 import "./e1"; import { } from "./e2"; import type «n» from "./e3"; import { type a } from "./e4";
1 import defer * as «n» from "./e1"; «v».«k»;
1 import «n» = require("./e1"); export import «n» = require("./e2"); import type «n» = require("./e3"); «v»;
1 import x«0» = «v».«k»; export import y«0» = «v».«k».z; import type z«0» = «v»;
1 export = «v»;
1 export as namespace Umd;
1 declare global { interface Q { a: 1 } var g: any; }
1 declare module "./e1" { interface R { } }
1 declare namespace «N» { let a; namespace b { } export { a as c }; }
1 abstract class «C»<in out T = any> implements I, J<T> { abstract accessor x: T; abstract get y(); private constructor(); protected constructor(private z?) { super() } «m» }
2 type «T»<A extends any = 1> = { readonly [K in keyof A as `x${K & string}`]?: A[K] } | (new () => A) | [a?: A, ...b: A[]] | (A extends (infer U extends A)[] ? U : never) | typeof «v» | import("./e1").X<A>;
1 interface «T»<A> extends I, J<A> { (x: A): void; new (x?): A; readonly [k: string]: any; "q-r"?(this: A): asserts this is A; get g(): 1; set g(x); }
2 export const «n»: «T1»<any> = «e»; export function «f»(a: «T1»<1>, { b, ...c }: { b: 1 }, [d]: [1]): «T1»<2> { return «e»; }
2 "use strict"; "use client"; 'x'; "y".length;
2 var x = <any>«e», y = «e» as const, z = «e» satisfies any;
1 delete «v»[«e»], void 0, typeof «v», debugger1; debugger
1 «v» = function () { return «e» }, «v» = () => { }, «v» = class { };
1 («v»?.«k» as any).«k»; («v»?.«k»)!.«k»; «v»!?.«k»; («v»!)(«e»); «v»!«v1»;
""".strip("\n").replace("«v»!«v1»;", "«v»!;").split("\n")
PRINT_STATEMENTS = [(s.split(" ", 1)[1], int(s.split(" ", 1)[0])) for s in PRINT_STATEMENTS]
PRAGMAS = ["/** @jsx h */", "/** @jsxFrag F */ /** @jsx h.x */", "/** @jsxRuntime classic */", "/** @jsxRuntime automatic */", "/** @jsxImportSource p */",
           "/* @jsx h */", "#!/usr/bin/env node", "/// <reference path=\"./e1.ts\" />", "/// <reference types=\"node\" />", "/// <reference lib=\"es5\" />",
           "/// <reference path=\"./e2.ts\" preserve=\"true\" />", "/// <amd-module name=\"m\" />", "// @ts-nocheck", "\"use strict\";", "'use client'", "/*! license */",
           "/** doc of the file */", "// c0", "﻿", "", "\n\n", "/* a */ // b", "/// <reference no-default-lib=\"true\"/>", "// @ts-check", "/** @internal */"]
ENTITIES = "nbsp amp lt gt quot apos copy eacute Eacute hellip mdash euro hearts zwj thorn THORN sup1 frac12 Omega thetasym upsih rsaquo loz bogus AMP nbs lang".split()
SPACES = ["\n", "\n", "\n\n", "\n\n\n", "\n    ", "\t", "  ", "\r\n", "\r", " \n ", " ", "\f", " ", "\v"]


class PrintGen(EmitGen):
    VALUES, MEMBERS, STATEMENTS = EMIT_VALUES + PRINT_VALUES, EMIT_MEMBERS + PRINT_MEMBERS, EMIT_STATEMENTS + PRINT_STATEMENTS

    def fill(self, template, d, scope=()):
        name = lambda list_: list_[-1] if list_ else "a"
        for word, value in (("«T1»", choose(self.rng, self.types) or "Array"), ("«E1»", name([v for v in self.values if v[0] == "E"])), ("«f1»", name([v for v in self.values if v[0] == "f"])),
                            ("«C2»", name(self.classes)), ("«ent»", choose(self.rng, ENTITIES)), ("«num»", str(self.rng.choice([39, 65, 160, 8364, 55357, 128512, 1114112]))),
                            ("«hex»", self.rng.choice(["41", "1F600", "a0", "D83D", "110000", "zz"]))):
            if word in template and not re.search(rf"«{word[1]}»[^@]*" + word, template):
                template = template.replace(word, value)
        for word, prefix in (("«E1»", "E"), ("«f1»", "f"), ("«C1»", "C")):  # the name that the statement makes: the next number
            if word in template:
                template = template.replace(word, f"{prefix}{self.n + 1}").replace(f"«{prefix}»", f"{prefix}{self.n + 1}", 1)
                self.new(prefix, self.values, *([self.classes] if prefix == "C" else []))
        return super().fill(template, d, scope)

    def module(self, count):
        text = super().module(count)
        if self.rng.random() < 0.45:
            text = "\n".join(self.rng.sample(PRAGMAS, self.rng.choice([1, 1, 2, 3]))) + "\n" + text
        if self.rng.random() < 0.2:
            text = text.replace("\nexport {};\n", "")
        return text


def noise(rng, text):
    """Comments, line ends and other white space between many tokens."""
    s, share = Source(text), rng.choice([.01, .04, .1, .3])
    for i in range(len(s)):
        r = rng.random()
        if r < share:
            c = choose(rng, COMMENTS)
            s.lead[i] = choose(rng, [s.lead[i] + c, c + s.lead[i], s.lead[i] + c + choose(rng, SPACES), choose(rng, SPACES) + c, s.lead[i] + c + " "])
        elif r < 1.7 * share:
            s.lead[i] = choose(rng, SPACES)
        elif r < 2.2 * share and i and not (re.match(r"[\w$#]", s.text[i]) and re.search(r"[\w$]$", s.text[i - 1])):
            s.lead[i] = ""
    if rng.random() < share * 3:
        s.tail += choose(rng, COMMENTS)
    return s.edit()


# ---------------------------------------------------------------------------------------------------------------
# Random code for the declaration emit: inferred types with names that are not exported, are hidden by other names or come
# from other modules, and all forms of declarations, exports and written types. «f1» is the last name of a kind that the
# module made, «q» a type of another module, «x» the path of one, «u» a unique symbol and «en» an enum.

DTS_TYPES = """
'single'
"it's"
`tpl`
0x10
1_000
-1
1e3
.5
-0b11n
⟨ «t» | («t») ⟩
⟨| «t» | «t»⟩
⟨& «t»⟩
{ a: «t», b: «t»; c: «t» }
{ "a-b": «t»; 'c d'?: «t»; 1: «t»; [«us»]: «t» }
{ /* c */ a: /* d */ «t» /* e */; // f¶ /** doc */ b?: «t»¶}
{ a: { b: { c: «t»; d(): «t» } }[]; e: (typeof «v»)[] }
[first: «t», second?: «t», ...rest: («t»)[]]
readonly [a: «t», «t»?, ...(«t»)[]]
⟨(a: «t», { b, c: d }: { b: «t», c: «t» }, [e, , f]: any[], ...g: («t»)[]) => «t»⟩
⟨(this: «t», a?: «t») => asserts a is «t»⟩
⟨new <const A extends readonly («t»)[]>(...a: A) => A[0]⟩
⟨abstract new (...args: any) => «t»⟩
⟨<A extends «t» = «t»>(x: A, y?: typeof x) => typeof x⟩
typeof «v».«k»
typeof «v»<«t»>
typeof import("«x»")
typeof import("«x»").«k»
«q»
«q»
«q»["a"]
(«q»)[]
keyof typeof «v»
typeof «v»[«ks»]
«en».a
«en»
typeof «en»
typeof «en».b
globalThis.Array<«t»>
globalThis.Partial<«q»>
{ readonly [K in «keys» as Uppercase<K>]+?: «t:K» }
{ -readonly [K in keyof typeof «v»]-?: «t:K» }
{ [x: string]: «t»; [y: number]: any; [z: symbol]: «t»; [w: `a${string}`]: any }
{ <A>(x: A): A; new <A>(x: A): A; (): void; m?<B>(x: B): «t:B» }
{ get a(): «t»; set a(v: any) }
⟨«t» extends infer U extends string ? `${U}-${«ks»}` : never⟩
⟨«t» extends { a: infer U, b: infer U } ? «t:U» : «t»⟩
undefined | «t»
Promise<readonly «q»[]>
Record<`${«ks»}_${number}`, «t»>
""".strip().split("\n")
DTS_MEMBERS = """
«k»: «t»
"a-b"?: «t»
readonly 'c d': «t»
1: «t»
[«us»]: «t»
[«us»]?(x: «t»): «t»
readonly [Symbol.toStringTag]: «s»
["«k»"]: «t»
[«en».b]: «t»
method<B extends «t»>(this: this, cb: (x: B) => asserts x is B): this
get z(): «t»
set z(v: «q»)
new <A>(x: A): «t:A»
/** @internal */ hidden: «t»
/** doc of a member¶ * @deprecated */ shown?: «q»
// a line¶ «k»(): «t»
""".strip().split("\n")
DTS_VALUES = """
⟨{ «k»: «e», "a-b": «e», 1: «e», [«us»]: «e», «k»() { return «v»; }, get z() { return «e»; }, set z(x) { } }⟩
⟨{ [«en».a]: «e», [`t`]: «e», [-1]: «e», ["x y"]: «e», [Symbol.iterator]() { return null!; } }⟩
⟨{ /** doc */ «k»: «v», /* c */ «k»: «e», "__proto__": «e», "é": 1, constructor: «v» }⟩
⟨{ async «k»(a: «t») { return «v»; }, *«k»() { yield «v»; }, async *g() { yield «e»; } }⟩
⟨{ «k»: «v», get "q-r"(): «t» { return «e»; }, "s t"(x?: «t») { return x; } }⟩
«v»
⟨() => «v»⟩
⟨(a = «e», b?: «t», ...c: («t»)[]) => ({ a, b, c })⟩
⟨({ «k»: a, «k»: b = «e», ...c }: «t») => [a, b, c]⟩
⟨<A,>(a: A) => <B,>(b: B) => ({ a, b, c: «v» })⟩
⟨<A extends «t»>(a: A, b = a) => { type L = A | B1; interface B1 { x: A } return null! as L; }⟩
⟨(x: unknown) => typeof x === "string"⟩
⟨(x: «t» | null) => x !== null⟩
⟨(x: «q»): x is «q» & {} => true⟩
⟨async (x: «t») => «v»⟩
⟨function* (a: «t») { const z: «t» = yield «v»; return z; }⟩
⟨class { «k» = «e»; private p = «v»; static s: «t» = «e» }⟩
⟨class extends «c» { «k» = «v»; #q = 1; get r() { return «v»; } }⟩
[«v», «e», { «k»: «v» }]
⟨[«v», ...«v»] as const⟩
⟨{ «k»: [«s», 1n, -1, null, undefined, `a`], «k»: { «k»: true } } as const⟩
«v».«k»
«v»<«t»>
«v»(«e»)
new «c»(«e»)
«en».a
«en»
⟨{ ...«en», ...«v» }⟩
Symbol()
Symbol.for("x")
«us»
null
undefined
⟨-1⟩
⟨- 1n⟩
`a${1}`
"é\\n\\u{1F600}\\"'"
(«e» satisfies «t»)
(«e» as const)
(«e» as «t»)
(«e» as «q»)
⟨<«t»>«e»⟩
«v»!
import("«x»")
import.meta
/a/g
Object.freeze(«e»)
""".strip().split("\n")
DTS_STATEMENTS = """
6 «x!»const «n» = «e»;
3 «x!»const «n» = «e», «n»: «t» = «e», «n» = () => «v»;
3 «x!»let «n» = «e»;
3 «x!»var «n» = «v», «n»: «t»;
3 «x!»const { «k»: «n», «k»: { «k»: «n» } = «e», ...«n» } = «v»;
2 «x!»const [«n», , [«n»] = [«e»], ...«n»] = «e»;
2 «x!»const «n»: unique symbol = Symbol();
3 declare const «U»: unique symbol;
2 «x!»declare const «U»: unique symbol;
4 «x!»function «f»(a = «e», { «k»: b, «k»: c = «e», ...d } = «e», [g, h = «e»]: «t» = «e», ...r: («t»)[]) { return { a, b, d, r }; }
4 «x!»function «f»(a?: «t», b: «t» = «e», c?: «t» | undefined, d = «v», e: «q») { return [a, b, d, e] as const; }
3 «x!»function «f»<A extends «t», B = A>(this: «t», a: A, b = a) { return { a, b, c: () => a, d: class { x = a; static y: B } }; }
2 «x!»function «f»(a: «t»): «t»; «x=»function «f1»(a: «t», b?: «t»): «q»; «x=»function «f1»(...a: any[]) { return a as any; }
2 «x!»async function «f»(a: «t») { return «v»; }
2 «x!»async function* «f»(a = «e») { yield a; const z: «t» = yield «v»; return «v»; }
2 «x!»function «f»(x: «t» | null) { return x !== null && x !== undefined; }
3 «x!»function «f»() { return «v»; } «f1».«k» = «e»; «f1».«k» = () => «f1»; «f1»["x-y"] = «v»; «f1».b = class { a = «v» };
3 «x!»const «f» = (x: «t») => x; «f1».«k» = «v»; «f1».c = «e»;
2 «x!»function «f»() { class Local { «k» = «e»; private p = «v» } return new Local(); }
2 «x!»function «f»<T>(x: T) { interface Local<U> { a: T; b: U } return null! as Local<«t:T»>; }
2 «x!»function «f»<T extends new (...args: any[]) => {}>(Base: T) { return class M extends Base { «k» = «e»; static s = «v»; }; } «x!»class «C» extends «f1»(«c») { z = «v» }
5 «x!»class «C» { constructor(public a = «e», private b?: «t», protected readonly c: «t» = «e», readonly d = «v», ...f: («t»)[]) { } «k» = «e»; private «k» = «v»; static readonly s = «s»; readonly t = -1; }
4 «x!»class «C»<A> extends «c» implements «h» { [«us»] = «e»; ["a-x"]: «t»; 12 = «v»; static [«us»]: «t»; [«en».a]() { return this; } get «k»() { return «e»; } set «k»(v) { } accessor h = «e»; static accessor q = «v»; declare r: «t:A»; t!: «t»; u?(): «t»; }
3 «x!»abstract class «C» { abstract «k»: «t»; protected abstract get x(): «t»; abstract set x(v); m(a: «t»): «t»; m(a: any, b?: «t») { return «e»; } private n<T>(x: T) { return x; } #p = 1; static { } }
2 «x!»class «C» { private constructor(a: «t»); private constructor(a: any, public b: «t») { } private static p = «v»; protected static get q() { return «v»; } private set w(x: «t») { } }
2 «x!»class «C» extends («v» as new () => «t») { «k» = «v»; }
2 «x!»class «C» { a = «v» } «x=»interface «C1» { «m» } «x=»namespace «C1» { export type Q = «t»; const hidden = «e»; export const shown = hidden; interface R { } export let r: R; }
4 «x!»type «T» = «t»;
3 «x!»type «T»<A, B extends «t» = A> = «t:A,B» | «q»;
4 «x!»interface «T» { «m»; «m»; «m» }
3 «x!»interface «T»<A = «t»> extends «h» { «m:A»; «m» }
1 «x!»interface «T» { «m» } «x=»interface «Tl» { «m» }
3 «x!»enum «E» { a, b = 1 << 2, c = a | b, "x-y" = 4, d = -1, e = "s'\\"", f = `t`, g = "abc".length, h = 1 / 0, i = 1e21, j = c }
2 «x!»const enum «E» { a = "a", b = 1.5, c = -0, d = 0xff }
1 «x!»declare enum «E» { a, b = 2, c }
1 «x!»enum «E» { a = 10 } «x=»enum «E1» { b = a, c = 3 }
3 «x!»namespace «N» { interface Hidden { «m» } export const a: Hidden = «e»; export function b() { return a; } export namespace M { export type T = Hidden; export class K { x: T = a; y = «v»; } } const q = «e»; export { q as r }; }
2 «x!»namespace «N».Inner.Deep { export let x = «v»; export type T = «t»; } «x!»import «n» = «N1».Inner; «x!»import «n» = «N1».Inner.Deep.x;
1 «x!»declare namespace «N» { let a: «t»; function b(): «t»; class C { x; private y: «t» } namespace D { const e = 1; } export {}; export { a }; }
1 declare global { interface Array<T> { g«#»: «t» } var glob«#»: typeof «v»; namespace NG { type T = «t» } }
1 declare module "«x»" { interface Extra { z: «t» } export function added(): «t»; }
2 export { «v» as «al», «v» as "string name «#»", type «ty» as «al» };
2 export * from "«x»"; export * as «al» from "«x»";
1 export type * from "«x»"; export type * as «al» from "«x»"; export { default as «al» } from "«x»";
1 { const block = «e»; } «v»;
""".strip().split("\n")
DTS_STATEMENTS = [(s.split(" ", 1)[1], int(s.split(" ", 1)[0])) for s in DTS_STATEMENTS]
DTS_DEFAULTS = """
export default «e»;
export default «v»;
export default { «k»: «v», m() { return «v»; } };
export default function () { return «v»; }
export default function «f»<A>(a: A): «t:A»; export default function «f1»(a) { return a; }
export default class { «k» = «v» }
export default abstract class «C» extends «c» { abstract x: «t»; }
export default interface «T» { «m» }
export { «v» as default };
""".strip().split("\n")
DTS_HIDING = ["interface Array<T> { mine: T }", "type Promise<T> = T;", "class Map { a = 1 }", "namespace React { export interface Node { } }", "type Record = 1;",
              "interface Partial<T> { p: T }", "type string2 = string;", "const Symbol = globalThis.Symbol;", "type Iterable = 1;", "class Generator { }"]
BARE = re.compile(r"(?<=[=:,] )«([et])((?::[\w,]+)?)»(?=[,;)\]}]| [=}]|$)")  # places of a value or a type that need no parentheses
for table in (DTS_TYPES, DTS_MEMBERS, DTS_VALUES, DTS_STATEMENTS, DTS_DEFAULTS):
    table[:] = [(BARE.sub(r"«\1i\2»", x[0]), x[1]) if isinstance(x, tuple) else BARE.sub(r"«\1i\2»", x) for x in table]
DTS_NOISE = ["/** doc */ ", "/** @internal */ ", "/* c */ ", "// line\n", "/** a\n * b\n */\n", "/*! keep */ ", "/** @deprecated */ ", "/**\n * @internal\n * x */\n",
             "// @ts-ignore\n", "/** one */ /** two */ ", "\n\n", "/* @internal */ "]


class DtsGen(Gen):
    """A module for the declaration emit. `made` are the modules before it: [(path, DtsGen)]. It has nearly no name that
    does not exist: for such a name Go looks for a similar one in a random order, and then makes its types in that order."""
    EXPORTED = re.compile(r"\bexport (?:declare |abstract |async |const |default )*(?:function\*? ?|class|interface|type|enum|namespace|let|var|const) ?(\w+)")

    def __init__(self, rng, made):
        super().__init__(rng)
        self.made, self.uniques, self.aliases, self.word, self.exported = made, [], 0, "", {"E0", "u0"}

    def g_t(self, d, scope):
        if d > 0 and self.rng.random() < 0.3:
            return self.fill(choose(self.rng, DTS_TYPES), d, scope)
        return super().g_t(d, scope)

    def g_m(self, d, scope):
        return self.fill(choose(self.rng, DTS_MEMBERS), d + 1, scope) if self.rng.random() < 0.6 else super().g_m(d, scope)

    def g_e(self, d, scope):
        if d > 0 and self.rng.random() < 0.6:
            return self.fill(choose(self.rng, DTS_VALUES), d, scope)
        text = super().g_e(d, scope)
        return f"⟨{text}⟩" if re.match(r"[-\d.!{<]|(?:async|function|class|await|yield|typeof|void|x|a)\b|\((?:.*)\)(?:: [^=]*)? =>", text) or "=>" in text else text

    def bare(self, text):
        """The text without its outer parentheses, mostly. The marks ⟨ and ⟩ are parentheses that a value or a type needs only
        as a part of another one."""
        if text[:1] == "⟨" and self.rng.random() < 0.8:
            depth = 0
            for i, c in enumerate(text):
                depth += (c == "⟨") - (c == "⟩")
                if not depth:
                    return text[1:-1] if i == len(text) - 1 else text
        return text

    def g_ei(self, d, scope):
        return self.bare(self.g_e(d, scope))

    def g_ti(self, d, scope):
        return self.bare(self.g_t(d, scope))

    def last(self, prefix, lists):
        return next((n for n in reversed(lists) if re.fullmatch(prefix + r"\d+", n)), "E0")

    g_f1 = lambda self, d, scope: self.last("f", self.values)
    g_C1 = lambda self, d, scope: self.last("C", self.values)
    g_E1 = lambda self, d, scope: self.last("E", self.values)
    g_N1 = lambda self, d, scope: self.last("N", self.values)
    g_Tl = lambda self, d, scope: self.last("T", self.types)
    g_ty = lambda self, d, scope: choose(self.rng, self.types) or "E0"

    def g_U(self, d, scope):
        return self.new("u", self.values, self.uniques)

    def g_us(self, d, scope):
        return choose(self.rng, self.uniques) if self.uniques and self.rng.random() < 0.8 else choose(self.rng, ["Symbol.iterator", "Symbol.asyncIterator", "u0"])

    def g_en(self, d, scope):
        return choose(self.rng, [v for v in self.values if v[0] == "E"]) or "E0"

    def g_x(self, d, scope):
        return choose(self.rng, self.made)[0] if self.made else "./d00"

    def g_q(self, d, scope):
        path, g = choose(self.rng, self.made) or (None, self)
        if not path:
            return "E0"
        if self.rng.random() < 0.03:
            return f'import("{path}")'
        name = choose(self.rng, [t for t in g.types if t in g.exported])
        n = g.arity.get(name, 0)
        return f'import("{path}").{name}' + (f"<{', '.join(self.g_t(d - 1, scope) for _ in range(n))}>" if n else "")

    def g_al(self, d, scope):
        self.aliases += 1
        return f"al{self.aliases}"

    def fill(self, template, d, scope=()):
        if "«#»" in template:
            self.aliases += 1
            template = template.replace("«#»", str(self.aliases))
        while "«x!»" in template:  # exported or not; «x=» is the same again
            self.word = "export " if self.rng.random() < 0.72 else ""
            head, _, tail = template.partition("«x!»")
            template = head + self.word + tail.replace("«x=»", self.word, tail.count("«x=»") if "«x!»" not in tail else tail.partition("«x!»")[0].count("«x=»"))
        return super().fill(template.replace("¶", "\n"), d, scope)

    def imports(self):
        out = []
        for path, g in self.rng.sample(self.made, min(len(self.made), self.rng.choice([0, 1, 1, 2, 3]))):
            r = self.rng.random()
            names = sorted(n for n in g.arity if n in g.exported or self.rng.random() < 0.01)
            names = self.rng.sample(names, min(len(names), self.rng.randint(1, 3)))
            if r < 0.15:
                self.values.append(ns := f"ns{len(out)}")
                self.arity[ns] = 0
                out.append(f'import {"type " if self.rng.random() < .1 else ""}* as {ns} from "{path}";')
            elif r < 0.25 and "default" in g.exported:
                self.values.append(ns := f"df{len(out)}")
                self.arity[ns] = 0
                out.append(f'import {ns} from "{path}";')
            elif r < 0.3:
                self.values.append(ns := f"rq{len(out)}")
                self.arity[ns] = 0
                out.append(f'import {ns} = require("{path}");')
            elif names:
                parts = []
                for name in names:
                    mine = name if name not in self.arity and self.rng.random() < 0.3 else f"{name}_{path.rsplit('/', 1)[-1].split('.')[0]}"
                    parts.append((choose(self.rng, ["", "", "", "type "]) if r < .8 else "") + (name if mine == name else f"{name} as {mine}"))
                    self.arity[mine] = g.arity[name]
                    for of, to in ((g.types, self.types), (g.values, self.values), (g.classes, self.classes), (g.uniques, self.uniques)):
                        if name in of:
                            to.append(mine)
                out.append(f'import {"type " if r > .9 else ""}{{ {", ".join(parts)} }} from "{path}";')
        return out

    def module(self, count):
        out = self.imports()
        if "E0" not in self.arity:
            out.append("export enum E0 { a = 1, b = \"b\" } export declare const u0: unique symbol;")
            self.values += ["E0", "u0"]
            self.types.append("E0")
            self.arity.update(E0=0, u0=0)
        if self.rng.random() < 0.12:
            out.append(choose(self.rng, DTS_HIDING))
        for _ in range(count):
            s = weighted(self.rng, DTS_STATEMENTS) if self.rng.random() < 0.8 else weighted(self.rng, STATEMENTS)
            out.append(("" if self.rng.random() < 0.8 else choose(self.rng, DTS_NOISE)) + self.declaration(s))
            self.exported.update(self.EXPORTED.findall(out[-1]))
        if self.rng.random() < 0.3:
            out.append(self.fill(choose(self.rng, DTS_DEFAULTS), 2))
            self.exported.add("default")
        self.rng.random() < 0.1 and self.rng.shuffle(out)
        return "\n".join(out).replace("⟨", "(").replace("⟩", ")") + ("\nexport {};\n" if self.rng.random() < 0.8 else "\n")


# ---------------------------------------------------------------------------------------------------------------
# Random projects: files in some directories, packages with exports and imports, links, and options for them.

CONDITIONS = ["types", "import", "require", "node", "default", "types", "import", "require", "default", "custom",
              "types@>=5", "types@<4", "module-sync", "browser"]
CODE_EXT = [".ts"] * 9 + [".tsx", ".mts", ".mts", ".cts", ".cts", ".d.ts", ".d.ts", ".d.mts", ".d.cts", ".js", ".js", ".mjs", ".cjs"]
OUT_EXT = {".ts": ".js", ".tsx": ".js", ".mts": ".mjs", ".cts": ".cjs", ".d.ts": ".js", ".d.mts": ".mjs", ".d.cts": ".cjs", ".jsx": ".js"}


def split_ext(name):
    m = re.search(r"(?:\.d)?\.[cm]?[jt]sx?$|\.json$", name)
    return (name[:m.start()], m[0]) if m else (name, "")


class Project:
    def __init__(self, rng):
        self.rng, self.files, self.links, self.packages, self.names = rng, {}, {}, {}, {}
        self.count = 0
        dirs = ["", "src", "src", "src/a", "lib", "src/a/b"]
        homes = rng.sample(["node_modules/p", "node_modules/q", "node_modules/@s/r", "node_modules/p/node_modules/q", "packages/w",
                            "packages/v", "node_modules/@types/u", "node_modules/@types/q", "src/node_modules/p", "types/amb"],
                           rng.choice([0, 1, 2, 2, 3, 4]))
        paths = []
        for _ in range(rng.randint(2, 8) if rng.random() < 0.95 else rng.randint(60, 300)):
            paths.append(posixpath.join(choose(rng, dirs), choose(rng, ["m", "n", "index", "k", "util", "x.y", "Big"]) +
                                        (str(rng.randrange(4 + len(paths) // 2)) if rng.random() < 0.5 else "") + choose(rng, CODE_EXT)))
        for home in homes:
            for _ in range(rng.randint(1, 4)):
                name = choose(rng, ["index", "index", "main", "sub", "lib/deep", "features/one", "features/two", "dist/index"])
                paths.append(f"{home}/{name}{choose(rng, CODE_EXT[9:] if 'node_modules' in home and rng.random() < 0.85 else CODE_EXT)}")
        self.paths = sorted(set(paths))
        for p in self.paths:  # the names that a file exports
            self.names[p] = [(f"{choose(rng, 'abcdefg')}{k}", choose(rng, ["const", "const", "type", "interface", "class", "function",
                                                                          "enum", "namespace"])) for k in range(rng.randint(0, 4))]
        for home in homes:
            self.package(home)
            if home.startswith("packages/") and rng.random() < 0.8:
                self.links[f"node_modules/{posixpath.basename(home)}"] = home
        if rng.random() < 0.6:
            pkg = {"name": "root", "type": choose(rng, ["module", "module", "commonjs"])}
            if rng.random() < 0.4:
                pkg["imports"] = {choose(rng, ["#x", "#a/*", "#x", "#lib/*.js", "#int"]): self.target(
                    "", choose(rng, [p for p in self.paths if "node_modules" not in p] or self.paths)) for _ in range(rng.randint(1, 3))}
            if rng.random() < 0.3:
                pkg["exports"] = self.exports("")
            self.files["package.json"] = json.dumps(pkg, indent=1)
        if rng.random() < 0.2:
            self.files["src/package.json"] = json.dumps({"type": choose(rng, ["module", "commonjs"])})
        for p in self.paths:
            self.files[p] = self.content(p)
        if rng.random() < 0.1:
            name = choose(rng, ["lib-es5", "lib-dom", "lib-esnext", "lib-es2015/promise", "lib-dom/iterable", "lib-es2020"])
            text = "interface Array<T> { length: number; replaced: T } interface Boolean {} interface CallableFunction {} interface Function {} interface IArguments {}\n"
            text += "interface NewableFunction {} interface Number {} interface Object {} interface RegExp {} interface String {}\n"
            self.files[f"node_modules/@typescript/{name}/index.d.ts" if rng.random() < 0.7 else f"node_modules/@typescript/{name}.d.ts"] = text
        if rng.random() < 0.15:
            self.files["node_modules/tslib/package.json"] = '{ "name": "tslib", "types": "tslib.d.ts" }'
            helpers = rng.sample(["__extends", "__assign", "__rest", "__decorate", "__awaiter", "__importStar", "__importDefault", "__exportStar", "__esDecorate"], 5)
            self.files["node_modules/tslib/tslib.d.ts"] = "".join(f"export declare function {h}(...a: any[]): any;\n" for h in helpers)
        for name, text in (("src/data.json", '{ "a": 1, "b": { "c": "x" }, "l": [1, "2", null] }'), ("src/style.css", "a {}"),
                           ("src/style.d.css.ts", "declare const s: { a: string }; export default s;"), ("data.json", "[1, 2]")):
            if rng.random() < 0.25:
                self.files[name] = text

    # package.json

    def inside(self, home):
        return [p for p in self.paths if p.startswith(home + "/")] if home else [p for p in self.paths if "node_modules" not in p]

    def target(self, home, path=None):
        """A path in a package.json for a file of the package: the source, its output, or a wrong one."""
        rng = self.rng
        path = path or choose(rng, self.inside(home)) or "none.ts"
        stem, ext = split_ext(posixpath.relpath(path, home or "."))
        return "./" + stem + choose(rng, [ext, OUT_EXT.get(ext, ext), OUT_EXT.get(ext, ext), ".js", ".d.ts", ""])

    def conditional(self, home, d=2):
        rng = self.rng
        r = rng.random()
        if d and r < 0.55:
            return {c: self.conditional(home, d - 1) for c in rng.sample(CONDITIONS, rng.randint(1, 4))}
        if r < 0.6:
            return None
        if r < 0.65:
            return [self.conditional(home, 0), self.conditional(home, 0)]
        return self.target(home)

    def exports(self, home):
        rng = self.rng
        if rng.random() < 0.3:
            return self.conditional(home)
        out = {}
        for key in rng.sample([".", ".", "./sub", "./*", "./*.js", "./features/*", "./features/*.js", "./lib/*", "./internal/*",
                               "./package.json", "./index.js", "./"], rng.randint(1, 5)):
            if "*" in key:
                value = choose(rng, ["./*", "./*.js", "./*.d.ts", "./*.ts", "./dist/*.js", "./features/*.js", "./lib/*", None,
                                     {"types": "./*.d.ts", "default": "./*.js"}, {"import": "./*.mjs", "require": "./*.cjs"}])
            else:
                value = "./package.json" if key == "./package.json" else self.conditional(home)
            out[key] = value
        return out

    def package(self, home):
        rng = self.rng
        name = home.split("node_modules/")[-1].removeprefix("packages/").removeprefix("types/")
        self.packages[home] = name
        pkg = {"name": name, "version": choose(rng, ["1.0.0", "2.1.0-beta"])}
        for key, share in (("main", .5), ("types", .5), ("typings", .1), ("module", .1)):
            if rng.random() < share:
                pkg[key] = self.target(home)
        if rng.random() < 0.5:
            pkg["type"] = choose(rng, ["module", "commonjs"])
        if rng.random() < 0.6:
            pkg["exports"] = self.exports(home)
        if rng.random() < 0.2:
            pkg["imports"] = {"#x": self.conditional(home), "#in/*": "./*"}
        if rng.random() < 0.1:
            pkg["typesVersions"] = {choose(rng, ["*", ">=5", "<4"]): {choose(rng, ["*", "sub", "lib/*"]): ["./*", self.target(home)]}}
        if rng.random() < 0.93:
            items = list(pkg.items())
            rng.shuffle(items)
            self.files[f"{home}/package.json"] = json.dumps(dict(items), indent=1)

    # Contents

    def specifier(self, at, to):
        rng = self.rng
        r = rng.random()
        home = next((h for h in sorted(self.packages, key=len, reverse=True) if to.startswith(h + "/")), None)
        if home and not at.startswith(home + "/") and r < 0.9:
            name, rest = self.packages[home], posixpath.relpath(to, home)
            stem, ext = split_ext(rest)
            return choose(rng, [name, name, name, f"{name}/{stem}", f"{name}/{stem}{OUT_EXT.get(ext, ext)}", f"{name}/sub", f"{name}/{rest}",
                                f"{name}/package.json", f"{name}/features/one", f"{name}/features/one.js", f"{name}/{stem.split('/')[0]}"])
        if r > 0.93:
            return choose(rng, ["#x", "#a/m", "#lib/n.js", "fs", "node:path", "amb", "missing", "./missing.js", "./data.json", "./style.css",
                                "../src/data.json", ".", "..", "./", "/src/m.ts", "", "@s", "u", "wild/x", "./" + posixpath.basename(at)])
        rel = posixpath.relpath(to, posixpath.dirname(at) or ".")
        rel = rel if rel.startswith("..") else "./" + rel
        stem, ext = split_ext(rel)
        forms = [stem, stem, stem + OUT_EXT.get(ext, ext), stem + OUT_EXT.get(ext, ext), stem + OUT_EXT.get(ext, ext), stem + ext, stem + ".js"]
        if posixpath.basename(stem) == "index":
            forms += [posixpath.dirname(stem) or ".", posixpath.dirname(stem) + "/"]
        text = choose(rng, forms)
        return text.replace("Big", "big") if rng.random() < 0.05 else text

    def imports(self, at, js):
        """An import form of another file, and the statements that use it."""
        rng = self.rng
        to = choose(rng, self.paths)
        self.count += 1
        q, spec, names = self.count, self.specifier(at, to), self.names[to]
        name, kind = choose(rng, names) or ("none", "const")
        a = f"i{q}"
        use = [f"export const u{q} = {a};", f"export const u{q} = {a}.{name};", f"let u{q} = {a}; u{q} = 1;", f"{a}.none;", f"{a}();", f"new {a}();",
               f"export const u{q} = () => new {a}();", f"export const u{q} = {{ x: [{a}] }};", f"export function u{q}(p) {{ return {a}(p); }}",
               f"export class u{q} extends {a} {{ m() {{ return {a}; }} }}"]
        if not js:
            use += [f"export const u{q} = null! as {a};", f"export const u{q} = (p: {a}) => [p];", f"export const u{q} = null! as Array<typeof {a}>;",
                    f"export function u{q}<T extends {a}>(p: T) {{ return {{ p, q: {a} }}; }}", f"export abstract class u{q} {{ p = {a}; abstract q: {a}; }}"] * 2
            use += [f"export type U{q} = {a};", f"export type U{q} = typeof {a};", f"export let u{q}: {a};", f"export let u{q}: {a}.{name};",
                    f"export class K{q} extends {a} {{}}", f"export interface J{q} extends {a} {{ z: 1 }}", f"export default {a};"]
        forms = [f"import {{ {name} as {a} }} from \"{spec}\";"] * 6 + [
            f"import {a} from \"{spec}\";", f"import {a} from \"{spec}\";", f"import * as {a} from \"{spec}\";", f"import * as {a} from \"{spec}\";",
            f"import \"{spec}\"; const {a} = 0;", f"export {{ {name} as {a} }} from \"{spec}\";", f"export * from \"{spec}\"; const {a} = 1;",
            f"export * as {a} from \"{spec}\";", f"const {a} = await import(\"{spec}\");", f"const {a} = import(\"{spec}\");",
            f"export {{ default }} from \"{spec}\"; const {a} = 2;", f"export {{ default as {a} }} from \"{spec}\";",
            f"import {a} from \"{spec}\" with {{ type: \"json\" }};"]
        if js:
            forms += [f"const {a} = require(\"{spec}\");", f"const {{ {name}: {a} }} = require(\"{spec}\");", f"const {a} = require(\"{spec}\").{name};",
                      f"/** @type {{import(\"{spec}\").{name}}} */ let {a};", f"/** @import {{ {name} as {a} }} from \"{spec}\" */",
                      f"/** @typedef {{import(\"{spec}\")}} {a} */", f"module.exports = require(\"{spec}\"); let {a};"] * 2
        else:
            forms += [f"import type {{ {name} as {a} }} from \"{spec}\";", f"import {{ type {name} as {a} }} from \"{spec}\";",
                      f"import type * as {a} from \"{spec}\";", f"import type {a} from \"{spec}\";", f"import {a} = require(\"{spec}\");",
                      f"import type {a} = require(\"{spec}\");", f"export import {a} = require(\"{spec}\");", f"export type * from \"{spec}\"; type {a} = 0;",
                      f"export type {{ {name} as {a} }} from \"{spec}\";", f"let {a}: import(\"{spec}\").{name};", f"let {a}: typeof import(\"{spec}\");",
                      f"import type {{ {name} as {a} }} from \"{spec}\" with {{ \"resolution-mode\": \"{choose(rng, ['import', 'require'])}\" }};",
                      f"type {a} = import(\"{spec}\", {{ with: {{ \"resolution-mode\": \"{choose(rng, ['import', 'require'])}\" }} }}).{name};",
                      f"declare module \"{spec}\" {{ interface {name} {{ extra: 1 }} export const extra{q}: 1; }} type {a} = 1;"]
        out = [choose(rng, forms), *([choose(rng, use)] if rng.random() < 0.8 else [])]
        if m := re.search(r"export (?:const|let|function|class|abstract class) (u\d+)", out[-1]):
            names_here = self.names[at]
            names_here.append((m[1], "class" if "class" in m[0] else "const"))  # a later file can import it
        return out

    def export(self, at, name, kind, js, declaration):
        rng = self.rng
        k = rng.randrange(4)
        if js:
            return choose(rng, [f"export const {name} = {k};", f"exports.{name} = {k};", f"module.exports.{name} = {{ a: {k} }};",
                                f"export class {name} {{ a = {k} }}", f"export function {name}(x) {{ return x }}",
                                f"/** @typedef {{{{ a: {k} }}}} {name} */", f"class {name} {{}} module.exports = {{ {name} }};"])
        if kind == "const":
            return f"export {'declare ' if declaration else ''}const {name}: {choose(rng, [k, 'string', '{ a: number }', '() => void'])};" if (
                declaration) else f"export const {name} = {choose(rng, [k, '{ a: 1 }', '() => 1', '[1]', f'{k} as const'])};"
        return {"type": f"export type {name} = {{ a: {k} }};", "interface": f"export interface {name} {{ a: {k} }}",
                "class": f"export {'declare ' if declaration else ''}class {name} {{ a: {k}; private p; }}",
                "function": f"export {'declare ' if declaration else ''}function {name}(x: {k}): {k};" if declaration else
                            f"export function {name}(x: number) {{ return x; }}",
                "enum": f"export {'declare ' if declaration else ''}{choose(rng, ['', 'const '])}enum {name} {{ a = {k}, b }}",
                "namespace": f"export {'declare ' if declaration else ''}namespace {name} {{ const a: {k}; type T = {k}; }}"}[kind]

    def content(self, path):
        rng = self.rng
        ext = split_ext(path)[1]
        js, declaration = "ts" not in ext, ".d." in ext
        out = [self.export(path, n, k, js, declaration) for n, k in self.names[path]]
        for _ in range(rng.choice([0, 1, 1, 2, 3, 4])):
            out += self.imports(path, js)
        r = rng.random()
        if r < 0.2:
            out.append(choose(rng, ["export default 1;", "export default class D { d = 1 }", "export default function () {}", "export { d as default }; const d = 1;"])
                       if not declaration else "declare const d: { d: 1 }; export default d;")
        elif r < 0.3 and not js:
            out = [x for x in out if not x.startswith("export") or " from " in x] if rng.random() < 0.7 else out
            out.append(choose(rng, ["export = z; declare const z: { a: 1 };", "export = z; declare namespace z { const a: 1; type T = 1; }",
                                    "export = z; declare class z { a: 1 }", "export = 1;" if not declaration else "export = z; declare let z: any;"]))
        elif r < 0.33 and declaration:
            out.append("export as namespace Umd;")
        elif r < 0.4:
            out.append(choose(rng, ["declare module \"amb\" { export const a: 1; }", "declare module \"wild/*\" { const v: string; export default v; }",
                                    "declare global { interface Glob { a: 1 } var glob: Glob; }", "declare module \"*.css\";",
                                    "declare module \"p\" { export const more: 1; }"]) if not js else "module.exports = { a: 1, b() {} };")
        if rng.random() < 0.08:
            out.insert(0, choose(rng, ["/// <reference types=\"u\" />", "/// <reference types=\"p\" />", "/// <reference path=\"./m.ts\" />",
                                       "/// <reference types=\"q\" resolution-mode=\"require\" />", "/// <reference lib=\"es2020\" />",
                                       "/// <reference path=\"../lib/n.d.ts\" preserve=\"true\" />", "/// <reference no-default-lib=\"true\"/>"]))
        if rng.random() < 0.5:
            rng.shuffle(out)
        return "\n".join(out) + "\n"

    def options(self):
        rng = self.rng
        o = {"lib": ["esnext"], "target": choose(rng, ["esnext", "es2022", "es2020"]), "strict": rng.random() < 0.7}
        module = weighted(rng, [("nodenext", 5), ("node16", 2), ("node20", 1), ("node18", 1), ("esnext", 4), ("commonjs", 3), ("preserve", 2)])
        o["module"] = module
        if not module.startswith("node"):
            o["moduleResolution"] = "bundler"
        for name, share in (("allowJs", .6), ("checkJs", .3), ("resolveJsonModule", .4), ("esModuleInterop", .3), ("isolatedModules", .15),
                            ("verbatimModuleSyntax", .15), ("allowArbitraryExtensions", .15), ("preserveSymlinks", .1), ("skipLibCheck", .3),
                            ("forceConsistentCasingInFileNames", .1), ("noUncheckedSideEffectImports", .15), ("allowUmdGlobalAccess", .05),
                            ("resolvePackageJsonExports", .05), ("resolvePackageJsonImports", .05), ("noResolve", .02),
                            ("rewriteRelativeImportExtensions", .1), ("deduplicatePackages", .1), ("libReplacement", .15), ("importHelpers", .1),
                            ("experimentalDecorators", .05)):
            if rng.random() < share:
                o[name] = rng.random() < 0.9 if name not in ("resolvePackageJsonExports", "resolvePackageJsonImports", "esModuleInterop",
                                                              "deduplicatePackages") else name == "esModuleInterop"
        if o.get("checkJs"):
            o["allowJs"] = True
        if module.startswith("node"):
            o.pop("resolvePackageJsonExports", None), o.pop("resolvePackageJsonImports", None)
        if rng.random() < 0.2:
            o["paths"] = {choose(rng, ["p", "@/*", "*", "q/*", "lib/*", "missing"]): rng.sample(
                ["./src/*", "./lib/*", "./packages/*", "./src/m.ts", "./node_modules/p", "./src/a/index"], rng.randint(1, 2)) for _ in range(rng.randint(1, 2))}
        if rng.random() < 0.08:
            o["rootDirs"] = ["./src", "./lib"]
        if rng.random() < 0.2:
            o["types"] = rng.sample(["u", "p", "*", "q", "@s/r", "none", "amb"], rng.randint(0, 2))
        if rng.random() < 0.1:
            o["typeRoots"] = rng.sample(["./types", "./node_modules/@types", "./packages"], rng.randint(1, 2))
        if rng.random() < 0.15:
            o["customConditions"] = ["custom"]
        if rng.random() < 0.05:
            o["moduleSuffixes"] = [".ios", ""]
        if rng.random() < 0.1:
            o["moduleDetection"] = choose(rng, ["force", "auto", "legacy"])
        if rng.random() < 0.1:
            o["maxNodeModuleJsDepth"] = rng.randint(0, 3)
        return o


# ---------------------------------------------------------------------------------------------------------------
# Config files and command lines

CONFIG_FLAGS = """allowJs checkJs strict noImplicitAny strictNullChecks declaration declarationMap sourceMap inlineSourceMap inlineSources composite incremental
noEmit emitDeclarationOnly noEmitOnError noCheck skipLibCheck resolveJsonModule esModuleInterop isolatedModules isolatedDeclarations verbatimModuleSyntax
removeComments importHelpers listFiles listEmittedFiles preserveConstEnums allowImportingTsExtensions rewriteRelativeImportExtensions noResolve
allowArbitraryExtensions preserveSymlinks forceConsistentCasingInFileNames emitDecoratorMetadata experimentalDecorators noUnusedLocals pretty
exactOptionalPropertyTypes strictPropertyInitialization downlevelIteration alwaysStrict stripInternal emitBOM noLib resolvePackageJsonExports
allowSyntheticDefaultImports libReplacement disableSourceOfProjectReferenceRedirect disableSolutionSearching deduplicatePackages explainFiles""".split()
CONFIG_VALUES = {
    "target": "es2022 ESNext es5 es3 es6 es2015 es2025 latest".split(), "module": "nodenext NodeNext esnext commonjs amd node16 preserve none es6 system".split(),
    "moduleResolution": "bundler nodenext node node10 classic Bundler node16".split(), "jsx": "react react-jsx preserve React none".split(),
    "newLine": ["lf", "crlf", "LF", "cr"], "moduleDetection": ["force", "auto", "legacy", "x"], "jsxImportSource": ["preact", ""], "jsxFactory": ["h", "a.b", "1x"],
    "outDir": ["out", "./out", "./", ".", "src", "../out", "${configDir}/out", "./out/", "/", "lib"], "rootDir": ["src", ".", "./src/", "lib", "${configDir}", ".."],
    "declarationDir": ["types", "./out/types", "out"], "tsBuildInfoFile": ["info", "./out/x.tsbuildinfo", "${configDir}/i.tsbuildinfo"],
    "baseUrl": [".", "src"], "outFile": ["all.js"], "sourceRoot": ["/x", "https://x.dev/"], "mapRoot": ["maps", "/m"], "ignoreDeprecations": ["5.0", "6.0", "7"],
    "maxNodeModuleJsDepth": [0, 2, -1], "locale": ["de", "ja-JP", "xx"], "reactNamespace": ["R"], "checkers": [1, 3], "charset": ["utf8"],
    "lib": [["esnext"], ["es2020", "DOM"], ["es5", "bad"], ["lib.es5.d.ts"], [], ["esnext.disposable", "ES2015.Iterable"]], "types": [[], ["p"], ["*"], ["missing"], ["./src/a"]],
    "typeRoots": [["types"], ["./node_modules/@types", "${configDir}/t"], []], "rootDirs": [["src", "lib"], ["."]], "moduleSuffixes": [[".x", ""], [""]],
    "customConditions": [["custom"], []], "paths": [{"@/*": ["./src/*"]}, {"*": ["${configDir}/lib/*"]}, {"a": []}, {"a*b*": ["./*"], "b": ["*/*"]}, {"a": ["src/a"]}, {"c": "x"}, {}],
    "plugins": [[{"name": "x"}], [1]], "unknownOption": [1], "Strict": [True], "sourcemap": [True], "noImplicitany": [True], "keyofStringsOnly": [True],
    "importsNotUsedAsValues": ["error"], "preserveWatchOutput": [True], "traceResolution": [True], "extendedDiagnostics": [False]}
CONFIG_WRONG = [1, "x", True, False, None, [], {}, "", ["a", 1, None], -1.5, "true", [None], {"a": 1}, ["src", ""], 1e99]
CONFIG_GLOBS = """src src/ ./src src/** src/**/* **/* **/*.ts src/*.ts * ** **/** src/?.ts **/a* **/.* .hid/** lib test/**/*.ts src/../lib ${configDir}/src ${configDir}/**/*
src/**/ src//a SRC src/a.ts src/a.js **/*.js **/*.json src/*.json **/*.d.ts node_modules node_modules/p **/node_modules/p/* src/**/../x ../p/src /src **/x/**/y/** dist out
!src [ab].ts src/{a,b}.ts src/a* src/*/ *.min.js **/*.min.js . .. ./ ./* src/. *.* src/*.*.ts **/*.tsx **/a/** a.ts b src/a src/[ **/[a] ./**/*.mts src/a/*/b.ts""".split()
CONFIG_NAMES = """a.ts b.ts c.ts a.tsx a.js b.js b.jsx c.d.ts a.d.ts m.mts m.cts m.mjs m.d.mts x.json a.min.js A.ts a.b.ts a.b.d.ts index.ts index.js t.test.ts .h.ts noext
a.d.json.ts x.jsonc tsconfig.ts e\u0301.ts \u00e9.ts src.ts a.ts.map s\u0070ace\u00a0.ts a.TS package.ts""".split()
CONFIG_DIRS = ["", "", "src", "src", "src", "src/a", "src/a/b", "lib", "test", ".hid", "src/.hid", "node_modules/p", "node_modules/@types/u", "src/node_modules/q", "dist", "out", "bower_components"]


class Configs:
    """A small program with its own config files (extends, include patterns, references, wrong values) and its own command line."""

    def __init__(self, rng, build):
        self.rng, self.files, self.links = rng, {}, {}
        for _ in range(weighted(rng, [(0, 1), (2, 6), (4, 6), (8, 4), (14, 1)])):
            name = posixpath.join(choose(rng, CONFIG_DIRS), choose(rng, CONFIG_NAMES).encode().decode("unicode_escape"))
            self.files[name] = self.source(name)
        self.configs = []
        if build or rng.random() < 0.15:
            homes = rng.sample(["packages/x", "packages/y", "packages/z", "src", "lib"], rng.randint(1, 3))
            for home in homes:
                for name in rng.sample(["index.ts", "a.ts", "src/b.ts", "x.json", "c.d.ts"], rng.randint(1, 3)):
                    self.files[f"{home}/{name}"] = self.source(f"{home}/{name}", homes)
                self.config(f"{home}/tsconfig.json", 1, homes, composite=posixpath.basename(home))
            if rng.random() < 0.3:
                self.links = {f"node_modules/{posixpath.basename(h)}": h for h in homes}
            self.config("tsconfig.json", 1, homes, solution=True)
        else:
            self.config("tsconfig.json", 2, [])
        if rng.random() < 0.06:
            self.links[choose(rng, ["src/link", "link", "lib/up", "src/a/loop"])] = choose(rng, ["lib", "src", "test", "."])
        if rng.random() < 0.25:
            self.files["package.json"] = json.dumps({"name": "root", "type": choose(rng, ["module", "commonjs"])})
        if rng.random() < 0.15:
            self.files["node_modules/p/package.json"] = json.dumps({"name": "p", "types": "./c.d.ts", **({"tsconfig": "./base.json"} if rng.random() < 0.5 else {}),
                                                                    **({"exports": {"./*": "./*", ".": "./base.json"}} if rng.random() < 0.3 else {})})

    def source(self, name, homes=()):
        rng = self.rng
        if name.endswith((".json", ".jsonc", ".map")):
            return choose(rng, ['{ "a": 1 }', '{ "a": 1, }', "[1]", "", "{ // c\n}"])
        if ".d." in name:
            return "export declare const d: 1;\n"
        out = [f"export const v{rng.randrange(5)} = {rng.randrange(9)};"]
        if rng.random() < 0.3:
            out.append(choose(rng, ["let bad: string = 1;", "let x = ;", "missing;", "export const f = (p) => p;", "export default class { x; }"]))
        if rng.random() < 0.35:
            to = choose(rng, [n for n in self.files if n != name]) or name
            stem = re.sub(r"(?:\.d)?\.[cm]?[jt]sx?$", "", posixpath.relpath(to, posixpath.dirname(name) or "."))
            stem = stem if stem.startswith(".") else "./" + stem
            out.append(f'import * as i from "{stem}{choose(rng, ["", "", ".js"])}"; i;')
        if homes and rng.random() < 0.6:
            home = choose(rng, sorted(homes))
            out.append(f'export * from "{choose(rng, [posixpath.basename(home), posixpath.relpath(home, posixpath.dirname(name)) + choose(rng, ["", "/a", "/index.js", "/src/b"])])}";')
        rng.shuffle(out)
        text = "\n".join(out) + "\n"
        return text if rng.random() < 0.95 else self.encoded(text)

    def encoded(self, text):
        """The text with a byte order mark, in UTF-16, or with bytes that are no text."""
        rng = self.rng
        data = choose(rng, [b"\xef\xbb\xbf" + encode(text), b"\xff\xfe" + text.encode("utf-16-le", "surrogatepass"), b"\xfe\xff" + text.encode("utf-16-be", "surrogatepass"), b"\xff\xfe" + encode(text),
                            text.encode("utf-16-le", "surrogatepass"), encode(text) + b"\xff// \xe2\x82 \x80\n", b"\xef\xbb\xbf", b"\xff\xfe", b"\xfe", encode(text) + b"\0", encode(text)[:-1] + b"\r"])
        return data.decode("utf-8", "surrogateescape")

    def options(self, composite=""):
        rng, o = self.rng, {"lib": ["es5"], "types": []} if self.rng.random() < 0.8 else {}
        if composite and rng.random() < 0.9:
            o.update(composite=True, **({"outDir": choose(rng, ["dist", "out", f"../../out/{composite}"])} if rng.random() < 0.7 else {}))
        for name in rng.sample(CONFIG_FLAGS, rng.choice([0, 1, 1, 2, 3, 5])):
            o[name] = choose(rng, CONFIG_WRONG) if rng.random() < 0.08 else rng.random() < 0.8
        for name in rng.sample(sorted(CONFIG_VALUES), rng.choice([0, 1, 1, 2, 3])):
            o[name] = choose(rng, CONFIG_WRONG) if rng.random() < 0.12 else choose(rng, CONFIG_VALUES[name])
        return o

    def config(self, name, depth, homes, composite="", solution=False):
        """Adds a config file, and the files that it extends."""
        if name in self.configs:
            return
        self.configs.append(name)
        rng, here, c = self.rng, posixpath.dirname(name), []
        some = lambda items: rng.sample(items, min(len(items), rng.choice([1, 1, 2, 3])))
        if depth and rng.random() < 0.35:
            to, bases = some(["./base.json", "./base", "./cfg/b.json", "p", "p/base.json", "@s/c/tsconfig.json", "../base.json", "./tsconfig.json", "./none.json", "", "p/cfg",
                              "/base.json", ".", "./cfg"]), []
            for spec in to:
                file = posixpath.join(here, spec) if spec.startswith(".") else "node_modules/" + spec
                file = posixpath.normpath(file + ("" if file.endswith(".json") else choose(rng, [".json", "/tsconfig.json", "/base.json"])))
                if spec and not file.startswith("..") and rng.random() < 0.9:
                    self.config(file, depth - 1, [])
                bases.append(spec)
            c.append(("extends", bases[0] if len(bases) == 1 and rng.random() < 0.8 else bases))
        if rng.random() < 0.85 or composite:
            c.append(("compilerOptions", self.options(composite)))
        code = sorted(self.files)
        if rng.random() < (0.7 if solution else 0.25):
            files = [posixpath.relpath(n, here or ".") for n in some(code)] if code and rng.random() < 0.9 else ["none.ts"]
            c.append(("files", [] if solution and rng.random() < 0.7 else files + ([files[0]] if rng.random() < 0.1 else [])))
        for key, share in (("include", 0.1 if solution or composite else 0.55), ("exclude", 0.3)):
            if rng.random() < share:
                c.append((key, some(CONFIG_GLOBS) if rng.random() < 0.95 else []))
        if homes and (solution or rng.random() < 0.6):
            refs = [posixpath.relpath(h, here or ".") + choose(rng, ["", "", "/tsconfig.json", "/"]) for h in homes if solution or rng.random() < 0.5]
            c.append(("references", [{"path": choose(rng, ["./", ""]) + r, **({"circular": True} if rng.random() < 0.05 else {})} for r in refs]))
        for key, value, share in (("compileOnSave", True, .03), ("typeAcquisition", {"enable": True, "include": ["x"], "bad": 1}, .03), ("watchOptions", {"watchFile": "x"}, .03),
                                  ("$schema", "https://x", .05), ("excludes", ["x"], .03), ("strict", True, .03), ("references", [{"path": "./none"}], .03), ("display", "D", .03)):
            if rng.random() < share:
                c.append((key, value))
        if rng.random() < 0.07 and c:
            k = rng.randrange(len(c))
            c[k] = (c[k][0], choose(rng, CONFIG_WRONG))
        rng.shuffle(c)
        text = "{" + ",".join(f"\n  {json.dumps(k)}: {json.dumps(v)}" for k, v in c) + "\n}\n"
        if rng.random() < 0.3:
            text = "{" + ",".join(f"\n  {json.dumps(k)}: {json.dumps(v, indent=2)}" for k, v in c) + "\n}\n"
        while rng.random() < 0.2:
            text = self.noise(text)
        self.files[name] = text

    def noise(self, text):
        """A comment, or an error in the JSON text."""
        rng = self.rng
        r = rng.random()
        if r < 0.06:
            return choose(rng, ["", "{", "[]", "null", "1", '"x"', "{}{}", "// only\n", "[{}]", "{} x"])
        if r < 0.12:
            return self.encoded(text)
        at = choose(rng, [m.start() for m in re.finditer(r'[{}\[\],:"]', text)]) or 0
        if r < 0.45:
            return text[:at] + choose(rng, ["/* c */", " // c\n", "/** @x */\n", "\n\n", "\r\n", "\t"]) + text[at:]
        if r < 0.6:
            return text[:at] + text[at + 1:]
        if r < 0.75:
            return re.sub(r"(?<=[^\s{\[,])(?=\s*[}\]])", ",", text, count=rng.randint(1, 3))
        if r < 0.85:
            return text[:at] + choose(rng, [",", "'x'", "x", "1", "}", "{", ": 1", "`t`", "-1", "+", "\\", "\u2028"]) + text[at:]
        if r < 0.93:
            line = choose(rng, text.split("\n"))
            return text.replace(line, line.rstrip(",") + ",\n" + line, 1)
        return text.replace('"', "'", 2)

    def args(self, build):
        """The words after `tsc`. Not one that never ends (--watch) or has a random output (a profile)."""
        rng, out = self.rng, []
        if build:
            words = ["--verbose", "--dry", "--force", "--clean", "--stopBuildOnErrors", "--builders", "-v", "-d", "-f", "--listEmittedFiles", "--explainFiles", "--noEmit",
                     "--declaration", "--incremental", "--pretty", "--quiet", "--listFiles", "--noCheck", "--emitDeclarationOnly", "--strict", "--showConfig", "--sourceMap"]
            out = [w for w, share in ((w, .35 if k == 0 else .08 if k < 5 else .03) for k, w in enumerate(words)) if rng.random() < share]
            if rng.random() < 0.08:
                out.append(choose(rng, ["packages/x", "packages/y/tsconfig.json", "missing", "src", "--bad"]))
            return out
        r = rng.random()
        if r < 0.75:
            out = ["-p", "."]
        elif r < 0.92:
            out = [choose(rng, ["-p", "--project", "-P"]), choose(rng, [*self.configs, "src", "none", "tsconfig", "./tsconfig.json", "packages/x"])]
        elif r < 0.97:
            out = [n for n in rng.sample(sorted(self.files), min(len(self.files), rng.randint(1, 3))) if not re.search(r"\s", n)]
            out += ["--ignoreConfig"] if rng.random() < 0.7 else []
        r = rng.random()
        if r < 0.3:
            out.append("--showConfig")
        elif r < 0.6:
            out.append(choose(rng, ["--listFilesOnly", "--listFiles", "--explainFiles"]))
        elif r < 0.62:
            out.append(choose(rng, ["--init", "--help", "--all", "-h", "--version", "-v", "-?", "--build"]))
        for _ in range(rng.choice([0, 0, 0, 1, 1, 2])):
            r = rng.random()
            if r < 0.5:
                name = choose(rng, CONFIG_FLAGS)
                out += [choose(rng, ["--", "--", "--", "-"]) + (name.lower() if rng.random() < 0.2 else name)]
                out += [choose(rng, ["true", "false", "null", "False", "1"])] if rng.random() < 0.35 else []
            elif r < 0.95:
                name = choose(rng, sorted(CONFIG_VALUES))
                value = choose(rng, CONFIG_VALUES[name])
                value = ",".join(value) if isinstance(value, list) and all(isinstance(x, str) for x in value) else value if isinstance(value, (str, int)) else "x"
                out += ["--" + name, *([str(value)] if value != "" and rng.random() < 0.93 else [])]
            else:
                out.append(choose(rng, ["--bad", "-", "--", "@args.txt", "@none", "--traceResolution", "x.ts", "--target=es5", "-t", "es2020", "-m", "--strict=true", "null"]))
        if "@args.txt" in out:
            self.files["args.txt"] = choose(rng, ["--strict\n--target es2020", '"--outDir" "a b" --noEmit', "--noEmit -p .", '"x', "@args.txt", ""])
        return ["raw", *out]


# Edits (kind `edits`): small files that use each other, and an edit between two incremental runs. {k} is the number of the
# file, {o} the number of another one, {v} a value, {t} a type, {i} a number.

EDIT_VALUES = ["1", "2", '"s"', '"r"', "true", "[1]", "{{ p: 1 }}", '{{ p: "s" }}', "() => 1", "(x: string) => x", "null!", "a{o}", "a{o}", "f{o}", "C{o}", "E{o}.A",
               "CE{o}.A", "new C{o}()", "f{o}(1)", "gv", "gs", "GE.A", "class {{ q = 1 }}", "Symbol()"]
EDIT_TYPES = ["1", "2", "string", "number", '"s" | 1', "{{ p: number }}", "() => number", "any", "T{o}", "T{o}", "I{o}", "I{o}", "typeof a{o}", "keyof I{o}", "E{o}", "CE{o}",
              "C{o}", 'I{o}["p"]', 'import("{path}").T{o}', "G", "GE", "GT", "typeof gv", "Partial<I{o}>", "T{k}[]"]
EDIT_LINES = {  # by the kind of file: a share and a line
    "module": """5 export const a{k} = {v};
2 export let a{k}: {t} = {v};
3 export type T{k} = {t};
4 export interface I{k} {{ p: {t}; q?: {t} }}
1 export interface I{k} extends I{o} {{ z: {t} }}
2 export enum E{k} {{ A = {i}, B }}
3 export const enum CE{k} {{ A = {i}, B = {i} }}
3 export class C{k} {{ p = {v}; m(x: {t}) {{ return {v}; }} private r = {v}; }}
2 export class C{k} extends C{o} {{ q = {v}; }}
3 export function f{k}(x: {t}) {{ return {v}; }}
2 export function f{k}<T>(x: T, y?: {t}) {{ return {{ x, y }}; }}
2 export default {v};
1 export default class {{ p = {v}; }}
1 export namespace N{k} {{ export const n = {v}; export const enum NE {{ A = {i} }} }}
3 export {{ a{o} as b{k}, T{o} as U{k} }} from "{path}";
2 export {{ CE{o} as CE{k} }} from "{path}";
4 export * from "{path}";
2 export * as ns{k} from "{path}";
2 import * as S{k} from "{path}"; export const s{k} = S{k}.a{o};
1 import d{k} from "{path}"; export const e{k} = d{k};
1 import r{k} = require("{path}"); export const h{k} = r{k};
1 export const y{k} = import("{path}");
3 const bad{k}: string = a{o};
2 let bad{k}: I{o} = {{ p: {v} }};
2 export const c{k} = CE{o}.A;
1 declare global {{ interface G {{ g{k}: {t} }} }}
1 declare global {{ const enum GE {{ A = {i} }} }}
1 declare global {{ var gv: {t}; }}
2 declare module "{path}" {{ interface I{o} {{ z{k}: {t} }} }}
1 declare module "amb" {{ interface Q {{ z{k}: {t} }} }}
2 import {{ q, Q }} from "amb"; export const am{k} = q; export type AM{k} = Q;
1 import {{ pk }} from "pk"; export const p{k} = pk;
1 import j{k} from "./j.json"; export const j{k}2 = j{k};
1 // note {i}
1 let unused{k} = {v};""",
    "script": """3 interface G {{ s{k}: {t} }}
2 const enum GE {{ A = {i} }}
3 var gs = {v};
2 declare var gv: {t};
2 type GT = {t};
2 function gf{k}(x: {t}) {{ return {v}; }}
2 const sbad{k}: string = gv;
1 namespace GN {{ export const z{k} = {v}; }}
1 // note {i}""",
    "global": """3 interface G {{ d{k}: {t} }}
2 declare var gv: {t};
2 declare const enum GE {{ A = {i} }}
2 type GT = {t};
4 declare module "amb" {{ export const q: {t}; export interface Q {{ p: {t} }} }}
2 declare module "Map" {{ export const q: {t}; }}
1 declare module "*.x" {{ const x: {t}; export default x; }}
1 /// <reference types="pk" />""",
    "types": """4 export declare const a{k}: {t};
3 export type T{k} = {t};
3 export interface I{k} {{ p: {t} }}
2 export declare const enum CE{k} {{ A = {i} }}
2 export declare class C{k} {{ p: {t}; private r; }}
2 export * from "{path}";
2 export {{ a{o} as b{k} }} from "{path}";
1 declare global {{ interface G {{ g{k}: {t} }} }}""",
    "js": """3 exports.a{k} = {v};
2 module.exports = {{ a{k}: {v}, b: {v} }};
2 const y{k} = require("{path}"); exports.z{k} = y{k}.a{o};
3 export const a{k} = {v};
2 /** @typedef {{{t}}} T{k} */
2 /** @param {{{t}}} x */ export function f{k}(x) {{ return {v}; }}
1 export class C{k} {{ constructor() {{ this.p = {v}; }} }}""",
}
EDIT_LINES = {k: [(x.split(" ", 1)[1], int(x.split(" ", 1)[0])) for x in v.split("\n")] for k, v in EDIT_LINES.items()}
EDIT_NAME = re.compile(r"(?<![\w.])(CE|[aTIECf])(\d+)\b")
EDIT_EXT = {"module": ".ts", "script": ".ts", "global": ".d.ts", "types": ".d.ts", "js": ".js"}


class Edits:
    def __init__(self, rng, parts):
        self.rng, self.parts = rng, parts  # parts: the directories of the projects
        n = rng.randint(2, 9)
        self.kinds = [weighted(rng, [("module", 14), ("script", 2), ("global", 2), ("types", 2), ("js", 1)]) for _ in range(n)]
        self.dirs = [choose(rng, parts) for _ in range(n)]
        self.lines = [[self.line(k) for _ in range(rng.choice([1, 2, 2, 3, 4, 6]))] for k in range(n)]
        self.files = {self.name(k): self.text(k) for k in range(n)}
        self.files["node_modules/pk/index.d.ts"] = "export declare const pk: 1;\ndeclare global { var gp: string; }\n"
        for d in set(self.dirs):
            self.files[d + "j.json"] = '{ "p": 1 }\n'

    def name(self, k):
        return f"{self.dirs[k]}m{k}{EDIT_EXT[self.kinds[k]]}"

    def path(self, k, o):
        path = posixpath.relpath(f"/{self.dirs[o]}m{o}", f"/{self.dirs[k]}")
        return path if path.startswith(".") else "./" + path

    def line(self, k, form=None):
        rng = self.rng
        before = [o for o in range(len(self.kinds)) if self.dirs[o] <= self.dirs[k]]  # the projects that this one refers to
        o = choose(rng, before) if rng.random() < 0.97 else rng.randrange(len(self.kinds))
        form = form or weighted(rng, EDIT_LINES[self.kinds[k]])
        at = {"k": k, "o": o, "path": self.path(k, o)}
        text = re.sub(r"(?<!\{)\{([vti])\}(?!\})|(?<=\{\{)\{([vti])\}(?=\}\})", lambda m: {"v": lambda: choose(rng, EDIT_VALUES), "t": lambda: choose(rng, EDIT_TYPES),
                      "i": lambda: str(rng.randint(1, 4))}[m[1] or m[2]](), form)
        return form, text.format(**at)

    def text(self, k):
        lines, names = [t for _, t in self.lines[k]], collections.defaultdict(set)
        if self.kinds[k] in ("module", "types", "js"):
            for t in lines:
                for name, o in EDIT_NAME.findall(t) if not re.search(r"\bfrom\b.*;$", t) or "import" in t else ():
                    if int(o) != k and int(o) < len(self.kinds):
                        names[int(o)].add(name + o)
        head = [f'import {"type " if self.rng.random() < 0.1 else ""}{{ {", ".join(sorted(v))} }} from "{self.path(k, o)}";' for o, v in sorted(names.items())]
        if self.kinds[k] in ("module", "types") and not head and not any(re.match(r"import|export", t) for t in lines):
            lines.append("export {};")
        return "\n".join(head + lines) + "\n"

    def edit(self):
        """The second state: {name: text} of the changed files."""
        rng, new = self.rng, {}
        for k in rng.sample(range(len(self.kinds)), min(len(self.kinds), rng.choice([0, 1, 1, 1, 2, 2, 3]))):
            r, lines, old = rng.random(), self.lines[k], self.name(k)
            i = rng.randrange(len(lines))
            if r < 0.45:
                lines[i] = self.line(k, lines[i][0])
            elif r < 0.6:
                lines.insert(i, self.line(k))
            elif r < 0.7:
                del lines[i]
            elif r < 0.76:
                lines.insert(0, ("", choose(rng, ["", "// note", "/** doc */"])))
            elif r < 0.8:
                lines.append(("", choose(rng, ["import", "export const = 1;", "let", "@"])))
            elif r < 0.84:
                self.kinds[k] = choose(rng, sorted(EDIT_LINES))
                self.lines[k] = [self.line(k) for _ in lines]
            elif r < 0.88:
                new[old] = GONE
                continue
            elif r < 0.92:
                self.kinds.append(weighted(rng, [("module", 3), ("script", 1), ("global", 1), ("types", 1)]))
                self.dirs.append(choose(rng, self.parts))
                self.lines.append([self.line(len(self.kinds) - 1) for _ in range(2)])
                new[self.name(len(self.kinds) - 1)] = self.text(len(self.kinds) - 1)
            else:
                new[self.dirs[k] + "j.json"] = choose(rng, ['{ "p": "s" }\n', '{ "p": 2 }\n', "{"])
            if self.name(k) != old:
                new[old] = GONE
            new[self.name(k)] = self.text(k)
        if rng.random() < 0.05:
            new["node_modules/pk/index.d.ts"] = "export declare const pk: string;\n"
        return {n: t for n, t in new.items() if t != self.files.get(n)}


def edit_options(rng, build):
    o = {"module": choose(rng, ["esnext", "esnext", "preserve", "commonjs", "nodenext"]), "target": choose(rng, TARGETS), "lib": ["es2015"], "types": [], "strict": rng.random() < 0.8}
    if o["module"] != "nodenext":
        o["moduleResolution"] = "bundler"
    for name, share in {"declaration": 0.6, "declarationMap": 0.2, "sourceMap": 0.15, "isolatedModules": 0.2, "assumeChangesOnlyAffectDirectDependencies": 0.12,
                        "skipLibCheck": 0.4, "skipDefaultLibCheck": 0.1, "noEmitOnError": 0.15, "allowJs": 0.4, "checkJs": 0.1, "resolveJsonModule": 0.5,
                        "noUnusedLocals": 0.2, "noCheck": 0.05, "verbatimModuleSyntax": 0.05, "preserveConstEnums": 0.1, "emitDeclarationOnly": 0.07,
                        "esModuleInterop": 0.2, "removeComments": 0.1, "stripInternal": 0.05, "allowUnreachableCode": 0.1}.items():
        if rng.random() < share:
            o[name] = True
    if not o.get("declaration"):
        o.pop("declarationMap", None), o.pop("emitDeclarationOnly", None)
    if rng.random() < 0.3 and not build:
        o["noEmit"] = True
    o["composite" if rng.random() < (0.7 if build else 0.15) else "incremental"] = True
    return o


# ---------------------------------------------------------------------------------------------------------------
# Long lists. Tables, unions and sorts of the compiler change their method with the size.

SIZES = [3, 5, 8, 9, 10, 11, 15, 16, 17, 20, 25, 26, 31, 32, 33, 40, 50, 63, 64, 65, 80, 100, 128, 130, 200, 257, 300, 520, 1100]


# Names that are the same key, or nearly the same: the binder, the checker and the printer each have a rule of their own for them.
NAME_GROUPS = [g.split() for g in (
    '1 "1" [1] [+1] 0x1 1.0 1e0 "+1" "1.0" 1n [1n] [n] ["1"] 0b1 "0x1" [E0.A] ["+1"] "01" [(1)]',
    '"-1" [-1] ["-1"] [-1.0] "-1.0" [m] [E0.C] [-(1)] 1 [+1]',
    '0 "0" [-0] [+0] "-0" "+0" ["-0"] 0.0 "" [""] [``] 0e0',
    'a "a" ["a"] [`a`] [s] \\u0061 "\\u0061" "\\x61" __a "__a" _a #a [E0.B] ["a"_as_const] \'a\' \\u{61}',
    '__proto__ "__proto__" ["__proto__"] ___proto__ "___proto__" [`__proto__`]',
    'constructor "constructor" ["constructor"] prototype "prototype" #constructor name length "name" caller toString hasOwnProperty',
    '1e21 1000000000000000000000 "1e+21" "1e21" [1e21] [+1e21] 1e-7 0.0000001 "1e-7" 9007199254740993 9007199254740992',
    '0.1 .1 "0.1" ".1" [0.1] [+.1] 1_0 10 "10" "1_0" 0o12 0xA',
    'Infinity "Infinity" [Infinity] [-Infinity] NaN "NaN" [NaN] 1e999 "-Infinity" [+Infinity] undefined "undefined"',
    '[u] [Symbol.iterator] [Symbol.toStringTag] "__@iterator" "Symbol.iterator" [w] [Symbol["iterator"]] "__@u" __computed',
    'default "default" class "class" get set static async await readonly declare accessor abstract public in out const function new "new"',
    'this any typeof import export enum yield let of type satisfies as is asserts infer keyof unique override private interface namespace',
    'module global require object string number symbol bigint never unknown void null true "true" "null" [null] [true] [undefined]',
    '"\\ud800" "\\udc00" "\\ud83d\\ude00" "😀" "\\u{1f600}" é "é" "e\\u0301" ["😀"] "\\ud83d" "a-b" "\\n" "\\0" "\'" \'"\'',
    '[v] [str] [num] ["a"+"b"] [`${s}`] [`x${str}`] [E0["B"]] [("a")] [f0()] [s_as_any] [str!] [a0.b] [a0["b"]] [a0?.b]')]
NAME_VALUES = ["1", '"s"', "true", "null", "{ q: 1 }", "[1]", "() => 1", "(p) => p", "class { }", "undefined", "s", "x0", "-1", "1n", "this"]
NAME_TYPES = ["1", "string", "number", "() => void", "(p: string) => number", "any", "this", '"s" | 1', "unique symbol", "{ q: 1 }", "undefined"]


def names_module(rng, js=False):
    """One module: members whose names are nearly the same, in all things that have members, and uses of them."""
    group = choose(rng, NAME_GROUPS) if rng.random() < 0.8 else [n for g in NAME_GROUPS for n in g]
    names = [choose(rng, group).replace("_as_any", "" if js else " as any").replace("_as_const", "" if js else " as const") for _ in range(rng.choice([2, 2, 3, 3, 4, 6]))]
    for other in rng.sample(["b", "zz", "1", '"c"'], rng.choice([0, 1, 1, 2])):
        names.insert(rng.randrange(len(names) + 1), other)
    value, typ = (lambda: choose(rng, NAME_VALUES)), (lambda: choose(rng, NAME_TYPES))
    mod = lambda ms: choose(rng, ms) + " " if rng.random() < 0.12 else ""
    at = lambda n: n if n[0] == "[" else "." + n if re.match(r"[\w#\\$]|[^\x00-\x7f]", n) and not n[0].isdigit() else f"[{n}]"

    def literal(n):
        m = mod(["default", "export", "static", "async", "readonly", "*", "get", "public", "const", "abstract"])
        return m + rng.choice([f"{n}: {value()}"] * 5 + [f"{n}() {{ return {value()}; }}", f"get {n}() {{ return {value()}; }}", f"set {n}(v) {{ }}",
                               n, f"{n}: {value()}, ...x0", f"...{{ {n}: {value()} }}"])

    def member(n):
        m = mod(["static", "readonly", "declare", "abstract", "default", "export", "async", "accessor", "override", "private", "*", "@v"])
        t = "" if js else rng.choice(["", "", f": {typ()}", f"?: {typ()}", f"!: {typ()}"])
        return m + rng.choice([f"{n}{t} = {value()};"] * 3 + [f"{n}{t};", f"{n}() {{ return {value()}; }}", f"get {n}() {{ return {value()}; }}", f"set {n}(v) {{ }}",
                               f"static {n} = {value()};", f"static {n}() {{ return this{at(n)}; }}"])

    def signature(n):
        return mod(["readonly", "static", "default", "export", "public", "get"]) + rng.choice(
            [f"{n}: {typ()};"] * 4 + [f"{n}?: {typ()};", f"{n}(): {typ()};", f"get {n}(): {typ()};", f"set {n}(v: {typ()});", f"{n};"])

    def pattern(n, k):
        return rng.choice([f"{n}: p{k}"] * 4 + [f"{n}: p{k} = {value()}", n, f"{n}: {{ q: p{k} }}"])
    # A comma list has a line for each member, so that the reduction can take it away.
    rows = lambda f, sep=",": (sep + "\n").join(f(n) for n in names)
    types = [f"export interface X {{\n{rows(signature, '')}\n}}\ndeclare let x: X;", f"export type X = {{\n{rows(signature, '')}\n}};\ndeclare const x: X;",
             f"export enum X {{\n{rows(lambda n: n + rng.choice(['', ' = 1', ' = X' + at(n)]))}\n}}\nlet x = X;",
             f"export type X = {{ [K in {' | '.join(n if n[0] != '[' else n[1:-1] for n in names)}]: K }};\ndeclare const x: X;",
             f"export type X = [\n{rows(lambda n: (n if re.match('[a-z_]', n) else 'e') + ': ' + typ())}\n];\ndeclare const x: X;"]
    code = rng.choice([f"export const x = {{\n{rows(literal)}\n}};"] * 4 + [f"export class X {{\n{rows(member, '')}\n}}\nconst x = new X();"] * 2 + [
        f"export function x() {{ }}\n{rows(lambda n: f'x{at(n)} = {value()}', ';')};", f"export const x = {{ }}{'' if js else ' as any'};\nexport const {{\n{rows(lambda n: pattern(n, names.index(n)))},\n...r0 }} = x;",
        *([f"exports{at(n)} = {value()};" for n in names[:1]] + [f"function X() {{\n{rows(lambda n: f'this{at(n)} = {value()}', ';')} }}\nX.prototype{at(names[0])} = function () {{ }};\nexport const x = new X();"] if js else types * 2)])
    n = lambda: choose(rng, names)
    uses = [lambda: f"x{at(n())};", lambda: f"x{at(n())} = {value()};", lambda: f"export const c{rng.randrange(99)} = x{at(n())};", lambda: f"({n().strip('[]')}) in x;",
            lambda: f"export const {{ {n()}: d{rng.randrange(99)}, ...rest{rng.randrange(99)} }} = x;", lambda: f"export const s{rng.randrange(99)} = {{ ...x, {literal(n())} }};",
            lambda: f"({{ {n()}: x0.y }} = x);", lambda: f"delete x{at(n())};", lambda: f"x?.{at(n()).lstrip('.')};", lambda: f"if (x{at(n())}) x{at(n())}; else x{at(n())};"]
    if not js:
        key = lambda: n().strip("[]") or '"a"'
        uses += [lambda: f"let bad{rng.randrange(99)}: {{ nope: 1 }} = x;", lambda: f"export let k{rng.randrange(99)}: keyof typeof x = {key()};", lambda: f"export type T{rng.randrange(99)} = typeof x[{key()}];",
                 lambda: f"let i{rng.randrange(99)}: {{\n{rows(signature, '')}\n}} = {{\n{rows(literal)}\n}};", lambda: f"export type O{rng.randrange(99)} = Omit<typeof x, {key()}>; export type P{rng.randrange(99)} = Pick<typeof x, {key()}>;",
                 lambda: f"export type M{rng.randrange(99)} = {{ [K in keyof typeof x as K extends {key()} ? K : never]: K }};", lambda: f"x.nope;",
                 lambda: f"export class D{rng.randrange(99)} implements Record<{key()}, any> {{\n{member(n())}\n{member(n())}\n}}",
                 lambda: f"declare function f{rng.randrange(99)}<T>(p: {{ {signature(n())} t: T }}): T;", lambda: f"export function g({{ {n()}: p }}: typeof x) {{ return p; }}"]
    lines = [choose(rng, uses)() for _ in range(rng.randint(1, 5))]
    head = 'const s = "a", n = 1, m = -1, u = Symbol(), w = Symbol(); let v, str = "", num = 0, x0 = { y: 1 }, a0 = { b: "a" }; function f0() { return "a"; }' if js else (
        'const s = "a", n = 1, m = -1; declare const u: unique symbol, w: unique symbol, v: any, str: string, num: number, a0: { b: "a" }; declare let x0: { y?: any };'
        ' declare function f0(): "a"; enum E0 { A = 1, B = "a", C = -1 }')
    return "\n".join([head, code, *lines]) + "\n"


JSX_NAMES = ["a", "b", "children", "kids", "key", "ref", "kind", '"a-b"', '"data-x"', "onClick", "render", '"x:y"', "className", "props", "f", "x"]
JSX_TYPES = ["string", "number", "boolean", '"l1" | "l2"', "() => void", "(e: string) => void", "(e: { q: number }) => string", "{ q: 1 }", "JSX.Element", "JSX.Element[]",
             "[JSX.Element, string]", "JSX.Element | string | (JSX.Element | string)[]", "any", "unknown", "never", "1 | 2", "string[]", "undefined", "T", "{}", "null", "typeof F0",
             "(x: string) => JSX.Element", "[]", "readonly [JSX.Element]", "`d${string}`", "keyof JSX.IntrinsicElements"]


def jsx_namespace(rng):
    """The members of the namespace JSX: each one can be away or have an odd form."""
    some = lambda text, chance=0.75: text if rng.random() < chance else ""
    props = lambda: jsx_props(rng, False)
    return "\n".join(x for x in (
        choose(rng, ["interface Element { e: 1 }"] * 4 + ["type Element = any;", "interface Element extends ElementClass { }", ""]),
        some(choose(rng, ["interface ElementClass { render(): any }"] * 3 + ["interface ElementClass { props: any }", "interface ElementClass { }"])),
        some(choose(rng, ["interface ElementAttributesProperty { props: {} }"] * 4 + ["interface ElementAttributesProperty { }", "interface ElementAttributesProperty { props: {}; a: {} }", "interface ElementAttributesProperty { x: {} }"])),
        some(choose(rng, ["interface ElementChildrenAttribute { children: {} }"] * 4 + ["interface ElementChildrenAttribute { kids: {} }", "interface ElementChildrenAttribute { children: {}; kids: {} }", "interface ElementChildrenAttribute { }"])),
        some(choose(rng, ["type LibraryManagedAttributes<C, P> = C extends { defaultProps: infer D } ? Partial<Pick<P, keyof P & keyof D>> & Omit<P, keyof D> : P;",
                          "type LibraryManagedAttributes<C, P> = P & { key?: 1 };", "type LibraryManagedAttributes<C, P> = { [K in keyof P]: P[K] };", "type LibraryManagedAttributes<P> = P;",
                          "type LibraryManagedAttributes<C, P> = C extends { propTypes: infer T; } ? T : P extends { kind: 'a' } ? { a: 1 } : P;"]), 0.5),
        some("interface IntrinsicAttributes { key?: string | number }", 0.6), some("interface IntrinsicClassAttributes<T> { ref?: (x: T) => void }", 0.5),
        some(choose(rng, ["type ElementType = string | ((p: any) => any) | (new (p: any) => any);", "type ElementType = 'div' | ((p: any) => Element);", "type ElementType<P = any> = { [K in keyof IntrinsicElements]: P extends IntrinsicElements[K] ? K : never }[keyof IntrinsicElements] | ((p: P) => any);"]), 0.2),
        some(f"interface IntrinsicElements {{ div: {props()}; a: {props()}; 'my-tag': {props()}; span: any; {some('[k: string]: any;', 0.2)} {some('p: {};')} {some('ns: { b: 1 };')} 'ns:b': {{ b?: 1 }} }}", 0.95)) if x)


def jsx_factories(rng, files, options):
    """The factory, its fragment and its module from options and from comments at the top of a file, with a namespace JSX of its own."""
    space = lambda: "export namespace JSX {\n" + jsx_namespace(rng) + "\n}" if rng.random() < 0.7 else ""
    for name, values in (("jsxFactory", ["h", "h.x", "React.createElement", "React.h", "no.h"]), ("jsxFragmentFactory", ["Frag", "h.Frag", "null", "no"]), ("reactNamespace", ["h", "no"]), ("jsxImportSource", ["y", "react", "no"])):
        if rng.random() < 0.25:
            options[name] = choose(rng, values)
    body = f"export function x(...a: any[]): any; export const Frag: any; {space()}"
    files["h.d.ts"] = f"export declare function h(...a: any[]): any;\nexport declare namespace h {{ {body} }}\nexport declare const Frag: {choose(rng, ['any', 'any', 'string', '() => 1', '(p: { children: 1 }) => any'])};\nexport default h;\n{space()}\n"
    for m in ("jsx-runtime", "jsx-dev-runtime"):
        files[f"node_modules/y/{m}.d.ts"] = space() + "\n" + "".join(f"export declare const {n}: any;\n" for n in ("jsx", "jsxs", "jsxDEV", "Fragment") if rng.random() < 0.9)
    if rng.random() < 0.3:
        files["jsx.d.ts"] += f"declare function h(...a: any[]): any;\ndeclare namespace h {{ {body} }}\n"
    notes = ["/** @jsx h */", "/** @jsx h.x */", "/** @jsx no */", "/** @jsxFrag Frag */", "/** @jsxFrag h.Frag */", "/** @jsxFrag null */", "/** @jsxRuntime classic */", "/** @jsxRuntime automatic */",
             "/** @jsxImportSource y */", "/** @jsxImportSource no */", "/* @jsx h */", "// @jsx h", "/** @jsx h @jsxFrag Frag */", "/** @jsx */"]
    imports = ['import { h } from "./h";', 'import { h, Frag } from "./h";', 'import * as h from "./h";', 'import h from "./h";', 'import type { h } from "./h";', 'import { h as React } from "./h";', 'import { type h, Frag } from "./h";', 'import h = require("./h");']
    for n in [n for n in files if n.endswith(".tsx") and rng.random() < 0.8]:
        files[n] = "".join(choose(rng, notes) + "\n" for _ in range(rng.choice([0, 1, 1, 2]))) + (choose(rng, imports) + "\n" if rng.random() < 0.7 else "") + files[n]


def jsx_props(rng, generic=True):
    one = lambda: "{ " + " ".join(f"{choose(rng, JSX_NAMES)}{choose(rng, ['', '?', '?'])}: {choose(rng, [t for t in JSX_TYPES if generic or t not in ('T', 'typeof F0')])};" for _ in range(rng.choice([0, 1, 2, 2, 3, 4]))) + " }"
    r = rng.random()
    if r < 0.6:
        return one()
    if r < 0.8:
        return f"({{ kind: 'a'; a: {choose(rng, JSX_TYPES[:8])} }} | {{ kind: 'b'; b?: {choose(rng, JSX_TYPES[:8])} }} | {one()})"
    return choose(rng, ["any", "{}", f"{one()} & {one()}", f"{one()} | {one()}", f"Partial<{one()}>", f"Readonly<{one()}>", "never", "unknown", "undefined", "Record<string, number>"])


def jsx_module(rng):
    """One .tsx module: components of all kinds and elements that use them."""
    tags = ["F0", "F1", "C0", "C1", "G0", "O0", "U0", "S0", "A0", "N0.M", "N0.C", "div", "a", "my-tag", "span", "p", "ns:b", "none", "this", "None", "L0", "K0"]
    lit = lambda: choose(rng, ['"l1"', '"s"', "1", "true", "null", "() => 1", "e => e", "(e) => e.q", "e => { e.nope; }", "{ q: 1 }", "[]", "x0", "undefined", "[1]", "G0", "`d1`", "s0"])

    def attribute():
        n = choose(rng, JSX_NAMES).strip('"')
        return rng.choice([f"{n}={{{lit()}}}"] * 6 + [n, f'{n}="l1"', f"{n}='l2'", f"{n}={{<{choose(rng, tags[:4])} />}}", f"{{...{choose(rng, ['x0', 'p0', 'a0', '{ a: 1, b: x0 }', '{}', 'null', 'p1'])}}}", f"{n}=<div />", f"{n}={{}}"])

    def child(depth):
        return rng.choice(["text", " ", "\n  ", "{1}", "{x0}", "{e => e}", "{(e) => e.q}", "{}", "{/* c */}", "{...a1}", "&nbsp;", "{'s'}", "{[<div />]}", "{null}"] + [element(depth + 1)] * (0 if depth > 2 else 5))

    def element(depth=0):
        tag = choose(rng, tags) if rng.random() < 0.9 else ""
        attributes = " ".join(attribute() for _ in range(rng.choice([0, 1, 1, 2, 2, 3, 4]))) if tag else ""
        types = f"<{choose(rng, JSX_TYPES[:8])}>" if tag in ("G0", "F0", "O0", "div") and rng.random() < 0.15 else ""
        if tag and rng.random() < 0.5:
            return f"<{tag}{types} {attributes} />"
        return f"<{tag}{types} {attributes}>{''.join(child(depth) for _ in range(rng.choice([0, 1, 1, 2, 3])))}</{tag}>".replace("< ", "<").replace("  >", ">")
    head = [f"declare function F0(p: {jsx_props(rng, False).replace('typeof F0', 'any')}): JSX.Element;", f"const F1 = (p: {jsx_props(rng, False)}) => {choose(rng, ['<div />', 'null', '1', '<F0 {...p} />', 'x0'])};",
            f"declare class C0<P = {{}}> {{ constructor(p: P); props: P; render(): JSX.Element; {choose(rng, ['', 'static defaultProps: { a: string };'])} }}",
            f"class C1 extends C0<{jsx_props(rng, False)}> {{ {choose(rng, ['', 'static defaultProps = { a: 1, b: 2 };', 'x = 1;'])} render() {{ return {element()}; }} }}",
            f"function G0<T>(p: {jsx_props(rng)}) {{ return {choose(rng, ['<div />', '<F0 {...p} />', '<G0 {...p} />', 'x0'])}; }}",
            f"declare const O0: {{ (p: {jsx_props(rng, False)}): JSX.Element; (p: {jsx_props(rng, False)}): JSX.Element }};", "declare const U0: typeof F0 | typeof C0; declare const L0: 'div' | 'a'; declare const K0: keyof JSX.IntrinsicElements;",
            f"const S0 = {choose(rng, ['\"div\"', '\"none\"', '\"div\" as string'])}; declare const A0: any; declare const N0: {{ M: typeof F0; C: typeof C0 }};",
            f"declare let x0: any, s0: string, a1: any[], p0: {jsx_props(rng, False)}, a0: {{ a: string; b?: number }}, p1: JSX.Element;"]
    lines = [rng.choice([f"{element()};", f"export const e{k} = {element()};", f"export const e{k} = s0 ? {element()} : {element()};", f"let v{k}: JSX.Element = {element()};", f"({element()}).nope;",
                         f"export function W{k}(p: {jsx_props(rng, False)}) {{ return {element()}; }}\n<W{k} {attribute()} />;", f"F1({{ children: {element()} }} as any);", f"type P{k} = JSX.LibraryManagedAttributes<typeof C1, {{ a: 1; b: 2 }}>; let q{k}: P{k} = {{ a: 1 }};"])
             for k in range(rng.randint(2, 7))]
    return "\n".join(head + lines) + "\nexport {};\n"


REFERENCES = "o.a.c o.a.b o.a.b?.v o.a.b!.v o.d.v o.d o.a o.d.w o.d.w?.v o.a['c'] o['a'].c o.d.kind v kind u o.a.b?.w?.w?.v (o.a.c)".split()
# Statements that narrow a reference, or must not: 9 is a number.
NARROW = ["if («e» === 9) «f»;", "if (typeof «e» === \"string\") «f»; else «e»;", "if (isS(«e»)) «f»;", "is(«e»);", "is(«e» !== 9);", "if (!«e») no();", "«e» && «f»;", "«e» ?? «f»;",
          "if (o.d.kind === 9) { o.d.v; «f»; } else o.d;", "if (kind === 9) v;", "switch (o.d.kind) { case 9: o.d.v; break; case 1: «f»; default: «e»; }", "o.a.c = 9;", "o.a.c = \"9\";", "o.a.b = o.d;",
          "o.d = { kind: 9, v: null! };", "o.a = o.a;", "for (;;) { if («e») break; «f»; }", "try { «e»; o.a.c = 9; } finally { «f»; }", "(() => { «e»; })();", "if (\"w\" in o.d) «f»;",
          "if («e» === «f») «e»; else «f»;", "if (u instanceof Error || «e») «f»;", "do { «e»; o.a.c = undefined; } while («f»);", "«e» ? «f» : o.a.c;", "o.a.c ??= 9;", "if (o.a.b?.kind === 9) «f»;", "u = «e»;"]
# Signatures of the types that `callable_type` makes. The signature list of a type can be the one of its base type.
SIGNATURES = ["(x: any): 1", "(x: any): 1", "(x?: number): 1", "(x: string): 2", "(...x: any[]): any", "<A>(x: A): A", "(this: { a: 1 }, x: string): void", "(x: string, y?: number): string", "(): void",
              "new (x: any): { c: 1 }", "new (x?: string): { c: 2 }", "new <A>(x: A): A", "(x: any): 1; new (x: any): 1", "(x: 1): 1; (x: 2): 2", "a: 1", "(x: string): asserts x"]


def callable_type(rng, i):
    a, b = f"S{rng.randrange(i or 1)}", f"S{rng.randrange(i or 1)}"
    own = f"interface S{i} {{ {choose(rng, SIGNATURES)}; b{i}: 1 }}"
    return own if i < 2 else rng.choice([own, own, f"interface S{i} extends {a} {{ b{i}: 1 }}", f"interface S{i} extends {a} {{ b{i}: 1 }}", f"interface S{i} extends {a} {{ {choose(rng, SIGNATURES)} }}",
        f"interface S{i} extends {a}, {b} {{ b{i}: 1 }}", f"type S{i} = {a} & {{ c{i}: 1 }};", f"type S{i} = {a} & {b};", f"type S{i} = {a} | {b};", f"type S{i} = {{ [K in keyof {a}]: {a}[K] }} & {b};"])


# Names that are not declared: the checker keeps its suggestions for the second time.
UNKNOWN = """Arary Obejct Strng parseItn JSNO consle docment Widgte Thign Spcae setTimeot Promis Mpa Infinty undefned NaM Errro prat inenr
x:Arary<1> x:Strng x:Thign x:Widgte x:Promis<1> x:Spcae.Inner x:Space.Innr x:Partail<1> x:Recrod<"a",1> x:Parms x:Mpa<1,2> x:Iterabel<1>
Space.innr new.Widgte new.Mpa new.Thing typeof.Widgte Thing Partial Space""".split()
UNKNOWN = [f"{{ let y: {u[2:]}; }}" if u[:2] == "x:" else u.replace("new.", "new ").replace("typeof.", "typeof ") + ";" for u in UNKNOWN]


def big_module(rng):
    """One module with a few long things of the same size that meet each other."""
    n = choose(rng, SIZES)
    few, k, j = min(n, 60), rng.randrange(n), rng.randrange(n)
    rows = lambda f, sep=" ", m=n: sep.join(f(i) for i in range(m))
    some_types = lambda: " | ".join(f"S{rng.randrange(min(n, 15))}" for _ in range(rng.choice([2, 2, 3, 3, 4]))) + choose(rng, ["", "", " | ((y?: 1) => 1)", " | (new (y?: 1) => 1)", " | undefined", " | Function"])
    callers = lambda i: f'declare let u{i}: {some_types()}; ' + rng.choice([f"u{i}(1);", f"u{i}();", f'u{i}("a", 2);', f"new u{i}(1);", f"new u{i};", f"if (u{i}) 1;", f"export const r{i} = u{i}(null!);", f"u{i}`a`;",
        f"let p{i}: Parameters<typeof u{i}>;", f"const f{i}: (x: string) => 1 = u{i};", f"u{i} = u{i // 2};", f"[1].map(u{i});", f"u{i}?.(1).c;", f"class C{i} extends u{i} {{}}", f"u{i}(x => x);"])
    affix = lambda i: choose(rng, [f"`p{i}-${{string}}`", f"`p{i}-${{string}}`", f"`${{string}}-q{i}`", f"`p{i}${{number}}`", f"`p${{string}}x{i % 3}`", f"`${{number}}-q{i}`", f"`p{i}-${{Uppercase<string>}}`"])
    leaf = lambda i: choose(rng, ["string", "number", f'"k{i}"', "boolean", f"{i}", "null", "string[]", f"{{ a: {i} }}", "() => void", "undefined"])
    kinds = [rng.choice(["string", "number", "boolean"]) for _ in range(7)]
    forms = {
        "literals": lambda: f'type L = {rows(lambda i: f"""{chr(34)}k{i}{chr(34)}""", " | ")}; type X = Exclude<L, "k{k}">; declare let l: L; declare let x: X; l = x; x = l; '
                            f'const r: Record<L, number> = {{ {rows(lambda i: f"k{i}: {i},", m=n - 1)} }}; r["k{k}"]; r[l]; r.none; const u: Uppercase<L> = l; '
                            f'type T = `${{L}}-${{"a" | "b"}}`; const t: T = "k{k}-c"; if (l === "k{k}") l; else l; if (l !== "k{j}" && l !== "k{k}") {{ const y: X = l; }}',
        "kinds": lambda: f'type D = {rows(lambda i: f"{{ kind: {chr(34)}k{i}{chr(34)}; a{i % 5}: {kinds[i % 7]}; b?: {i} }}", " | ")}; declare let d: D; switch (d.kind) {{ '
                         f'{rows(lambda i: f"case {chr(34)}k{i}{chr(34)}: d.a{i % 5}; {"break;" if i % 3 else ""}", m=n - 1)} default: const x: never = d; }} '
                         f'd = {{ kind: "k{k}", a0: 1 }}; d = {{ kind: "none" }}; if (d.kind === "k{j}") d.a1; else if ("a2" in d) d.a2; d.a0; const e = {{ ...d, b: 1 }}; d = e; const f: D["kind"] = d.kind + "";',
        "calls": lambda: f'{rows(lambda i: callable_type(rng, i), chr(10), min(n, 15))} {rows(callers, chr(10), min(n, 12))}',
        "index": lambda: f'type V = "a" | "b" | "c-1"; interface I {{ {rows(lambda i: f"[k: {affix(i)}]: {leaf(i)};", m=few)} {choose(rng, ["", "[k: string]: any;", "[k: number]: 1;"])} }} declare let i: I, s: string, n: number; '
                         f'i["p{k}-a"]; i["p{j}-"]; i["none"]; i["a-q{j}"]; i[`p{k}-${{s}}`]; i[`${{n}}-q{j}`]; i[s]; i = {{ "p{k}-a": 1, "x-q{j}": "", q: 1 }}; type M = {{ [K in keyof I]: I[K] }}; let m: M = i; i = m; m["p{j}-b"]; '
                         f'type N = {{ [K in keyof I as `${{K & string}}z`]: I[K] }}; let o: N = i; o["p{k}-az"]; type P = {{ [K in `p${{{rows(str, " | ", few)}}}-${{V}}`]: K }}; let p: P = i; i = p; '
                         f'type Q = {{ [K in keyof P]: I[K] }}; type R = {{ readonly [K in keyof Q as K extends `${{string}}-${{infer X extends V}}` ? `${{X}}-q{k}` : never]?: Q[K] }}; let r: R = p; r["a-q{k}"]; i = r; export {{ i, m, o, p, r }};',
        "refs": lambda: f'type D = {rows(lambda i: f"{{ kind: {i % 9}; v: {leaf(i)}; w?: D }}", " | ", few)}; declare let o: {{ a: {{ b?: D; c: string | number | undefined }}; d: D }}, u: unknown; declare function is(x: unknown): asserts x; '
                        f'declare function isS(x: unknown): x is string; declare function no(): never; const {{ kind, v }} = o.d; '
                        f'{rows(lambda i: choose(rng, NARROW).replace("9", str(i % 9)).replace("«e»", choose(rng, REFERENCES)).replace("«f»", choose(rng, REFERENCES)), m=few)} o.a.c; o.a.b; o.d.v; '
                        f'while (o.a.c) {{ {rows(lambda i: choose(rng, NARROW).replace("9", str(i % 9)).replace("«e»", choose(rng, REFERENCES)).replace("«f»", choose(rng, REFERENCES)), m=min(n, 9))} }} export const e = [o.a.c, o.a.b, o.d.v, v, () => o.a.c];',
        "names": lambda: f'interface Thing {{ size: 1 }} class Widget {{ part = 1; other() {{ prat; }} }} namespace Space {{ export const inner = 1; export type Inner = 1; }} {rows(lambda i: choose(rng, UNKNOWN), chr(10))} '
                         f'function f(argument: 1) {{ {rows(lambda i: choose(rng, UNKNOWN), m=min(n, 20))} argumnt; type Loacl = 1; let local = 1; loacl; Local; }} {rows(lambda i: choose(rng, UNKNOWN), chr(10), min(n, 30))}',
        "object": lambda: f'const o = {{ {rows(lambda i: f"p{i}: {choose(rng, LITERALS[:9])},")} }}; interface I {{ {rows(lambda i: f"p{i}: {kinds[i % 7]};")} }} let i: I = o; '
                          f'const p = {{ ...o, p{k}: () => 1 }}; const {{ p{j}, ...r }} = p; r.p{j}; i = r; o.q{k}; const q: Partial<I> = {{ p{k}: null, zz: 1 }}; for (const z in o) o[z]; '
                          f'let v: I[keyof I] = o.p{k}; type K = {{ [P in keyof I as I[P] extends string ? P : never]: P }}; const w: K = o; export {{ p, r, w }};',
        "enum": lambda: f'enum E {{ {rows(lambda i: f"m{i}{"" if i % 9 else f" = {i * 2}"},")} }} declare let e: E; switch (e) {{ {rows(lambda i: f"case E.m{i}: break;", m=n - 1)} default: const x: never = e; }} '
                        f'e = {k}; e = {n * 5}; const r: {{ [K in E]: K }} = {{ {rows(lambda i: f"[E.m{i}]: E.m{i},", m=n - 1)} }}; let f: E.m{k} = e; f = E.m{j}; export const g = [E.m{k}, E.m{j}];',
        "overloads": lambda: f'{rows(lambda i: f"declare function f(x: {chr(34)}k{i}{chr(34)}, y: {kinds[i % 7]}): {leaf(i)};", chr(10), few)} f("k{k % few}", 1); f("k{j % few}", true); f("none", 1); f(1); '
                             f'export const g = f("k{k % few}" as "k{k % few}" | "k{j % few}", "" as any); type R = ReturnType<typeof f>; const h: (x: "k1", y: string) => void = f;',
        "flow": lambda: f'declare function a(): boolean; let x: string | number | undefined; let y = null; {rows(lambda i: f"if (a()) x = {choose(rng, [i, chr(39) + str(i) + chr(39), chr(117) + chr(110) + chr(100) + "efined"])};")} x; '
                        f'while (a()) {{ {rows(lambda i: f"if (x === {i}) y = x; ", m=few)} x = y; }} y; {rows(lambda i: f"y = [y, x];", m=min(n, 12))} y;',
        "array": lambda: f'const a = [{rows(leaf_value, ", ")}]; a[0] = null; type T = [{rows(leaf, ", ")}]; declare let t: T; t[{k}]; t[{n}]; t = a; const [b, ...c] = t; c[{k}]; c.length; '
                         f'type U = T[number]; let u: U = {{}}; const s = [...t, ...t] as const; s[{n + k}]; export const e = a, z = t.map(x => [x]);',
        "bases": lambda: f'interface B0 {{ p0: 1; m(x: string): void }} {rows(lambda i: f"interface B{i + 1} extends B{i} {{ p{i + 1}: {i % 4} }}", chr(10), few)} declare let b: B{few}; b.p0; b.p{k % few}; b.none; '
                         f'const z: B0 = b; b = z; class C implements B{few} {{ p0 = 1 as const; }} type S = {rows(lambda i: f"B{i}", " & ", few)}; const s: S = b; const u: {rows(lambda i: f"B{i}", " | ", few)} = b; u.p1;',
        "mix": lambda: f'type S = {rows(lambda i: f"{{ a{i}: {leaf(i)} }}", " & ")}; declare let s: S; s.a{k}; s.b; s = {{ a0: 1 }}; type P = {{ [K in keyof S]?: S[K] }}; const p: P = s; '
                       f'type F = {rows(lambda i: f"((x: {leaf(i)}) => {leaf(i)})", " | ", few)}; declare let f: F; f(null!); type G = {rows(lambda i: f"((x: {leaf(i)}) => {leaf(i)})", " & ", few)}; declare let g: G; g(1); f = g; g = f;',
        "classes": lambda: f'class C {{ {rows(lambda i: f"m{i}(x: {leaf(i)}) {{ return this.m{(i + 1) % n}; }}", chr(10))} static s = 1; }} class D extends C {{ m{k}(x: string) {{ return super.m{k}(x as any); }} }} new D().m{j}; '
                           f'const c: C = new D(); export const d = {{ ...c }}; const e: Omit<C, "m{k}"> = c; type M = {{ [K in keyof C]: Parameters<C[K]>[0] }}; declare let m: M; m.m{k}; const n: {{ m0: 1 }} = m;',
        "params": lambda: f'declare function p<{rows(lambda i: f"T{i}", ", ", few)}>({rows(lambda i: f"f{i}: (x: T{i}) => T{(i + 1) % few}", ", ", few)}): [{rows(lambda i: f"T{i}", ", ", few)}]; '
                          f'export const r = p({rows(lambda i: choose(rng, ["x => x", f"(x: number) => {i}", "String", "() => null", "x => [x]"]), ", ", few)}); r[{k % few}];',
        "text": lambda: f'const s = {rows(lambda i: f"{chr(34)}a{chr(34)} + b{i % 3}", " + ")}; declare let b0: string, b1: number, b2: bigint; type D = "0" | "1" | "2" | "3" | "4"; type M = `${{D}}${{D}}${{D}}`; '
                        f'let m: M = "01{k % 9}"; m = b0; type N = `${{M}}${{M}}`; const t = {rows(lambda i: f"b{i % 3} ? {i} : ")} null; export {{ s, t }};',
        "merge": lambda: f'{rows(lambda i: f"interface M {{ p{i % 40}: {kinds[i % 5]}; f(x: {i % 11}): {i % 3} }} namespace N {{ export const v{i % 50} = {i}; }}", chr(10))} declare let m: M; m.f({k % 11}); m.f(12); m.p{k % 40}; N.v{k % 50}; N.none; m = N;',
    }

    def leaf_value(i):
        return choose(rng, [f"{i}", f'"k{i}"', "null", "{ a: 1 }", f"{{ a: {i}, b: \"\" }}", "[]", "[1]", "() => 1", "true", "/x/", "undefined"])
    some = rng.sample(sorted(forms), 1 if n > 300 else rng.choice([1, 2]))
    return "\n".join(f"namespace M{k} {{ {forms[f]()} }}" if k else forms[f]() for k, f in enumerate(some)) + "\nexport {};\n"


# ---------------------------------------------------------------------------------------------------------------
# The pool of cases


class Unit:
    """One test case: its files with relative names, and its options."""

    def __init__(self, rel, files, options):
        self.rel, self.files, self.options = rel, files, options
        code = [(n, t) for n, t in files.items() if re.search(r"\.[cm]?[jt]sx?$", n) and "node_modules" not in n]
        self.js = any(re.search(r"\.[cm]?jsx?$", n) for n, _ in code)
        self.modules = all(re.search(r"^\s*(?:import|export)\b", t, re.M) for _, t in code)
        self.single = len(files) == 1
        self.code = [n for n, _ in code]
        self.global_ = any(re.search(r"\bdeclare\s+(?:global|module\s+[\"'])", t) for _, t in code)


def relative(name):
    name = name.replace("\\", "/")
    name = re.sub(r"^(?:[A-Za-z]:)?/+", "", name)
    return posixpath.normpath("/" + name)[1:]


class Pool:
    def __init__(self, skip=()):
        DC.mount_files()
        self.units, self.big = [], 0
        for path, rel in DC.corpus_cases():
            if rel.startswith("transpile/") or rel in skip:
                continue
            case = DC.Case(path, rel)
            files = {}
            for name, data in case.units:
                files[relative(name)] = data.decode("utf-8", "surrogateescape").removeprefix("﻿")
            if sum(map(len, files.values())) > 25_000 or case.links or not files:
                self.big += 1
                continue
            options = {k: v for k, v in case.variants()[0][1].items() if k not in DC.HARNESS and not DC.removed(k, v)
                       and k not in DC.CONFIG_ONLY}
            self.units.append(Unit(rel, files, options))
        self.texts = [u for u in self.units if u.single and not u.js and u.code and not u.code[0].endswith(".d.ts")]
        self.batch = [u for u in self.units if u.code and (u.single or u.modules) and not u.global_ and not u.js]
        self.js = [u for u in self.units if u.js and u.code and (u.single or u.modules)]
        self.cases = [u for u in self.units if u.code]
        self.byname = {u.rel: u for u in self.units}

    def source(self, rng):
        u = choose(rng, self.texts)
        return Source(next(iter(u.files.values())))


# ---------------------------------------------------------------------------------------------------------------
# Options

STRICT = """strictNullChecks strictFunctionTypes strictBindCallApply strictPropertyInitialization strictBuiltinIteratorReturn
noImplicitThis useUnknownInCatchVariables noImplicitAny""".split()
TARGETS = "es2015 es2016 es2017 es2018 es2019 es2020 es2021 es2022 es2023 es2024 es2025 esnext".split()
MORE = {  # option: how often it is on
    "exactOptionalPropertyTypes": .2, "noUncheckedIndexedAccess": .2, "noImplicitOverride": .1, "noImplicitReturns": .1,
    "noFallthroughCasesInSwitch": .1, "noPropertyAccessFromIndexSignature": .07, "noUnusedLocals": .07, "noUnusedParameters": .07,
    "isolatedModules": .08, "verbatimModuleSyntax": .07, "erasableSyntaxOnly": .06, "allowUnreachableCode": .1,
    "allowUnusedLabels": .05, "experimentalDecorators": .15, "preserveConstEnums": .06, "removeComments": .08,
    "noEmitHelpers": .1, "stripInternal": .05, "importHelpers": .03, "stableTypeOrdering": .08, "noErrorTruncation": .15,
    "allowUmdGlobalAccess": .03, "emitBOM": .02, "noUncheckedSideEffectImports": .05, "skipLibCheck": .5,
    "resolveJsonModule": .1, "noStrictGenericChecks": 0}


def random_options(rng, own=None):
    """A valid set of compiler options."""
    o = {}
    if rng.random() < 0.65:
        o["strict"] = True
    elif rng.random() < 0.5:
        o["strict"] = False
    if rng.random() < 0.25:
        for name in STRICT:
            if rng.random() < 0.3:
                o[name] = rng.random() < 0.5
    for name, share in MORE.items():
        if rng.random() < share:
            o[name] = rng.random() < 0.95
    o["target"] = choose(rng, TARGETS) if rng.random() < 0.6 else "esnext"
    module = weighted(rng, [("esnext", 8), ("commonjs", 4), ("preserve", 2), ("nodenext", 2), ("node16", 1), ("es2015", 1), ("node20", 1)])
    o["module"] = module
    if module not in ("nodenext", "node16", "node20"):
        o["moduleResolution"] = "bundler"
    if rng.random() < 0.35:
        o["jsx"] = choose(rng, ["preserve", "react", "react-jsx", "react-jsxdev", "react-native"])
    if rng.random() < 0.12:
        o["useDefineForClassFields"] = rng.random() < 0.5
    if o.get("experimentalDecorators") and rng.random() < 0.6:
        o["emitDecoratorMetadata"] = True
    r = rng.random()
    if r < 0.6:
        o["lib"] = ["esnext"]
    elif r < 0.75:
        o["lib"] = ["esnext", "dom"]
    elif r < 0.9:
        o["lib"] = [choose(rng, ["es5", "es2015", "es2017", "es2020", "es2022", "es6", "es2018", "esnext"])]
        if rng.random() < 0.3:
            o["lib"] += rng.sample(["dom", "dom.iterable", "esnext.disposable", "esnext.decorators", "es2015.iterable", "scripthost",
                                    "decorators.legacy", "es2015.promise", "es2018.asynciterable", "webworker"], 2)
    if own:
        o.update(own)
    return valid(rng, o)


def valid(rng, o):
    """Drops the options that would stop the compiler before the check."""
    strict = o.get("strict", True)
    if not o.get("strictNullChecks", strict):
        for name in ("exactOptionalPropertyTypes", "strictPropertyInitialization"):
            o.pop(name, None)
    if o.get("emitDecoratorMetadata") and not o.get("experimentalDecorators"):
        del o["emitDecoratorMetadata"]
    if o.get("isolatedModules") or o.get("verbatimModuleSyntax"):
        o.pop("preserveConstEnums", None)
    return o


def output_options(rng, o):
    """Adds the options of the emit."""
    if rng.random() < 0.25:
        o["noEmit"] = True
        if rng.random() < 0.5:
            o["declaration"] = True
        return o
    o["outDir"] = "out"
    if rng.random() < 0.8:
        o["declaration"] = True
        if rng.random() < 0.3:
            o["declarationMap"] = True
        if rng.random() < 0.12 and not o.get("allowJs"):
            o["isolatedDeclarations"] = True
        if rng.random() < 0.06:
            o["emitDeclarationOnly"] = True
        if rng.random() < 0.05:
            o["declarationDir"] = "out/types"
        if rng.random() < 0.08:  # the types of the d.ts files are then the first that the checker makes
            o["noCheck"] = True
    if rng.random() < 0.4:
        o["sourceMap"] = True
        if rng.random() < 0.2:
            o["inlineSources"] = True
    elif rng.random() < 0.1:
        o["inlineSourceMap"] = True
    if rng.random() < 0.05:
        o["noEmitOnError"] = True
    if rng.random() < 0.05:
        o["incremental"] = True
    if rng.random() < 0.05:
        o["newLine"] = choose(rng, ["crlf", "lf"])
    return o


def dts_options(rng, o):
    """The options of the emit for the kind `dts`: always with declarations."""
    o.pop("noEmit", None)
    o.update(outDir="out", declaration=True)
    for name, value, share in (("declarationMap", True, .3), ("isolatedDeclarations", True, .2), ("stripInternal", True, .25), ("emitDeclarationOnly", True, .1),
                               ("declarationDir", "out/types", .05), ("noCheck", True, .1), ("removeComments", True, .08),
                               ("sourceMap", True, .1), ("newLine", choose(rng, ["crlf", "lf"]), .05)):
        if rng.random() < share:
            o[name] = value
    if o.get("isolatedDeclarations"):
        o.pop("allowJs", None), o.pop("checkJs", None)
    return o


# ---------------------------------------------------------------------------------------------------------------
# Programs


class Program:
    """The files (path: text), the compiler options, the extra arguments of the command line, and links (path: target)."""

    def __init__(self, files, options, roots=None, args=(), links=None):
        self.files, self.options, self.args, self.links = files, options, list(args), links or {}
        self.roots = roots

    def root_files(self):
        roots = self.roots if self.roots is not None else [
            n for n in self.files if re.search(r"\.[cm]?[jt]sx?$", n) and "node_modules" not in n]
        return [n for n in roots if n in self.files]

    def config(self):
        if "tsconfig.json" in self.files:  # kind `config`
            return self.files["tsconfig.json"]
        options = self.options
        if {"incremental", "composite"} & set(options) and "outDir" not in options:  # the build info of a run is not input of the next run
            options = {**options, "tsBuildInfoFile": "./out/tsconfig.tsbuildinfo"}
        return json.dumps({"compilerOptions": options, "files": self.root_files()}, indent=1)

    def but(self, **changes):
        p = Program(self.files, self.options, self.roots, self.args, self.links)
        for k, v in changes.items():
            setattr(p, k, v)
        return p

    def text(self, mode, note=""):
        """The program as one file in the format of a test case."""
        out = [f"// fuzz: mode={mode}" + (f" args={' '.join(self.args)}" if self.args else "") + (f" {note}" if note else "")]
        for k, v in self.options.items():
            out.append(f"// @{k}: {','.join(v) if isinstance(v, list) else json.dumps(v) if isinstance(v, dict) else str(v).lower() if isinstance(v, bool) else v}")
        out += [f"// @link: {target} -> {path}" for path, target in self.links.items()]
        roots = self.root_files() if "tsconfig.json" not in self.files else self.files
        for n, t in self.files.items():
            out += [f"// @filename: {n}" + ("" if n in roots or not re.search(r"\.[cm]?[jt]sx?$", n) else " (not a root)"), t]
        return "\n".join(out) + "\n"


def read_program(text):
    """The Program, the mode and the note of `Program.text`."""
    head, _, rest = text.partition("\n")
    m = re.match(r"// fuzz: mode=(\S+)(?: args=(.*))?", head)
    mode, args = (m[1], (m[2] or "").split()) if m else ("default", [])
    if not m:
        rest = text
    options, files, links, roots, name, lines = {}, {}, {}, [], None, []
    for line in rest.split("\n"):
        m = re.match(r"// @(\w+): ?(.*)$", line)
        if m and m[1] == "filename":
            if name is not None:
                files[name] = "\n".join(lines)
            name, lines = m[2].removesuffix(" (not a root)"), []
            if re.search(r"\.[cm]?[jt]sx?$", name) and not m[2].endswith(" (not a root)"):
                roots.append(name)
        elif m and m[1] == "link":
            target, _, path = m[2].partition(" -> ")
            links[path] = target
        elif m and name is None:
            options[DC.OPTIONS.get(m[1].lower(), m[1])] = option_value(m[1].lower(), m[2])
        else:
            lines.append(line)
    if name is None:
        name, roots = "a.ts", ["a.ts"]
    files[name] = "\n".join(lines).removesuffix("\n")
    return Program(files, options, roots, [a for a in args if not a.startswith("split=")], links), mode


def option_value(name, value):
    if value.startswith("{"):
        return json.loads(value)
    if name in DC.LISTS:
        return [x.strip() for x in value.split(",") if x.strip()]
    if name in DC.NUMBERS:
        return int(value)
    if value in ("true", "false") and name in DC.BOOLS:
        return value == "true"
    return value


# mode: (flags of Go, flags of ours)
MODES = {"default": ([], []), "single": (["--singleThreaded"], ["--singleThreaded"]), "two": (["--checkers", "2"], ["--checkers", "2"]),
         "fast": ([], ["--fast"]), "split": ([], ["--fast"]), "order": (["--singleThreaded"], ["--singleThreaded"]),
         "again": ([], []), "build": (["-b", "."], ["-b", "."])}
OTHER_MODES = ("order", "again", "build")  # only with --modes
THEN, GONE = " (then)", "// (gone)"  # the name of a file of the second state, the text of a file that is not in it
GO_LIMIT, OUR_LIMIT = 20, 60  # seconds


def encode(text):
    """The bytes of a text. A half of a surrogate pair gives the 3 bytes that are not valid UTF-8."""
    return text.encode("utf-8", "surrogatepass" if re.search("[\ud800-\udc7f\udd00-\udfff]", text) else "surrogateescape")


class Answer:
    """What one tsc did."""
    __slots__ = ("code", "out", "err", "files", "cpu", "wall", "rss", "state", "single")


DIAG = re.compile(r"^(?:(.+?)\((\d+),(\d+)\): )?(error|warning|message) TS(\d+): (.*)$")
PRETTY = re.compile(r"^(?:(.+?):(\d+):(\d+) - )?(error|warning|message) TS(\d+): (.*)$")
STAT = re.compile(r"^([A-Z][A-Za-z/ -]*?):\s+([\d.]+)(K|s)?$", re.M)
STATS = ("Files", "Lines", "Identifiers", "Symbols", "Types", "Instantiations")
TYPE_NAME = re.compile(rb'"symbolName":"[^"]*"|"display":"(?:[^"\\\\]|\\\\.)*"')
PRIVATE = re.compile(rb"(?<=#)\d+(?=@#)|(?<=\"pattern@)\d+")  # the id of the class in the inner name of a private member: with threads another number in each run
GENERATED = re.compile(rb"\((?:generated|auto)@\d+\)")
CLOCK = re.compile(r"(?<!\d)\d{1,2}:\d\d:\d\d [AP]M\b")

CRASH = re.compile(r"panicked at|panic:|fatal error:|internal error|stack overflow|SIG[A-Z]+|goroutine \d+")


def mask_generated(text, single):
    """The js without the numbers of names that the name generator does not know, and without the inline map (its columns move
    with the length of a number). `generated` has the number of a node, from a counter of all threads: ours has other numbers
    (a known difference). `auto` has the number of the name: with one thread it is equal."""
    if not GENERATED.search(text):
        return text
    text = GENERATED.sub(lambda m: m[0] if single and b"auto" in m[0] else b"(n)", text)
    return re.sub(rb"(?<=sourceMappingURL=data:)\S+", b"", text)



def store_switches(mode, seed):
    """A program with fewer than 20,000 nodes uses the shared store of --fast only with one of these switches."""
    if mode == "split":
        return {"GOPORT_STORE_THREADS": "1", "GOPORT_STORE_ORDER": str(seed)}
    pick = lambda name, values: random.choice(os.environ.get(name, values).split(","))
    order = pick("FUZZ_ORDERS", "-,-,rev,1,2,3,4,5,6,7")
    return {"GOPORT_STORE_THREADS": pick("FUZZ_THREADS", "1,2,3,4,16"), **({} if order == "-" else {"GOPORT_STORE_ORDER": order})}


class Lab:
    """The work directory of one worker, and the runs in it."""

    def __init__(self, base, bins, switches=None):
        self.base, self.bins = Path(base), bins
        self.switches = switches.split(",") if switches else []
        shutil.rmtree(self.base, ignore_errors=True)
        self.dir = self.base / "p"
        self.dir.mkdir(parents=True)
        self.outs = [os.open(self.base / n, os.O_RDWR | os.O_CREAT | os.O_CLOEXEC, 0o600) for n in ("stdout", "stderr")]
        self.env = {"PATH": "/usr/bin:/bin", "HOME": str(self.base), "GOMAXPROCS": "4", "GOGC": "400", "TZ": "UTC"}
        self.runs, self.cpu = collections.Counter(), collections.Counter()

    def write(self, program):
        shutil.rmtree(self.dir, ignore_errors=True)
        self.dir.mkdir()
        self.given = {n: encode(t) for n, t in program.files.items() if not n.endswith(THEN)} if "tsconfig.json" in program.files else None
        made = set()
        for name, text in {**program.files, "tsconfig.json": program.config()}.items():
            if name.endswith(THEN):
                continue
            path = self.dir / name
            if path.parent not in made:
                path.parent.mkdir(parents=True, exist_ok=True)
                made.add(path.parent)
            path.write_bytes(encode(text))
        for name, target in program.links.items():
            (self.dir / name).parent.mkdir(parents=True, exist_ok=True)
            os.symlink(os.path.relpath(target, posixpath.dirname(name)), self.dir / name)

    def tsc(self, which, args, env=None, limit=OUR_LIMIT, keep=False):
        """Runs a tsc in the directory of the last `write`, and takes the files that it wrote away (or leaves them: `keep`)."""
        for fd in self.outs:
            os.ftruncate(fd, 0)
            os.lseek(fd, 0, 0)
        a, start = Answer(), time.monotonic()
        a.single = "--singleThreaded" in args
        words = [w for w in args if w != "raw"] if "raw" in args or "-b" in args else ["-p", ".", *args]
        p = subprocess.Popen([self.bins[which], *words], cwd=self.dir, stdin=subprocess.DEVNULL, stdout=self.outs[0],
                             stderr=self.outs[1], env={**self.env, **(env or {})}, start_new_session=True)
        pidfd = os.pidfd_open(p.pid)
        late = not select.select([pidfd], [], [], limit)[0]
        os.close(pidfd)
        if late:
            os.killpg(p.pid, signal.SIGKILL)
        _, status, use = os.wait4(p.pid, 0)
        a.wall = time.monotonic() - start
        a.code = p.returncode = os.waitstatus_to_exitcode(status)
        a.cpu, a.rss = use.ru_utime + use.ru_stime, use.ru_maxrss // 1024
        self.runs[which] += 1
        self.cpu[which] += a.cpu
        mask = (lambda b: b) if "--singleThreaded" in args else lambda b: PRIVATE.sub(b"n", b)
        read = lambda fd: mask(os.pread(fd, min(os.fstat(fd).st_size, 1 << 26), 0)).decode("utf-8", "surrogateescape")
        a.out, a.err, a.files = read(self.outs[0]), read(self.outs[1]), {}
        if "-b" in args:
            a.out = CLOCK.sub("TIME", a.out)
        if "--singleThreaded" not in args:  # --traceResolution: the thread that is first makes the lookup
            a.out = a.out.replace(" according to earlier cached lookups.", ".")
        out = self.dir / "out"
        if self.given is not None:
            a.files = {n: mask(data) for n, data in self.outputs(keep)}
        elif out.is_dir():
            for d, _, names in os.walk(out):
                for n in names:
                    a.files[os.path.relpath(f"{d}/{n}", self.dir)] = mask(Path(d, n).read_bytes())
            if not keep:
                shutil.rmtree(out)
        a.state = "ok"
        if late:
            a.state = "hang"
        elif a.code == -signal.SIGKILL:
            a.state = "memory"
        elif a.code < 0 or a.code > 5 or CRASH.search(a.err):
            a.state = "crash"
        return a

    def outputs(self, keep):
        """The files that are new or changed, in each directory. Takes them away and brings the input back (not with `keep`)."""
        missing = dict(self.given)
        for d, _, names in list(os.walk(self.base, topdown=False)):  # also `../out`
            for path in (Path(d, n) for n in names if d != str(self.base) or n not in ("stdout", "stderr")):
                name = os.path.relpath(path, self.dir)
                if path.is_symlink() or (data := path.read_bytes()) == missing.pop(name, None):
                    continue
                yield name, data
                if not keep and name in self.given:
                    path.write_bytes(self.given[name])
                elif not keep:
                    path.unlink()
            if not keep and d not in (str(self.dir), str(self.base)) and not os.listdir(d):
                os.rmdir(d)
        for name, data in missing.items():
            yield name, b"(deleted)"
            if not keep:
                (self.dir / name).parent.mkdir(parents=True, exist_ok=True)
                (self.dir / name).write_bytes(data)

    def ask(self, which, program, mode, seed=0, limit=None, env=None):
        flags = MODES[mode][0 if which == "go" else 1]
        more = program.args if program else []
        if mode == "order" and which != "go":  # Go again, with the files in the reverse order
            roots, config = program.root_files(), self.dir / "tsconfig.json"
            types = [n for n in roots if ".d." in n]
            config.write_text(program.but(roots=types + [n for n in reversed(roots) if n not in types]).config())
            answer = self.tsc("go", [*more, *flags], env, GO_LIMIT)
            config.write_text(program.config())
            return answer
        if mode in ("again", "build"):
            return self.twice(which, program, [*flags, *more], env, limit or (GO_LIMIT if which == "go" else OUR_LIMIT))
        if mode in ("fast", "split") and which != "go":
            env = {**store_switches(mode, seed), **(env or {})}
        return self.tsc(which, [*more, *flags], env, limit or (GO_LIMIT if which == "go" else OUR_LIMIT))

    def twice(self, which, program, args, env, limit):
        """Two runs in one directory. Between them the files of the second state are written."""
        a = self.tsc(which, args, env, limit, keep=True)
        old = {n: t for n, t in program.files.items() if not n.endswith(THEN)}
        new = {n.removesuffix(THEN): t for n, t in program.files.items() if n.endswith(THEN)}
        options = {**program.options, **(json.loads(new.pop("tsconfig.json", "{}")) if self.given is None else {})}
        if self.given is None and program.options.get("noEmit") and not options.get("noEmit"):
            options.setdefault("outDir", "out")  # else the outputs are beside the sources, and the next run has them as input
        roots = program.root_files() + [n for n in new if n not in old and re.search(r"\.[cm]?[jt]sx?$", n)]
        state = Program({n: t for n, t in {**old, **new}.items() if t != GONE}, {k: v for k, v in options.items() if v is not None}, roots)
        if self.given is None:
            old["tsconfig.json"], new["tsconfig.json"] = program.config(), state.config()

        made = []  # the directories that only the second state has

        def put(texts):
            for n, t in texts.items():
                if self.given is not None:
                    self.given[n] = encode(t)
                    if t == GONE:
                        del self.given[n]
                if t == GONE:
                    (self.dir / n).unlink(missing_ok=True)
                    d = (self.dir / n).parent
                    while d != self.dir and d.is_dir() and not os.listdir(d):  # an empty folder of a package counts as a lookup
                        os.rmdir(d)
                        d = d.parent
                elif not (self.dir / n).is_file() or (self.dir / n).read_bytes() != encode(t):  # the time of an equal file stays
                    made.extend(d for d in (self.dir / n).parents if not d.exists())
                    (self.dir / n).parent.mkdir(parents=True, exist_ok=True)
                    (self.dir / n).write_bytes(encode(t))
        if a.state != "ok":
            shutil.rmtree(self.dir / "out", ignore_errors=True)
            return a
        put(new)
        b = self.tsc(which, args, env, limit)
        put({n: old.get(n, GONE) for n in new})
        for d in sorted(made, reverse=True):
            if d.is_dir() and not os.listdir(d):
                d.rmdir()
        b.out, b.err = f"{a.out}\nthen:\n{b.out}", a.err + b.err
        b.files = {**{"first/" + n: t for n, t in a.files.items()}, **b.files}
        b.cpu, b.wall = a.cpu + b.cpu, a.wall + b.wall
        if b.state == "ok":
            b.code += 10 * a.code
        return b

    def causes(self, program, mode, seed, go, keys, all_=False, times=None):
        """The switches of the probe binary that make the difference go away (the first one, or `all_`)."""
        found, times = [], times or (3 if mode in ("fast", "split") else 1)
        limit = min(60, max(5, 40 * go.wall)) if any(k.startswith("hang") for k in keys) else None
        for switch in self.switches if "probe" in self.bins else ():
            name, _, value = switch.rstrip("+").partition("=")
            if "FAST" in name and mode not in ("fast", "split"):
                continue
            for _ in range(times):
                our = self.ask("probe", program, mode, seed, limit, {name: value or "1"})
                if keys & {short(k) for k, _, _ in compare(go, our)}:
                    break
            else:
                found.append(switch)
                if not all_:
                    break
        return found


def diagnostics(out):
    """The diagnostics of an output: [((file, line, column, code), message)], and all other lines. With --pretty the
    code frame and the related information are a part of the message."""
    found, rest = [], []
    pretty = "\x1b[" in out
    if pretty:
        out = re.sub(r"\x1b\[[\d;]*m", "", out)
    for line in out.split("\n"):
        m = (PRETTY if pretty else DIAG).match(line)
        if m:
            found.append([(m[1] or "", int(m[2] or 0), int(m[3] or 0), int(m[5])), m[6]])
        elif found and not rest and (line.startswith("  ") or pretty and not line.startswith("Found ")):
            found[-1][1] += "\n" + line
        elif line:
            rest.append(line)
    return [tuple(x) for x in found], rest


def shape(text):
    """A text without its names, to group equal differences."""
    text = re.sub(r"\"[^\"\n]*\"|'[^'\n]*'|`[^`\n]*`", "s", text)
    text = re.sub(r"\b[A-Za-z_$][\w$]*\b", lambda m: m[0] if m[0] in WORDS else "x", text)
    return re.sub(r"\d+", "0", re.sub(r"\s+", " ", text)).strip()[:60]


def crash_text(a):
    """The panic message and its place."""
    text = a.err or a.out
    m = re.search(r"panicked at ([^\n]*)\n?([^\n]*)", text)
    if m:
        place = re.sub(r":\d+:?$", "", m[1].strip().rstrip(":"))
        return re.sub(r"\d+", "0", f"{place.split('/')[-1]} {m[2][:100]}")
    m = re.search(r"(panic:|fatal error:|internal error|stack overflow)[^\n]*", text)
    return re.sub(r"0x[0-9a-f]+|\d+", "0", m[0][:120]) if m else f"exit {a.code}"


def no_ids(answer):
    """The answer without the symbol ids in the texts of late bound names (`@name@12`): they come from a counter of all threads."""
    answer = copy.copy(answer)
    answer.out = re.sub(r"(@[^@\s'\"]+@)\d+", r"\1", answer.out)
    answer.files = {n: re.sub(rb"(@[^@\s'\"]+@)\d+", rb"\1", t) for n, t in answer.files.items()}
    return answer


def lines_of(answer):
    """The errors of an answer and the lines of its files, without an order and without symbol ids."""
    answer = no_ids(answer)
    errors = collections.Counter((*at, text) for at, text in diagnostics(answer.out)[0])
    return {*errors.items(), *((n, line) for n, t in answer.files.items() if not n.endswith((".map", ".tsbuildinfo")) and "/trace/" not in n
                               for line in t.split(b"\n"))}


def go_site(err):
    """The line of Go's source where a crash began. A stack overflow has no such line."""
    trace = err.partition("\ngoroutine ")[2].partition("\n\ngoroutine ")[0]
    frames = re.findall(r"^(\S[^\n]*)\n\t(\S+?):(\d+)", trace, re.M) if "stack overflow" not in err else []
    last = max((i for i, f in enumerate(frames) if f[0].startswith("panic(")), default=-1)
    return next((f"{f.split('/internal/')[-1]}:{n}" for name, f, n in frames[last + 1:] if not re.match(r"runtime|\S*/internal/debug\.", name)), "")


def crash_lines(a):
    """What a crash prints before the stack: the panic values, and the signal line when it is there."""
    m = re.search(r"^(?:panic: |fatal error: )[\s\S]*?(?=\n\n|\ngoroutine |\Z)", a.err, re.M)
    return re.sub(r"pc=0x[0-9a-f]+", "pc=", m[0]) if m else f"exit {a.code}: {a.err[:400]}" if a.state == "crash" else f"no crash, exit {a.code}"


def compare_crash(go, our):
    """Go crashed. Ours must crash with the same lines and exit code. With one thread the output before it is equal too:
    with more threads the crash comes at another moment in each run."""
    text = crash_text(go).partition(" [recovered")[0]
    key = f"go crash {text} {go_site(go.err)}".rstrip()
    a, b = crash_lines(go), crash_lines(our)
    if "stack overflow" in a and our.code != 70:  # the limit of Go's stack, 1 GB. Ours can end with an answer (its frames are
        return []  # smaller), with the text and the signal of Rust (gostd/stack.rs), or at the memory limit of this tool
    if "Debug failure. False expression" in a and our.state != "crash":  # the port goes on where only a debug.Assert of Go stops
        return []  # (decision sweepN3-go-assert-2026-10-01)
    if "[signal" not in b:  # the port has not the address of each nil dereference
        a = re.sub(r"\n\[signal [^\n]*", "", a)
    if a != b or go.code != our.code:
        return [(key, "", f"exit code: go {go.code}, ours {our.code}\n  go:   {a[:500]}\n  ours: {b[:500]}")]
    if not go.single:
        return []
    out = []
    if go.out != our.out:
        out.append((key + " (stdout)", "", f"go: {go.out[:600]!r}\n  ours: {our.out[:600]!r}"))
    files = [n for n in sorted({*go.files, *our.files}) if mask_generated(go.files.get(n, b"-"), True) != mask_generated(our.files.get(n, b"-"), True)
             and not n.endswith(".map") and "/trace/" not in n]
    if files:
        out.append((key + " (files)", files[0], "\n  ".join(f"{n}: go {len(go.files.get(n, b''))} bytes, ours {len(our.files.get(n, b''))} bytes" for n in files[:8])))
    return out


def compare(go, our):
    """The differences between two answers: [(key, file, detail)]. The same key means the same kind of difference."""
    if go.state == "crash":
        return compare_crash(go, our)
    if our.state != "ok":
        return [(f"{our.state}: {crash_text(our) if our.state == 'crash' else ''}", "", (our.err or our.out)[:1500])]
    out = []
    if go.out != our.out:
        a, arest = diagnostics(go.out)
        b, brest = diagnostics(our.out)
        left, right = collections.Counter(a), collections.Counter(b)
        lost, more = list((left - right).elements()), list((right - left).elements())
        for at, text in lost:
            twin = next((m for m in more if m[0] == at), None)
            if twin:
                more.remove(twin)
                out.append((f"text TS{at[3]}", at[0], f"{at[0]}({at[1]},{at[2]}) TS{at[3]}\n  go:   {text}\n  ours: {twin[1]}"))
            else:
                out.append((f"missing TS{at[3]}", at[0], f"{at[0]}({at[1]},{at[2]}) TS{at[3]}: {text}"))
        for at, text in more:
            out.append((f"extra TS{at[3]}", at[0], f"{at[0]}({at[1]},{at[2]}) TS{at[3]}: {text}"))
        if not out and a != b:
            k = next(k for k in range(len(a)) if a[k] != b[k])
            out.append(("order of diagnostics", a[k][0][0], f"go: {a[k]}\n  ours: {b[k]}"))
        stats = [dict((m[1], m[2]) for m in STAT.finditer("\n".join(r)) if m[1] in STATS) for r in (arest, brest)]
        for name in STATS:
            if stats[0].get(name) != stats[1].get(name):
                out.append((f"count {name}", "", f"{name}: go {stats[0].get(name)}, ours {stats[1].get(name)}"))
        if not stats[0]:
            x = next(((p, q) for p, q in zip(arest + [""], brest + [""]) if p != q), None)
            if x or len(arest) != len(brest):
                out.append(("other output", "", f"go: {(x or arest)[0]!r}\n  ours: {(x or brest)[-1]!r}"[:1500]))
    if go.code != our.code:
        out.append((f"exit code {go.code} {our.code}", "", f"exit code: go {go.code}, ours {our.code}"))
    if go.err != our.err:
        out.append(("stderr", "", f"go: {go.err[:300]!r}\n  ours: {our.err[:300]!r}"))
    for name in sorted({*go.files, *our.files}):
        x, y = go.files.get(name), our.files.get(name)
        # Go writes the number of a generated name in the private names of a class without a name. The map of such a file has
        # other columns.
        if GENERATED.search(x or b""):
            x, y = (z and mask_generated(z, go.single) for z in (x, y))
        elif name.endswith(".map") and GENERATED.search(go.files.get(name[:-4], b"")):
            continue
        kind = name.rsplit(".", 1)[-1]
        if name.endswith("/trace.json") and go.single and None not in (x, y):
            a, b = trace_events(x), trace_events(y)
            k = next((k for k in range(max(len(a), len(b))) if a[k:k + 1] != b[k:k + 1]), None)
            if k is not None:
                out.append(("trace events", "", f"event {k}\n  go:   {a[k:k + 2]}\n  ours: {b[k:k + 2]}"[:1500]))
            continue
        if "/trace/" in name:
            if "/types_" not in name:  # the events depend on the threads
                continue
            # The symbol ids in the names of unique symbols come from a counter of all threads.
            x, y = (re.sub(rb"(__@[^@\"]+@)\d+", rb"\1", z or b"") for z in (x, y))
            kind = "trace order"
            left, right = (collections.Counter(TYPE_NAME.findall(z)) for z in (x, y))
            if left != right:
                out.append(("trace types", "", "\n".join(f"{w} {n} times: {t}" for w, c in (("only go", left - right), ("only ours", right - left))
                                                       for t, n in list(c.items())[:4])[:1500]))
                continue
        if x == y:
            continue
        if re.search(r"\.d\.[cm]?ts$", name):
            kind = "d.ts"
        source = re.sub(r"(?:\.d)?\.[cm]?[jt]sx?(?:\.map)?$", "", name.removeprefix("out/").removeprefix("types/"))
        if x is None or y is None:
            out.append((f"file .{kind} {'extra' if x is None else 'missing'}", source, name))
            continue
        p, q = first_change(x.decode("utf-8", "replace"), y.decode("utf-8", "replace"))
        out.append((f"file .{kind}" + (f": {shape(p[1])} / {shape(q[1])}" if kind != "map" else ""), source,
                    f"{name}:{p[0]}\n  go:   {p[1][:600]}\n  ours: {q[1][:600]}"))
    return out


def trace_events(raw):
    """The events of a trace that do not depend on the time, with one thread. Go emits the files of an incremental
    program in a random order."""
    events = [json.dumps([e["ph"], e["cat"], e["name"], e.get("args"), e["tid"]], sort_keys=True) for e in json.loads(raw) if e["ph"] not in "XM"]
    return sorted(events) if any('"emitBuildInfo"' in e for e in events) else events


def first_change(x, y):
    a, b = x.split("\n"), y.split("\n")
    k = next((k for k in range(min(len(a), len(b))) if a[k] != b[k]), min(len(a), len(b)))
    if k < min(len(a), len(b)) and len(a[k]) > 500:  # a map or a trace in one line
        i = next((i for i in range(min(len(a[k]), len(b[k]))) if a[k][i] != b[k][i]), 0)
        a[k], b[k] = a[k][max(0, i - 80):i + 200], b[k][max(0, i - 80):i + 200]
    return (k + 1, a[k] if k < len(a) else "<end>"), (k + 1, b[k] if k < len(b) else "<end>")


def short(key):
    """The key without the shape of a line: two programs with one cause can have other lines."""
    return key.split(": ")[0] if key.startswith("file") else key


# ---------------------------------------------------------------------------------------------------------------
# Reduction


def fewer(items, good, spend):
    """The items that `good` needs: takes away parts of half the size, a quarter, and so on."""
    size = max(1, len(items) // 2)
    while items and spend():
        i, hit = 0, False
        while i < len(items) and spend():
            trial = items[:i] + items[i + size:]
            if good(trial):
                items, hit = trial, True
            else:
                i += size
        if size == 1 and not hit:
            break
        if size > 1 or not hit:
            size = max(1, size // 2)
    return items


# The errors of the parser. (The checker also gives some errors with a number below 2000.)
PARSER = {1002, 1003, 1005, 1007, 1009, 1010, 1011, 1012, 1109, 1110, 1121, 1124, 1125, 1126, 1127, 1128, 1129, 1130, 1131, 1132, 1134,
          1135, 1136, 1137, 1138, 1139, 1140, 1141, 1142, 1144, 1145, 1146, 1160, 1161, 1177, 1178, 1179, 1180, 1181, 1199, 1351, 1357,
          1358, 1359, 1381, 1382, 1386, 1389, 1390, 1434, 1435, 1436, 1437, 1438, 1440, 1441, 1442, 1472, 1477, 17002, 17008, 17012, 17014}


def parser_errors(go):
    return {at[3] for at, _ in diagnostics(go.out)[0]} & PARSER


class Reducer:
    def __init__(self, lab, program, mode, seed, keys, with_main, go, seconds=150, tries=1):
        self.lab, self.program, self.mode, self.seed = lab, program, mode, seed
        self.broken = bool(parser_errors(go))  # a program without syntax errors stays so
        self.valid = not diagnostics(go.out)[0]  # and valid code stays valid
        self.keys = {short(k) for k in keys}
        self.state = go.state  # a crash of Go stays one
        self.with_main = with_main  # main gives Go's answer, and it must stay so
        self.end, self.tests = time.time() + seconds, 0
        self.hang = any(k.startswith("hang") for k in keys)
        self.tries = tries  # more than one for a difference that comes and goes

    def spend(self):
        return time.time() < self.end and self.tests < 1500

    def differs(self, program, mode=None):
        """True when the program still has a difference of the same kind."""
        mode = mode or self.mode
        self.tests += 1
        self.lab.write(program)
        go = self.lab.ask("go", program, mode, self.seed, 10)
        if go.state != self.state:
            return False
        limit = min(20, max(3, 30 * go.wall)) if self.hang else 60
        if self.valid and diagnostics(go.out)[0]:
            return False
        if not self.broken and parser_errors(go) or not any(
                {short(k) for k, _, _ in compare(go, self.lab.ask("ours", program, mode, self.seed, limit))} & self.keys
                for _ in range(self.tries)):
            return False
        if self.with_main:
            main = self.lab.ask("main", program, mode, self.seed, 10)
            return not {short(k) for k, _, _ in compare(go, main)} & self.keys
        return True

    def keep(self, **changes):
        p = self.program.but(**changes)
        if self.differs(p):
            self.program = p
            return True
        return False

    def run(self, suspects=()):
        p = self.program
        # First try only the files that have a difference.
        stems = {re.sub(r"_\d$", "", s.split("/")[0]) for s in suspects if s}
        for want in [next(iter(stems), None)] if len(stems) == 1 else [next(iter(stems), None), stems]:
            if want:
                want = want if isinstance(want, set) else {want}
                files = {n: t for n, t in p.files.items() if re.sub(r"_\d$", "", re.sub(r"\..*", "", n.split("/")[0])) in want
                         or n in want or n == "prelude.d.ts"}
                if files and len(files) < len(p.files) and self.keep(files=files):
                    break
        for mode in ("single", "default") if self.mode != "order" else ():
            if self.mode != mode and self.spend() and self.differs(self.program, mode):
                self.mode = mode
                break
        self.files()
        for name in list(self.program.args):
            args = [a for a in self.program.args if a != name]
            self.keep(args=args)
        for name in [n for n in self.program.options if n not in ("outDir", "noEmit")]:  # a file beside the source is input of the next run
            if self.spend():
                self.keep(options={k: v for k, v in self.program.options.items() if k != name})
        for round_ in range(4):
            before = sum(map(len, self.program.files.values()))
            for name in list(self.program.files):
                self.shrink_file(name)
            self.files()
            if not self.spend() or sum(map(len, self.program.files.values())) == before:
                break
        return self.program

    def files(self):
        names = list(self.program.files)
        if len(names) > 1:
            old = self.program.files
            fewer(names, lambda some: bool(some) and self.keep(files={n: old[n] for n in some}), self.spend)

    def put(self, name, text):
        return self.keep(files={**self.program.files, name: text})

    def shrink_file(self, name):
        text = self.program.files[name]
        bare = re.sub(r"\n\s*\n+", "\n", re.sub(r"^\s*//[^\n]*\n|/\*.*?\*/", "", text, flags=re.S | re.M))
        if bare != text and self.put(name, bare):
            text = bare
        if not re.search(r"\.[cm]?[jt]sx?$|\.json$", name.removesuffix(THEN)) or name == "tsconfig.json" + THEN and not self.lab.given:
            return
        # Statements, then the elements of each bracket from the outside to the inside.
        done = -2
        while self.spend():
            s = Source(self.program.files[name])
            todo = sorted(i for i in [-1, *s.groups()] if i > done)
            if not todo:
                break
            i = done = todo[0]
            parts = s.parts(i)
            all_ = set(parts)
            cut = lambda some: s.edit(*[(a, b, "") for a, b in all_ - set(some)])
            fewer(parts, lambda some: self.put(name, cut(some)), self.spend)
        # Whole brackets, clauses, and then small groups of tokens.
        for size in (0, 12, 6, 3, 2, 1):
            i = 0
            while self.spend():
                s = Source(self.program.files[name])
                if i >= len(s):
                    break
                if not size:
                    end = s.close.get(i)
                    if end and (self.put(name, s.edit((i, end + 1, ""))) or
                                end > i + 1 and s.text[i] == "{" and self.put(name, s.edit((i, end + 1, "{}")))):
                        continue
                    t = s.type_end(i)
                    if t and t > i + 1 and self.put(name, s.edit((i, t, "any"))):
                        pass
                    i += 1
                    continue
                if not self.put(name, s.edit((i, min(len(s), i + size), ""))):
                    i += 1 if size < 3 else size
        text = self.program.files[name]
        neat = re.sub(r"[ \t]+", " ", re.sub(r"\s*\n\s*", "\n", text)).strip() + "\n"
        if neat != text:
            self.put(name, neat)


# ---------------------------------------------------------------------------------------------------------------
# The fuzz run


class Fuzz:
    def __init__(self, args, pool, lab, out):
        self.args, self.pool, self.lab, self.out = args, pool, lab, out
        self.stats, self.codes, self.stops, self.block = collections.Counter(), collections.Counter(), collections.Counter(), None
        self.modes = args.modes.split(",") if args.modes else [m for m in MODES if m not in OTHER_MODES]

    # Blocks

    def run_block(self, n):
        rng = random.Random(f"{self.args.seed}/{n}")
        self.block, self.part = n, 0
        kinds = [(k, float(w)) for k, w in (x.split("=") for x in self.args.kinds.split(","))]
        kind = weighted(rng, kinds)
        self.kind = kind
        getattr(self, "block_" + kind)(rng)
        self.stats["blocks"] += 1
        self.stats["blocks " + kind] += 1

    def block_batch(self, rng):
        """150 changed cases: one run without a type check finds the ones without syntax errors, and these go in
        programs of 20 to 50."""
        tsx, js = rng.random() < 0.25, rng.random() < 0.18
        pool = self.pool.js if js else self.pool.batch
        start = rng.randrange(len(pool))
        near = rng.random() < 0.5  # neighbors have the same subject
        cases = []
        for k in range(rng.choice([60, 100, 150])):
            u = pool[(start + k) % len(pool)] if near else choose(rng, pool)
            cases.append(self.changed(rng, u, f"c{k:03}", tsx, js))
        options = random_options(rng)
        if js:
            options.update(allowJs=True, checkJs=True)
            options.pop("isolatedDeclarations", None)
        bad = self.syntax(rng, cases, options)
        good = [c for c in cases if not bad & set(c)]
        wrong = [c for c in cases if bad & set(c)]
        rng.shuffle(good)
        while good:
            size = rng.randint(20, 50)
            some, good = good[:size], good[size:]
            o = random_options(rng)
            if js:
                o.update(allowJs=True, checkJs=True)
            self.semantic(rng, {n: t for c in some for n, t in c.items()}, o)
        if wrong and rng.random() < 0.5:  # the emit of broken files
            files = {n: t for c in wrong[:40] for n, t in c.items()}
            o = {**random_options(rng), "outDir": "out", "declaration": True}
            if js:
                o.update(allowJs=True)
            self.compare(rng, Program(files, valid(rng, o)), self.a_mode(rng))

    def changed(self, rng, u, stem, tsx, js):
        """The files of a case after changes, as modules in the directory or the file `stem`."""
        force = lambda t: t if re.search(r"^\s*export\b", t, re.M) else t + "\nexport {};\n"
        if u.single:
            text = change(rng, next(iter(u.files.values())), self.pool, table=JS_CHANGES if js else CHANGES)
            if rng.random() < 0.06 and not js:  # two cases in one file
                o = choose(rng, self.pool.texts)
                text += "\n" + change(rng, next(iter(o.files.values())), self.pool, rng.choice([0, 1]))
            ext = os.path.splitext(u.code[0])[1]
            if ext in (".ts", ".tsx") and not u.code[0].endswith(".d.ts"):
                ext = ".tsx" if tsx or ext == ".tsx" else weighted(rng, [(".ts", 30), (".mts", 1), (".cts", 1), (".d.ts", 1)])
                if ext in (".ts", ".tsx", ".mts") and rng.random() < 0.12:
                    return split_modules(rng, text, stem, ext)
            elif u.code[0].endswith(".d.ts"):
                ext = ".d.ts"
            return {stem + ext: force(text)}
        out = {}
        for name, text in u.files.items():
            if re.search(r"(?:ts|js)config[^/]*\.json$", name):
                continue
            if name in u.code and rng.random() < 0.6:
                text = change(rng, text, self.pool, rng.choice([0, 1, 1, 2, 3]), JS_CHANGES if re.search(r"\.[cm]?jsx?$", name) else CHANGES)
            out[f"{stem}/{name}"] = text
        return out

    def syntax(self, rng, cases, options):
        """Compares the parse and the emit of the cases without a check. Returns the files with syntax errors."""
        files = {n: t for c in cases for n, t in c.items()}
        o = {k: v for k, v in options.items() if k in ("target", "module", "moduleResolution", "jsx", "removeComments", "allowJs",
                                                       "experimentalDecorators", "useDefineForClassFields", "verbatimModuleSyntax",
                                                       "isolatedModules", "noEmitHelpers", "newLine", "preserveConstEnums")}
        o.update(noCheck=True, noLib=True, noResolve=True, outDir="out", **({"sourceMap": True} if rng.random() < 0.3 else {}))
        go = self.compare(rng, Program(files, o), choose(rng, ["default", "single"]), what="syntax")
        if go is None:
            return set(files)
        return {at[0] for at, _ in diagnostics(go.out)[0]}

    def a_mode(self, rng):
        table = [("default", 5), ("fast", 4), ("split", 3), ("single", 3), ("two", 2), ("again", 5), ("build", 4)]
        return weighted(rng, [(m, w) for m, w in table if m in self.modes] or [(self.modes[0], 1)])

    def then(self, rng, program, mode):
        """The program with a second state (see `Lab.twice`): changed, new and removed files, and another option."""
        files, o = dict(program.files), dict(program.options)
        if mode == "again" or rng.random() < 0.5:
            o["incremental"] = True
        if mode == "build":
            o["outDir"] = "out"  # it always writes a build info
        code = [n for n in files if re.search(r"\.[cm]?[jt]sx?$", n)]
        for n in rng.sample(code, min(len(code), rng.choice([1, 1, 2, 3]))) if rng.random() < 0.9 else ():
            t, r = files[n], rng.random()
            if r < 0.08:
                t = GONE
            elif r < 0.25:
                t += "\nexport const then1 = 1;\n"
            elif r < 0.35:
                t += "\nlet then2: string = 1;\n"
            elif r < 0.45:
                t = "\n" + t  # only the positions change
            else:
                t = change(rng, t, self.pool, rng.choice([1, 1, 2]), JS_CHANGES if re.search(r"\.[cm]?jsx?$", n) else CHANGES)
            if t != files[n]:
                files[n + THEN] = t
        packages = [n for n in files if n.endswith("package.json")]
        if packages and rng.random() < 0.15:
            n = choose(rng, packages)
            files[n + THEN] = choose(rng, [GONE, "{}", re.sub(r'"(?:types|main|exports|type|imports)"', '"was"', files[n], count=1), re.sub(r"\./\w+", "./index", files[n], count=1)])
        if code and rng.random() < 0.12:
            n = choose(rng, code)
            stem, ext = split_ext(n)
            files[(stem + choose(rng, [e for e in CODE_EXT if e != ext]) if rng.random() < 0.6 else f"{stem}/index.ts") + THEN] = files[n]
            if rng.random() < 0.5:
                files[n + THEN] = GONE
        if rng.random() < 0.08 and code:
            files["then.ts" + THEN] = f'import * as z from "./{re.sub(r"(?:[.]d)?[.][cm]?[jt]sx?$", "", choose(rng, code))}";\nexport const then3 = z;\n'
        if rng.random() < 0.3:
            k, v = choose(rng, [(k, v) for k in ("strict", "noImplicitAny", "noEmit", "declaration", "noCheck", "skipLibCheck", "sourceMap",
                                                 "noUnusedLocals", "removeComments", "declarationMap", "emitDeclarationOnly", "composite",
                                                 "noEmitOnError", "allowJs", "checkJs") for v in (True, False)] + [("target", choose(rng, TARGETS))] * 3)
            files["tsconfig.json" + THEN] = json.dumps({k: None if o.get(k) == v else v})
        return program.but(files=files, options=o)

    def semantic(self, rng, files, options, what="check", output=output_options):
        if self.modes == ["order"]:  # only modules: the merge of global names has the order of the files too
            files = {n: t + "\nexport {};\n" if re.search(r"(?<!\.d)\.[cm]?[jt]sx?$", n) and "node_modules" not in n else t for n, t in files.items()}
        if "dom" not in options.get("lib", ["dom"]):
            files = {"prelude.d.ts": PRELUDE, **files}
        output(rng, options)
        args = []
        mode = self.a_mode(rng)
        if mode in ("default", "single", "two"):
            r = rng.random()
            if r < 0.65:
                args = ["--extendedDiagnostics"]
            elif r < 0.8:
                args = ["--generateTrace", "out/trace"]
        if rng.random() < 0.15:
            args = [*args, "--pretty"]
        program = Program(files, options, args=args)
        if mode in ("again", "build"):
            program = self.then(rng, program.but(args=choose(rng, [[], ["--listEmittedFiles"], ["--listEmittedFiles"], ["--extendedDiagnostics"]])), mode)
        return self.compare(rng, program, mode, what)

    def block_case(self, rng):
        """Single cases (or two in one program) with their own files and options."""
        for _ in range(12):
            units = [choose(rng, self.pool.cases)]
            if rng.random() < 0.3:
                units.append(choose(rng, self.pool.cases))
            files, own = {}, {}
            for u in units:
                for name, text in u.files.items():
                    if re.search(r"(?:ts|js)config[^/]*\.json$", name) and "node_modules" not in name:
                        continue
                    if name in u.code and rng.random() < 0.8:
                        text = change(rng, text, self.pool, table=JS_CHANGES if re.search(r"\.[cm]?jsx?$", name) else CHANGES)
                    while name in files:
                        name = "x_" + posixpath.basename(name)
                    files[name] = text
                for k, v in u.options.items():
                    if k not in ("traceresolution", "noemit", "outdir", "declarationdir", "rootdir", "checkers", "pretty", "nolib",
                                 "listfiles", "explainfiles", "tsbuildinfofile", "incremental", "composite", "locale", "maproot",
                                 "sourceroot", "generatecpuprofile", "listemittedfiles", "diagnostics", "extendeddiagnostics"):
                        own[DC.OPTIONS[k]] = option_value(k, v)
            for k in ("sourceMap", "inlineSourceMap", "inlineSources", "declaration", "declarationMap", "emitDeclarationOnly",
                      "allowImportingTsExtensions", "isolatedDeclarations", "noEmitOnError"):
                own.pop(k, None)
            if not any(re.search(r"\.[cm]?[jt]sx?$", n) and "node_modules" not in n for n in files):
                continue
            if any(re.search(r"\.[cm]?jsx?$", n) for n in files):
                own["allowJs"] = True
            keep = rng.random()
            o = dict(own) if keep < 0.5 else random_options(rng, own if keep < 0.8 else None)
            if own.get("allowJs"):
                o["allowJs"] = True
                o.pop("isolatedDeclarations", None)
            if "module" in o and o["module"].lower().startswith("node") and not str(o.get("moduleResolution", "")).lower().startswith("node"):
                o.pop("moduleResolution", None)
            if "module" not in o and str(o.get("moduleResolution", "")).lower().startswith("node"):
                o["module"] = o["moduleResolution"]
            self.semantic(rng, files, valid(rng, o), "case")

    def modules(self, rng, kind=Gen):
        """Modules of random code. Some of them import names of each other."""
        files, made = {}, []
        tsx = rng.random() < 0.1
        for k in range(rng.randint(8, 36)):
            g = (MoreGen if kind is JsGen and rng.random() < 0.25 else kind)(rng)
            ext = "." + g.ext
            head = []
            for stem, o in rng.sample(made, min(len(made), rng.choice([0, 0, 1, 2]))):
                for name in rng.sample(sorted(o.arity), min(len(o.arity), rng.randint(1, 3))):
                    mine = f"{name}_{stem}"
                    head.append(f"import {{ {name} as {mine} }} from \"./{stem}\";")
                    g.arity[mine] = o.arity[name]
                    for of, to in ((o.types, g.types), (o.values, g.values), (o.classes, g.classes)):
                        if name in of:
                            to.append(mine)
            text = "\n".join([*head, g.module(rng.choice([4, 8, 12, 20]))])
            if made and rng.random() < 0.15:  # a circular import
                stem, o = choose(rng, made)
                if g.arity:
                    name, to = choose(rng, sorted(g.arity)), f"{stem}.{o.ext}"
                    files[to] = f"import {{ {name} as z{k} }} from \"./g{k:02}\";\n{files[to]}export const y{k} = z{k};{'' if o.ext == 'js' else f' export type Y{k} = z{k};'}\n"
            if rng.random() < 0.25:
                text = change(rng, text, self.pool, rng.choice([1, 1, 2]), JS_CHANGES if g.ext == "js" else CHANGES)
            files[f"g{k:02}{ext}"] = text
            made.append((f"g{k:02}", g))
        return {n + "x": t for n, t in files.items()} if tsx else files

    def block_more(self, rng):
        self.block_gen(rng, MoreGen if rng.random() < 0.65 else JsGen)

    def block_gen(self, rng, kind=Gen):
        for _ in range(4):
            files = self.modules(rng, kind)
            o = random_options(rng)
            o.pop("isolatedModules", None), o.pop("verbatimModuleSyntax", None)
            if kind is JsGen:
                o.update(allowJs=True, checkJs=rng.random() < 0.92)
                o.pop("isolatedDeclarations", None)
            go = self.semantic(rng, files, o, "gen")
            if go and self.stopped(go):  # a change made a syntax error: again without these files
                bad = {at[0] for at, _ in diagnostics(go.out)[0]}
                self.semantic(rng, {n: t for n, t in files.items() if n not in bad}, o, "gen")

    def block_clean(self, rng):
        """Code without errors: the statements with an error go away until Go finds none. The fast modes must give the
        output of Go for it, whatever checker gets a file."""
        for _ in range(4):
            js, files = False, {}
            if rng.random() < 0.5:
                files = self.modules(rng)
            else:
                js = rng.random() < 0.25
                for k in range(rng.randint(15, 40)):
                    some = self.changed(rng, choose(rng, self.pool.js if js else self.pool.batch), f"c{k:03}", False, js)
                    if not some:
                        continue
                    (name, text), *more = some.items()
                    stem, ext = split_ext(name)
                    if not more and ext in (".ts", ".tsx", ".mts", ".js") and rng.random() < 0.7:  # what a checker met before is only seen over an import
                        some = split_modules(rng, text, stem, ext)
                    files.update(some)
            o = {k: v for k, v in random_options(rng).items() if k not in (
                "noUnusedLocals", "noUnusedParameters", "erasableSyntaxOnly", "verbatimModuleSyntax", "isolatedModules", "noEmit")
                and (k != "isolatedDeclarations" or rng.random() < 0.2)}
            o = valid(rng, {**o, "declaration": True, "outDir": "out"})
            if js:
                o.update(allowJs=True, checkJs=True)
                o.pop("isolatedDeclarations", None)
            found = True
            for n in range(12):
                program = Program(files, o)
                self.lab.write(program)
                go = self.lab.ask("go", program, "default")
                found = go.state != "ok" or diagnostics(go.out)[0]
                if go.state != "ok" or not found:
                    break
                files = self.without(files, found, n)
            if not found:
                self.stats["clean lines"] += sum(t.count("\n") for t in files.values())
                for mode in ("split", "split", "split", "fast", "default"):
                    if mode in self.modes:
                        self.compare(rng, program, mode, "clean")

    @staticmethod
    def without(files, found, n):
        """The files without the statements that have an error: first the inner statements, later those of the file."""
        places, out = collections.defaultdict(set), dict(files)
        for (name, line, column, _), _ in found:
            places[name].add((line, column))
        for name in places.keys() & files.keys():
            s, lines = Source(files[name]), [0, *(m.end() for m in re.finditer("\n", files[name]))]
            starts = list(itertools.accumulate((len(a) + len(b) for a, b in zip(s.lead, s.text)), initial=0))
            starts = [a + len(b) for a, b in zip(starts, s.lead)]
            cuts = set()
            for line, column in places[name]:
                i = max(0, bisect.bisect_right(starts, lines[min(line, len(lines)) - 1] + column - 1) - 1)
                inside = [g for g, end in s.close.items() if s.text[g] == "{" and g < i < end] if n < 4 else ()
                cuts |= {(a, b) for a, b in s.parts(max(inside, default=-1)) if a <= i < b}
            out[name] = s.edit(*((a, b, "") for a, b in cuts))
            if not re.search(r"\b(?:import|export)\b", out[name]):
                out[name] += "\nexport {};\n"
        return out

    def block_emit(self, rng):
        """Modules with all kinds of syntax, and only the emit of js files, without lib files. Most have type errors."""
        tsx = rng.random() < 0.3
        files = {f"e{k}.ts{'x' * tsx}": EmitGen(rng, tsx).module(rng.choice([1, 2, 3, 5, 8])) for k in range(rng.randint(30, 90))}
        for name in list(files):
            if rng.random() < 0.3:
                files[name] = change(rng, files[name], self.pool, 1)
        for _ in range(3):
            o = {k: v for k, v in random_options(rng).items() if k not in ("lib", "strict", "skipLibCheck", *STRICT)}
            o.update(noLib=True, outDir="out", target=choose(rng, TARGETS), noCheck=rng.random() < 0.7)
            if rng.random() < 0.5:
                o["sourceMap"] = True
            go = self.compare(rng, Program(files, o), self.a_mode(rng), "emit")
            # One time with the syntax errors, then without these files.
            bad = parser_errors(go) and {at[0] for at, _ in diagnostics(go.out)[0]} if go else ()
            files = {n: t for n, t in files.items() if n not in bad}

    def block_print(self, rng):
        """All syntax with comments and odd line ends: js, d.ts and map files, with the options for paths, comments and helpers."""
        tsx = rng.random() < 0.35
        files = {}
        for k in range(rng.randint(15, 50)):
            r = rng.random()
            if r < 0.75:
                text = PrintGen(rng, tsx).module(rng.choice([1, 2, 3, 5]))
            elif r < 0.85:
                text = Gen(rng).module(rng.choice([2, 5, 8]))
            else:
                text = next(iter(choose(rng, self.pool.batch).files.values()))
            if rng.random() < 0.7:
                text = noise(rng, text)
            if rng.random() < 0.15:
                text = change(rng, text, self.pool, 1)
            if rng.random() < 0.06:
                text = change_text(rng, Source(text), self.pool) or text
            ext = ".tsx" if tsx else weighted(rng, [(".ts", 20), (".mts", 1), (".cts", 1), (".js", 2)])
            files[choose(rng, ["", "", "", "s/", "s/t/"]) + f"e{k}{ext}"] = text
        for n in range(4):
            o = {k: v for k, v in random_options(rng).items() if k not in ("strict", "skipLibCheck", *STRICT)}
            o.update(outDir="out", target=choose(rng, TARGETS), noCheck=rng.random() < 0.6, allowJs=True)
            if rng.random() < 0.8:
                o.pop("lib", None)
                o["noLib"] = True
            if rng.random() < 0.6:
                o["declaration"] = True
                for name, share in (("declarationMap", .5), ("stripInternal", .2), ("emitDeclarationOnly", .05), ("isolatedDeclarations", .1)):
                    if rng.random() < share:
                        o[name] = True
                if o.get("isolatedDeclarations"):
                    o.pop("allowJs")
                if rng.random() < 0.15:
                    o["declarationDir"] = choose(rng, ["out/types", "out/a/b"])
            r = rng.random()
            if r < 0.7:
                o["sourceMap" if r < 0.55 else "inlineSourceMap"] = True
                for name, value, share in (("inlineSources", True, .3), ("mapRoot", choose(rng, ["maps", "http://x/y", "out/m/"]), .1),
                                           ("sourceRoot", choose(rng, ["src", "http://x/z/", "/abs"]), .1)):
                    if rng.random() < share and not (name == "mapRoot" and r >= 0.55):
                        o[name] = value
            for name, value, share in (("rootDir", ".", .5), ("newLine", choose(rng, ["crlf", "lf"]), .15), ("emitBOM", True, .05), ("removeComments", True, .1),
                                       ("importHelpers", True, .1), ("jsxFactory", choose(rng, ["h", "a.b.c"]), .15), ("jsxFragmentFactory", "F", .1),
                                       ("reactNamespace", "R", .05), ("jsxImportSource", "p", .15), ("rewriteRelativeImportExtensions", True, .1),
                                       ("esModuleInterop", False, .1), ("moduleDetection", choose(rng, ["force", "legacy", "auto"]), .2), ("noEmitHelpers", True, .05)):
                if rng.random() < share:
                    o[name] = value
            if o.get("jsxFactory"):
                o.pop("reactNamespace", None)
                if str(o.get("jsx", "react")) != "react":
                    o["jsx"] = "react"
            else:
                o.pop("jsxFragmentFactory", None)
            if o.get("jsx", "react") in ("react", "preserve", "react-native"):
                o.pop("jsxImportSource", None)
            else:
                o.pop("reactNamespace", None)
            more = {"node_modules/tslib/index.d.ts": "export declare const __rest: any, __decorate: any;"} if o.get("importHelpers") and rng.random() < 0.6 else {}
            args = ["--listEmittedFiles"] if rng.random() < 0.05 else []
            go = self.compare(rng, Program({**files, **more}, valid(rng, o), args=args), self.a_mode(rng), "print")
            # One time with the syntax errors, then without these files.
            bad = parser_errors(go) and {at[0] for at, _ in diagnostics(go.out)[0]} if go and n == 0 else ()
            files = {n: t for n, t in files.items() if n not in bad}
            if not files:
                break

    def block_dts(self, rng):
        """Small modules that import each other, for the declaration emit."""
        for _ in range(4):
            files, made, homes = {}, [], choose(rng, [[""], [""], ["", "a/"], ["", "a/", "a/b/"]])
            for k in range(rng.randint(10, 40)):
                home = choose(rng, homes)
                g = DtsGen(rng, [(p if (p := posixpath.relpath(path, home or ".")).startswith(".") else "./" + p, m) for path, m in made]
                           if rng.random() < 0.9 else [])
                text = g.module(rng.choice([2, 3, 5, 8]))
                if rng.random() < 0.15:
                    text = change(rng, text, self.pool, rng.choice([1, 1, 2]))
                files[f"{home}d{k:02}{'.d' * (rng.random() < .05)}.ts"] = text
                made.append((f"{home}d{k:02}", g))
            o = random_options(rng)
            go = self.semantic(rng, files, valid(rng, o), "dts", dts_options)
            if go and self.stopped(go):  # a syntax error: again without these files
                bad = {at[0] for at, _ in diagnostics(go.out)[0]}
                self.semantic(rng, {n: t for n, t in files.items() if n not in bad}, valid(rng, o), "dts", dts_options)

    def block_names(self, rng):
        for _ in range(3):
            js = rng.random() < 0.2
            files = {f"n{k:02}.{'js' if js and rng.random() < 0.8 else 'ts'}": "" for k in range(rng.randint(20, 50))}
            files = {n: names_module(rng, n.endswith("js")) for n in files}
            o = random_options(rng)
            o.pop("isolatedModules", None), o.pop("verbatimModuleSyntax", None)
            if js:
                o.update(allowJs=True, checkJs=rng.random() < 0.8)
            for _ in range(2):
                go = self.semantic(rng, files, dict(o), "names")
                bad = {at[0] for at, _ in diagnostics(go.out)[0]} if go and parser_errors(go) else ()
                files = {n: t for n, t in files.items() if n not in bad}
                if not bad or not files:
                    break

    def block_jsx(self, rng):
        for _ in range(3):
            files = {f"j{k:02}.tsx": jsx_module(rng) for k in range(rng.randint(8, 25))}
            o = random_options(rng)
            o.pop("isolatedModules", None), o.pop("verbatimModuleSyntax", None)
            o["jsx"] = choose(rng, ["preserve", "react", "react", "react-jsx", "react-jsxdev", "react-native"])
            space = "namespace JSX {\n" + jsx_namespace(rng) + "\n}"
            files["jsx.d.ts"] = "declare " + space + "\ndeclare var React: any;\n"
            if o["jsx"] in ("react-jsx", "react-jsxdev") or rng.random() < 0.2:  # the namespace of the module, not the global one
                names = "jsx jsxs jsxDEV Fragment createElement".split()
                for m in ("jsx-runtime", "jsx-dev-runtime"):
                    files[f"node_modules/react/{m}.d.ts"] = (space if rng.random() < 0.5 else "").replace("namespace", "export namespace", 1) + "\n" + "".join(f"export declare const {n}: any;\n" for n in names)
                files["node_modules/react/index.d.ts"] = "export declare const a: any;\n"
            if rng.random() < 0.4:
                jsx_factories(rng, files, o)
            for _ in range(2):
                go = self.semantic(rng, files, dict(o), "jsx")
                bad = {at[0] for at, _ in diagnostics(go.out)[0]} if go and parser_errors(go) else ()
                files = {n: t for n, t in files.items() if n not in bad or n.endswith(".d.ts")}
                if not bad:
                    break

    def block_big(self, rng):
        for _ in range(4):
            files = {f"b{k}.ts": big_module(rng) for k in range(rng.randint(2, 10))}
            if rng.random() < 0.3:
                name = choose(rng, sorted(files))
                files[name] = change(rng, files[name], self.pool, 1)
            self.semantic(rng, files, random_options(rng), "big")

    def block_project(self, rng):
        for _ in range(12):
            p = Project(rng)
            files, options = p.files, p.options()
            for name in list(files):
                if re.search(r"\.[cm]?[jt]sx?$", name) and rng.random() < 0.08:
                    files[name] = change(rng, files[name], self.pool, 1)
            mode, args = self.a_mode(rng), []
            r = rng.random()
            if r < 0.12:
                args = ["--explainFiles"]
            elif r < 0.2:
                args = ["--listFiles"]
            elif r < 0.45 and "single" in self.modes:
                mode, args = "single", ["--traceResolution"]
            elif r < 0.7 and mode in ("default", "single", "two"):
                args = ["--extendedDiagnostics"]
            if rng.random() < 0.1:
                args = [*args, "--pretty"]
            output_options(rng, options)
            roots = None
            if rng.random() < 0.3:  # only a part of the files are roots
                roots = [n for n in files if re.search(r"\.[cm]?[jt]sx?$", n) and "node_modules" not in n and rng.random() < 0.5]
            program = Program(files, options, roots or None, args, p.links)
            if mode in ("again", "build"):
                program = self.then(rng, program, mode)
            if program.root_files():
                self.compare(rng, program, mode, "project")

    def block_edits(self, rng):
        for _ in range(20):
            mode = self.a_mode(rng) if {"again", "build"} & set(self.modes) else "again"
            many = mode == "build" and rng.random() < 0.6
            parts = ["a/", "b/", "c/"][:rng.randint(2, 3)] if many else [""]
            e, o = Edits(rng, parts), edit_options(rng, mode == "build")
            files, again = e.files, dict(o)
            if rng.random() < 0.2:
                name = choose(rng, "strict declaration noEmit skipLibCheck noEmitOnError isolatedModules sourceMap declarationMap allowJs noUnusedLocals noCheck composite removeComments".split())
                again[name] = not o.get(name)
            args = rng.choice([[], ["--listEmittedFiles"], ["--extendedDiagnostics"], ["--singleThreaded"] if many or rng.random() < 0.3 else ["--explainFiles"] if rng.random() < 0.3 else ["--pretty"]])
            if many:  # each project refers to those before it
                own = {d: {**o, "composite": True, "outDir": f"../out/{d[0]}", **({} if o["module"] == "nodenext" else {"rootDir": "."} if rng.random() < 0.3 else {})} for d in parts}
                refs = {d: [{"path": "../" + p[0]} for p in parts[:i] if rng.random() < 0.97] for i, d in enumerate(parts)}
                config = lambda d, more: json.dumps({"compilerOptions": {**own[d], **more}, "include": ["*"], "references": refs[d]}) + "\n"
                files.update({d + "tsconfig.json": config(d, {}) for d in parts})
                files["tsconfig.json"] = json.dumps({"files": [], "references": [{"path": d[0]} for d in parts]}) + "\n"
                new = e.edit()
                if again != o:
                    d = choose(rng, parts)
                    new[d + "tsconfig.json"] = config(d, {k: v for k, v in again.items() if o.get(k) != v and k != "composite"})
                program = Program({**files, **{n + THEN: t for n, t in new.items()}}, {}, args=args)
            else:
                new = {n + THEN: t for n, t in e.edit().items()}
                if again != o:
                    new["tsconfig.json" + THEN] = json.dumps({k: v for k, v in again.items() if o.get(k) != v})
                program = Program({**files, **new}, {**o, "outDir": "out"}, args=args)
            self.compare(rng, program, mode, "edits")

    def block_config(self, rng):
        for _ in range(25):
            mode = self.a_mode(rng)
            c = Configs(rng, mode == "build")
            args = c.args(mode == "build")
            program = Program(c.files, {}, args=args, links=c.links)
            if mode in ("again", "build") and rng.random() < 0.8:
                for n in rng.sample(sorted(c.files), min(len(c.files), rng.choice([1, 1, 2]))):
                    t, r = c.files[n], rng.random()
                    if r < 0.2 and n != "tsconfig.json":
                        t = GONE
                    elif re.search(r"config|base|cfg", n):
                        again = Configs(rng, False)
                        again.config("x.json", 0, [])
                        t = choose(rng, [again.files["x.json"], c.noise(t), re.sub(r"\btrue\b", "false", t, count=1), t + " ", t.replace("}\n", ', "z": 1 }\n')])
                    else:
                        t = choose(rng, [t + "export const then1 = 1;\n", t + "let then2: string = 1;\n", "\n" + t, "", c.source(n)])
                    if t != c.files[n]:
                        c.files[n + THEN] = t
            self.compare(rng, program, mode, "config")

    # Comparison

    def compare(self, rng, program, mode, what="check"):
        """Runs the program in Go and in ours, and saves a difference. Returns the answer of Go, or None."""
        self.part += 1
        seed = rng.randrange(1 << 30)
        lab, st = self.lab, self.stats
        lab.write(program)
        go = lab.ask("go", program, mode)
        st["programs"] += 1
        st["files"] += len(program.files)
        st[f"programs {what}"] += 1
        st[f"mode {mode}"] += 1
        if go.state != "ok":
            st[f"go {go.state}"] += 1
            if go.state == "crash" and st["go crash"] <= 5:
                self.save(program, mode, seed, [("go " + crash_text(go), "", go.err[:1500])], "go-crash", go)
            if go.state == "crash" and mode != "order":
                our = lab.ask("ours", program, mode, seed)
                if found := compare(go, our):
                    self.difference(program, mode, seed, go, our, found)
            return None
        for at, _ in diagnostics(go.out)[0]:
            self.codes[at[3]] += 1
        if what == "check" and self.stopped(go):
            st["no type check"] += 1
            self.stops.update({at[3] for at, _ in diagnostics(go.out)[0]})
        our = lab.ask("ours", program, mode, seed)
        if our.wall > 3 and our.wall > 4 * go.wall and our.state != "hang":
            wall = min(our.wall, lab.ask("ours", program, mode, seed).wall)  # not a moment when the machine stood still
            if wall > 3 and wall > 4 * go.wall:
                st["slow"] += 1
                self.save(program, mode, seed, [("slow", "", f"seconds: go {go.wall:.2f}, ours {wall:.2f}")], "slow", go)
        found = compare(go, our)
        if found:
            self.difference(program, mode, seed, go, our, found)
        return go

    @staticmethod
    def stopped(go):
        """True when only syntax or option errors were reported, so that no type was checked."""
        codes = {at[3] for at, _ in diagnostics(go.out)[0]}
        return bool(codes) and all(c < 2000 or 5000 <= c < 7000 or 8000 <= c < 9000 or 17000 <= c < 19000 for c in codes)

    def order(self, program, seed, go, found):
        """Go against Go with the files in the reverse order: one record for each error code that changes."""
        moving = {short(k) for _ in range(3) for k, _, _ in compare(go, self.lab.ask("go", program, "order"))}
        moving |= {"file .tsbuildinfo", "other output"}  # these have the list of the files
        for sig, f in {signature("order", "", f[0], go): f for f in reversed(found) if short(f[0]) not in moving}.items():
            self.stats[sig] += 1
            self.save(program, "order", seed, [f], "order", go)

    def mix_of_go(self, program, mode, our):
        """True when each line of ours is in one of 100 runs of Go, and each pair of lines in one of 300. The lines that change
        from run to run are of many places that do not depend on each other, so that the whole answer can be in no run."""
        ours, runs = lines_of(our), []
        while len(runs) < 300:
            runs += [lines_of(self.lab.ask("go", program, mode)) for _ in range(20)]
            # For each line: the runs that have it as ours, there or not there.
            same = {sum(1 << k for k, r in enumerate(runs) if (x in r) == (x in ours)) for x in ours.union(*runs)}
            if all(a & b for a in same for b in same):
                return True
            if len(runs) >= 100 and 0 in same:
                return False
        return False

    def difference(self, program, mode, seed, go, our, found):
        if mode == "order":
            return self.order(program, seed, go, found)
        st, lab = self.stats, self.lab
        st["raw differences"] += 1
        # Go again: what changes between two runs of Go is not a difference of ours.
        moving, cause = set(), ""
        for n in range(60):
            again = lab.ask("go", program, mode)
            moving |= {short(k) for k, _, _ in compare(go, again)} if again.state == go.state else {short(k) for k, _, _ in found}
            if n >= 3 and moving >= {short(k) for k, _, _ in found}:
                break
            if n == 3 and our.state == "ok":
                cause = "".join(lab.causes(program, mode, seed, go, {short(k) for k, _, _ in found}))
            # Two files of one program can crash, and the time decides which crash Go reports.
            if n >= 3 and (cause and not cause.endswith("+") or our.state != "ok" and (n >= 20 or go.state != "crash")):
                break
        if left := [f for f in found if short(f[0]) not in moving and not (moving and f[0].startswith(("count", "trace")))]:
            found = left
        else:
            st["go unstable"] += 1
            # Ours must be one of the answers of Go. (The order in a trace and the counts have too many forms.)
            ask = our.state == "ok" and not all(k.startswith(("file .trace", "count", "trace")) for k, _, _ in found)
            none = ask and self.count("asked " + found[0][0]) <= 60 and not self.mix_of_go(program, mode, our)
            self.save(program, mode, seed, found, "go-unstable" if not none else "one-thread" if self.one_thread(program, mode, our) else "none-of-go", go)
            return
        if mode == "build" and our.state == "ok":
            # Two projects of one build write the same file, or one reads what the other writes: the time decides, also in Go.
            one = program.but(args=[*program.args, "--builders", "1"])
            if not compare(lab.ask("go", one, mode), lab.ask("ours", one, mode)):
                st["order of projects"] += 1
                self.save(program, mode, seed, [("order of projects", *f[1:]) for f in found], "go-unstable", go)
                return
        if self.one_thread(program, mode, our):
            st["one thread"] += 1
            self.save(program, mode, seed, found, "one-thread", go)
            return
        keys = {k for k, _, _ in found}
        results = [our, *(lab.ask("ours", program, mode, seed) for _ in range(3))]
        same = [bool({short(k) for k, _, _ in compare(go, r)} & {short(k) for k in keys}) for r in results]
        state = "ours-unstable" if not all(same) else "new"
        if mode in ("fast", "split"):
            # Does the answer of Go depend on the number of checkers?
            for flags in (["--singleThreaded"], ["--checkers", "2"], ["--checkers", "3"], ["--checkers", "7"], ["--checkers", "16"]):
                other_go = lab.tsc("go", [*program.args, *flags], limit=GO_LIMIT)
                if other_go.state == "ok" and {k for k, _, _ in compare(go, other_go)} >= keys:
                    st["go depends on checkers"] += 1
                    self.save(program, mode, seed, found, "go-order", go)
                    return
        if "main" in lab.bins and state == "new":
            main = lab.ask("main", program, mode, seed, 20)
            old = {short(k) for k, _, _ in compare(go, main)}
            if {short(k) for k in keys} <= old:
                state = "old"
            else:
                found = [f for f in found if short(f[0]) not in old]
        st[state] += 1
        if state == "ours-unstable":
            cause = "".join(lab.causes(program, mode, seed, go, {short(k) for k, _, _ in found}, times=12))
        elif our.state != "ok":
            cause = "".join(lab.causes(program, mode, seed, go, {short(k) for k, _, _ in found}))
        self.save(program, mode, seed, found, state, go, cause)

    def one_thread(self, program, mode, our):
        """Is ours the answer of Go with one thread? Ours loads files in that order where the order of Go's threads decides."""
        one = program.but(args=[*program.args, "--singleThreaded"])
        return mode in ("default", "again", "build") and our.state == "ok" and any(not compare(self.lab.ask("go", one, mode), our) for _ in range(3))

    def save(self, program, mode, seed, found, state, go, cause=""):
        """Writes the program, and its reduction when there are only a few with this signature."""
        rank = lambda f: (f[0].startswith(("count", "exit", "trace")), f[0].startswith("count"), f[0].endswith(".map"))
        found = sorted(found, key=rank)
        key = found[0][0]
        sig = signature(state, cause, key, go)
        count = self.count(sig)
        id_ = f"{self.args.seed}-{self.block}-{self.part}"
        rec = {"id": id_, "state": state, "sig": sig, "cause": cause, "key": key, "keys": sorted({k for k, _, _ in found})[:12], "mode": mode,
               "kind": self.kind, "seed": seed, "detail": found[0][2][:1500], "n": count}
        if count <= 40:
            (self.out / "raw" / f"{id_}.ts").write_bytes(encode(program.text(mode, f"split={seed}")))
        limit = 3 if cause or state != "new" else 8
        other_line = key != short(key) and not parser_errors(go) and count <= 200 and not cause and self.count(f"{state} {key}") == 1
        if state in ("new", "old", "ours-unstable", "order") and (count <= limit or count in (12, 20, 40, 80, 160, 320, 640) or other_line):
            r = Reducer(self.lab, program, mode, seed, [key], state == "new" and "main" in self.lab.bins, go,
                        tries=8 if state == "ours-unstable" else 1)
            small = r.run({f for k, f, _ in found if k == key})
            self.lab.write(small)
            go, our = self.lab.ask("go", small, r.mode), self.lab.ask("ours", small, r.mode, seed)
            left = compare(go, our)
            text = small.text(r.mode, f"split={seed}" if r.mode == "split" else "")
            (self.out / "small" / f"{id_}.ts").write_bytes(encode(text))
            rec.update(small=len(text), tests=r.tests, small_mode=r.mode, small_keys=[k for k, _, _ in left][:8],
                       small_detail="\n".join(d for _, _, d in left[:3])[:2000])
            self.stats["reduced"] += 1
            if not cause and our.state == "ok" and left:  # the program can have had more than one cause
                cause = "".join(self.lab.causes(small, r.mode, seed, go, {short(k) for k, _, _ in left}, times=12 if r.tries > 1 else None))
                if cause:
                    rec.update(cause=cause, sig=signature(state, cause, left[0][0], go))
                    self.count(rec["sig"])
                elif state in ("new", "old") and any(not compare(self.lab.ask("go", small, r.mode), our) for _ in range(60)):
                    rec.update(state="go-unstable", sig=signature("go-unstable", "", left[0][0], go))
        with open(self.out / "diffs.jsonl", "a") as f:
            f.write(json.dumps(rec) + "\n")

    def count(self, sig):
        """How many differences have this signature, over all workers."""
        path = self.out / "sigs" / hashlib.md5(sig.encode("utf-8", "replace")).hexdigest()
        with open(path, "ab") as f:
            f.write(b".")
            f.flush()
            return os.fstat(f.fileno()).st_size


def signature(state, cause, key, go):
    """The name of the group of a difference: its state and its cause, and its kind when the cause is not known (or has many kinds)."""
    if cause and not cause.endswith("+"):
        return f"{state} [{cause}]"
    if state == "order":
        key = re.sub(r"^(?:missing|extra|text) (?=TS)", "", short(key))
    return (f"{state} [{cause.rstrip('+')}]" if cause else state) + f" {short(key)}" + (" after a syntax error" if parser_errors(go) else "")


PRELUDE = """declare var console: { log(...args: any[]): void; error(...args: any[]): void; warn(...args: any[]): void };
declare function setTimeout(handler: (...args: any[]) => void, timeout?: number, ...args: any[]): number;
declare function alert(message?: any): void;
interface EventTarget { addEventListener(type: string, listener: (e: Event) => void): void }
interface Event { type: string; target: EventTarget | null }
interface MouseEvent extends Event { clientX: number; clientY: number }
interface Node extends EventTarget { nodeName: string; parentNode: Node | null }
interface Element extends Node { id: string; tagName: string }
interface HTMLElement extends Element { title: string; onclick: ((this: HTMLElement, ev: MouseEvent) => any) | null }
interface HTMLDivElement extends HTMLElement { align: string }
interface Document extends Node { getElementById(id: string): HTMLElement | null; createElement(name: "div"): HTMLDivElement; createElement(name: string): HTMLElement }
declare var document: Document;
declare var window: { document: Document; name: string };
"""


def limit_memory(number, workers):
    """Puts this process and its children in a cgroup, so that a program that needs too much memory stops alone."""
    group = f"/sys/fs/cgroup/fuzz{number}"
    ram = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")
    most = max(3 << 30, int(ram * 2 / workers))
    script = f"mkdir -p {group} && echo {most} > {group}/memory.max && echo 0 > {group}/memory.swap.max && echo {os.getpid()} > {group}/cgroup.procs"
    done = subprocess.run([*DC.SUDO, "sh", "-c", script], capture_output=True)
    if done.returncode:
        resource.setrlimit(resource.RLIMIT_AS, (64 << 30, 64 << 30))


def make_bins(args, base):
    """The lib files with the compilers beside them: all see the same path of the lib files."""
    lib = base / "lib"
    lib.mkdir(parents=True, exist_ok=True)
    DC.mount_files()
    for f in (DC.FILES / "lib").iterdir():
        if f.is_file():
            shutil.copy2(f, lib / f.name)
    loc = Path(args.ours).resolve().parent / "loc"  # the messages in other languages (crates/ts_goport/data/loc)
    if loc.is_dir():
        shutil.copytree(loc, lib / "loc", dirs_exist_ok=True)
    bins = {}
    for name, path in (("go", DC.oracle_lib() / "tsc"), ("ours", args.ours), ("main", args.main), ("probe", getattr(args, "probe", None))):
        if path:
            shutil.copy2(path, lib / name)
            os.chmod(lib / name, 0o755)
            bins[name] = str(lib / name)
    return bins


def worker(k, args, pool, base, bins, out, end):
    limit_memory(k, args.j)
    lab = Lab(base / f"w{k}", bins, args.switches)
    fuzz = Fuzz(args, pool, lab, out)
    state = out / f"worker{k}.json"
    n, before, spent = k, {}, 0.0
    if state.exists():
        old = json.loads(state.read_text())
        n, before, spent = old["next"], old["stats"], old["seconds"]
        fuzz.stats.update(before)
        fuzz.codes.update({int(c): v for c, v in old["codes"].items()})
    start = saved = time.time()
    while time.time() < end:
        try:
            fuzz.run_block(n)
        except Exception:
            fuzz.stats["errors of this tool"] += 1
            with open(out / "errors.txt", "a") as f:
                f.write(f"block {n}\n{traceback.format_exc()}\n")
        n += args.j
        if time.time() - saved > 20 or time.time() >= end:
            saved = time.time()
            for which in lab.runs:
                fuzz.stats[f"runs {which}"] = before.get(f"runs {which}", 0) + lab.runs[which]
                fuzz.stats[f"cpu {which}"] = round(before.get(f"cpu {which}", 0) + lab.cpu[which])
            tmp = state.with_suffix(".tmp")
            tmp.write_text(json.dumps({"next": n, "stats": fuzz.stats, "codes": fuzz.codes, "stops": fuzz.stops, "seconds": spent + saved - start}))
            tmp.replace(state)


def cmd_run(args):
    out = Path(args.out or Path.home() / "fuzz" / args.seed)
    for d in ("raw", "small", "sigs"):
        (out / d).mkdir(parents=True, exist_ok=True)
    base = Path(f"/dev/shm/fuzz-{args.seed}" + (f"-{os.getpid()}" if args.block is not None else ""))
    shutil.rmtree(base, ignore_errors=True)
    bins = make_bins(args, base)
    (out / "run.json").write_text(json.dumps({"seed": args.seed, "kinds": args.kinds, "j": args.j, "ours": sha(args.ours),
                                              "main": args.main and sha(args.main)}))
    t = time.time()
    slow = out / "slow.json"
    pool = Pool(set(json.loads(slow.read_text())) if slow.exists() else ())
    if not slow.exists():
        slow.write_text(json.dumps(find_slow(pool, bins, base, args.j)))
        pool = Pool(set(json.loads(slow.read_text())))
    print(f"{len(pool.units)} cases ({len(pool.batch)} for batches, {len(pool.js)} with JavaScript), {time.time() - t:.0f} s", flush=True)
    if args.block is not None:
        lab = Lab(base / "w0", bins, args.switches)
        fuzz = Fuzz(args, pool, lab, out)
        fuzz.run_block(args.block)
        print(json.dumps(fuzz.stats, indent=1))
        shutil.rmtree(base, ignore_errors=True)
        return 0
    end = time.time() + args.hours * 3600
    pids = []
    for k in range(args.j):
        pid = os.fork()
        if not pid:
            try:
                worker(k, args, pool, base, bins, out, end)
            except BaseException:
                traceback.print_exc()
            os._exit(0)
        pids.append(pid)
    for pid in pids:
        os.waitpid(pid, 0)
    return cmd_status(argparse.Namespace(out=str(out)))


def find_slow(pool, bins, base, j):
    """The cases for which one of the compilers needs more than a second, or more than 1 GB."""
    pids, parts = [], [base / f"slow{k}.json" for k in range(j)]
    for k in range(j):
        pid = os.fork()
        if not pid:
            lab, slow = Lab(base / f"s{k}", bins), []
            limit_memory(k, j)
            for u in pool.cases[k::j]:
                p = Program({n: t for n, t in u.files.items() if not n.endswith("tsconfig.json")},
                            {"noEmit": True, "lib": ["esnext"], "allowJs": True})
                lab.write(p)
                for which in ("go", "ours"):
                    a = lab.tsc(which, ["--singleThreaded"], limit=5)
                    if a.cpu > 1 or a.rss > 1000 or a.state == "hang":
                        slow.append(u.rel)
                        break
            parts[k].write_text(json.dumps(slow))
            os._exit(0)
        pids.append(pid)
    for pid in pids:
        os.waitpid(pid, 0)
    return sorted(x for p in parts for x in json.loads(p.read_text()))


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()[:12]


def cmd_status(args):
    out = Path(args.out or max((Path.home() / "fuzz").iterdir(), key=os.path.getmtime))
    total, codes, stops, seconds = collections.Counter(), collections.Counter(), collections.Counter(), 0
    for f in out.glob("worker*.json"):
        w = json.loads(f.read_text())
        total.update(w["stats"])
        codes.update(w["codes"])
        stops.update(w["stops"])
        seconds = max(seconds, w["seconds"])
    print(f"{out}: {seconds / 3600:.2f} h, {total['programs'] / max(1, seconds):.1f} programs/s, {total['files'] / max(1, seconds):.0f} files/s")
    print("  " + ", ".join(f"{k} {v}" for k, v in sorted(total.items())))
    print(f"  {len(codes)} error codes, most: " + ", ".join(f"TS{c} {v}" for c, v in codes.most_common(12)))
    print("  codes of the programs without a type check: " + ", ".join(f"TS{c} {v}" for c, v in stops.most_common(12)))
    return 0


def cmd_report(args):
    rows = []
    for d in args.out or sorted(map(str, (Path.home() / "fuzz").iterdir())):
        for line in open(Path(d) / "diffs.jsonl"):
            rows.append({**json.loads(line), "dir": d})
    groups = collections.defaultdict(list)
    for r in rows:
        groups[r["sig"]].append(r)
    for sig, some in sorted(groups.items(), key=lambda g: (g[0].split()[0], -len(g[1]))):
        modes = collections.Counter(r["mode"] for r in some)
        best = min((r for r in some if "small" in r), key=lambda r: r["small"], default=None)
        print(f"{len(some):6} {sig}  [{', '.join(f'{m} {n}' for m, n in modes.most_common())}]" +
              (f"  {best['dir']}/small/{best['id']}.ts" if best else f"  {some[0]['dir']}/raw/{some[0]['id']}.ts"))
    return 0


def programs_of(paths):
    for p in map(Path, paths):
        for f in sorted(p.rglob("*.ts")) if p.is_dir() else [p]:
            data = f.read_bytes()  # not read_text: it changes the line ends
            text = data.decode("utf-8", "surrogatepass" if b"\xed\xa0" in data or b"\xed\xb0" in data else "surrogateescape")
            program, mode = read_program(text)
            m = re.search(r"split=(\d+)", text.partition("\n")[0])
            yield f, program, mode, int(m[1]) if m else 1


def cmd_check(args):
    base = Path(f"/dev/shm/fuzz-check{os.getpid()}")
    bad = 0
    try:
        lab = Lab(base / "w", make_bins(args, base))
        for f, program, mode, seed in programs_of(args.files):
            shown = set()
            for m in args.mode.split(",") if args.mode else dict.fromkeys([mode, *(m for m in MODES if m not in OTHER_MODES)]):
                lab.write(program)
                go = lab.ask("go", program, m)
                rows = {w: compare(go, lab.ask(w, program, m, seed)) for w in ("ours", "main") if w in lab.bins}
                bad += bool(rows["ours"])
                if rows["ours"] or args.verbose:
                    print(f"{f} {m}: " + ", ".join(f"{w} {'differs' if d else 'equal'}" for w, d in rows.items()))
                for detail in [d for _, _, d in rows["ours"][:4]] + (["go: " + go.out[:1500].replace("\n", "\n  ")] if args.verbose else []):
                    if detail not in shown:
                        print("  " + detail[:700])
                        shown.add(detail)
    finally:
        shutil.rmtree(base, ignore_errors=True)
    print(f"{bad} differences")
    return 1 if bad else 0


def cmd_why(args):
    base = Path(f"/dev/shm/fuzz-why{os.getpid()}")
    try:
        lab = Lab(base / "w", make_bins(args, base), args.switches)
        for f, program, mode, seed in programs_of(args.files):
            mode = args.mode or mode
            lab.write(program)
            go = lab.ask("go", program, mode)
            keys = {short(k) for _ in range(3) for k, _, _ in compare(go, lab.ask("ours", program, mode, seed))}
            found = lab.causes(program, mode, seed, go, keys, True) if keys else ["no difference"]
            print(f"{f.stem} {mode} {', '.join(sorted(keys))[:90]}: {', '.join(found) or 'none of the switches'}", flush=True)
    finally:
        shutil.rmtree(base, ignore_errors=True)
    return 0


def cmd_shrink(args):
    base = Path(f"/dev/shm/fuzz-shrink{os.getpid()}")
    try:
        lab = Lab(base / "w", make_bins(args, base))
        for f, program, mode, seed in programs_of(args.files):
            mode = args.mode or mode
            lab.write(program)
            go = lab.ask("go", program, mode)
            found = compare(go, lab.ask("ours", program, mode, seed))
            if not found:
                print(f"{f}: no difference in mode {mode}")
                continue
            key = args.key or found[0][0]
            with_main = "main" in lab.bins and not {short(k) for k, _, _ in compare(go, lab.ask("main", program, mode, seed))} & {short(key)}
            r = Reducer(lab, program, mode, seed, [key], with_main, go, args.seconds)
            print(r.run({x for k, x, _ in found if k == key}).text(r.mode, f"split={seed}" if r.mode == "split" else ""))
            print(f"// {key}, {r.tests} tests")
    finally:
        shutil.rmtree(base, ignore_errors=True)
    return 0


def cmd_unpack(args):
    _, program, mode, seed = next(programs_of([args.file]))
    for name, text in {**program.files, "tsconfig.json": program.config()}.items():
        path = Path(args.dir, name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(encode(text))
    for link, target in program.links.items():
        Path(args.dir, link).parent.mkdir(parents=True, exist_ok=True)
        Path(args.dir, link).symlink_to(Path(args.dir, target).resolve())
    for which, flags in zip(("go: ", "ours:"), MODES[mode]):
        print(which, "tsc -p", args.dir, *program.args, *flags)
    return 0


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--ours", required=True)
    r.add_argument("--main")
    r.add_argument("--probe")
    r.add_argument("--switches")
    r.add_argument("--seed", default="1")
    r.add_argument("--hours", type=float, default=2)
    r.add_argument("--out")
    r.add_argument("--kinds", default="batch=10,case=4,gen=8,project=3,big=1,emit=4")
    r.add_argument("--modes")
    r.add_argument("--block", type=int)
    r.add_argument("-j", type=int, default=os.cpu_count())
    s = sub.add_parser("status")
    s.add_argument("out", nargs="?")
    s = sub.add_parser("report")
    s.add_argument("out", nargs="*")
    for name in ("check", "shrink", "why"):
        s = sub.add_parser(name)
        s.add_argument("files", nargs="+")
        s.add_argument("--ours", required=True)
        s.add_argument("--main")
        s.add_argument("--probe")
        s.add_argument("--switches")
        s.add_argument("--mode")
        s.add_argument("--key")
        s.add_argument("--seconds", type=float, default=300)
        s.add_argument("-v", "--verbose", action="store_true")
    s = sub.add_parser("unpack")
    s.add_argument("file")
    s.add_argument("dir")
    a = p.parse_args()
    return globals()["cmd_" + a.cmd](a)


if __name__ == "__main__":
    sys.exit(main())
