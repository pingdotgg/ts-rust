#!/usr/bin/env node
// Orders the functions of the wasm module so that gzip and brotli compress
// it better. scripts/wasm/build.sh runs it around wasm-opt:
//   strip, wasm-opt, order, wasm-opt --reorder-functions-by-name --strip-debug
//
// usage: node scripts/wasm/order-functions.mjs strip <linked.wasm> <out.wasm>
//        node scripts/wasm/order-functions.mjs order <opt.wasm> <out.wasm>
//
// strip  Drops the custom sections. wasm-opt's choices depend on the names of
//        the functions, so it must not see them.
// order  Names each function with its position in the new order.
//
// Why the order matters: gzip only sees 32 KB back, and brotli pays more bits
// for a far match. lld spreads similar functions (the copies of a generic
// function, the checks of similar nodes) across the module. The new order:
// 1. The 128 - <imports> functions that are used most (call, ref.func, table
//    entries, exports) get the indexes below 128, so each use is a 1-byte
//    LEB128 instead of 2 bytes.
// 2. Then always the function that gains most from the 32 KB before it.
// At 938f21432 this saves 67 KB gzip and 21 KB brotli against lld's order, and
// 29 KB gzip and 5 KB brotli against an order by the path in the name.
import fs from 'node:fs';

// The position of each function in the new order, as a name. Zero-padded
// positions sort as strings in the same order. Imports keep theirs: wasm-opt
// writes them first anyway.
function positions(m) {
  const uses = countUses(m).slice(m.imports);
  const byUse = uses.map((_, f) => f).sort((a, b) => uses[b] - uses[a] || a - b);
  const names = Array.from({ length: m.imports }, (_, i) => i);
  similarOrder(m.bodies, byUse.slice(0, Math.max(0, 128 - m.imports))).forEach((f, position) => {
    names[m.imports + f] = m.imports + position;
  });
  const width = String(names.length).length;
  return names.map((position) => String(position).padStart(width, '0'));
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

// The sections, the function import count and the code bodies of a module.
function parseModule(b) {
  if (b.readUInt32LE(0) !== 0x6d736100) throw new Error('not a wasm module');
  const r = reader(b, 8);
  const sections = [];
  let imports = 0;
  let bodies = [];
  while (r.p < b.length) {
    const start = r.p;
    const id = b[r.p++];
    const end = r.u() + r.p;
    const s = { id, start, body: r.p, end, name: id === 0 ? r.name() : '' };
    if (id === 2) {
      for (let n = r.u(); n > 0; n--) {
        r.name();
        r.name();
        const kind = b[r.p++];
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
    } else if (id === 10) {
      bodies = [];
      for (let n = r.u(); n > 0; n--) {
        const len = r.u();
        bodies.push(b.subarray(r.p, r.p + len));
        r.p += len;
      }
    }
    sections.push(s);
    r.p = end;
  }
  return { b, sections, imports, bodies };
}

// The module without its custom sections. With `names` (one for each function,
// by index) it gets a name section.
function writeModule(m, names) {
  const parts = [m.b.subarray(0, 8)];
  for (const s of m.sections) if (s.id !== 0) parts.push(m.b.subarray(s.start, s.end));
  if (!names) return Buffer.concat(parts);
  const sub = Buffer.concat([leb(names.length), ...names.flatMap((name, i) => [leb(i), str(name)])]);
  const body = Buffer.concat([str('name'), Buffer.from([1]), leb(sub.length), sub]);
  parts.push(Buffer.from([0]), leb(body.length), body);
  return Buffer.concat(parts);
}

// The uses of each function index: calls, ref.func, table entries, exports
// and the start function. Each use is a LEB128 of the index.
function countUses(m) {
  const uses = new Array(m.imports + m.bodies.length).fill(0);
  const use = (i) => uses[i]++;
  const b = m.b;
  for (const s of m.sections) {
    const r = reader(b, s.body);
    if (s.id === 6) {
      for (let n = r.u(); n > 0; n--) {
        r.p += 2; // valtype, mutability
        scanCode(r, use);
      }
    } else if (s.id === 7) {
      for (let n = r.u(); n > 0; n--) {
        r.name();
        const kind = b[r.p++];
        const index = r.u();
        if (kind === 0) use(index);
      }
    } else if (s.id === 8) {
      use(r.u());
    } else if (s.id === 9) {
      for (let n = r.u(); n > 0; n--) {
        const flags = r.u();
        if ((flags & 3) === 2) r.u(); // table index
        if (!(flags & 1)) scanCode(r, use); // offset
        if (flags & 3) r.p++; // elemkind or reftype
        for (let k = r.u(); k > 0; k--) {
          if (flags & 4) scanCode(r, use);
          else use(r.u());
        }
      }
    }
  }
  for (const body of m.bodies) {
    const r = reader(body, 0);
    for (let n = r.u(); n > 0; n--) {
      r.u();
      r.p++; // valtype
    }
    scanCode(r, use);
    if (r.p !== body.length) throw new Error('a function body does not end at its last end');
  }
  return uses;
}

// Reads instructions up to the `end` of the current block and calls
// use(index) for each function index (call, ref.func). Knows the opcodes of
// the features that build.sh enables, and fails on any other opcode.
function scanCode(r, use) {
  const b = r.b;
  let depth = 0;
  for (;;) {
    const op = b[r.p++];
    if (op === 0x0b) {
      if (depth-- === 0) return;
    } else if (op >= 0x02 && op <= 0x04) {
      r.u(); // block type
      depth++;
    } else if (op === 0x10 || op === 0xd2) {
      use(r.u());
    } else if (op === 0x0c || op === 0x0d || (op >= 0x20 && op <= 0x26) || (op >= 0x3f && op <= 0x42) || op === 0xd0) {
      r.u();
    } else if (op === 0x11) {
      r.u();
      r.u();
    } else if (op === 0x0e) {
      for (let n = r.u() + 1; n > 0; n--) r.u();
    } else if (op === 0x1c) {
      r.p += r.u();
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
    } else if (!(op <= 0x01 || op === 0x05 || op === 0x0f || op === 0x1a || op === 0x1b || (op >= 0x45 && op <= 0xc4) || op === 0xd1)) {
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

function leb(x) {
  const out = [];
  do {
    const byte = x & 0x7f;
    x = Math.floor(x / 128);
    out.push(x ? byte | 0x80 : byte);
  } while (x);
  return Buffer.from(out);
}

function str(s) {
  return Buffer.concat([leb(Buffer.byteLength(s)), Buffer.from(s)]);
}

// --- the command ---

const [mode, input, output] = process.argv.slice(2);
if (!output || (mode !== 'strip' && mode !== 'order')) {
  console.error(fs.readFileSync(new URL(import.meta.url), 'utf8').split('\nimport ')[0]);
  process.exit(2);
}
const wasm = parseModule(fs.readFileSync(input));
fs.writeFileSync(output, writeModule(wasm, mode === 'order' ? positions(wasm) : undefined));
