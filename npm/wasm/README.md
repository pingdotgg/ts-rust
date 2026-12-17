# ts-rust-wasm

The ts-rust TypeScript compiler (`crates/ts_goport`, a Rust port of typescript-go) as one
WebAssembly module. It type-checks and emits like the native `tsc-rs`, in Node, Deno, Bun and
browsers. The package is not on npm: build it from this repository.

The module has 2,077,452 bytes, 954,010 with gzip and 828,154 with brotli. TypeScript
7.1.0-beta has no WebAssembly module.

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

In memory (Node, browsers and Deno). `files` maps absolute paths to text. The result has every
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

In a browser, call `tsc` from a module Web Worker, as `examples/browser` does, so that a run does not
block the page. It also works on the page's main thread. With emit on, a Chrome worker reaches about
1,300 terms of `a + b + ...` and a chain of 650 method calls. A Safari worker has a small stack and
no JSPI: a run there fails at about 230 terms, or at a chain of 200 method calls, and on Safari's
main thread at about 7,000 terms. The Safari numbers are from an older module. In the same engine
(Bun), the present module reaches 10% to 20% more than that one for these two shapes.
Serve `ts_rust.wasm` as `application/wasm`, so that it compiles while it downloads.
To try the example, run `python3 -m http.server -d npm/wasm` and open
`http://localhost:8000/examples/browser/`.

`runTsc` (on the calling thread) and `runTscAsync` (a promise) from `ts-rust-wasm/core` take any
`HostFileSystem` and a compiled module, for hosts that keep files elsewhere.

## How it works

- `crates/ts_wasm` is the module: `tsc` from `ts_goport` for `wasm32-wasip1`. The `wasm` cargo
  profile (opt-level z, fat LTO), the settings of `scripts/wasm/build.sh` and wasm-opt make it
  2.2 MB (0.99 MB gzip, 0.86 MB brotli). `scripts/wasm/order-functions.mjs` puts similar functions
  next to each other and numbers their locals in one way, so gzip and brotli find more matches. With
  `CARGO_PROFILE_WASM_OPT_LEVEL=s` a run takes 9% fewer instructions, at 2.5 MB.
- The script also builds the standard library, with the changes in `scripts/wasm/std.patch`. They
  make the module 3% smaller (2% with gzip and with brotli).
- The memory of a run grows to at most 4 GB, and it does not shrink before the run ends. A check
  takes about 125 MB for the server package of tRPC, 325 MB for Excalidraw and 2.4 GB for VS Code.
  With emit of JavaScript, declarations and source maps, it is 120 MB, 350 MB and 2.6 GB.
- The libs (0.09 MB) and the diagnostic message texts (0.03 MB) are in the module as packs of
  words (`crates/ts_goport/parts/goport_packed/src/text.rs`). The libs have blanks in place of the
  comments that fill whole lines, so each position stays the same. A code frame of `--pretty` that
  covers such lines of a lib shows the blanks.
- The host (`core.js`) gives the file system through two imports (`ts_host.fs`, `fs_take`), and a
  small WASI shim gives clocks, random bytes, stdout and stderr. There is no WASI file system and
  no `node:wasi`.
- wasm has one thread. The checkers run their jobs on the calling thread
  (`program.rs` `send_thread_job`), as Go's `--singleThreaded` runs its work groups inline.
- Each run uses a new instance of the compiled module, because the compiler keeps one program per
  process. The module is compiled once. Memory goes back when a run ends.
- A module can use up to 4 GiB of memory. A project that needs more than 2 GiB works in Node, Deno, Bun,
  Chrome, Firefox and WebKit. A run that needs more than 4 GiB ends with exit code 70. The peak memory with
  the module of commit `077f1618d`:

| Input | Module in Node | Native `tsc-rs` |
| --- | ---: | ---: |
| Check of VS Code | 2,670 MB | 2,478 MB |
| Check of Sentry | 1,988 MB | 1,751 MB |
| Sentry with `.js`, `.d.ts` and maps | 2,338 MB | 1,054 MB |
| The file with the union | exit code 70 at 4 GiB | 65 MB |

  The last row is a file of 96 KB with a union of 1,300 types and one `if` for each type. `tsc` 7 needs
  more than 4 minutes for it. The module keeps all temporary lists of this check, so it has not enough
  memory.
- The compiler recurses on some deep nesting, so it can run out of stack. Node runs each call in a
  worker thread with a 256 MB stack. Bun ignores that setting, so under Bun a call runs on the
  calling thread. In a browser worker, `tsc` runs through JSPI where the engine has it, which gives
  about 2 times the stack in Chrome.
- Long chains of binary operators, such as `a + b + c`, `a, b, c`, `a || b || c` or
  `a ?? b ?? c`, bind and check in a loop (issue #99). A host with about 1 MB of stack (a Node
  worker with `stackSizeMb: 1`, the Node main thread through `core.js`) checks 20,000 terms of
  such a chain with `noEmit`. Other shapes still recurse, as in Go. In a worker with
  `stackSizeMb: 1`, the stack ends at about (the lowest result of Node 22, 24 and 26):
  - 600 calls of a method chain, as in `a.f().f().f()`
  - 600 functions inside each other
  - 700 levels of arrays with emit on
  - 760 levels of parentheses, as in `((a + b) + c) + d`
  - 950 levels of blocks or `else if`, with emit on
  - 1,150 terms of any chain with emit on
  - 1,150 terms of a destructuring chain, as in `[a] = [b] = [c]`
  - 1,250 levels of type arguments, as in `A<A<A<number>>>`
  - 1,350 terms of a chain in unreachable code, or after `false &&`
  - 1,450 terms of a `**` chain, as in `a ** b ** c`, or of `a = b = c`
  - 1,500 terms of a `?:` chain, as in `a ? 1 : b ? 2 : 3`

  Go recurses the same way, but its stacks grow. Issue #99 tracks these shapes. With the 256 MB
  stack of Node, the module's own stack of 32 MB ends first, at about 25,000 method calls. A run
  with no more stack throws. A run that used the last KB of the module's stack gives exit code 70,
  because its output can be wrong.
- `scripts/wasm/diff.mjs` compares the module with the native tsgo on Query core, Hono, the multiprog
  fixtures and more, and `scripts/wasm/corpus.mjs` on the TypeScript compiler test cases. Exit codes,
  output and emitted files are the same, byte for byte. 7 print another path for a lib file: the module
  has these files inside.
- wasm cannot unwind, and the module has no text for a Rust panic. A run that ends in one gives exit code
  70, and so does a run that has no more memory. Then stderr shows the memory in use and the wasm stack. A
  panic that Go has too keeps the text and the exit code 2 of tsgo.
- Not supported: `--watch`, `--pprofDir`, `--lsp`, `--api`, diagnostics as JSON with `--build`, and
  plugins or content mappers that start processes. There is no `--fast`: the module has one thread, so
  there is nothing to share. `--locale` gives English: the module has no
  message catalogs, to keep it small. With `--generateTrace`, a panic in the trace's type display
  ends the run (native recovers from it).
- `tsc -b` keeps a part of each finished project until the run ends, as native does: 22 MB of a
  project with 180 files. 40 such projects take 1.5 GB.
