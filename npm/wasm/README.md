# ts-rust-wasm

The ts-rust TypeScript compiler (`crates/ts_goport`, a Rust port of typescript-go) as one
WebAssembly module. It type-checks and emits like the native `tsc-rs`, in Node, Deno, Bun and
browsers. The package is not on npm: build it from this repository.

The module has 2.2 MB, 1.02 MB with gzip and 0.88 MB with brotli. The one of Go
(`@typescript/typescript-wasip1-wasm` 7.2.0-dev.20261208.1, upstream calls it experimental) has
53.6 MB, 13.4 MB with gzip and 9.7 MB with brotli. It is for WASI hosts, and it also has
the language server and the messages in 13 languages, which this module does not have.

## Build

```sh
scripts/wasm/build.sh          # writes npm/wasm/ts_rust.wasm (needs rustup, Node, curl and patch)
cd npm/wasm && npm test
```

The script gets the tools that it is pinned to: Rust 1.100.1 through rustup, and binaryen 134 as a
download with a hash check. `WASM_PROFILE=release WASM_OPT=none scripts/wasm/build.sh` builds
faster and larger, with your own toolchain (`rustup target add wasm32-wasip1`).

## Use

Install the package from your copy of this repository, after the build:

```sh
npm install <path of the repository>/npm/wasm
```

Node, Bun or Deno, on the real file system:

```sh
npx tsc-wasm -p tsconfig.json                                            # Node
bun node_modules/ts-rust-wasm/bin/tsc-wasm.js -p tsconfig.json           # Bun
deno run -A node_modules/ts-rust-wasm/bin/tsc-wasm.js -p tsconfig.json   # Deno
```

```js
import { tsc } from "ts-rust-wasm";

const { exitCode, stdout } = await tsc(["-p", "tsconfig.json"]);
```

In memory (Node, Bun, Deno and browsers). `files` maps absolute paths to text. The result has every
file after the run, emitted ones included:

```js
import { tsc } from "ts-rust-wasm";

const { exitCode, diagnostics, files } = await tsc(["-p", "/app"], {
    files: {
        "/app/tsconfig.json": '{ "compilerOptions": { "strict": true, "outDir": "out" } }',
        "/app/index.ts": "export const n: number = 'one';",
    },
    diagnostics: "json",
});
// diagnostics: [{ fileName: "/app/index.ts", code: 2322, category: 1, text: "...", ... }]
// files.get("/app/out/index.js")
```

`diagnostics: "json"` returns the diagnostics as objects (the TypeScript API's
`DiagnosticResponse`, with UTF-16 positions) and does not print them. Without it, `stdout` has
tsc's usual text.

In a browser, call `tsc` from a module Web Worker, as `examples/browser` does. So a run does not block
the page. `tsc` also works on the main thread of the page. Serve `ts_rust.wasm` as `application/wasm`,
so that it compiles while it downloads.

To try the example, run `python3 -m http.server -d npm/wasm` and open
`http://localhost:8000/examples/browser/`.

A browser gives a run less stack than Node does. So a run can fail there on code that is very deep, or
on a very long expression: see [The stack](#the-stack).

`runTsc` (on the calling thread) and `runTscAsync` (a promise) from `ts-rust-wasm/core` take any
`HostFileSystem` and a compiled module, for hosts that keep files elsewhere.

## How it works

- `crates/ts_wasm` is the module: `tsc` from `ts_goport` for `wasm32-wasip1`. The `wasm` cargo profile
  (opt-level z, fat LTO), the settings of `scripts/wasm/build.sh` and wasm-opt make it small. Its bytes
  change a little with the folder in which you build it. `scripts/wasm/order-functions.mjs` puts similar
  functions next to each other and numbers their locals in one way, so gzip and brotli find more
  matches.
- The standard library of the module is a changed copy (`scripts/wasm/std.patch`), which makes the
  module smaller. A drop gives only the pointer of the memory to the allocator, so the global allocator
  must be the one of `goport_cell` (`alloc.rs`).
- `CARGO_PROFILE_WASM_OPT_LEVEL=s` makes a larger module that needs fewer instructions for a run.
- The libs (0.09 MB) and the diagnostic message texts (0.03 MB) are in the module as packs of words
  (`crates/ts_goport/parts/goport_packed/src/text.rs`). The libs have blanks in place of the comments
  that fill whole lines, so each position stays the same. A code frame of `--pretty` that covers such
  lines of a lib shows the blanks.
- The host (`core.js`) gives the file system through two imports (`ts_host.fs`, `fs_take`), and a
  small WASI shim gives clocks, random bytes, stdout and stderr. There is no WASI file system and
  no `node:wasi`.
- wasm has one thread. The checkers run their jobs on the calling thread
  (`program.rs` `send_thread_job`), as Go's `--singleThreaded` runs its work groups inline.
- Each run uses a new instance of the compiled module, because the compiler keeps one program per
  process. The module is compiled once. Memory goes back when a run ends.
- A module can use up to 4 GiB of memory. A run that needs more ends with exit code 2 and the line
  `error: out of memory` on stderr. A project that needs more than 2 GiB works in Node, Deno, Bun,
  Chrome, Firefox and WebKit (tested on 2026-12-15 with an older commit). A value gives its memory back
  when nothing uses it any more, but the memory of a wasm module does not shrink before the run ends.
  The peak memory with the module of commit `a04476180`:

| Input | Module in Node | Native `tsc-rs` |
| --- | ---: | ---: |
| Check of VS Code | 2,474 MB | 2,445 MB |
| Check of Sentry | 1,745 MB | 1,692 MB |
| Sentry with `.js`, `.d.ts` and maps | 1,071 MB | 1,046 MB |
| The file with the union | 150 MB | 59 MB |

  The last row is a file of 96 KB with a union of 1,300 types and one `if` for each
  type.
- `scripts/wasm/diff.mjs` compares the module with the native tsgo on Query core, Hono, the
  multiprog fixtures and more, and `scripts/wasm/corpus.mjs` on the TypeScript compiler test cases.
  Exit codes, output and emitted files are the same, byte for byte.**[wasm.paths: not measured yet]**
- wasm cannot unwind, and the module has no text for a Rust panic. A run that ends in one gives exit
  code 70, and stderr shows the memory in use and the wasm stack. A panic that Go has too keeps the text
  and the exit code 2 of tsgo.
- Not supported: `--watch`, `--pprofDir`, `--lsp`, `--api`, diagnostics as JSON with `--build`, and
  plugins or content mappers that start processes. There is no `--fast`: the module has one thread, so
  there is nothing to share. `--locale` gives English: the module has no
  message catalogs, to keep it small. With `--generateTrace`, a panic in the trace's type display
  ends the run (native recovers from it).
- `tsc -b` keeps a part of each finished project until the run ends, as the native one does: 22 MB of a
  project with 180 files. A build of 40 such projects takes 1.5 GB (an older commit, 2026-12-16).

## The stack

The compiler recurses on deep code, so it can run out of stack. Go recurses in the same way, but its
stacks grow. A run with no more stack throws. A run that used the last KB of the module's own stack ends
with exit code 70, because its output can be wrong. Issue
[#99](https://github.com/pingdotgg/ts-rust/issues/99) has the kinds of code.

A long chain of `+`, `,`, `||` or `??` needs little stack with `noEmit`, because the module binds and
checks it in a loop. There, 20,000 terms of `+` work with `stackSizeMb: 1`.

| Where | What works |
| --- | --- |
| Node | Each call runs in a worker thread with a stack of 256 MB. A chain of 20,000 method calls works |
| Node, with `stackSizeMb: 1` | See the next table |
| Bun | A call runs on the calling thread, because Bun ignores the size of the stack |
| A worker of Chromium 153, first run | 1,300 terms of `a + b + ...` with emit, and a chain of 650 method calls. The module uses JSPI there, which gives it more stack |
| Safari | We have not run this module there. An older one failed at about 230 terms, or at a chain of 200 method calls, in a worker. On the main thread it failed at about 7,000 terms. Safari has no JSPI |

We tried Chromium with the module of commit `a04476180` on 2026-12-16.

With `stackSizeMb: 1`, these sizes work in Node 22, 24 and 26 (commit `b5ac2ac23`, 2026-12-17). A little
more can fail:

| Code | Size |
| --- | ---: |
| Functions inside each other | 580 |
| A chain of method calls, as in `a.f().f().f()` | 650, and 560 with emit |
| Objects inside each other, with emit | 560 (Node 22 and 24) |
| Arrays inside each other, with emit | 700 |
| Parentheses, as in `((a + b) + c) + d` | 750 |
| Blocks inside each other, or `else if`, with emit | 950 |
| Any chain, with emit | 1,150 |
| `[a] = [b] = [c]` | 1,150 |
| Type arguments, as in `A<A<A<number>>>` | 1,150 |
| A chain after `return` or `false &&` | 1,300 |
| `a ** b ** c`, or `a = b = c` | 1,400 |
| `a ? 1 : b ? 2 : 3` | 1,500 |
