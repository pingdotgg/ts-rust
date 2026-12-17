# ts-rust (aka tsc-rs)

I wanted to see if LLMs could port the TypeScript compiler, checker and lsp to Rust. Turns out they can.

It [cost over $420,000](#how-did-this-go) in tokens to do it, but you could probably have done it for ~$20k (see below).

## Benchmark: T3 Code with Effect diagnostics

Full type check of [T3 Code](https://github.com/pingdotgg/t3code) with Effect diagnostics on.\*
Time is the sum of the medians for its five checked projects. Lower is faster. Bar length is
in proportion to time. See [Benchmark: T3 Code](#benchmark-t3-code) for the method and the run
without Effect diagnostics.

| Checker | Time | Relative time | Speed vs tsc 7 |
| --- | ---: | --- | ---: |
| `tsc-rs --fast` | 9.77s | █ | 4.35× |
| `tsc-rs` | 14.30s | ██ | 2.98× |
| `tsc` 7 | 42.55s | █████ | baseline |
| `bun check` | 59.24s | ███████ | 0.72× |
| `tsc` 6 | 191.00s | ████████████████████████ | 0.22× |

\* `tsc-rs` is 0.6.0 with Effect diagnostics built in. `tsc` 7 is from `@effect/tsgo`. The
`bun check` time adds a separate `effect-tsgo diagnostics` run. `tsc` 6 uses the JavaScript
Effect plugin.

## Motivations

- Test model capabilities
- Make a fast TypeScript type checker
- Make a ts checker that can work in WASM with high performance
- Memes

## Warnings

**This is an early release.** It has 100% compatibility in every real world project we have
tested. It should work as a drop in
replacement for the vast majority of apps. See [Known problems](#known-problems).

Also worth mentioning: I've never read a line of this code.

## Install

Be warned, I have no idea if this will actually work.

```sh
npm install -D tsc-rs
npx tsc-rs -p tsconfig.json
```

## How did this go?

I used a lot of OpenAI models to try and complete this port. In total I did **over $400,000 in API priced tokens with GPT-5.6 Sol and GPT 6 Astra**. They wrote over 1.3m lines of Rust over multiple months of /goal loops and never got past like 84% compat.

When I saw how little my Claude Code limits were burning, I figured it'd be fun to throw Opus 5.5 at this. It had a working v0 in 10 hours.

I assumed it kept using the code the Codex models wrote. I was wrong. **Opus 5.5 started from scratch. It got further than Astra in 1/10th the time.**

I let it keep going, and it definitely did. Total token spend was **~$24,047 of API spend over 2 weeks**. I was using my Claude accounts, and it worked out to somewhere between **925% and 983% of my $200 plan weekly limits**.

Expensive, for sure, but not that bad considering how much work has gone into typescript-go.

# "The Slop Line"

Everything below this was written by my LLMs, not me. 

> **Draft.** This page describes commit `83504bd92`. The final numbers are not there yet. In this draft:
>
> - platforms.txt (linux-arm64, darwin-arm64, darwin-x64, win32-x64, win32-arm64): of commit `db37aaff9`, not of commit 83504bd92
> - wasm-memory, programs, realtime-a, realtime-b, realtime-c, realtime-d: of commit `077f1618d`, not of commit 83504bd92
> - real-a: of a tsc with sha256 `124246e5b8d9`, not of commit 83504bd92
> - real-b: of a tsc with sha256 `a35e92521a46`, not of commit 83504bd92
> - real-c: of a build with no commit and no sha256, not of commit 83504bd92
> - real-d: of a tsc with sha256 `e2dc8a9209ea`, not of commit 83504bd92
> - fuzz.txt (fuzz.py, runs root-ns1 to root-ns3, 8 threads, state of 00:25 PST): of commit `2f25fa315`, not of commit 83504bd92
> - fuzz.txt (types.py, 1 to 16 threads): of commit `899f59a43`, not of commit 83504bd92
> - bench-all, bench-quiet, bench-effect, bench-modes: of commit `9422afea8`, not of commit 83504bd92
> - `--fast` of commit 83504bd92 uses the store of types only with GOPORT_STORE=1, and the documents describe a build that always uses it
> - tests.txt: FAIL: retained 186834, recovered 0, lost 0, absent 155, unrun 7, removedByMap 0, new names 180 (0 failed)

## What actually is this?

ts-rust is a direct port of Microsoft's native TypeScript compiler, which is written in Go
([microsoft/TypeScript](https://github.com/microsoft/TypeScript), formerly
[typescript-go](https://github.com/microsoft/typescript-go)). It keeps Go's algorithms and
behavior and has the same command line (`tsc`), language server and API. Only the form of the data
in memory is different from Go's: see [Development](#development). On this page, "Go" and "`tsc` 7" are
that native compiler.

## Install

```sh
npm install -D tsc-rs
npx tsc-rs -p tsconfig.json
```

`tsc-rs` takes the same options as `tsc`. The npm package is `tsc-rs` so that it does not clash
with the `typescript` package. To use tsc-rs as the `typescript` package (its `tsc` bin, its JS API
and the TypeScript 7 VS Code extension), install
[@tsc-rs/typescript](npm/typescript-readme.md) under that name:

```json
{ "devDependencies": { "typescript": "npm:@tsc-rs/typescript@<version>" } }
```

Each [release](https://github.com/pingdotgg/ts-rust/releases) also has a standalone archive per
platform: the `tsc` binary with the lib files next to it.

Platforms: Linux x64 and arm64 (static, any distribution), macOS arm64 and x64, Windows x64 and
arm64.

To use it in VS Code, see [@tsc-rs/typescript](npm/typescript-readme.md#vs-code). There is also a
WebAssembly module for Node, Deno, Bun and browsers. It is not on npm: see
[npm/wasm](npm/wasm/README.md).

## Effect diagnostics

`tsc-rs` has the [Effect](https://effect.website) language service diagnostics built in (codes
377xxx), so an Effect project needs no second compiler. They come from the same check as the
TypeScript diagnostics, and the language server shows them too. They run only when the tsconfig has
the plugin, as with `@effect/language-service`:

```json
{ "compilerOptions": { "plugins": [{ "name": "@effect/language-service" }] } }
```

The rules, options and `@effect-diagnostics` comments are a port of
[Effect-TS/tsgo](https://github.com/Effect-TS/tsgo) 0.51.1. The language server also has its editor
features: hover (with the Layer summary), inlay hints, quick fixes, document symbols, completions,
refactors and the auto-import style. All the editor features of 0.51.1 are ported. The lightbulb, the quick
fix menu and the editor's Refactor menu show the Effect refactors. As in 0.51.1, the server lists
`refactor.rewrite` in its code action kinds.

The API stability rules of 0.51.1 read the `@stability` JSDoc tags of Effect 4.
`unstableApiUsage` (TS377136) and `experimentalApiUsage` (TS377135) report each use of an
`unstable` or `experimental` API, as warnings by default. `allowedUnstableApis` and
`allowedExperimentalApis` in the plugin entry allow a module (`effect/cli`) or one export
(`effect/cli/Command#make`). `apiStabilityLeak` (TS377137, off by default) is for library
maintainers. So a project on `effect@4` gets TS377136 warnings for its unstable imports, as with
effect-tsgo 0.51.1. See [the Effect diagnostics doc](docs/effect-diagnostics.md#api-stability-rules).

## Status

The port is pinned to one upstream revision, microsoft/TypeScript
[`37bcb0e907ba`](https://github.com/microsoft/TypeScript/commit/37bcb0e907ba5311a7f012e9d105a3fbe6da7922)
(2026-12-08, TypeScript 7.2.0-dev; [UPSTREAM.md](UPSTREAM.md)), and compared with Go at that
revision. To compare, use `typescript@7.2.0-dev.20261208.1` (the same commit), not 7.0.x or
`@typescript/native-preview`. A difference that this build also shows is upstream behavior, and it
goes away when the port moves to a newer pin. [UPSTREAM.md](UPSTREAM.md#earlier-pins) lists the
pins of the earlier releases.

This page describes the source in this repository. The last release on npm, 0.8.0, is older. It has
the old core, it is slower and larger, and its `--fast` works in another way. The tables below show
it as a tool of its own.

- **Same results.** On our test sets, the default mode of `tsc-rs` gives the same bytes as `tsc`
  7.1.0-beta. This is so for the text, the exit code, the emitted files and the counts of
  `--extendedDiagnostics`. It runs 4 checkers, as Go does. The language server and the API give Go's
  answers. [Conformance](#conformance) has the tests and the few exceptions.
- **Faster.** On 11 projects and 16 vCPUs, the default mode is 5.3 times as fast as `tsc` 7,
  and `--fast` is 13.4 times as fast (geometric mean). See
  [the benchmark](#benchmark-real-world-apps).
- **Less memory.** In the same runs, the peak memory of the default mode is 21% to 46% of the
  peak of `tsc` 7.
- **Smaller.** `tsc` for Linux x64 has 11.6 MB. The one of TypeScript 7.1.0-beta has 24.5 MB.
  See [Size](#size).

Three options can make a check faster. None of them is on by default.

- **`--fast`** (or `GOPORT_FAST=1`) checks with more threads, and all of them use one store of types.
  In the default mode each of the 4 checkers makes its own copy of the types that it needs, as in
  `tsc` 7. With `--fast`, a type, a signature or a relation that one thread has made is there for all
  threads. See [How `--fast` works](#how---fast-works).

  Our aim: `--fast` prints the errors of the default mode in each program where Go has one answer, and
  it prints the same text on each run. We are not there yet. We have not run our set of real projects
  with this build yet. But we know small programs where it prints another error: see [Known
  problems](#known-problems). When `--fast` and a run without it do not agree, the run without it is
  right.

  In some programs Go itself has more than one answer. An error can change with the value of `--checkers`
  or with the order of the files (zod is one such project). There, `--fast` prints one of Go's answers. It
  also has other counts in `--extendedDiagnostics`, and they change from run to run.

  Times on 16 vCPUs, with `--fast` and without it: VS Code 0.716 s and 1.98 s, Sentry 0.636 s
  and 1.89 s, T3 Code `apps/server` 0.355 s and 1.51 s. `--fast` needs 0.93 to 1.34 times the
  CPU time of the default mode on our 11 projects, and 0.75 to 0.98 times its peak memory. Some projects
  are slower with it: see [Known problems](#known-problems).

  - It is an option of the command line only. `--help` does not show it, `tsconfig.json` and response
    files cannot have it, and `--Fast` is an error. With `tsc -b`, `-b` must come first, as in Go.
  - It also works with emit, `--incremental`, `--composite`, `--watch` and the Effect rules. We have no
    times for `--fast` with emit or with `--incremental`.
  - The language server, the API and the WebAssembly module do not have it. With `--generateTrace` it
    changes nothing.
  - It starts one worker (a thread that checks files) for each CPU that the process can use, at most 16.
    CPU affinity and cgroup limits count. A small program gets fewer workers. When two threads share one
    core of the CPU, a project with many declaration files gets fewer workers, down to one for each
    core.
  - `--checkers N` and `--singleThreaded` still set the number of workers.
- **`--checkers N`** (Go's option; the default is 4) sets the number of checkers of the default mode.
  The output is the same as Go's with the same `N`. Each checker makes its own types, so more checkers
  need more CPU time and more memory. Go's own output can change with `N`: on zod, a TS5115 moves from
  4 to 8 checkers.
- **`GOPORT_FAST_NEVER_ORDER=1`** checks some intersection types in a faster order. With the core of
  an older version, the test project of mongodb went from 8.9 s to 1.6 s. The counts of
  `--extendedDiagnostics` are then lower than Go's. Diagnostics and emit stay the same as Go's, except
  near the TS2589 limit (5,000,000 type instantiations): there, a TS2589 that Go reports can go away.
  `--fast` does not turn it on.

`GOPORT_LAZY_MEMBERS` and `GOPORT_FAST_STEAL`, two switches of 0.8.0, are gone: they do nothing now.
In 0.8.0, `GOPORT_FAST=1` also changed the language server. Now it does not.

## Size

The size of the file `tsc` (`tsc.exe`) in the npm package of each platform, in bytes. Linux x64: commit
`83504bd92`. Linux arm64, macOS arm64, macOS x64, Windows x64 and Windows arm64: commit `db37aaff9`.

| Platform | `tsc` 7.1.0-beta | `tsc-rs` | Share |
| --- | ---: | ---: | ---: |
| Linux x64 | 24,522,912 | 11,605,728 | 47.3% |
| Linux arm64 | 23,199,904 | 10,051,336 | 43.3% |
| macOS arm64 | 24,244,594 | 10,337,976 | 42.6% |
| macOS x64 | 25,448,544 | 11,557,952 | 45.4% |
| Windows x64 | 24,913,760 | 14,704,128 | 59.0% |
| Windows arm64 | 23,276,384 | 13,360,640 | 57.4% |

- The lib files (`lib.*.d.ts`) are not in these numbers. They are separate files in both packages.
- Go's `tsc` has the messages of 13 languages inside. `tsc-rs` reads them from files next to it
  (`loc`, 1,139,148 bytes). With these files, the share on Linux x64 is 52.0%.
- Packed with `gzip -9`, `tsc` for Linux x64 has 6,064,991 bytes, and Go's has 9,469,569 (64.0%).
- The WebAssembly module has 2,077,452 bytes, 954,010 with gzip and 828,154 with brotli.
  TypeScript 7.1.0-beta has no such module. Our own module before the new core had
  5,100,700 bytes (1,786,106 with brotli).

Why it is smaller than our old core:

- One heap with one set of table code replaces many generic copies, and a handle to an object has 4 bytes.
- Code that seldom runs is built for size, and the standard library is built with the compiler.
- The binary has no second copy of the parsed lib files.

## Conformance

Results of commit `83504bd92` against Go at the pin `3e9236361fa9` (`typescript@7.1.0-beta`). These
checks run on our own machines, not in GitHub CI. "Same" is: the same text, the same exit code and the
same bytes in each written file.

| Check | What it compares with Go | Result |
| --- | --- | --- |
| Test cases and command line | 86,985 runs of `tsc`: 15,524 configurations of all test cases of TypeScript in 5 modes, the build and watch scenarios of Go, 13 languages, 18 real projects | 86,873 same, 94 with the lines in another order, 17 known differences, 1 not judged (Go has another trace in each run), 0 others |
| Test cases with `--fast` | 102,532 runs with 16 workers, and again with 2 workers. Only the counts can differ | No new difference, only other counts in 5 runs |
| Real projects | 79 open-source repositories, 1,372 configurations, 15,370 comparisons: check, strict, emit, `.d.ts`, incremental and `tsc -b` | 14,983 same, 51 one of Go's answers, 336 known differences, 0 others |
| Real projects with `--fast` | The same configurations, 4,104 comparisons: check (10 runs each), strict and `.d.ts` (4 runs each) | Not run yet with this build |
| Test suite | Go's tests and baselines (ported), and our own tests | 187,014 pass, 0 fail |
| API client tests | The tests of `packages/typescript` | 964 of 966 pass. The other 2 pass only in a build that has the lib files inside of the binary |
| Language server | 231,011 requests on Query core, Hono, zod and Effect, and in the editor tests of TypeScript | 229,678 same, 1,177 not judged (Go has more than one answer), 156 known differences |
| API | 179,593 requests on the same projects | 179,243 same, 335 not judged (Go has more than one answer), 11 the same but for an id number, 4 known differences |
| Types, builds, editor | The type and symbol of each node of 5 projects, `tsc -b` in up to 52 steps on 5 repositories, 12 editor sessions | 255 of 255 items same |
| `tsc -b --fast` | The same build steps | 229 of 229 steps same |
| WebAssembly | The package tests, and the test cases of TypeScript with emit against the native `tsc-rs` | 19 of 19 package tests pass. All test cases are the same, but 7 print another path for a lib file |

What is behind these results:

- Test cases: all 17 known differences are in the build info (`.tsbuildinfo`) of real projects: see
  [Known problems](#known-problems). In 94 runs our lines have another order than Go's, or a
  trace has other words about cached lookups. Go's own output changes there from run to run.
- Real projects: 336 comparisons have a known difference. 328 of them are the build info after an edit.
  The other 8 are a count of `--extendedDiagnostics`, a line about a file, or lines of a trace. 31
  comparisons did not run. In 21 of them Go needs more than 27 GB of memory, and in 10 the configuration
  has no source file to edit.
- Language server: 130 of the known differences are the Effect rules and refactors, which Go does not
  have. The other 26 are texts of errors in requests that make Go itself panic.
- API: `tsc-rs` asks the file system of the client for a few files more than Go. An id is the number that
  the server gives to a type or a symbol.
- The recordings have 17,487 more requests for the language server and 519,616 for the API. We did not send
  them, to Go or to `tsc-rs`: each one needs an item of an earlier answer, and that answer has none.
- Builds: 13 steps on Hono are "same", but their build info has the known difference of a project with
  `noEmit`. In 1 editor session, some completion lists have an import from another module: Go's list
  changes there from run to run too.
- The language server, the API, the type dump and the editor sessions run without `--fast`, because they do
  not have it.
- What this does not show: `--fast` can depend on the timing of the threads. A test finds a wrong order
  only when it happens. So we run the same program many times, also with random pauses.

## Benchmark: T3 Code

Full type check of [T3 Code](https://github.com/pingdotgg/t3code) at
[`cd41c4ad`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c),
with and without Effect diagnostics. Each time is the **sum of the medians** for `apps/server`,
`apps/web`, `apps/mobile`, `packages/client-runtime` and `packages/shared`. Lower is faster. Bar
length is in proportion to time.

**With Effect diagnostics**

| Checker | Time | Relative time | Speed vs `tsc` 7 |
| --- | ---: | --- | ---: |
| `tsc-rs --fast` | 1.28s | ▏ | 26.59× |
| `tsc-rs` | 4.28s | ▌ | 7.95× |
| `tsc-rs` 0.8.0 `--fast` | 6.89s | ▊ | 4.93× |
| `tsc-rs` 0.8.0 | 10.03s | █▏ | 3.39× |
| `tsc` 7 (Effect) | 33.98s | ███▋ | baseline |
| `bun check` + `effect-tsgo` | 55.37s | █████▉ | 0.61× |
| `tsc` 6 (Effect plugin) | 224.76s | ████████████████████████ | 0.15× |

`tsc-rs --fast` is 26.6 times as fast as `tsc` 7 with the Effect patch, and the default mode 7.9 times.
`bun check` has no Effect diagnostics, so `effect-tsgo diagnostics` runs after it. Its time is in the
row.

**Without Effect diagnostics**

| Checker | Time | Relative time | Speed vs `tsc` 7 |
| --- | ---: | --- | ---: |
| `tsc-rs --fast` | 0.98s | █▏ | 20.43× |
| `tsrs --fast` | 2.20s | ██▋ | 9.12× |
| `bun check` | 2.25s | ██▋ | 8.95× |
| `tsc-rs` | 3.26s | ███▉ | 6.17× |
| `tsrs` | 4.09s | ████▉ | 4.92× |
| `tsc-rs` 0.8.0 `--fast` | 5.78s | ██████▉ | 3.48× |
| `tsc-rs` 0.8.0 | 7.58s | █████████ | 2.65× |
| `tsc` 7 | 20.12s | ████████████████████████ | baseline |

What the tools report with Effect diagnostics:

| Checker | Effect diagnostics | Other lines with a TypeScript code |
| --- | ---: | ---: |
| `tsc` 7 (Effect) | 4,823 | 26 |
| `tsc-rs` 0.8.0 | 4,823 | 27 |
| `tsc-rs` 0.8.0 `--fast` | 4,823 | 27 |
| `tsc-rs` | 4,823 | 27 |
| `tsc-rs --fast` | 4,823 | 27 |
| `bun check` + `effect-tsgo` | 4,823 | 1 |
| `tsc` 6 (Effect plugin) | 304 | 1 |

The tools for `tsc` 7 and `tsc-rs` have the same Effect rules, and the JavaScript plugin of `tsc` 6 has
other ones. 26 of the other lines are TS2790. The last one is a TS2322 in `apps/server`. `tsc` 7 at our pin
reports it too. The Effect compiler does not, because it is built on an older TypeScript.

Method: 2026-12-16, 16 vCPUs (AMD EPYC), 32 GB. Each tool runs in turn, and a time is the median of 5
runs (3 for `tsc` 6). The flags are `--noEmit --incremental false --composite false`, with default
thread counts. `@effect/tsgo` 0.51.1 gives the patched `tsc` 7 (TypeScript 7.0.2, not our pin). `tsc` 6
is 6.0.3 with `@effect/language-service` 0.87.4, on Node 26.13.1 with 16 GB of heap. Bun is
1.5.0-canary.1+c5362f7e8. The table without Effect is from the benchmark below, and its configs have no
Effect plugin.

The table at the top of this page is older. It is of tsc-rs 0.6.0, measured on 2026-10-13 on
Blacksmith runners with 16 vCPUs:
[results, samples, hashes and metadata](docs/benchmarks/2026-10-13-blacksmith.json) of
[this run](https://github.com/pingdotgg/ts-rust/actions/runs/38461793814). Do not compare its times
with the ones here: the machine is another one. The
[benchmark workflow](.github/workflows/bench-apps.yml) and [scripts/bench-apps](scripts/bench-apps)
repeat it.

## Benchmark: real-world apps

Full type check (`--noEmit`, not incremental) of six open-source apps and the five projects of T3
Code. Median of 7 runs, in seconds. Lower is faster. The fastest tool of each row is bold.

**16 vCPUs (AMD EPYC), 32 GB, a cloud machine** (`tsc-rs` is commit `9422afea8`)

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [VS Code](https://github.com/microsoft/vscode/tree/3f07e1aba32acacb8b08ae91bfdc954b580ad1fd) | 9.04 | 5.10 | 2.37 | 1.98 | **0.716** | 2.68 | 0.890 | 1.29 |
| [Sentry (frontend)](https://github.com/getsentry/sentry/tree/8294650589dbd26f230c73f4ab26b62a68aede8f) | 10.03 | 5.68 | 3.24 | 1.89 | **0.636** | 2.82 | 0.999 | 2.90 |
| [Playwright](https://github.com/microsoft/playwright/tree/d469960fdfc461e2d5795a3fa48a58a52a91ecaf) | 0.901 | 0.424 | 0.240 | 0.196 | **0.074** | 0.250 | 0.120 | 0.184 |
| [TypeORM](https://github.com/typeorm/typeorm/tree/c64a1f052fc39f6688b6b73b83d065d7147ba8bb) | 0.680 | 0.410 | 0.231 | 0.159 | **0.081** | 0.228 | 0.128 | 0.131 |
| [Excalidraw](https://github.com/excalidraw/excalidraw/tree/53973c3a423fbd75a4ce68107786b4fcb90e4968) | 1.61 | 0.745 | 0.470 | 0.225 | **0.078** | 0.304 | 0.149 | 0.214 |
| [tRPC (server package)](https://github.com/trpc/trpc/tree/d756e591a5e37ef20b8d75ecd4d736c195497289) | 0.209 | 0.094 | 0.097 | 0.050 | **0.046** | 0.062 | 0.054 | 0.095 |
| [T3 Code `apps/server`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/server) | 11.00 | 3.57 | 2.49 | 1.51 | **0.355** | 1.97 | 0.700 | 0.911 |
| [T3 Code `apps/web`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/web) | 3.88 | 1.83 | 1.39 | 0.774 | **0.274** | 0.958 | 0.632 | 0.625 |
| [T3 Code `apps/mobile`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/mobile) | 2.70 | 1.17 | 0.995 | 0.534 | **0.166** | 0.633 | 0.474 | 0.334 |
| [T3 Code `client-runtime`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/client-runtime) | 1.72 | 0.688 | 0.598 | 0.315 | **0.132** | 0.365 | 0.287 | 0.246 |
| [T3 Code `shared`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/shared) | 0.822 | 0.326 | 0.305 | 0.126 | **0.058** | 0.164 | 0.111 | 0.132 |
| **Speed, `tsc` 7 = 1** (geometric mean) | **1.0×** | **2.2×** | **3.1×** | **5.3×** | **13.4×** | **4.1×** | **7.5×** | **5.8×** |

`tsc-rs --fast` is the fastest tool on all 11 projects. On average (geometric mean) it needs 0.56 of the
time of `tsrs --fast`, 0.44 of the time of `bun check`, and 0.07 of the time of `tsc` 7. The default
mode of `tsc-rs` needs 0.77 of the time of the default mode of `tsrs`.

<details>
<summary><strong>6 cores, 12 threads (AMD EPYC 4245P), a machine with no other work</strong></summary>

`tsc-rs` is commit `9422afea8`.

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [VS Code](https://github.com/microsoft/vscode/tree/3f07e1aba32acacb8b08ae91bfdc954b580ad1fd) | 6.10 | 3.67 | 2.54 | 1.53 | **0.823** | 2.05 | 1.18 | 1.45 |
| [Sentry (frontend)](https://github.com/getsentry/sentry/tree/8294650589dbd26f230c73f4ab26b62a68aede8f) | 7.09 | 4.11 | 2.92 | 1.29 | **0.596** | 2.04 | 1.14 | 2.81 |
| [Playwright](https://github.com/microsoft/playwright/tree/d469960fdfc461e2d5795a3fa48a58a52a91ecaf) | 0.628 | 0.347 | 0.262 | 0.148 | **0.091** | 0.188 | 0.130 | 0.163 |
| [TypeORM](https://github.com/typeorm/typeorm/tree/c64a1f052fc39f6688b6b73b83d065d7147ba8bb) | 0.466 | 0.279 | 0.208 | 0.109 | **0.068** | 0.167 | 0.114 | 0.118 |
| [Excalidraw](https://github.com/excalidraw/excalidraw/tree/53973c3a423fbd75a4ce68107786b4fcb90e4968) | 1.08 | 0.566 | 0.585 | 0.172 | **0.082** | 0.228 | 0.145 | 0.198 |
| [tRPC (server package)](https://github.com/trpc/trpc/tree/d756e591a5e37ef20b8d75ecd4d736c195497289) | 0.141 | 0.072 | 0.074 | 0.037 | **0.035** | 0.044 | 0.039 | 0.069 |
| [T3 Code `apps/server`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/server) | 7.92 | 2.46 | 2.23 | 1.04 | **0.390** | 1.48 | 0.788 | 0.807 |
| [T3 Code `apps/web`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/web) | 2.69 | 1.39 | 1.40 | 0.564 | **0.280** | 0.741 | 0.732 | 0.496 |
| [T3 Code `apps/mobile`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/mobile) | 1.84 | 0.877 | 1.05 | 0.386 | **0.183** | 0.496 | 0.568 | 0.294 |
| [T3 Code `client-runtime`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/client-runtime) | 1.16 | 0.521 | 0.645 | 0.231 | **0.107** | 0.292 | 0.325 | 0.217 |
| [T3 Code `shared`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/shared) | 0.557 | 0.245 | 0.256 | 0.095 | **0.051** | 0.126 | 0.089 | 0.106 |
| **Speed, `tsc` 7 = 1** (geometric mean) | **1.0×** | **2.0×** | **2.2×** | **5.0×** | **9.4×** | **3.7×** | **5.0×** | **4.5×** |

`tsc-rs --fast` is the fastest tool on all 11 projects. On average (geometric mean) it needs 0.53 of the
time of `tsrs --fast`, 0.48 of the time of `bun check`, and 0.11 of the time of `tsc` 7. The default
mode of `tsc-rs` needs 0.74 of the time of the default mode of `tsrs`. The columns of `tsc` 7 and
`tsc-rs` 0.8.0 are from a run on another machine of the same type, some hours before. The times of
`tsrs` and Bun in the two runs differ by less than 3%.

</details>

`tsrs` is another port of TypeScript 7 to Rust ([oxc-project/tsrs](https://github.com/oxc-project/tsrs), the
npm package `tsrs`). `bun check` is the type checker of [Bun](https://bun.sh).

The tools do not do the same work:

- `tsc-rs` 0.8.0, `tsc-rs` 0.8.0 `--fast`, `tsc-rs` and `tsc-rs --fast` report the errors of `tsc` 7: 10
  in VS Code, 2 in Sentry (frontend) and 1 in T3 Code `apps/server`, and none in the other projects.
  `tsrs`, `tsrs --fast` and `bun check` report fewer errors. In VS Code they report 0, and `tsc` 7
  reports 10. In Sentry (frontend) they report 1, and `tsc` 7 reports 2.
- `tsrs` 7.1.0-rc.5 and Bun follow a later TypeScript (7.1.1) than the pin of `tsc-rs`. A part of
  the differences in errors and in work comes from this.
- `tsc-rs` 0.8.0 is the last release on npm, with the old core and the pin of 2026-10-08.

[docs/benchmarks/results.md](docs/benchmarks/results.md) has the CPU time and the peak memory of each
tool, the versions, the changes that we made to the configs, and the commands.

### Builds and watch mode

`tsc -b --force` builds each project again. With `tsc -w`, the time is from an edit to the next result.
Commit `9422afea8`, 2026-12-16, 16 vCPUs, median of 7, in seconds:

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, [TanStack Query](https://github.com/TanStack/query/tree/6a85e7fcc91f1502a9180b47033bab60c2cc4559), 28 projects | 1.70 | 1.46 | 0.544 | 0.646 | 0.543 | **0.438** | 0.530 |
| `-b`, [Effect](https://github.com/Effect-TS/effect/tree/6a4c7095b8fa6e34465b08fabd220cdad589c3c2), 53 projects | 12.65 | 6.02 | **2.66** | 3.19 | 3.30 | 3.33 | 3.14 |
| `-b`, T3 Code, the 5 projects above | 14.56 | 4.79 | 1.89 | **0.990** | 2.67 | 2.54 | 1.72 |
| `-w`, T3 Code `apps/server`, a new export in a file that about 200 files import | 14.00 | 2.76 | 1.19 | **0.301** | 2.28 | 1.14 | no `-w` |
| `-w`, the same file, a new comment | 0.108 | 0.091 | 0.048 | 0.042 | **0.025** | 0.395 | no `-w` |

- The builds with `--fast`, against the default mode: 19% more time in TanStack Query, 20% more time in
  Effect and 48% less time in T3 Code.
- In these builds `tsc-rs` gives the text, the exit code and each written file of `tsc` 7, byte for
  byte, with `--fast` too. The number of files is 1,638 in TanStack Query, 6,021 in Effect and 5 in T3 Code.
- `bun check -b` only checks. It writes no `.js` and no `.d.ts` files.

[docs/benchmarks/results.md](docs/benchmarks/results.md#builds-and-watch-mode) tells how we measured this.

### How `--fast` works

`tsc` 7 starts 4 checkers and gives each one its files before the check starts. Each checker makes its
own copy of the types that it needs. So more checkers repeat more work. With 4 checkers,
`tsc` 7 makes more types than with one: 1.2 times as many in VS Code, 1.4 times in Sentry and up to 2.5
times in T3 Code.

`--fast` has one store of types for all threads, as `bun check` has. (`tsrs --fast` shares a small part:
the types of some declarations.) Each thread is a worker: it takes the next file when it is ready.
A type is computed one time and published, and each other worker reads it without a lock. When two workers
compute the same value at the same time, one result stays and the other one is dropped.

The difficult part is the order. Some answers of Go depend on what was checked before: which of two types
is newer, or where a circle of types starts. In `tsc` 7 each checker has its files before the check
starts, so its order is always the same. With one store and many threads the order changes from run to
run. So `--fast` has these rules:

1. The order of the threads never decides. Sometimes Go asks which of two types is newer. A worker uses
   that order only when it made both types itself, for the file that it checks.
2. When something of another file decides, two answers are possible. `--fast` looks if both end in the
   same result. Then that is the result.
3. If not, the file has a sign: its answer can depend on other files. Then a new checker that shares
   nothing checks the file again, as Go does.
4. A type that needs itself (a circle) can have another error where the check enters the circle. So a
   file with a circle is checked again from its last statement to its first. The order decides when that
   finds other errors, or when the check of one file finds an error of a circle in another file. Then all
   files with a circle are checked again in the order of the program.
5. A value that is right only for one file (because of a circle, a limit or the order) stays with the
   worker that made it. The others do not get it.
6. Sometimes the whole program is checked again, as in the default mode. This is so when a limit such as
   TS2589 decides an error, or when too many files have a sign. It is also so when the files keep too many
   values of their own, or when the output of a file changes with the order. Such a run takes longer than a
   run without `--fast`.

The aim of these rules is that the answer does not depend on which worker checks which file. The default
mode does none of this: it keeps the 4 checkers and the order of Go.

## Known problems

- **`--fast` can print a wrong error.** It is new. A wrong answer is an error too many, a lost error, or
  another text of an error. The default mode does not have this problem. What we know:
  - We have not run our set of real projects with this build yet.
  - We have 205 small programs that were hard for it, from our own tests and from random generators.
    They have types over several files that refer to each other in circles, or very deep types. The
    default mode is right in all of them. `--fast` gives a wrong answer in 28 of them, in some or all of
    30 runs each. In 5 its text changes from run to run.
  - We also ran 544,085 random programs. 510,872 are test cases of TypeScript with random changes, or
    small random projects. 33,213 have random types that refer to each other in circles. `--fast` gave
    an answer that `tsc` 7 never gives in 169 of them. In 17 its text changed from run to run, where
    `tsc` 7 has one text. 129 took much longer than with `tsc` 7.

  Please report it when `--fast` and a run without it do not agree.
- **`--fast` can be slower than the default mode.** We measured both modes on 1,370 configurations of
  real projects (2026-12-16, 16 vCPUs). With `--fast`, 248 were faster and 282 were slower, by more than
  15% and 10 ms. 127 of the slower ones needed more than two times as long. 5 did not end in one minute:
  `apollo-client/root`, `apollo-client/tests.ts7`, `apollo-client/types.modern`,
  `apollo-client/types.classic` and `hono-middleware/zod-openapi.spec`. The sum of all others is 899 s
  with `--fast` and 227 s without it. Most of the lost time was in drizzle-orm, jest, ts-pattern,
  es-toolkit and solid. The usual reason is that files are checked again. A new checker that shares
  nothing (rule 3) can need more time for one file than all workers for the whole program.
- A long chain of files with `export * from` needs more memory than `tsc` 7. With 200 such files, `tsc-rs`
  needs 700 MB and `tsc` 7 needs 161 MB.
- After an edit, the build info (`.tsbuildinfo`) of a project with `noEmit` is not the same as Go's. Go
  stores a hash of the `.d.ts` text of a file. In a project of more than 32 files, `tsc-rs` stores the
  hash of the file itself. The reason is time: the `.d.ts` text takes longer to make than the check. Go
  also notes there a few `package.json` files that only this step looks for. The errors of the next run
  are the same.
- In `tsc -b`, when one project imports the output of another project without a project reference,
  the two projects can build at the same time. Then `tsc` reads each output file before or after the
  other project writes it. This is timing, so the result of `tsc` changes between runs, file by
  file. `tsc-rs` makes the programs one at a time and writes the outputs of a project together when
  that project ends. So it can read old or missing output where `tsc` reads new output, or the
  reverse. Often the only difference is the file hashes in the reading project's `.tsbuildinfo`.
  Sometimes it is an error, such as TS2305, TS2307 or TS2322. Add the reference to fix it.
- In some monorepos, the source files of a workspace package are reachable both through
  `node_modules` and through a direct import. There, `tsc-rs` can write output for more of those
  files than `tsc` does, and report TS6059 (file is not under `rootDir`) for them. `tsc` decides
  this by timing, so its own result changes between runs. `tsc-rs` gives the same result in every
  run (the result of TypeScript 6).
- Some errors print a private name with a number (`#4@#secret`). `tsc -b` and `tsc -w` check more than
  one program in a process, and there the number depends on the order of the checks, as in `tsc`. So
  it can change between runs. With `--fast` it can change in each run.
- On Linux 5.9 or newer, `tsc-rs` ends before its memory is free. A small helper process gives the
  memory back to the system and then ends by itself. We measured 6 to 11 ms for tRPC, 80 to 154 ms for
  Sentry and 134 to 234 ms for VS Code. The times in our tables do not contain it. The helper starts
  only when the first process of the system or container is one that collects such processes (`systemd`,
  `init`, `tini`, `bash` and some others). Elsewhere the same work is a part of the run, which then
  takes 10 to 250 ms longer.
- `tsc-rs --version` prints the TypeScript version that it ports (7.2.0-dev.20261208.1), not the
  npm version. The compiler matches `typesVersions` against it.

In the editor, the memory grows a little in a long session. In sessions of 1,000 edits on Query core and
Hono, the language server grew by 2 to 7 MiB between edit 200 and the end. It then had 115 and 117 MiB
on Query core (Go: 243 and 245) and 157 and 158 MiB on Hono (Go: 307 and 362). We have not run longer
sessions with this core.

## Development

`crates/ts_goport` is the compiler. It has five parts crates in `crates/ts_goport/parts`:
`goport_core` (everything below the language service), `goport_util` and `goport_lsproto`. Their
files stay in `crates/ts_goport/src`. The fourth, `goport_cell`, is the kernel: the heap of the
nodes, symbols and types, the allocator, the shared containers, and all code with `unsafe`. The
fifth, `goport_packed`, packs the lib files, the messages and some tables for the wasm module. The
compiler uses the lib files in `crates/ts_goport/libs`, and parses and binds them on each run.

How the core works, in short:

- AST nodes, symbols, types, signatures, mappers and names are objects in one heap. A handle to an
  object has 4 bytes, and a read of a field is one instruction.
  `crates/ts_goport/parts/goport_cell/src/heap.rs` has the heap, and `alloc.rs` beside it the allocator.
- `unsafe` is forbidden in `ts_goport` and in each parts crate but `goport_cell`. Two crates around the
  compiler have some too: `crates/ts_wasm` (the edge of the wasm module) and `crates/vendor/hashbrown`.
- `crates/vendor` has a changed copy of `hashbrown` and `rustc-hash`: hundreds of types of maps share one
  copy of the table code ([crates/vendor/README.md](crates/vendor/README.md)).

`tools/ts_ast_codegen` generates `crates/ts_goport/src/ast/ast_generated.rs` and
`crates/ts_goport/src/astdata/syntax_kind.rs`, and
`tools/ts_diagnostics_codegen` generates `crates/ts_goport/src/diagnostics/catalog.rs` and
`crates/ts_goport/src/diag.rs`. `crates/ts_wasm` is the WebAssembly build
([npm/wasm](npm/wasm/README.md)).

```sh
./scripts/run-cargo-capped.sh build --release -p ts_goport --bins
./scripts/verify.sh
```

`tsgo` is the compiler that we ship as `tsc`: the command line, the language server and the API. The other
eight bins are tools for tests and measurements, for example `goport` (type check only). The Go baseline
tests run with
`TS_GO_REPO=/path/to/typescript-go ./scripts/run-cargo-capped.sh test -p ts_goport --test go_baselines`.

- Port rules: [crates/ts_goport/PORTING.md](crates/ts_goport/PORTING.md)
- Measurement and gate scripts: [scripts/goport](scripts/goport/README.md)
- npm packages and releases: [npm/README.md](npm/README.md)
- Typechecker work rules: [AGENTS.md](AGENTS.md), the
  [accountability rules](docs/typechecker-accountability.md) and the
  [saved state](docs/typechecker-state/current.json)
- How the project started: [docs/history.md](docs/history.md)

### The release build

`crates/ts_goport/scripts/build-release.sh` builds the `tsc` that we ship. Its header has the steps.

- It builds the compiler two times. The first build counts what runs while it checks 8 projects. The
  second build uses these counts: hot functions are built for speed, all others for size.
- The standard library is built from source in the same step. The build for wasm uses a changed standard
  library ([scripts/wasm](scripts/wasm)).
- On Linux, two builds of one commit with the same C compiler give the same bytes, also on another
  machine. For this, the machine must allow the FIFO scheduler and must not emulate the CPU. Elsewhere the
  build prints a warning and can differ. On macOS and Windows, two builds are the same only with the same
  saved profiles.
- On Linux it needs `sudo` with no password for the training. macOS and Windows do not need it.

### Develop on Windows

CI builds and tests `x86_64-pc-windows-msvc` (the Windows job of
[ci.yml](.github/workflows/ci.yml)). The shipped tsc.exe is a `gnullvm` build
(`crates/ts_goport/scripts/build-release.sh` tells why).

- Install Rust with the MSVC toolchain (rustup's default on Windows) and the Visual Studio Build
  Tools (C++ workload).
- Clone with LF line endings: `git clone -c core.autocrlf=false ...`. `.gitattributes` forces LF
  for `*.rs`, `*.sh` and the bundled libs, but the test fixtures need LF too.
- Use `cargo` directly. `scripts/run-cargo-capped.sh` needs `systemd-run`.
- Run the tests with `RUST_TEST_THREADS=1`, as CI and `goport-tests.sh` do. The Go baseline tests
  need `TS_GO_REPO` and Node, as on Linux (see the CI job for the setup).
- Two `fswatch_watcher` tests (`test_subscribe_symlink_create` and `_delete`) make file symlinks,
  which need Developer Mode (Settings, System, For developers) or an elevated shell. Without
  either they fail with OS error 1314.
- The scripts are bash. The release scripts (`crates/ts_goport/scripts/build-release.sh`,
  `copy-libs.sh`, `scripts/goport/pgo-train.sh`) and `scripts/goport/win-go-compare.sh` run in
  Git Bash. The other tools in `scripts/` (the revision pipeline, the gate, `remote.sh`) are for
  the Linux hosts only.

## Releases

Push a tag `v<version>` (for example `v0.1.0`). The
[release workflow](.github/workflows/release.yml) builds, packs and tests the packages, publishes
them to npm and creates a GitHub release. A stable version goes to the dist-tag `latest`, and a
prerelease version (`v0.2.0-beta.1`) to `next` and a GitHub prerelease. See
[npm/README.md](npm/README.md#tsc-rs-releases).

## License

[MIT](LICENSE). The port keeps the licenses and notices of the code it ports: TypeScript
(Apache-2.0) and parts of the Go standard library (BSD-3-Clause). See [NOTICE.md](NOTICE.md).
