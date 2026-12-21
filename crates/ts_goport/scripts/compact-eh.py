#!/usr/bin/env python3
"""Compacts the unwind tables (.eh_frame) of an ELF object file, before the link.

usage: compact-eh.py <llvm-objdump> <object>...     each object is changed in place

A panic unwinds a frame only at a call, so only the unwind row that holds at each call of a function matters. The compiler
writes a row for each push, pop and epilogue too. This tool keeps for each function the rows at its calls: one row for most
functions, which then lives in a CIE that many functions share. A function without a call has no frame below it that can
panic, so it needs no entry. The order of the functions, their code and their exception tables do not change.

An entry with an instruction that this tool does not know is copied as it is. x86-64 and aarch64, little endian.
"""
import bisect
import collections
import re
import struct
import subprocess
import sys

DW_CFA_ARGS_SIZE = 0x2E


def uleb(b, i):
    r = s = 0
    while True:
        x = b[i]
        i += 1
        r |= (x & 0x7F) << s
        s += 7
        if x < 0x80:
            return r, i


def enc(n):
    out = bytearray()
    while True:
        x = n & 0x7F
        n >>= 7
        out.append(x | (0x80 if n else 0))
        if not n:
            return bytes(out)


class Unknown(Exception):
    pass


def run(code, state, caf, rows, loc=0, init=None):
    """Runs call frame instructions. A state is (cfa register, cfa offset, saved registers, args size)."""
    reg, off, saved, args = state
    saved = dict(saved)
    stack = []
    i = 0

    def advance(n):
        nonlocal loc
        rows.append((loc, (reg, off, tuple(sorted(saved.items())), args)))
        loc += n * caf

    while i < len(code):
        op = code[i]
        i += 1
        low = op & 0x3F
        if op >> 6 == 1:
            advance(low)
        elif op >> 6 == 2:
            saved[low], i = uleb(code, i)
        elif op >> 6 == 3:
            if init is None or low in init:
                raise Unknown
            saved.pop(low, None)
        elif op == 0x00:
            pass
        elif op in (0x02, 0x03, 0x04):
            size = {2: 1, 3: 2, 4: 4}[op]
            advance(int.from_bytes(code[i : i + size], "little"))
            i += size
        elif op == 0x05:
            r, i = uleb(code, i)
            saved[r], i = uleb(code, i)
        elif op == 0x0A:
            stack.append((reg, off, dict(saved), args))
        elif op == 0x0B:
            # The args size too: the unwinder of the static musl binary (LLVM libunwind) has it in the state.
            reg, off, saved, args = stack.pop()
        elif op == 0x0C:
            reg, i = uleb(code, i)
            off, i = uleb(code, i)
        elif op == 0x0D:
            reg, i = uleb(code, i)
        elif op == 0x0E:
            off, i = uleb(code, i)
        elif op == DW_CFA_ARGS_SIZE:
            args, i = uleb(code, i)
        else:
            raise Unknown
    rows.append((loc, (reg, off, tuple(sorted(saved.items())), args)))
    return rows


def cfa(a, b):
    """The instructions that turn the row a into the row b (the saved registers of b hold those of a)."""
    out = b""
    if a[0] != b[0]:
        out += b"\x0c" + enc(b[0]) + enc(b[1])
    elif a[1] != b[1]:
        out += b"\x0e" + enc(b[1])
    old = dict(a[2])
    for r, o in b[2]:
        if old.pop(r, None) != o:
            out += bytes([0x80 | r]) + enc(o) if r < 64 else b"\x05" + enc(r) + enc(o)
    assert not old
    if a[3] != b[3]:
        out += bytes([DW_CFA_ARGS_SIZE]) + enc(b[3])
    return out


def compact(objdump, src):
    data = bytearray(open(src, "rb").read())
    if data[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", data, 16)[0] != 1:
        sys.exit(f"{src}: not a 64-bit little endian ELF object")
    machine = struct.unpack_from("<H", data, 18)[0]
    shoff = struct.unpack_from("<Q", data, 40)[0]
    shnum, shstr = struct.unpack_from("<HH", data, 60)
    if shnum == 0:
        shnum = struct.unpack_from("<Q", data, shoff + 32)[0]
    if shstr == 0xFFFF:
        shstr = struct.unpack_from("<I", data, shoff + 40)[0]
    secs = [list(struct.unpack_from("<IIQQQQIIQQ", data, shoff + 64 * i)) for i in range(shnum)]
    names = data[secs[shstr][4] : secs[shstr][4] + secs[shstr][5]]
    name = lambda s: names[s[0] : names.index(0, s[0])].decode()  # noqa: E731
    eh = [i for i, s in enumerate(secs) if name(s) == ".eh_frame"]
    if not eh:
        return 0, 0
    if len(eh) != 1:
        sys.exit(f"{src}: {len(eh)} .eh_frame sections")
    eh = eh[0]
    rela = next(i for i, s in enumerate(secs) if s[1] == 4 and s[7] == eh)
    symtab = secs[secs[rela][6]]
    # The section numbers of the symbols that do not fit in 16 bits.
    wide = next((s[4] for s in secs if s[1] == 18 and s[6] == secs[rela][6]), None)
    frame = bytes(data[secs[eh][4] : secs[eh][4] + secs[eh][5]])
    relocs = {}
    for o in range(secs[rela][4], secs[rela][4] + secs[rela][5], 24):
        at, info, add = struct.unpack_from("<QQq", data, o)
        relocs[at] = (info, add)

    # The calls of each code section, from the disassembly. objdump prints the sections in the order of the file.
    call = re.compile(r"^\s*([0-9a-f]+):\s+(?:callq?|blr?|blra[ab]z?)\b".replace("blr?", "blr|bl") if machine == 183 else r"^\s*([0-9a-f]+):\s+(?:lock |data16 |rex64 )*callq?\b")
    code = [i for i, s in enumerate(secs) if s[1] == 1 and s[2] & 4 and s[5]]
    calls = collections.defaultdict(list)
    out = subprocess.Popen([objdump, "-d", "--no-show-raw-insn", src], stdout=subprocess.PIPE, text=True)
    at = -1
    for line in out.stdout:
        if line.startswith("Disassembly of section "):
            at += 1
            if line[23:-2] != name(secs[code[at]]):
                sys.exit(f"{src}: objdump section {line[23:-2]!r}, expected {name(secs[code[at]])!r}")
        elif m := call.match(line):
            calls[code[at]].append(int(m[1], 16))
    if out.wait() or at != len(code) - 1:
        sys.exit(f"{src}: objdump printed {at + 1} of {len(code)} code sections")

    cies = {}
    entries = []
    i = 0
    while i < len(frame):
        size = struct.unpack_from("<I", frame, i)[0]
        if size == 0:
            break
        end = i + 4 + size
        cie = struct.unpack_from("<I", frame, i + 4)[0]
        if cie == 0:
            j = i + 9
            z = frame.index(0, j)
            aug = frame[j:z]
            caf, j = uleb(frame, z + 1)
            daf, j = uleb(frame, j)
            _, j = uleb(frame, j)
            if aug[:1] != b"z" or frame[i + 8] != 1:
                sys.exit(f"{src}: CIE with augmentation {aug}")
            n, j = uleb(frame, j)
            head = frame[i + 8 : j + n]
            row = run(frame[j + n : end], (0, 0, (), 0), caf, [])[-1][1]
            cies[i] = (head, [(o - i, relocs[o]) for o in relocs if i <= o < end], row, caf, (len(head), daf))
        else:
            c = i + 4 - cie
            head, _, first, caf, _ = cies[c]
            info, add = relocs[i + 8]
            sym = symtab[4] + 24 * (info >> 32)
            sec = struct.unpack_from("<H", data, sym + 6)[0]
            start = struct.unpack_from("<Q", data, sym + 8)[0] + add
            length = struct.unpack_from("<I", frame, i + 12)[0]
            n, j = uleb(frame, i + 16)
            if sec == 0xFFFF:
                sec = struct.unpack_from("<I", data, wide + 4 * (info >> 32))[0]
            sites = calls[sec]
            sites = sites[bisect.bisect_left(sites, start) : bisect.bisect_left(sites, start + length)]
            aug = (frame[j : j + n], [(o - j, relocs[o]) for o in range(j, j + n) if o in relocs])
            if sites:
                try:
                    rows = run(frame[j + n : end], first, caf, [], init=dict(first[2]))
                    at = [r[0] for r in rows]
                    keep = []
                    for s in sites:
                        row = rows[bisect.bisect_right(at, s - start) - 1][1]
                        # DW_CFA_restore gives the rule of the CIE, and the new CIE can have one for the register.
                        if keep and dict(keep[-1][1][2]).keys() - dict(row[2]).keys():
                            raise Unknown
                        if not keep or keep[-1][1] != row:
                            keep.append((s - start, row))
                except Unknown:
                    keep = frame[j + n : end]
                entries.append((c, relocs[i + 8], length, aug, keep))
        i = end

    # One CIE for each set of saved registers; its row has the most common CFA. A row that differs costs instructions in the entry.
    use = collections.defaultdict(collections.Counter)
    for c, _, _, _, keep in entries:
        if isinstance(keep, list):
            use[c, keep[0][1][2]][keep[0][1]] += 1
    new = bytearray()
    rel = []
    place = {}

    def record(body, fix):
        pad = -(len(body) + 4) % 4
        at = len(new)
        new.extend(struct.pack("<I", len(body) + pad) + body + bytes(pad))
        rel.extend((at + o, *r) for o, r in fix)
        return at

    def new_cie(c, row):
        if (c, row) not in place:
            head, fix, first = cies[c][:3]
            # The first instructions set the CFA (always, so that a reader that keeps no default works).
            ins = b"\x0c" + enc(row[0]) + enc(row[1]) + cfa((row[0], row[1], (), 0), row)
            place[c, row] = record(struct.pack("<I", 0) + head + ins, fix)
        return place[c, row]

    for c, start, length, (aug, fix), keep in entries:
        if isinstance(keep, list):
            row = keep[0][1]
            best, count = use[c, row[2]].most_common(1)[0]
            base = best if row[3] == best[3] else row
            if sum(use[c, row[2]].values()) < 3:
                base = cies[c][2]
            at = new_cie(c, base)
            ins = cfa(base, row)
            where = 0
            for site, nxt in keep[1:]:
                step, rest = divmod(site - where, cies[c][3])
                ins += bytes([0x40 | step]) if step < 64 else b"\x02" + bytes([step]) if step < 256 else b"\x03" + struct.pack("<H", step) if step < 65536 else b"\x04" + struct.pack("<I", step)
                ins += cfa(row, nxt)
                row, where = nxt, site
                assert rest == 0
        else:
            at, ins = new_cie(c, cies[c][2]), keep
        here = len(new)
        body = struct.pack("<I", here + 4 - at) + bytes(4) + struct.pack("<I", length) + enc(len(aug))
        record(body + aug + ins, [(8, start)] + [(4 + len(body) + o, r) for o, r in fix])

    def put(index, blob):
        data.extend(bytes(-len(data) % 8))
        struct.pack_into("<QQ", data, shoff + 64 * index + 24, len(data), len(blob))
        data.extend(blob)

    rel.sort()
    put(eh, bytes(new))
    put(rela, b"".join(struct.pack("<QQq", *r) for r in rel))
    open(src, "wb").write(data)
    return len(frame), len(new)


def main():
    old, new = map(sum, zip(*(compact(sys.argv[1], src) for src in sys.argv[2:])))
    print(f"compact-eh: {old} -> {new} bytes")


if __name__ == "__main__":
    main()
