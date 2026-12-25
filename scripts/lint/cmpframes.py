#!/usr/bin/env python3
"""Compares two outputs of `--lint headless` as multisets of frames.

Usage: cmpframes.py A ROOT_A B ROOT_B [--show N]
       cmpframes.py --text OUTPUT ROOT          (prints the compact text of one output)

A and B: the bytes that a binary wrote, or a file of scripts/lint/expected (*.txt, its ROOT is not used: give -).
ROOT: the T3 Code checkout of that run. It is taken out of every frame, so two checkouts can be compared.
Prints the count of frames, then for each rule how many are only in A and only in B, then N of them (default 20).
Exit code: 0 = same set, 1 = different, 2 = a broken output (cut frame, error frame, wrong JSON form).

As a module: decode(bytes, root) -> Counter of frames, by_file(frames), to_text(frames), from_text(text), report(a, b).
A frame is the JSON text of the message, with the root taken out.

The compact text has one line for each message, and one line for each place:
  m <key> {"kind":..,"message":{..},"category":..,"rule":..}
  <file, or - for a message with no file>
    <pos>-<end> <key> [the other fields as JSON]
"""
import collections
import hashlib
import json
import struct
import sys

FIELDS = ["kind", "message", "file_path", "category", "range", "rule", "labeled_ranges", "fixes", "suggestions"]


class Broken(Exception):
    """The output is not a list of diagnostic frames."""


def dump(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def canonical(frame):
    unknown = set(frame) - set(FIELDS)
    if unknown:
        raise Broken(f"unknown fields {sorted(unknown)}")
    return dump({name: frame[name] for name in FIELDS if name in frame})


def decode(data, root):
    """The multiset of the frames. Checks the length, the type, the order of the fields and the JSON form of each."""
    prefix = root.rstrip("/").encode() + b"/"
    frames = collections.Counter()
    at = 0
    while at < len(data):
        if at + 5 > len(data):
            raise Broken("the output ends inside of a frame head")
        length, kind = struct.unpack("<IB", data[at : at + 5])
        body = data[at + 5 : at + 5 + length]
        if len(body) != length:
            raise Broken("the output ends inside of a frame")
        at += 5 + length
        if kind != 1:
            raise Broken(f"frame of type {kind}: {body[:400].decode(errors='replace')}")
        text = body.replace(prefix, b"").decode()
        if canonical(json.loads(text)) != text:
            raise Broken(f"fields in another order or other escapes: {text[:400]}")
        frames[text] += 1
    return frames


def to_text(frames):
    messages, files = {}, collections.defaultdict(list)
    for text, count in frames.items():
        frame = json.loads(text)
        head = dump({k: frame[k] for k in ("kind", "message", "category", "rule") if k in frame})
        key = hashlib.sha256(head.encode()).hexdigest()[:6]
        if messages.setdefault(key, head) != head:
            raise Broken("two messages have the same key: make the keys longer")
        span = frame.get("range")
        rest = {k: frame[k] for k in ("labeled_ranges", "fixes", "suggestions") if k in frame}
        place = f"{span['pos']}-{span['end']}" if span else "-"
        line = f"  {place} {key}" + (f" {dump(rest)}" if rest else "")
        order = (span["pos"], span["end"]) if span else (-1, -1)
        files[frame["file_path"] or "-"] += [(order, key, line)] * count
    out = [f"m {key} {head}" for key, head in sorted(messages.items(), key=lambda m: (rule_of(m[1]), m[1]))]
    for path in sorted(files):
        out.append(path)
        out += [line for _, _, line in sorted(files[path])]
    return "\n".join(out) + "\n"


def from_text(text):
    messages, frames, path = {}, collections.Counter(), None
    for line in text.splitlines():
        if line.startswith("m "):
            _, key, head = line.split(" ", 2)
            messages[key] = json.loads(head)
        elif line.startswith("  "):
            place, key, *rest = line.strip().split(" ", 2)
            frame = dict(messages[key], file_path=None if path == "-" else path)
            if place != "-":
                pos, end = place.split("-")
                frame["range"] = {"pos": int(pos), "end": int(end)}
            frame.update(json.loads(rest[0]) if rest else {})
            frames[canonical(frame)] += 1
        elif line and not line.startswith("#"):
            path = line
    return frames


def rule_of(text):
    """The rule of a frame, or the code of a type error."""
    frame = json.loads(text)
    return frame.get("rule") or frame["message"]["id"]


def by_file(frames):
    out = collections.defaultdict(collections.Counter)
    for text, count in frames.items():
        out[json.loads(text)["file_path"] or "-"][text] += count
    return out


def counts(frames):
    result = collections.Counter()
    for text, count in frames.items():
        result[rule_of(text)] += count
    return result


def report(a, b, names=("A", "B"), show=20, out=sys.stdout):
    """Prints what differs. Returns the number of frames that only one side has."""
    only_a, only_b = a - b, b - a
    total = sum(only_a.values()) + sum(only_b.values())
    print(f"frames: {names[0]} {sum(a.values())}, {names[1]} {sum(b.values())}: {'DIFFERENT' if total else 'same set'}", file=out)
    if not total:
        return 0
    by_rule = counts(only_a), counts(only_b)
    width = max(len(rule) for rule in {**by_rule[0], **by_rule[1]})
    for rule in sorted({**by_rule[0], **by_rule[1]}):
        print(f"  {rule:{width}}  only {names[0]}: {by_rule[0][rule]:4}  only {names[1]}: {by_rule[1][rule]:4}", file=out)
    for name, frames in ((names[0], only_a), (names[1], only_b)):
        for text in sorted(frames, key=lambda t: (json.loads(t)["file_path"] or "", t))[:show]:
            frame = json.loads(text)
            span = frame.get("range", {})
            place = f"{frame['file_path']}:{span.get('pos')}-{span.get('end')}"
            print(f"  only {name}: {place} {rule_of(text)} {frame['message']['description'][:300]!r}", file=out)
    return total


def load(path, root):
    data = open(path, "rb").read()
    return from_text(data.decode()) if path.endswith(".txt") else decode(data, root)


def main(argv):
    show = 20
    if "--show" in argv:
        at = argv.index("--show")
        show = int(argv[at + 1])
        del argv[at : at + 2]
    try:
        if len(argv) == 3 and argv[0] == "--text":
            sys.stdout.write(to_text(load(argv[1], argv[2])))
            return 0
        if len(argv) != 4:
            print(__doc__)
            return 2
        return 1 if report(load(argv[0], argv[1]), load(argv[2], argv[3]), show=show) else 0
    except Broken as error:
        print(f"BROKEN: {error}")
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
