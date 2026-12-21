#!/usr/bin/env node
// Makes gzip and brotli compress the wasm module better. It changes the order
// of the functions and the numbers of their locals, not what they do.
// scripts/wasm/build.sh runs it around wasm-opt: strip, wasm-opt, order.
//
// usage: node scripts/wasm/order-functions.mjs strip <linked.wasm> <out.wasm>
//        node scripts/wasm/order-functions.mjs order <opt.wasm> <out.wasm>
//
// strip  Drops the custom sections. wasm-opt's choices depend on the names of
//        the functions, so it must not see them.
// order  Numbers the locals (`numberLocals`), then orders the functions.
//
// Why the order matters: gzip only sees 32 KB back, and brotli pays more bits
// for a far match. lld spreads similar functions (the copies of a generic
// function, the checks of similar nodes) across the module. The new order:
// 1. The 128 - <imports> functions that are used most (call, ref.func, table
//    entries, exports) get the indexes below 128, so each use is a 1-byte
//    LEB128 instead of 2 bytes.
// 2. Then always the function that gains most from the 32 KB before it.
// At 04b7850f0 this saves 67 KB gzip and 21 KB brotli against lld's order, and
// 29 KB gzip and 5 KB brotli against an order by the path in the name.
//
// The script writes the module itself. After another read and write by
// wasm-opt it is 45 KB larger (27 KB with gzip, 17 KB with brotli).
import fs from 'node:fs';

// Gives the module other numbers for its locals and a new order.
function order(m) {
  m.functions.forEach(numberLocals);
  const uses = new Array(m.imports + m.functions.length).fill(0);
  visitFunctionUses(m, (_, index) => uses[index]++);
  const byUse = m.functions.map((_, f) => f).sort((a, b) => uses[m.imports + b] - uses[m.imports + a] || a - b);
  const first = byUse.slice(0, Math.max(0, 128 - m.imports));
  const newOrder = similarOrder(m.functions.map((f) => f.bytes), first);

  const index = uses.map((_, i) => i);
  newOrder.forEach((f, position) => (index[m.imports + f] = m.imports + position));
  const edits = new Map(m.sections.concat(m.functions).map((part) => [part, []]));
  visitFunctionUses(m, (part, i, at, end) => edits.get(part).push([at, end, index[i]]));
  for (const [part, list] of edits) part.bytes = edited(part.bytes, list);
  m.functions = newOrder.map((f) => m.functions[f]);
}

// --- the numbers of the locals ---

// The number of the copy of the stack pointer, after the parameters.
const STACK_POINTER = 9;

// Gives the locals that do the same work in many functions the same number, so
// that the same code has the same bytes. wasm-opt starts after the parameters
// of a function, and one of its locals has many values, one after the other. So
// what a number is used for depends on the whole function. Here each value has
// its own number (`valuesOf`):
//   9    the copy of the stack pointer. No other value gets this number.
//   10.. the other values: i32, then i64, f32 and f64. The ones that live
//        shortest for each of their uses come first. Each one gets the lowest
//        number that no value has that lives at the same time.
// So the values of the innermost code have the same few numbers in all
// functions. The numbers from the parameters to 9 are locals that nothing uses.
// They need no bytes: a function has the count of its locals, not a list.
// This saves 34 KB gzip and 35 KB brotli.
function numberLocals(f) {
  const values = valuesOf(f);
  const isFree = (value) => value.number === undefined; // not the first value of a parameter
  const stackPointer = values.find((value) => value.isStackPointer && isFree(value) && f.params <= STACK_POINTER);
  if (stackPointer) stackPointer.number = STACK_POINTER;
  const runs = []; // the declaration: the count of locals and their type
  let end = f.params;
  // i32 is the highest type, then come i64, f32 and f64.
  for (const type of [...new Set(values.map((value) => value.type))].sort((a, b) => b - a)) {
    const first = Math.max(end, STACK_POINTER + 1);
    let last = stackPointer?.type === type ? STACK_POINTER : -1;
    const left = values.filter((value) => value.type === type && isFree(value));
    const lifeOfUse = ({ life, places }) => life / Math.max(1, places.length - 1);
    left.sort((a, b) => lifeOfUse(a) - lifeOfUse(b) || a.places[0][0] - b.places[0][0]);
    for (const value of left) {
      const taken = new Set(Array.from(value.others, (other) => other.number));
      value.number = first;
      while (taken.has(value.number)) value.number++;
      last = Math.max(last, value.number);
    }
    if (last < 0) continue;
    runs.push(Buffer.concat([leb(last + 1 - end), leb(type)]));
    end = last + 1;
  }
  const places = values.flatMap(({ number, places }) => places.map(([at, end]) => [at - f.code, end - f.code, number]));
  places.sort((a, b) => a[0] - b[0]);
  const declaration = Buffer.concat([leb(runs.length), ...runs]);
  f.bytes = Buffer.concat([declaration, edited(f.bytes.subarray(f.code), places)]);
  f.code = declaration.length;
}

// The values of the locals of `f`. A value has all places that must have the
// same number: what a set stores, and each get that can read it. A parameter
// has its number, but only as long as its first value lives.
function valuesOf(f) {
  const blocks = basicBlocks(f);
  // `live`: the locals whose value at the start of the block can be read later.
  for (const block of blocks) {
    for (const { op, local } of block.uses) {
      if (op !== GET) block.sets.add(local);
      else if (!block.sets.has(local)) block.live.set(local, undefined);
    }
  }
  for (let changed = true; changed; ) {
    changed = false;
    for (const { live, sets, next } of blocks.toReversed()) {
      for (const local of next.flatMap((block) => [...block.live.keys()])) {
        if (sets.has(local) || live.has(local)) continue;
        live.set(local, undefined);
        changed = true;
      }
    }
  }

  // Each set and each start of a block begins a value. Two of them are the same
  // one when a local can come from the first to the second.
  const newValue = (local) => ({
    number: undefined,
    type: f.types[local],
    places: [],
    life: 0, // the uses of locals while it lives
    others: new Set(), // the values that live at the same time
    isStackPointer: false,
    same: undefined,
  });
  const find = (value) => {
    while (value.same) value = value.same = value.same.same ?? value.same;
    return value;
  };
  for (const { live } of blocks) for (const local of live.keys()) live.set(local, newValue(local));
  for (const { uses, live, next } of blocks) {
    const now = new Map(live);
    for (const use of uses) {
      if (use.op !== GET) now.set(use.local, newValue(use.local));
      use.value = now.get(use.local);
    }
    for (const [local, value] of next.flatMap((block) => [...block.live])) {
      const [a, b] = [find(now.get(local)), find(value)];
      if (a !== b) b.same = a;
    }
  }

  const values = new Set();
  const meet = (value, live) => {
    for (const other of live) {
      if (other === value) continue;
      value.others.add(other);
      other.others.add(value);
    }
  };
  for (const { uses, next } of blocks) {
    const live = new Set(next.flatMap((block) => [...block.live.values()].map(find)));
    for (const { op, value: of, at, end } of uses.toReversed()) {
      const value = find(of);
      values.add(value);
      value.places.push([at, end]);
      for (const other of live) other.life++;
      if (op === GET) {
        live.add(value);
        continue;
      }
      live.delete(value);
      meet(value, live);
      // local.tee <local>, global.set 0
      if (op === TEE && f.bytes[end] === 0x24 && f.bytes[end + 1] === 0) value.isStackPointer = true;
    }
  }
  // At the start the locals have 0, and the parameters their arguments.
  const start = new Set(Array.from(blocks[0].live.values(), find));
  for (const value of start) meet(value, start);
  for (const [local, value] of blocks[0].live) if (local < f.params) find(value).number = local;
  for (const value of values) value.places.sort((a, b) => a[0] - b[0]);
  return [...values];
}

const GET = 0x20;
const TEE = 0x22;

// The code of `f` without its jumps: each block runs from its start to its end.
// `uses` has its instructions with a local, and `next` the blocks after it.
function basicBlocks(f) {
  const blocks = [];
  const begin = (...before) => {
    const block = { uses: [], next: [], sets: new Set(), live: new Map() };
    blocks.push(block);
    for (const { next } of before) next.push(block);
    return block;
  };
  let block = begin();
  // The open blocks, loops and ifs: the start of a loop, or the blocks that jump
  // to the end.
  const open = [];
  scanCode(reader(f.bytes, f.code), {
    local: (op, local, at, end) => block.uses.push({ op, local, at, end, value: undefined }),
    flow(op, depths) {
      const last = block;
      if (op === 0x02) {
        open.push({ jumps: [] });
      } else if (op === 0x03) {
        block = begin(last);
        open.push({ start: block, jumps: [] });
      } else if (op === 0x04) {
        block = begin(last);
        open.push({ jumps: [last] });
      } else if (op === 0x05) {
        // The block with the condition jumps here and not to the end.
        block = begin(open.at(-1).jumps[0]);
        open.at(-1).jumps[0] = last;
      } else if (op === 0x0b) {
        if (open.length > 0) block = begin(last, ...open.pop().jumps);
      } else {
        for (const depth of depths) {
          const to = open.at(-1 - depth);
          if (to?.start) last.next.push(to.start);
          else to?.jumps.push(last);
        }
        block = op === 0x0d ? begin(last) : begin();
      }
    },
  });
  return blocks;
}

// --- the order ---

// How far gzip looks back.
const WINDOW = 32768;
// Two functions are similar when they have equal sequences of this many bytes.
const SEQUENCE = 5;
// So many of the functions with the most sequences in the window are compared
// by `Window.bits`. With 1 the module is 5 KB larger, with 200 it is the same.
const TRIES = 60;

// `first`, then all other functions of `bodies`. Each one is the function that
// gains most from its place: the bits that it needs after an average window
// less the bits that it needs here, divided by a root of its length.
function similarOrder(bodies, first) {
  const total = bodies.reduce((sum, body) => sum + body.length, 0);
  const ids = new Map(); // sequence -> its number
  const sequences = bodies.map((body) => {
    const own = new Set();
    for (let i = 0; i + SEQUENCE <= body.length; i++) {
      const sequence = body.readUIntBE(i, SEQUENCE);
      if (!ids.has(sequence)) ids.set(sequence, ids.size);
      own.add(ids.get(sequence));
    }
    return Int32Array.from(own);
  });
  // The functions with sequence s: users[start[s]] to users[start[s + 1] - 1].
  const start = new Int32Array(ids.size + 1);
  for (const own of sequences) for (const s of own) start[s + 1]++;
  for (let s = 0; s < ids.size; s++) start[s + 1] += start[s];
  const users = new Int32Array(start[ids.size]);
  const next = start.slice();
  sequences.forEach((own, f) => {
    for (const s of own) users[next[s]++] = f;
  });
  // How many sequences of each function an average window has.
  const usual = sequences.map((own) =>
    own.reduce((sum, s) => sum + 1 - Math.exp((-(start[s + 1] - start[s]) * WINDOW) / total), 0),
  );

  const window = new Window(total + Math.max(...bodies.map((body) => body.length)));
  const average = averageBits(bodies, window, total);
  const order = [];
  const inWindow = new Int32Array(ids.size); // functions of the window that have the sequence
  const score = new Int32Array(bodies.length); // sequences of the function that the window has
  let oldest = 0; // position of the first function of the window
  let size = 0;
  const count = (f, by) => {
    for (const s of sequences[f]) {
      const before = inWindow[s];
      inWindow[s] += by;
      if (before === 0 || inWindow[s] === 0) for (let i = start[s]; i < start[s + 1]; i++) score[users[i]] += by;
    }
  };
  const append = (f) => {
    order.push(f);
    window.push(bodies[f]);
    size += bodies[f].length;
    count(f, 1);
    for (; size > WINDOW && oldest < order.length - 1; oldest++) {
      size -= bodies[order[oldest]].length;
      count(order[oldest], -1);
    }
  };
  first.forEach(append);

  const left = new Set(bodies.keys());
  for (const f of first) left.delete(f);
  const tries = new Int32Array(TRIES);
  const share = new Float64Array(TRIES);
  while (left.size > 0) {
    let n = 0;
    for (const f of left) {
      const value = (score[f] - usual[f]) / (sequences[f].length + 1) ** 0.6;
      if (n === TRIES && value <= share[n - 1]) continue;
      let i = n < TRIES ? n++ : n - 1;
      for (; i > 0 && share[i - 1] < value; i--) {
        share[i] = share[i - 1];
        tries[i] = tries[i - 1];
      }
      share[i] = value;
      tries[i] = f;
    }
    let best = tries[0];
    let most = -Infinity;
    for (const f of tries.subarray(0, n)) {
      const gain = (average[f] - window.bits(bodies[f])) / Math.sqrt(bodies[f].length);
      if (gain > most) {
        most = gain;
        best = f;
      }
    }
    append(best);
    left.delete(best);
  }
  return order;
}

// The bits of each function after an average window: the mean of 6 places in
// the module. Leaves the window empty.
function averageBits(bodies, window, total) {
  const sum = new Float64Array(bodies.length);
  const places = new Int32Array(bodies.length);
  const ends = []; // of the functions so far
  let end = 0;
  let place = WINDOW;
  for (const body of bodies) {
    window.push(body);
    end += body.length;
    ends.push(end);
    if (end <= place) continue;
    place += total / 6;
    for (let f = 0; f < bodies.length; f++) {
      if (ends[f] > end - WINDOW) continue; // it is in this window
      sum[f] += window.bits(bodies[f]);
      places[f]++;
    }
  }
  window.clear();
  return sum.map((bits, f) => bits / Math.max(1, places[f]));
}

// The end of the module so far, and what a function costs after it. It finds
// matches as gzip does: `head` has the last place of each 3 bytes (by a hash),
// `before` the place before that one. Not zlib itself: Node's zlib has other
// matches on other CPUs, and the module must be the same everywhere.
class Window {
  constructor(size) {
    this.data = new Uint8Array(size);
    this.before = new Int32Array(size);
    this.head = new Int32Array(1 << 15);
    this.clear();
  }

  clear() {
    this.end = 0;
    this.head.fill(-1);
  }

  hash(i) {
    return ((this.data[i] << 10) ^ (this.data[i + 1] << 5) ^ this.data[i + 2]) & 0x7fff;
  }

  add(i) {
    const h = this.hash(i);
    this.before[i] = this.head[h];
    this.head[h] = i;
  }

  push(body) {
    this.data.set(body, this.end);
    const from = Math.max(0, this.end - 2);
    this.end += body.length;
    for (let i = from; i < this.end - 2; i++) this.add(i);
  }

  // About the bits of `body` here. The price of a byte without a match is
  // higher than in a real gzip file (about 6.5 bits): the order came out
  // better with it.
  bits(body) {
    const { data, before, head, end } = this;
    data.set(body, end);
    const stop = end + body.length;
    const added = [];
    const add = (i) => {
      if (i + 2 >= stop) return;
      added.push(this.hash(i));
      this.add(i);
    };
    let bits = 0;
    for (let i = end; i < stop; ) {
      let length = 2;
      let distance = 0;
      const max = Math.min(258, stop - i);
      let tries = 32;
      for (let j = max > 2 ? head[this.hash(i)] : -1; j >= 0 && i - j <= WINDOW && tries > 0; j = before[j], tries--) {
        if (data[j + length] !== data[i + length]) continue;
        let n = 0;
        while (n < max && data[j + n] === data[i + n]) n++;
        if (n <= length) continue;
        length = n;
        distance = i - j;
        if (n === max) break;
      }
      const price = 8.5 + (length > 10 ? log2(length - 3) - 2 : 0) + Math.max(0, log2(distance) - 1);
      const match = distance > 0 && price < 10 * length;
      bits += match ? price : 10;
      for (const next = i + (match ? length : 1); i < next; i++) add(i);
    }
    // Take the places of `body` out again, the last one first.
    for (let i = end + added.length - 1; i >= end; i--) head[added.pop()] = before[i];
    return bits;
  }
}

function log2(x) {
  return 31 - Math.clz32(x);
}

// --- wasm reading and writing ---

// The parts of a module: its sections without the custom ones (the code
// section has no bytes here), its functions and the count of its function
// imports. A function has its bytes, the place in them where its locals end
// and its code begins, the number of its type, the count of its parameters and
// the types of all its locals.
function parseModule(b) {
  if (b.readUInt32LE(0) !== 0x6d736100) throw new Error('not a wasm module');
  const sections = [];
  for (const r = reader(b, 8); r.p < b.length; ) {
    const id = b[r.p++];
    const length = r.u();
    if (id !== 0) sections.push({ id, bytes: b.subarray(r.p, r.p + length) });
    r.p += length;
  }
  const open = (id) => reader(sections.find((s) => s.id === id)?.bytes ?? Buffer.from([0]), 0);

  let imports = 0;
  const r = open(2);
  for (let n = r.u(); n > 0; n--) {
    r.name();
    r.name();
    const kind = r.b[r.p++];
    if (kind === 0) {
      r.u();
      imports++;
    } else if (kind === 1) {
      r.p++; // reftype
      if (r.u() & 1) r.u();
      r.u();
    } else if (kind === 2) {
      if (r.u() & 1) r.u();
      r.u();
    } else if (kind === 3) {
      r.p += 2;
    } else {
      throw new Error(`unknown import kind ${kind}`);
    }
  }

  const types = open(1);
  const params = list(types, () => {
    if (types.b[types.p++] !== 0x60) throw new Error('a type is not a function type');
    const own = list(types, () => types.b[types.p++]);
    const results = types.u();
    types.p += results;
    return own;
  });
  const typeOf = open(3);
  const functionTypes = list(typeOf, () => typeOf.u());
  const code = open(10);
  const functions = list(code, (i) => {
    const length = code.u();
    const bytes = code.b.subarray(code.p, code.p + length);
    code.p += length;
    const r = reader(bytes, 0);
    const own = params[functionTypes[i]];
    const types = own.concat(...list(r, () => new Array(r.u()).fill(bytes[r.p++])));
    return { bytes, code: r.p, type: functionTypes[i], params: own.length, types };
  });
  return { sections, imports, functions };
}

// The module as a file, without custom sections.
function moduleBytes(m) {
  const functions = (item) => Buffer.concat([leb(m.functions.length), ...m.functions.flatMap(item)]);
  const parts = [Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])];
  for (const { id, bytes } of m.sections) {
    const content =
      id === 3 ? functions((f) => [leb(f.type)]) : id === 10 ? functions((f) => [leb(f.bytes.length), f.bytes]) : bytes;
    parts.push(Buffer.from([id]), leb(content.length), content);
  }
  return Buffer.concat(parts);
}

// `bytes` with other LEB128 numbers at the places of `edits`: [start, end,
// number], in order.
function edited(bytes, edits) {
  const parts = [];
  let done = 0;
  for (const [start, end, number] of edits) {
    parts.push(bytes.subarray(done, start), leb(number));
    done = end;
  }
  parts.push(bytes.subarray(done));
  return Buffer.concat(parts);
}

// Calls visit(part, index, start, end) for each use of a function: calls,
// ref.func, table entries, exports and the start function. `part` is the
// section or the function with the use, and the index is at start..end in its
// bytes.
function visitFunctionUses(m, visit) {
  for (const s of m.sections) {
    const b = s.bytes;
    const r = reader(b, 0);
    const use = (index, start, end) => visit(s, index, start, end);
    const index = () => {
      const start = r.p;
      use(r.u(), start, r.p);
    };
    if (s.id === 6) {
      for (let n = r.u(); n > 0; n--) {
        r.p += 2; // valtype, mutability
        scanCode(r, { use });
      }
    } else if (s.id === 7) {
      for (let n = r.u(); n > 0; n--) {
        r.name();
        if (b[r.p++] === 0) index();
        else r.u();
      }
    } else if (s.id === 8) {
      index();
    } else if (s.id === 9) {
      for (let n = r.u(); n > 0; n--) {
        const flags = r.u();
        if ((flags & 3) === 2) r.u(); // table index
        if (!(flags & 1)) scanCode(r, { use }); // offset
        if (flags & 3) r.p++; // elemkind or reftype
        for (let k = r.u(); k > 0; k--) {
          if (flags & 4) scanCode(r, { use });
          else index();
        }
      }
    }
  }
  for (const f of m.functions) {
    const r = reader(f.bytes, f.code);
    scanCode(r, { use: (index, start, end) => visit(f, index, start, end) });
    if (r.p !== f.bytes.length) throw new Error('a function body does not end at its last end');
  }
}

// Reads instructions up to the `end` of the current block. Calls use(index,
// start, end) for each function index (call, ref.func) and local(opcode,
// index, start, end) for each local; the index is at start..end. Calls
// flow(opcode, depths) for each instruction that begins or ends a block or
// jumps. Knows the opcodes of the features that build.sh enables, and fails on
// any other.
function scanCode(r, { use, local, flow }) {
  const b = r.b;
  let depth = 0;
  for (;;) {
    const op = b[r.p++];
    const start = r.p;
    if (op === 0x0b) {
      flow?.(op, []);
      if (depth-- === 0) return;
    } else if (op >= 0x02 && op <= 0x04) {
      r.u(); // block type
      depth++;
      flow?.(op, []);
    } else if (op === 0x00 || op === 0x05 || op === 0x0f) {
      flow?.(op, []); // unreachable, else, return
    } else if (op >= 0x0c && op <= 0x0e) {
      const count = op === 0x0e ? r.u() + 1 : 1; // br_table has a list
      const depths = Array.from({ length: count }, () => r.u());
      flow?.(op, depths);
    } else if (op === 0x10 || op === 0xd2) {
      const index = r.u();
      use?.(index, start, r.p);
    } else if (op >= 0x20 && op <= 0x22) {
      const index = r.u();
      local?.(op, index, start, r.p);
    } else if ((op >= 0x23 && op <= 0x26) || (op >= 0x3f && op <= 0x42) || op === 0xd0) {
      r.u();
    } else if (op === 0x11) {
      r.u();
      r.u();
    } else if (op === 0x1c) {
      const types = r.u();
      r.p += types;
    } else if (op >= 0x28 && op <= 0x3e) {
      if (r.u() & 0x40) r.u(); // align, then a memory index
      r.u(); // offset
    } else if (op === 0x43) {
      r.p += 4;
    } else if (op === 0x44) {
      r.p += 8;
    } else if (op === 0xfc) {
      const sub = r.u();
      if (sub > 17) throw new Error(`unknown opcode 0xfc ${sub}`);
      if (sub >= 8) r.u();
      if (sub === 8 || sub === 10 || sub === 12 || sub === 14) r.u();
    } else if (!(op === 0x01 || op === 0x1a || op === 0x1b || (op >= 0x45 && op <= 0xc4) || op === 0xd1)) {
      throw new Error(`unknown opcode 0x${op.toString(16)}`);
    }
  }
}

function reader(b, p) {
  return {
    b,
    p,
    u() {
      let x = 0;
      let shift = 0;
      let byte;
      do {
        byte = b[this.p++];
        x += (byte & 0x7f) * 2 ** shift;
        shift += 7;
      } while (byte & 0x80);
      return x;
    },
    name() {
      const len = this.u();
      this.p += len;
      return b.toString('utf8', this.p - len, this.p);
    },
  };
}

// The items of a list: its length, and then `item(i)` reads each one.
function list(r, item) {
  return Array.from({ length: r.u() }, (_, i) => item(i));
}

function leb(x) {
  const out = [];
  do {
    const byte = x & 0x7f;
    x = Math.floor(x / 128);
    out.push(x ? byte | 0x80 : byte);
  } while (x);
  return Buffer.from(out);
}

// --- the command ---

const [mode, input, output] = process.argv.slice(2);
if (!output || (mode !== 'strip' && mode !== 'order')) {
  console.error(fs.readFileSync(new URL(import.meta.url), 'utf8').split('\nimport ')[0]);
  process.exit(2);
}
const wasm = parseModule(fs.readFileSync(input));
if (mode === 'order') order(wasm);
fs.writeFileSync(output, moduleBytes(wasm));
