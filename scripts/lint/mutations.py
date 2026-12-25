"""The edits of mutate.py: mistakes that people and agents make in TypeScript and Effect code.

An edit is (name, [(start, end, new text), ..]) on the text of one file. No parser: `mask` blanks comments and strings, and the
rest is regular expressions, so a few edits give a syntax error. That is fine: people make these too.
"""
import functools
import re

BLANK = "\x00"
CLOSE = {"(": ")", "[": "]", "{": "}"}
# Before one of these a `/` starts a regular expression.
BEFORE_REGEX = set("(,=:[!&|?{};+-*%~^\n")


def mask(text):
    """The text with the inside of strings, templates (not of `${}`), regular expressions and comments blank. Same length."""
    out, at, size, stack, last = list(text), 0, len(text), [], "\n"

    def blank(start, end):
        for i in range(start, end):
            if out[i] != "\n":
                out[i] = BLANK

    def template(start):
        """From the character after ` or the } of a hole, to after the closing ` or the ${."""
        i = start
        while i < size and text[i] != "`":
            if text[i] == "\\":
                i += 1
            elif text.startswith("${", i):
                stack.append("`")
                blank(start, i)
                return i + 2
            i += 1
        blank(start, min(i, size))
        return i + 1

    while at < size:
        char = text[at]
        if text.startswith("//", at) or text.startswith("/*", at):
            end = text.find("\n", at) if text[at + 1] == "/" else text.find("*/", at) + 2
            end = size if end < at + 2 else end
            blank(at, end)
            at = end
            continue
        if char in "\"'":
            end = at + 1
            while end < size and text[end] not in (char, "\n"):
                end += 2 if text[end] == "\\" else 1
            if end < size and text[end] == char:
                blank(at + 1, end)
                at = end
        elif char == "`":
            at = template(at + 1)
            last = "`"
            continue
        elif char == "{":
            stack.append("{")
        elif char == "}" and stack and stack.pop() == "`":
            at = template(at + 1)
            last = "`"
            continue
        elif char == "/" and last in BEFORE_REGEX and text[at + 1 : at + 2] != ">":
            line = text.find("\n", at)
            found = re.compile(r"/(?:\\.|\[(?:\\.|[^\]\\\n])*\]|[^/\\\n\[])+/[a-z]*").match(text, at)
            if found and (line < 0 or found.end() <= line):
                blank(at + 1, found.end())
                at = found.end() - 1
        if not char.isspace():
            last = char
        at += 1
    return "".join(out)


class File:
    """One file with what the edits ask about it."""

    def __init__(self, text):
        self.text, self.mask = text, mask(text)

    def all(self, pattern):
        return list(re.finditer(pattern, self.mask))

    def close(self, at):
        """The place of the bracket that closes the one at `at`, or None."""
        want, i = [CLOSE[self.mask[at]]], at + 1
        while i < len(self.mask) and i < at + 30000:
            char = self.mask[i]
            if char in CLOSE:
                want.append(CLOSE[char])
            elif char in ")]}":
                if char != want.pop():
                    return None
                if not want:
                    return i
            i += 1
        return None

    def parts(self, at):
        """The spans between the commas of the bracket at `at`, without space around them."""
        end = self.close(at)
        if end is None:
            return []
        spans, start, i, angle = [], at + 1, at + 1, 0
        while i < end:
            char = self.mask[i]
            if char in CLOSE:
                i = self.close(i) or end
            elif char == "<" and self.mask[i - 1].isalnum():
                angle += 1
            elif char == ">" and self.mask[i - 1] != "=" and angle:
                angle -= 1
            elif char == "," and not angle:
                spans.append((start, i))
                start = i + 1
            i += 1
        spans.append((start, end))
        out = []
        for start, end in spans:
            while start < end and self.text[start].isspace():
                start += 1
            while start < end and self.text[end - 1].isspace():
                end -= 1
            if start < end:
                out.append((start, end))
        return out

    def calls(self, name=r"[\w.$]+"):
        """(match, place of the opening bracket) for each call: no `if (`, no declaration."""
        out = []
        for found in self.all(rf"(?<![\w.$])(?:{name})\("):
            before = self.mask[max(0, found.start() - 12) : found.start()].split()
            if not before or before[-1] not in ("function", "function*", "get", "set"):
                out.append((found, found.end() - 1))
        return out

    def statements(self, pattern=r""):
        """Whole lines (or groups of lines) that are one statement and end with `;`."""
        out = []
        for found in self.all(rf"(?m)^([ \t]+)(?=[\w(\[]){pattern}"):
            i, start = found.end(1), found.start()
            while i < len(self.mask) and self.mask[i] != ";":
                if self.mask[i] in CLOSE:
                    i = self.close(i) or len(self.mask)
                elif self.mask[i] in ")]}":
                    i = len(self.mask)
                i += 1
            if i < len(self.mask) and self.mask[i + 1 : i + 2] == "\n" and i - start < 4000:
                out.append((start, i + 2))
        return out

    def generators(self):
        """The place after the `{` of each generator body that is likely in an Effect."""
        return [found.end() for found in self.all(r"function\* ?(?:<[^>(]*>)?\(") if "Effect" in self.mask[:400000] for found in self.body(found)]

    def body(self, found):
        end = self.close(found.end() - 1)
        return [m for m in [re.compile(r"\)[^{};]*?\{").match(self.mask, end)] if m] if end else []


KINDS = {}


def kind(name, group):
    def add(make):
        KINDS[name] = (group, make)
        return make

    return add


def swap(name, group, pattern, new, flags=""):
    """An edit that puts `new` in place of each match of `pattern` (on the blank text). `new` can use the groups of the match."""

    def make(file):
        out = []
        for found in file.all(pattern):
            texts = [file.text[found.start(i) : found.end(i)] if found.start(i) >= 0 else "" for i in range(len(found.groups()) + 1)]
            to = new(texts) if callable(new) else re.sub(r"\\(\d)", lambda g: texts[int(g[1])], new)
            if to is not None and to != texts[0]:
                out.append([(found.start(), found.end(), to)])
        return out

    KINDS[name] = (group, make)


def rename(name):
    """A typing mistake."""
    if len(name) < 4:
        return name + "s"
    at = len(name) // 2
    return name[:at] + name[at + 1] + name[at] + name[at + 2 :] if name[at] != name[at + 1 : at + 2] else name[:-1]


# ---- plain TypeScript

swap("drop-await", "ts", r"\bawait ", "")
swap("add-await", "ts", r"= (?=[\w.]+\()", "= await ")
swap("rename-property-use", "ts", r"\.([a-z]\w+)\b(?! ?=[^=>])", lambda t: "." + rename(t[1]))
swap("rename-property", "ts", r"(?m)^(\s+(?:readonly )?)([a-z]\w+)(\??: )", lambda t: t[1] + rename(t[2]) + t[3])
swap("rename-use", "ts", r"(?<=[(\s])([a-z]\w{3,})(?=[),;.])", lambda t: rename(t[1]))
swap("wrong-operator", "ts", r" (===|!==|&&|\|\||\?\?|<=|>=|<|>|\+|-) (?=[\w(\"'!`])", lambda t: " " + {"===": "!==", "!==": "==", "&&": "||", "||": "&&", "??": "||", "<=": "<", ">=": "===", "<": ">", ">": "===", "+": "-", "-": "+"}[t[1]] + " ")
swap("drop-optional-chain", "ts", r"\?\.(?=\w)", ".")
swap("drop-not", "ts", r"(?<=[(\s])!(?=\w)", "")
swap("wrong-type-name", "ts", r"(: |<|\| |, |\()(string|number|boolean|void|unknown|null|undefined)\b(?!:)", lambda t: t[1] + {"string": "number", "number": "string", "boolean": "string", "void": "string", "unknown": "never", "null": "undefined", "undefined": "null"}[t[2]])
swap("boxed-type-name", "ts", r"(: |<|\| )(string|number|boolean)\b", lambda t: t[1] + t[2].capitalize())
swap("rename-type", "ts", r"(: |<|extends |as |\| )([A-Z]\w{3,})\b(?!\()", lambda t: t[1] + rename(t[2]))
swap("to-any", "ts", r"(: |<)([A-Z][\w.]+)(?=[;,)>\s])", lambda t: t[1] + "any")
swap("drop-union-part", "ts", r" \| (null|undefined|string|\"\x00*\"|[A-Z][\w.]+)(?=[;,)>\s])", "")
swap("add-union-part", "ts", r"(: (?:string|number|boolean|[A-Z][\w.]+))(?=[;,)])", r"\1 | undefined")
swap("make-optional", "ts", r"(?m)^(\s+(?:readonly )?\w+)(: [^{\n]*;)$", r"\1?\2")
swap("make-required", "ts", r"\b(\w+)\?(: )", r"\1\2")
swap("drop-parameter-type", "ts", r"([(,] ?\w+)\??: [\w.]+(?:\[\])?(?=[,)])", r"\1")
swap("drop-variable-type", "ts", r"\b((?:const|let) \w+): [^=;\n(]+(?= = )", r"\1")
swap("drop-return-type", "ts", r"(\)): [\w.<>\[\], |]+(?= (?:=>|\{))", r"\1")
swap("drop-satisfies", "ts", r" satisfies [\w.]+", "")
swap("drop-as", "ts", r" as [\w.]+", "")
swap("as-another", "ts", r" as const\b", " as string")
swap("drop-readonly", "ts", r"\breadonly ", "")
swap("add-readonly", "ts", r"(?m)^(  +)(\w+\??: [^\n]*;)$", r"\1readonly \2")
swap("drop-return", "ts", r"\breturn (?=[\w(\[{`\"])", "")
swap("const-to-let", "ts", r"\bconst (?=\w+ =)", "let ")
swap("let-to-const", "ts", r"\blet (?=\w+)", "const ")
swap("drop-async", "ts", r"\basync (?=\(|function|\w+\()", "")
swap("add-async", "ts", r"(?<=[(=,] )(?=\(\w*\) =>)", "async ")
swap("drop-export", "ts", r"(?m)^export (?=const|function|class|interface|type|enum)", "")
swap("rename-export", "ts", r"(?m)^(export (?:const|function|class|interface|type) )(\w+)", lambda t: t[1] + rename(t[2]))
swap("drop-type-arguments", "ts", r"(?<=\w)<[\w.,\" \x00|]+>(?=[\s,;)(])", "")
swap("drop-extends", "ts", r" extends [\w.]+(?=[ ,>])", "")
swap("drop-type-parameter", "ts", r"(?<=\w)<([A-Z]\w*)(?: extends [\w.]+)?(?:, )", "<")
swap("drop-type-keyword", "ts", r"\bimport type (?=\{)", "import ")
swap("add-type-keyword", "ts", r"(?m)^import (?=\{)", "import type ")
swap("drop-extension", "ts", r"(?m)^(import [^\"\n]*\")([^\"]*)(\";)$", lambda t: t[1] + re.sub(r"\.tsx?$", "", t[2]) + t[3])
swap("wrong-module", "ts", r"(?m)^(import [^\"\n]*\")([^\"]*)(\";)$", lambda t: t[1] + (t[2][:-3] + "s.ts" if t[2].endswith(".ts") else t[2] + "s") + t[3])
swap("drop-import", "ts", r"(?m)^import [^;]*;\n", "")
swap("drop-import-name", "ts", r"(?m)(?<=^import \{ )(?:type )?\w+(?:, )?(?=[^\n]* from)", "")
swap("wrong-number", "ts", r"(?<=[(\s:=\[])\d[\d_]*(?=[),;\s\]])", lambda t: f'"{t[0]}"')
swap("wrong-boolean", "ts", r"(?<=[(\s:=])(true|false|null)\b(?=[),;\s])", lambda t: {"true": '"true"', "false": "0", "null": "undefined"}[t[1]])
swap("misspelled-string", "ts", r"(?<=[(\s:=\[!])\"\x00{4,40}\"", lambda t: '"' + rename(t[0][1:-1]) + '"')
swap("string-to-number", "ts", r"(?<=[(\s])\"\x00{1,40}\"(?=[,)])", "42")
swap("drop-index-check", "ts", r"\]!(?=\W)", "]")
swap("drop-non-null", "ts", r"(?<=[\w)\]])!(?=[.,;)\[])", "")
swap("add-non-null", "ts", r"(?<=\w)\?\.(?=\w)", "!.")
swap("drop-expect-error", "ts", r"$^", "")
swap("array-to-value", "ts", r"\b(\w+)\[\](?=[;,)>\s])", r"\1")
swap("enum-like-compare", "ts", r"(\w+) === \"\x00+\"", lambda t: t[1] + " === 1")
swap("throw-string", "ts", r"\bthrow new \w+\(([^()\n]*)\)", lambda t: "throw " + (t[1] or '"x"'))
swap("object-for-map", "ts", r"\bnew (?:Map|Set)(?:<[^(]*>)?\(\)", "{}")
swap("drop-new", "ts", r"\bnew (?=[A-Z])", "")
swap("template-of-string", "ts", r"(?<=[(\s])\"(\x00{1,30})\"(?=[;,)])", lambda t: '`${"' + t[1] + '"}`' if "`" not in t[1] and "\\" not in t[1] else None)
swap("dot-then", "ts", r"\bawait ([\w.]+\([\w., ]*\))", r"\1.then((value) => value)")


@kind("drop-comment-directive", "ts")
def drop_directive(file):
    return [
        [(found.start(), found.end(), "")]
        for found in re.finditer(r"(?m)^[ \t]*(?://|/\*|\{/\*) ?(?:oxlint-disable|@ts-|@effect-diagnostics)[^\n]*\n", file.text)
    ]


KINDS["drop-expect-error"] = ("ts", drop_directive)


WRONG_METHODS = (
    "map forEach filter find find filter some filter push concat includes indexOf forEach map join split slice splice get has set get has get"
    " add set trim toUpper split join keys entries values keys entries values"
).split()
WRONG_TYPES = (
    "Partial Required Required Partial Pick Omit Omit Pick Record Map ReadonlyArray Set Array Promise Extract Exclude Exclude Extract"
    " NonNullable Partial ReturnType Parameters Awaited Promise Parameters ReturnType ReadonlyMap ReadonlySet ReadonlySet ReadonlyMap Promise Array"
).split()


def pick_parts(change, name=r"[\w.$]+"):
    def make(file):
        out = []
        for _, at in file.calls(name):
            parts = file.parts(at)
            edit = change(file, at, parts) if parts else None
            if edit:
                out.append(edit)
        return out

    return make


def text_of(file, span):
    return file.text[span[0] : span[1]]


KINDS["drop-argument"] = ("ts", pick_parts(lambda file, at, parts: [(parts[-2][1], parts[-1][1], "")] if len(parts) > 1 else [(parts[0][0], parts[0][1], "")]))
KINDS["drop-first-argument"] = ("ts", pick_parts(lambda file, at, parts: [(parts[0][0], parts[1][0], "")] if len(parts) > 1 else None))
KINDS["swap-arguments"] = ("ts", pick_parts(lambda file, at, parts: [(*parts[0], text_of(file, parts[1])), (*parts[1], text_of(file, parts[0]))] if len(parts) > 1 else None))
KINDS["extra-argument"] = ("ts", pick_parts(lambda file, at, parts: [(parts[-1][1], parts[-1][1], ", undefined")]))
KINDS["double-argument"] = ("ts", pick_parts(lambda file, at, parts: [(parts[-1][1], parts[-1][1], ", " + text_of(file, parts[-1]))] if parts[-1][1] - parts[-1][0] < 60 else None))
KINDS["argument-to-object"] = ("ts", pick_parts(lambda file, at, parts: [(*parts[0], "{ value: " + text_of(file, parts[0]) + " }")] if parts[0][1] - parts[0][0] < 60 else None))
KINDS["argument-to-thunk"] = ("ts", pick_parts(lambda file, at, parts: [(parts[-1][0], parts[-1][0], "() => ")]))


KINDS["argument-spread"] = ("ts", pick_parts(lambda file, at, parts: [(parts[-1][0], parts[-1][0], "...")]))
KINDS["argument-in-list"] = ("ts", pick_parts(lambda file, at, parts: [(*parts[0], "[" + text_of(file, parts[0]) + "]")]))
KINDS["argument-first-item"] = ("ts", pick_parts(lambda file, at, parts: [(parts[0][1], parts[0][1], "[0]")]))
KINDS["argument-cast"] = ("ts", pick_parts(lambda file, at, parts: [(parts[0][1], parts[0][1], " as unknown as string")]))
swap("arrow-forgets-return", "ts", r"=> ([\w.]+\([\w., \x00\"]*\))(?=[,;)\n])", r"=> { \1 }")
swap("return-null", "ts", r"\breturn [\w.]+;", "return null;")
swap("destructure-wrong", "ts", r"(\bconst \{ )(\w+)", lambda t: t[1] + rename(t[2]))
swap("call-a-property", "ts", r"\.(length|size|name|id|message|stack)\b(?!\()", r".\1()")
swap("forget-call", "ts", r"\.(\w+)\(\)", r".\1")
swap("wrong-method", "ts", r"\.(map|filter|find|some|push|includes|forEach|join|slice|get|set|has|add|trim|split|keys|values|entries)\(", lambda t: "." + dict(zip(WRONG_METHODS[::2], WRONG_METHODS[1::2]))[t[1]] + "(")
swap("wrong-collection", "ts", r"\bnew (Map|Set)\b", lambda t: "new " + {"Map": "Set", "Set": "Map"}[t[1]])
swap("length-or-size", "ts", r"\.(length|size)\b", lambda t: {"length": ".size", "size": ".length"}[t[1]])
swap("wrong-utility-type", "ts", r"\b(Partial|Required|Pick|Omit|Record|ReadonlyArray|Array|Extract|Exclude|NonNullable|ReturnType|Awaited|Parameters|ReadonlyMap|ReadonlySet|Promise)<", lambda t: dict(zip(WRONG_TYPES[::2], WRONG_TYPES[1::2]))[t[1]] + "<")
swap("keyof-typeof", "ts", r"\bkeyof typeof ", "keyof ")
swap("typeof-in-type", "ts", r"(?<=: )typeof ", "")
swap("drop-modifier", "ts", r"\b(?:override|private|static|abstract|declare|protected) ", "")
swap("type-to-interface", "ts", r"\btype (\w+) = \{", r"interface \1 {")
swap("infinite-type", "ts", r"(?m)^((?:export )?type (\w+) = )(?=[^;{]*;)", r"\1\2 | ")
swap("tuple-type", "ts", r"\b(string|number)\[\]", r"[\1]")
swap("in-operator", "ts", r"\btypeof (\w+) === \"\x00+\"", r'"\1" in \1')
swap("instance-of", "ts", r"(\w+)\._tag === \"(\x00+)\"", r"\1 instanceof \2")
swap("drop-parentheses", "ts", r"\((\w+ (?:\?\?|&&|\|\||as) [\w.]+)\)", r"\1")
swap("index-by-string", "ts", r"\[(\w+)\](?=[.;,)])", r'[String(\1)]')
swap("negative-text", "ts", r"(?<=[=(,] )(\w+)(?=[;,)])", r"-\1")
swap("sum-with-object", "ts", r"(?<=[=(,] )(\w+)(?=[;,)])", r"\1 + {}")


def crossed(spans, limit=300):
    """Puts the text of one span in place of the next one: the code of the file at a wrong place."""

    def make(file):
        found = [span for span in spans(file) if 0 < span[1] - span[0] < limit]
        texts = [text_of(file, span) for span in found]
        out = [[(*span, texts[(at * 5 + 3) % len(texts)])] for at, span in enumerate(found)]
        return [edit for edit in out if edit[0][2] != file.text[edit[0][0] : edit[0][1]]]

    return make


KINDS["another-argument"] = ("ts", crossed(lambda file: [part for _, at in file.calls() for part in file.parts(at)]))
KINDS["another-type"] = ("ts", crossed(lambda file: [(m.start(1), m.end(1)) for m in file.all(r"(?<=\w)\??: ([A-Z][\w.]*(?:<[^<>()\n]*>)?)(?=[;,)])")]))
KINDS["another-statement"] = ("ts", crossed(lambda file: file.statements(), 600))
KINDS["another-value"] = ("ts", crossed(lambda file: [(m.start(1), m.end(1)) for m in file.all(r"(?m) = ([^;\n{}]+)(?=;$)")]))
KINDS["another-property"] = ("ts", crossed(lambda file: [(m.start(1), m.end(1)) for m in file.all(r"\.([a-z]\w+)\b")]))
KINDS["another-callee"] = ("ts", crossed(lambda file: [m.span() for m in file.all(r"(?<![\w.])[A-Za-z][\w.]*(?=\()") if m[0] not in ("if", "for", "while", "switch", "function", "catch", "return")]))


@kind("drop-object-part", "ts")
def drop_object_part(file):
    out = []
    for found in file.all(r"(?<=[(=:\s])\{(?=\s+\w+[:,])"):
        parts = file.parts(found.start())
        for one in range(min(len(parts), 6)):
            start = parts[one][0]
            end = parts[one + 1][0] if one + 1 < len(parts) else parts[one][1]
            if end - start < 3000:
                out.append([(start, end, "")])
    return out


@kind("add-object-part", "ts")
def add_object_part(file):
    out = []
    for found in file.all(r"(?<=[(=:\s])\{(?= \w+[:,]|\n\s+\w+[:,] )"):
        out.append([(found.end(), found.end(), " extra: 1,")])
    return out


@kind("drop-member", "ts")
def drop_member(file):
    return [[(found.start(), found.end(), "")] for found in file.all(r"(?m)^\s+(?:readonly )?\w+\??: [^{}()\n]*;\n")]


@kind("add-member", "ts")
def add_member(file):
    return [[(found.end(), found.end(), " readonly added: string;")] for found in file.all(r"\binterface \w+(?:<[^{]*>)?(?: extends [\w., <>\"\x00]+)? \{")]


@kind("drop-case", "ts")
def drop_case(file):
    out = []
    for found in file.all(r"(?m)^([ \t]+)case [^\n]*:"):
        after = re.compile(rf"(?m)^{found[1]}(?:case |default:)|^{found[1][:-2]}\}}").search(file.mask, found.end())
        if after:
            out.append([(found.start(), after.start(), "")])
    return out


@kind("drop-statement", "ts")
def drop_statement(file):
    return [[(start, end, "")] for start, end in file.statements()]


@kind("double-statement", "ts")
def double_statement(file):
    return [[(end, end, file.text[start:end])] for start, end in file.statements() if end - start < 400]


@kind("drop-break", "ts")
def drop_break(file):
    return [[(found.start(), found.end(), "")] for found in file.all(r"(?m)^\s+(?:break|continue|return);\n")]


@kind("early-return", "ts")
def early_return(file):
    return [[(start, start, "  return;\n")] for start, _ in file.statements(r"(?:const|if|return|yield)\b")]


@kind("try-catch", "ts")
def try_catch(file):
    out = []
    for start, end in file.statements(r"(?:yield\*|return|await|\w+\()"):
        if end - start < 1200:
            out.append([(start, start, "try {\n"), (end, end, "} catch (error) {\n  console.error(error.message);\n}\n")])
    return out


# What agents and people write into plain code. A line goes in before a statement.
PLAIN = """
console.log("here", value);
const later = setTimeout(() => {}, 1000);
const arr = [1, 2, 3]; delete arr[0];
for (const index in [1, 2, 3]) { console.log(index); }
const label = `${"a"}b`;
const parsed = JSON.parse("{}"); parsed.value;
const { a = 1 } = { a: 2 };
const total: number = "1" + 1;
const user: { name: string } = { nme: "x" };
let count; count = 1; count.toFixed();
Object.keys({}).map((key) => key.toUppercase());
const negative = -"1";
fetch("https://example.com").then((response) => response.json());
const flags: Record<string, boolean> = { a: 1 };
if (Date.now() > new Date()) { }
new Promise((resolve) => setTimeout(resolve, 10));
const first = [1, 2][0].toFixed(1);
const big = 10n + 1;
const emoji: number = "naïve 😀 – text"; const after: string = 1;
// @ts-expect-error\\nconst hidden: number = "a";
// @ts-expect-error nothing to expect\\nconst fine: number = 1;
// @ts-ignore\\nconst ignored: number = "a";
// @ts-nocheck\\nconst late: number = "a";
const nothing = null!.a; const loop = () => loop();
const enumLike: { [key: string]: number } = { a: "1" };
import { missing } from "./missing.ts";
export const inner = 1;
let unused;
debugger;
label: while (true) { break other; }
type Local = Local[] | Missing;
interface Duplicate { a: string } interface Duplicate { a: number }
function overload(a: string): void; function overload(a: number): number { return a; }
class Late extends Early {} class Early {}
abstract class Shape { abstract area(): number; } new Shape();
enum Color { Red, Green } if (Color.Red === "Red") {} const color: Color = 5;
""".strip().replace("\\n", "\0").splitlines()


@kind("plain-line", "ts")
def plain_line(file):
    lines = file.statements(r"(?:const|if|return|for|let)\b")
    return [[(start, start, PLAIN[(at * 7 + start) % len(PLAIN)].replace("\0", "\n") + "\n")] for at, (start, _) in enumerate(lines)]


@kind("whole-file", "ts")
def whole_file(file):
    """What an editor or a tool does to a whole file."""
    crlf = file.text.replace("\r\n", "\n").replace("\n", "\r\n")
    return [[(0, len(file.text), crlf)], [(0, 0, "\ufeff")], [(0, 0, "// @ts-nocheck\n")], [(0, 0, "/* @effect-diagnostics skip-file */\n")], [(0, 0, "\n// ü 😀\n")]]


# Declarations at the end of a file that change what other files see.
GLOBALS = """
declare global { interface Array<T> { readonly extra: T; map(): never; } }
declare global { interface Error { code: number; } interface Window { t3: string; } }
declare global { interface String { trim(): number; } var process: string; }
declare global { interface Promise<T> { readonly mark: T; } }
declare module "effect/Effect" { export const added: number; }
declare module "effect/Effect" { interface Effect<A, E, R> { readonly mark: A; } }
declare module "react" { interface HTMLAttributes<T> { readonly mark: T; } }
declare module "./missing.ts" { export const missing: number; }
declare module "*.svg" { const url: number; export default url; }
export * from "effect/Effect";
export * from "./missing.ts";
export default 1; export default 2;
export { missing };
export = 1;
declare const process: { env: { HOME: number } };
interface Error { readonly mark: string }
type Record<K, V> = Map<K, V>;
namespace Effect { export const a = 1; }
""".strip().splitlines()


@kind("add-global", "ts")
def add_global(file):
    return [[(len(file.text), len(file.text), "\n" + text + "\n")] for text in GLOBALS]


# ---- JSX

swap("jsx-rename-prop", "jsx", r"(?<=\s)([a-z]\w+)(?==\{|=\"\x00*\"[\s/>])", lambda t: rename(t[1]))
swap("jsx-wrong-value", "jsx", r"(?<=\s\w)(\w+)=\"\x00*\"(?=[\s/>])", r"\1={1}")
swap("jsx-drop-prop", "jsx", r"(?m)^\s+[a-z]\w+=(?:\{[^{}\n]*\}|\"\x00*\")\n", "\n")
swap("jsx-drop-braces", "jsx", r"(?<=\s\w)(\w+)=\{([\w.]+)\}", lambda t: f'{t[1]}="{t[2]}"')
swap("jsx-no-value", "jsx", r"(?<=\s\w)(\w+)=\{[^{}\n]*\}", r"\1")
swap("jsx-call-handler", "jsx", r"=\{(\w+)\}", r"={\1()}")
swap("jsx-wrong-tag", "jsx", r"<([A-Z]\w{2,})(?=[\s/>])", lambda t: "<" + rename(t[1]))
swap("jsx-extra-prop", "jsx", r"(<[A-Z][\w.]+)(?=[\s/>])", r"\1 extra={1}")
swap("jsx-hook-dependency", "jsx", r"(useCallback|useMemo|useEffect)\(\(\) =>", r"\1(async () =>")
swap("jsx-set-state", "jsx", r"\b(set[A-Z]\w+)\((\w+)\)", r"\1({ \2 })")
swap("jsx-state-type", "jsx", r"\buseState<[^>(]+>\(", "useState(")
swap("jsx-null-state", "jsx", r"\b(useState|useRef)(?:<[^(]*>)?\([^()\n]*\)", r"\1(null)")

# ---- Effect

swap("drop-yield-star", "effect", r"\byield\* ", "")
swap("yield-without-star", "effect", r"\byield\* ", "yield ")
swap("yield-to-await", "effect", r"\byield\* ", "await ")
swap("double-yield", "effect", r"\byield\* (?=[\w.]+\()", "yield* yield* ")
swap("yield-succeed", "effect", r"\byield\* ([\w.]+\([\w., \x00\"]*\))(?=[;,)])", r"yield* Effect.succeed(\1)")
swap("drop-return-yield", "effect", r"\breturn yield\* ", "yield* ")
swap("return-without-yield", "effect", r"\breturn yield\* ", "return ")
swap("drop-yield-statement", "effect", r"(?m)^(\s+)yield\* ", r"\1")
swap("unwrap-succeed", "effect", r"\bEffect\.succeed\((?=[^()\n]*\))", "(")
swap("wrap-return", "effect", r"\breturn ([\w.]+|\{[^{}\n;]*\});", r"return Effect.succeed(\1);")
swap("fail-to-throw", "effect", r"\byield\* Effect\.fail\(", "throw (")
swap("fail-to-return", "effect", r"\breturn yield\* Effect\.fail\(", "return (")
swap("fail-with-error", "effect", r"\bEffect\.fail\(\s*new [\w.]+\(", "Effect.fail(new Error(")
swap("die-with-error", "effect", r"\bEffect\.fail\(", "Effect.die(")
swap("gen-to-fn", "effect", r"\bEffect\.gen\(function\* ?\(\) ?\{", 'Effect.fn("name")(function* () {')
swap("fn-to-gen", "effect", r"\bEffect\.fn\(\"\x00*\"\)\(function\*", "Effect.gen(function*")
swap("fn-to-untraced", "effect", r"\bEffect\.fn\(\"\x00*\"\)\(", "Effect.fnUntraced(")
swap("fn-without-name", "effect", r"\bEffect\.fn\(\"\x00*\"\)\(", "Effect.fn(")
swap("untraced-to-fn", "effect", r"\bEffect\.fnUntraced\(", "Effect.fn(")
swap("gen-async", "effect", r"\bEffect\.gen\(function\* ?\(\)", "Effect.promise(async ()")
swap("gen-without-star", "effect", r"\bfunction\* ?\(", "function (")
swap("gen-adapter", "effect", r"\bEffect\.gen\(function\* ?\(\)", "Effect.gen(function* (_)")
swap("gen-arrow", "effect", r"\bEffect\.gen\(function\* ?\(\) ?\{", "Effect.gen(() => {")
swap("sync-to-promise", "effect", r"\bEffect\.sync\(\(\) =>", "Effect.sync(async () =>")
swap("promise-to-sync", "effect", r"\bEffect\.(?:promise|tryPromise)\(", "Effect.sync(")
swap("try-without-catch", "effect", r"\bEffect\.tryPromise\(\{", "Effect.promise({")
swap("map-to-flat-map", "effect", r"\b(Effect|Stream|Option|Layer|Schema)\.map\(", r"\1.flatMap(")
swap("flat-map-to-map", "effect", r"\b(Effect|Stream|Option|Layer)\.flatMap\(", r"\1.map(")
swap("map-error-to-map", "effect", r"\bEffect\.mapError\(", "Effect.map(")
swap("map-to-tap", "effect", r"\bEffect\.map\(", "Effect.tap(")
swap("and-then-to-flat-map", "effect", r"\bEffect\.andThen\(", "Effect.flatMap(")
swap("catch-all-old-name", "effect", r"\bEffect\.catch\(", "Effect.catchAll(")
swap("catch-tag-wrong", "effect", r"(\bcatchTags?\(\s*\{?\s*\"?)(\x00+|\w+)(?=\"|:)", lambda t: t[1] + rename(t[2]))
swap("catch-tag-to-catch", "effect", r"\bEffect\.catchTag\(\s*\"\x00*\",\s*", "Effect.catch(")
swap("catch-if-to-catch", "effect", r"\bEffect\.(?:catchIf|catchTags)\(", "Effect.catch(")
swap("catch-to-map-error", "effect", r"\bEffect\.catch\(", "Effect.mapError(")
swap("ignore-to-as-void", "effect", r"\bEffect\.(?:ignore|orDie)\b", "Effect.asVoid")
swap("or-die", "effect", r"\bEffect\.asVoid\b", "Effect.orDie")
swap("void-to-succeed", "effect", r"\bEffect\.void\b", "Effect.succeed(undefined)")
swap("void-call", "effect", r"\bEffect\.void\b", "Effect.void()")
swap("sleep-zero", "effect", r"\bEffect\.(?:yieldNow|sleep\([^()\n]*\))", "Effect.sleep(0)")
swap("fork-old-name", "effect", r"\bEffect\.fork(?:Child|Scoped|Detach)\b", "Effect.fork")
swap("fork-without-join", "effect", r"\bFiber\.join\((\w+)\)", r"\1")
swap("all-without-list", "effect", r"\bEffect\.all\(\[", "Promise.all([")
swap("for-each-to-map", "effect", r"\bEffect\.forEach\((\w+), ", r"\1.map(")
swap("drop-effect-error", "effect", r"(\bEffect\.Effect<[^<>,]+), [^<>,]+(?=[,>])", r"\1")
swap("drop-effect-context", "effect", r"(\bEffect\.Effect<[^<>,]+, [^<>,]+), [^<>,]+(?=>)", r"\1")
swap("effect-error-unknown", "effect", r"(\bEffect\.Effect<[^<>,]+, )[^<>,]+(?=[,>])", r"\1unknown")
swap("effect-any", "effect", r"(\bEffect\.Effect<)[^<>,]+(?=[,>])", r"\1any")
swap("effect-to-promise", "effect", r"\bEffect\.Effect<([^<>,]+)(?:, [^<>]+)?>", r"Promise<\1>")
swap("provide-to-merge", "effect", r"\bLayer\.(?:provide|provideMerge)\(", "Layer.merge(")
swap("merge-to-provide", "effect", r"\bLayer\.(?:merge|mergeAll)\(", "Layer.provide(")
swap("provide-merge-to-provide", "effect", r"\bLayer\.provideMerge\(", "Layer.provide(")
swap("layer-effect-to-succeed", "effect", r"\bLayer\.effect\(", "Layer.succeed(")
swap("layer-succeed-to-effect", "effect", r"\bLayer\.succeed\(", "Layer.effect(")
swap("option-value", "effect", r"\bOption\.(?:getOrNull|getOrUndefined|getOrThrow)\((\w+)\)", r"\1.value")
swap("option-some-raw", "effect", r"\bOption\.some\(", "(")
swap("option-none-null", "effect", r"\bOption\.none\(\)", "null")
swap("option-is-some", "effect", r"\bOption\.isSome\((\w+)\)", r"\1")
swap("option-tag", "effect", r"\bOption\.isNone\((\w+)\)", r'\1._tag === "none"')
swap("ref-value", "effect", r"\byield\* Ref\.get\((\w+)\)", r"\1")
swap("schema-wrong-type", "effect", r"\bSchema\.(String|Number|Boolean|Int)\b", lambda t: "Schema." + {"String": "Number", "Number": "String", "Boolean": "String", "Int": "Boolean"}[t[1]])
swap("schema-optional", "effect", r"\bSchema\.optionalKey\(", "Schema.optional(")
swap("schema-optional-key", "effect", r"\bSchema\.optional\(", "Schema.optionalKey(")
swap("schema-null-or", "effect", r"\bSchema\.NullOr\(([\w.]+)\)", r"\1")
swap("schema-to-undefined-or", "effect", r"\bSchema\.NullOr\(", "Schema.UndefinedOr(")
swap("schema-drop-array", "effect", r"\bSchema\.Array\(([\w.]+)\)", r"\1")
swap("schema-sync", "effect", r"\bSchema\.(decode|encode)(Unknown)?Effect\(", r"Schema.\1\2Sync(")
swap("schema-old-name", "effect", r"\bSchema\.(?:decodeUnknownEffect|decodeEffect)\(", "Schema.decodeUnknown(")
swap("schema-parse-json", "effect", r"\bSchema\.fromJsonString\(", "Schema.parseJson(")
swap("schema-literals", "effect", r"\bSchema\.Literals\(\[", "Schema.Literal(")
swap("schema-type", "effect", r"\btypeof (\w+)\.Type\b", r"Schema.Schema.Type<typeof \1>")
swap("schema-class-name", "effect", r"(\bextends Schema\.\w+<)(\w+)(?=>)", lambda t: t[1] + "Other")
swap("service-class-name", "effect", r"(\bextends Context\.Service<)(\w+)(?=[,>])", lambda t: t[1] + "Other")
swap("tagged-to-native-error", "effect", r"\bextends Schema\.TaggedError<\w+>\(\)\(", "extends Error (")
swap("sleep-seconds", "effect", r"\bDuration\.\w+\(([\d_]+)\)", r'"\1 second"')
swap("clock-to-date", "effect", r"\byield\* Clock\.currentTimeMillis\b", "Date.now()")
swap("run-promise", "effect", r"\byield\* (?=[\w.]+\()", "Effect.runSync(")
swap("run-in-effect", "effect", r"\byield\* ([\w.]+\([\w., \x00\"]*\));", r"await Effect.runPromise(\1);")


def pipe_edit(change):
    """Edits of `x.pipe(a, b)`: (start of x, the dot, [steps], end)."""

    def make(file):
        out = []
        for found in file.all(r"\s*\.pipe\("):
            parts = file.parts(found.end() - 1)
            end = file.close(found.end() - 1)
            start = head_of(file, found.start())
            if parts and start is not None:
                edit = change(file, start, found, parts, end)
                if edit:
                    out.append(edit)
        return out

    return make


def head_of(file, end):
    """The start of the expression that ends at `end`: names, dots, calls."""
    i = end
    while i > 0:
        char = file.mask[i - 1]
        if char in ")]":
            depth, j = 0, i - 1
            while j >= 0:
                depth += {")": 1, "]": 1, "}": 1, "(": -1, "[": -1, "{": -1}.get(file.mask[j], 0)
                if depth == 0:
                    break
                j -= 1
            i = j
        elif char.isalnum() or char in "_$.?!":
            i -= 1
        elif char == "\n" or char == " " and file.mask[i : i + 1] == ".":
            # A chain over some lines: go on when this line starts with a dot.
            before = len(file.mask[:i].rstrip())
            if file.mask[i:end].lstrip()[:1] != ".":
                break
            i = before
        else:
            break
    return i if 0 <= i < end and file.text[i : i + 1] not in "" else None


def to_function(file, start, found, parts, end):
    head = file.text[start : found.start()]
    steps = ", ".join(text_of(file, part) for part in parts)
    return [(start, end + 1, f"pipe({head}, {steps})")] if end - start < 2500 else None


def to_call(file, start, found, parts, end):
    """`x.pipe(f(a))` to `f(x, a)`."""
    first = file.text[parts[0][0] : parts[0][1]]
    call = re.match(r"([\w.]+)\(", first)
    if not call or len(parts) > 1 or end - start > 2500:
        return None
    inner = first[call.end() :]
    return [(start, end + 1, f"{call[1]}({file.text[start:found.start()]}, {inner}")]


KINDS["pipe-to-function"] = ("effect", pipe_edit(to_function))
KINDS["pipe-to-data-first"] = ("effect", pipe_edit(to_call))
KINDS["pipe-split"] = ("effect", pipe_edit(lambda file, start, found, parts, end: [(parts[0][1], parts[1][0], ").pipe(")] if len(parts) > 1 else None))
KINDS["pipe-swap"] = ("effect", pipe_edit(lambda file, start, found, parts, end: [(*parts[0], text_of(file, parts[1])), (*parts[1], text_of(file, parts[0]))] if len(parts) > 1 else None))
KINDS["pipe-drop-step"] = ("effect", pipe_edit(lambda file, start, found, parts, end: [(parts[-2][1], parts[-1][1], "")] if len(parts) > 1 else [(found.start(), end + 1, "")]))
KINDS["pipe-drop-first"] = ("effect", pipe_edit(lambda file, start, found, parts, end: [(parts[0][0], parts[1][0], "")] if len(parts) > 1 else None))

# One more step for a pipe. The words are the names of the modules that it needs.
STEPS = """
Effect.map((value) => value)
Effect.map(() => undefined)
Effect.map(() => "done")
Effect.map((value) => Effect.succeed(value))
Effect.map((value) => Option.some(value))
Effect.flatMap((value) => Effect.succeed(value))
Effect.flatMap(() => Effect.void)
Effect.flatMap((value) => Effect.log(value).pipe(Effect.as(value)))
Effect.flatMap((value) => (value ? Effect.succeed(value) : Effect.fail("none")))
Effect.map((value) => Effect.succeed(value)), Effect.flatten
Effect.mapError((error) => error)
Effect.mapError((error) => new Error(String(error)))
Effect.mapError(() => new Error("failed"))
Effect.mapError((error) => String(error)), Effect.mapError((text) => text.length)
Effect.catch((error) => Effect.fail(error))
Effect.catch((error) => Effect.fail(new Error("failed")))
Effect.catch(() => Effect.void)
Effect.catch(() => Effect.succeed(null))
Effect.catch((error) => Effect.die(error))
Effect.catch((error) => Effect.log(error).pipe(Effect.andThen(Effect.fail(error))))
Effect.catch((error) => (error._tag === "NotFound" ? Effect.succeed(1) : Effect.fail(error)))
Effect.catch((error) => { if (error._tag === "NotFound") { return Effect.void; } return Effect.fail(error); })
Effect.catchTag("NotFound", () => Effect.void)
Effect.catchTag("NotFound", () => Effect.void), Effect.catchTag("Other", () => Effect.void)
Effect.catchIf((error) => error._tag === "NotFound", () => Effect.void)
Effect.catchCause((cause) => Effect.failCause(cause))
Effect.catchCause(() => Effect.void)
Effect.orDie, Effect.orDie
Effect.orDie, Effect.catch(() => Effect.void)
Effect.timeout("5 seconds"), Effect.catchTag("TimeoutError", () => Effect.succeed(null))
Effect.timeout(1000)
Effect.retry({ times: 3 })
Effect.retry(Schedule.exponential("1 second"))
Effect.provide(Layer.empty)
Effect.provide(Layer.empty), Effect.provide(Layer.empty)
Effect.exit, Effect.runPromise
Effect.runPromise
Effect.runSync
Effect.matchEffect({ onFailure: (error) => Effect.fail(error), onSuccess: (value) => Effect.succeed(value) })
Effect.matchEffect({ onFailure: () => Effect.succeed(1), onSuccess: () => Effect.succeed(2) })
Effect.match({ onFailure: () => Option.none(), onSuccess: (value) => Option.some(value) })
Effect.match({ onFailure: () => false, onSuccess: () => true })
Effect.onExit((exit) => (exit._tag === "Failure" ? Effect.log("failed") : Effect.void))
Effect.tap((value) => console.log(value))
Effect.tap((value) => Effect.sync(() => console.log(value)))
Effect.withSpan("extra")
Effect.scoped
Effect.asVoid, Effect.asVoid
Effect.as(undefined)
Effect.flip, Effect.flip
Effect.option, Effect.map(Option.getOrThrow)
Effect.raceFirst(Effect.sleep("1 second").pipe(Effect.andThen(Effect.fail("timeout"))))
Effect.mapErro((error) => error)
Effect.annotateLogs({ time: Date.now() })
""".strip().splitlines()


@kind("pipe-add-step", "effect")
def add_step(file):
    out = []
    for number, (found, at) in enumerate(file.calls(r"[\w.$)]*\.pipe")):
        parts = file.parts(at)
        if parts:
            step = STEPS[(number * 13 + at) % len(STEPS)]
            out.append([(parts[-1][1], parts[-1][1], ", " + step)])
    return out


@kind("pipe-new", "effect")
def new_pipe(file):
    out = []
    for number, found in enumerate(file.all(r"\byield\* [\w.]+(?=;|\()")):
        end = found.end()
        if file.mask[end] == "(":
            end = (file.close(end) or -1) + 1
        if end and file.mask[end : end + 1] in (";", ")", ","):
            out.append([(end, end, f".pipe({STEPS[(number * 17 + end) % len(STEPS)]})")])
    return out


# Lines that go into the body of an Effect.gen or Effect.fn.
LINES = """
throw new Error("not implemented");
if (Math.random() > 0.5) { throw new Error("no"); }
const startedAt = Date.now();
const today = new Date();
const today = new Date().toISOString();
console.log("debug");
console.error("failed", { at: 1 });
const response = yield* Effect.promise(() => fetch("https://example.com"));
const response = await fetch("https://example.com");
fetch("https://example.com");
setTimeout(() => {}, 1000);
const timer = setInterval(() => console.log("tick"), 1000);
const data = JSON.parse("{}");
const text = JSON.stringify({ a: 1 });
const home = process.env.HOME;
const token = process.env["TOKEN"] ?? "";
const id = crypto.randomUUID();
const id = globalThis.crypto.randomUUID();
Effect.log("not run");
Effect.logWarning("not run").pipe(Effect.ignore);
yield Effect.log("no star");
yield* Effect.succeed(undefined);
yield* Effect.succeed(void 0);
yield* Effect.gen(function* () { yield* Effect.log("nested"); });
yield* Effect.gen(function* () { return yield* Effect.succeed(1); });
Effect.gen(function* () { yield* Effect.log("nested"); });
yield* Effect.fail("text");
yield* Effect.fail(new Error("native"));
return yield* Effect.fail(new Error("native"));
yield* Effect.die("dead");
yield* Effect.failCause(Cause.fail("x"));
yield* Effect.never;
Effect.runSync(Effect.log("inner"));
const result = Effect.runSync(Effect.succeed(1));
Effect.runPromise(Effect.log("inner"));
yield* Effect.promise(() => Effect.runPromise(Effect.log("inner")));
const controller = new AbortController();
try { yield* Effect.log("tried"); } catch (error) { console.log(error); }
try { JSON.parse("x"); } catch { return null; }
const values = yield* Effect.promise(() => Promise.all([Promise.resolve(1), Promise.resolve("a")]));
const fast = yield* Effect.promise(() => Promise.race([Promise.resolve(1), Promise.resolve("a")]));
const found: Array<number> = []; for (const n of [1, 2]) { found.push(yield* Effect.succeed(n)); }
for (const n of [1, 2, 3]) { yield* Effect.log(n); }
const pair = yield* Effect.all([Effect.succeed(1), Effect.succeed("a")]);
const lazy = yield* Effect.sync(() => Promise.resolve(1));
const wrapped = yield* Effect.sync(() => Effect.succeed(1));
const both = yield* Effect.succeed(Effect.succeed(1));
const tried = yield* Effect.try(() => JSON.parse("{}"));
const tried = yield* Effect.try({ try: () => JSON.parse("{}"), catch: (error) => new Error(String(error)) });
const tried = yield* Effect.tryPromise(() => Promise.resolve(1));
const tried = yield* Effect.tryPromise({ try: () => fetch("a"), catch: (cause) => cause });
const service = yield* Scope.Scope;
const file = yield* FileSystem.FileSystem;
const file = yield* FileSystem;
const maybe: Option.Option<string> = Option.fromNullable(null);
const maybe = Option.map(Option.some(1), (n) => Option.some(n));
const [first] = yield* Effect.all({ a: Effect.succeed(1) });
yield* Effect.log("a").pipe(Effect.zipRight(Effect.log("b")));
yield* Effect.sleep(0);
yield* Effect.sleep("1 secnd");
const schema = Schema.Struct({ a: Schema.String }); const decoded = Schema.decodeUnknownSync(schema)({ a: 1 });
const decoded = yield* Schema.decodeUnknownEffect(Schema.Struct({ a: Schema.Number }))(null); decoded.b;
const layer = Layer.succeed(Scope.Scope, {});
if (true) { return Effect.void; }
return Effect.succeed(1);
class Boom extends Error { readonly _tag = "Boom"; }
class Boom extends Data.TaggedError("Boom")<{ readonly message: string }> {} yield* new Boom({});
const random = Math.floor(Math.random() * 10);
const ref = yield* Ref.make(0); ref.value;
yield* Ref.update(yield* Ref.make(0), (n) => `${n}`);
const deferred = yield* Deferred.make<number>(); yield* Deferred.succeed(deferred, "a");
// @ts-expect-error\\nyield* Effect.fail(new Error("a"));
// @effect-diagnostics globalDate:off\\nconst off = Date.now();
// @effect-diagnostics-next-line globalDateInEffect:off\\nconst next = Date.now();
// @effect-diagnostics *:off\\nconsole.log(Math.random());
const { a, ...rest } = yield* Effect.succeed({ a: 1, b: 2 }); rest.c;
const text: string = yield* Effect.succeed(1);
""".strip().replace("\\n", "\0").splitlines()


def line(at):
    return LINES[at % len(LINES)].replace("\0", "\n")


@kind("line-in-effect", "effect")
def line_in_effect(file):
    return [[(at, at, "\n" + line(at * 31 + number))] for number, at in enumerate(file.generators())]


KINDS["line-in-effect-2"] = ("effect", lambda file: [[(at, at, "\n" + line(at * 17 + number * 5))] for number, at in enumerate(file.generators())])


@kind("line-before-yield", "effect")
def line_before_yield(file):
    spans = file.statements(r"(?:const [^=\n]* = )?(?:return )?yield\*")
    return [[(start, start, line(start * 11 + number) + "\n")] for number, (start, _) in enumerate(spans)]


@kind("wrong-effect-function", "effect")
def wrong_effect_function(file):
    names = "map flatMap andThen tap as asVoid succeed fail sync promise suspend catch mapError orDie ignore option exit forEach all provide scoped timeout retry ensuring flip".split()
    return [[(found.start(1), found.end(1), names[(found.start() * 7) % len(names)])] for found in file.all(r"\bEffect\.([a-z]\w+)\b")]


@kind("add-service", "effect")
def add_service(file):
    """A service that nobody provides."""
    line = ' const added = yield* Context.Service<{ readonly run: () => Effect.Effect<void> }>("Added"); yield* added.run();'
    return [[(at, at, line)] for at in file.generators()]


@kind("rename-tag", "effect")
def rename_tag(file):
    return [[(found.start(1), found.end(1), rename(file.text[found.start(1) : found.end(1)]))] for found in file.all(r"\bSchema\.Tagged\w+<\w+>\(\)\(\s*\"(\x00+)\"")]


@functools.cache
def bad_seeds():
    import seeds

    return [seed for seed in seeds.load()[0] if seed.want == "bad"]


@kind("paste-seed", "effect")
def paste_seed(file):
    """The bad code of one of our seeds at the end of a real file: each rule comes up in real surroundings."""
    out, jsx = [], re.search(r"</\w|/>", file.mask)
    for seed in bad_seeds():
        if jsx or not seed.path.endswith("x"):
            body = "".join(line for line in seed.text.splitlines(True) if not (line.startswith("import ") and line.rstrip() in file.text))
            out.append([(len(file.text), len(file.text), "\n" + body)])
    return out


KINDS["paste-seed-2"] = KINDS["paste-seed-3"] = KINDS["paste-seed-4"] = KINDS["paste-seed"]


# ---- mistakes in the syntax

swap("drop-bracket", "syntax", r"[(){}\[\]]", "")
swap("double-bracket", "syntax", r"[(){}]", r"\0\0")
swap("drop-semicolon", "syntax", r";(?=\n)", "")
swap("drop-comma", "syntax", r",(?=\s)", "")
swap("drop-colon", "syntax", r": (?=\w)", " ")
swap("drop-quote", "syntax", r"\"(?=\x00)", "")
swap("cut-word", "syntax", r"\b(const|function|return|interface|import|export|class|extends)\b", lambda t: t[0][:-1])
swap("conflict-mark", "syntax", r"(?m)^(?=\s+(?:const|return) )", "<<<<<<< HEAD\n")


# ---- tsconfig.json and package.json: on the text, and each edit has a line


def lines(name, pattern, new):
    def make(file):
        return [[(found.start(), found.end(), found.expand(new) if isinstance(new, str) else new(found))] for found in re.finditer(pattern, file.text, flags=re.M)]

    KINDS[name] = ("json", make)


lines("json-false", r"(?<=: )true\b", "false")
lines("json-drop-line", r"^\s+\"[^\n]*\n", "")
lines("json-drop-item", r"(?<=[\[ ])\"[^\"\n]*\",? ?(?=[\"\]])", "")
lines("json-rename-key", r"\"(\w{4,})\"(?=: )", lambda found: '"' + rename(found[1]) + '"')
lines("json-rename-value", r"(?<=[\[\s])\"([\w./*-]{4,})\"(?!:)", lambda found: '"' + rename(found[1]) + '"')
lines("json-number", r"(?<=: )\"[^\"\n]*\"", "1")
lines("json-to-list", r"(?<=: )(\"[^\"\n]*\")", r"[\1]")
lines("json-drop-comma", r",$", "")
lines("json-option", r"(\"compilerOptions\": \{)", lambda found: found[1] + ' "' + ["noUnusedLocals", "noUnusedParameters", "noImplicitReturns", "noPropertyAccessFromIndexSignature", "isolatedDeclarations", "noFallthroughCasesInSwitch", "checkJs", "composite", "declaration", "allowUnreachableCode", "baseUrl"][found.start() * 7 % 11] + '": true,')
lines("json-target", r"(\"compilerOptions\": \{)", r'\1 "target": "ES5", "lib": ["ES2020"],')


def make(rng, text, groups, count, tries=40):
    """`count` edits of a text, none over another one: [(kind, [(start, end, new)])]."""
    file, out, used = File(text), [], []
    names = {group: [name for name, (of, _) in KINDS.items() if of == group] for group in groups}
    for _ in range(tries * count):
        if len(out) == count:
            break
        name = rng.choice(names[rng.choices(list(groups), groups.values())[0]])
        places = KINDS[name][1](file)
        if not places:
            continue
        changes = rng.choice(places)
        if any(start < b and a < end or start == a for start, end, _ in changes for a, b in used):
            continue
        used += [(start, end) for start, end, _ in changes]
        out.append((name, changes))
    return out


def apply(text, edits):
    for start, end, new in sorted((c for _, changes in edits for c in changes), reverse=True):
        text = text[:start] + new + text[end:]
    return text
