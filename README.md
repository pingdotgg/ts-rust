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

> **Draft.** This page describes commit `a04476180`. The final numbers are not there yet. In this draft:
>
> - fast-open.md, programs: of commit `d1046ee0e`, not of commit a04476180
> - platforms.txt is missing: only Linux x64 has a size (native.txt)
> - tests.txt: FAIL: retained 186778, recovered 0, lost 0, absent 2, unrun 0, removedByMap 216, new names 6014 (0 failed)
> - by hand: realtime.text
> - by hand: real.fast_wrong
> - No value for `real.projects`, `real.configs`, `real.compares`, `real.result`, `real.fast_compares`, `real.fast_result`, `real.known`, `real.known_info`, `real.known_other`, `real.skipped`: target/goal/int/reh1/real-a.tar.zst is missing (real-{a,b,c,d}.tar.zst (results.json of real.py), real-{a,b,c,d}.txt)
> - No value for `fuzz.exact`, `fuzz.result`: target/goal/int/reh1/fuzz.txt is missing (fuzz.txt)
> - No value for `wasm.result`, `wasm.paths`: wasmcheck.txt has no line like: ^results: \S+results\.json (wasm.txt, wasmcheck.txt)
> - No value for `effect.table`, `effect.text`, `effect.diags`, `effect.method`, `top.table`, `effect.v.commit`: target/goal/int/reh1/bench-effect.json is missing (bench-effect.json, bench-effect.versions, bench-all.json)
> - No value for `modes.v.commit`, `modes.v.date`, `modes.v.vcpu`, `modes.runs`, `modes.times`, `modes.fast`, `modes.files`, `modes.v.cpu`, `modes.v.ram`, `modes.v.tsrs`, `modes.v.bun`, `modes.span`, `modes.cpu`, `modes.memory`, `modes.errors`, `modes.bun_errors`: target/goal/int/reh1/bench-modes.json is missing (bench-modes.json, bench-modes.versions)
> - No value for `walk.text`: target/goal/int/reh1/corpus-ex-walk.txt is missing (corpus-{ex,st16,st2}-walk.txt)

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

Newer plugins have more rules. `@effect/tsgo` 0.76.2, which T3 Code uses now, has 39 rule files that
0.51.1 does not have. `tsc-rs` does not have these rules yet, so it reports fewer Effect diagnostics
than that version. The TypeScript version of `tsc-rs` is the one of 0.76.2.

## Status

The port is pinned to one upstream revision, microsoft/TypeScript
[`37bcb0e907ba`](https://github.com/microsoft/TypeScript/commit/37bcb0e907ba5311a7f012e9d105a3fbe6da7922)
(2026-12-08, TypeScript 7.2.0-dev; [UPSTREAM.md](UPSTREAM.md)), and compared with Go at that
revision. T3 Code uses this TypeScript too, through `@effect/tsgo` 0.76.2. To compare, use
`typescript@7.2.0-dev.20261208.1` (the same commit), not 7.0.x or `@typescript/native-preview`. A
difference that this build also shows is upstream behavior. It goes away when the port moves to a
newer pin. [UPSTREAM.md](UPSTREAM.md#earlier-pins) lists the pins of the earlier releases.

This page describes the source in this repository. The releases up to 0.8.0 have the old core: they are
slower and larger, and their `--fast` works in another way.

- **Same results.** On our test sets, the default mode of `tsc-rs` gives the same bytes as `tsc`
  7.2.0-dev.20261208.1. This is so for the text, the exit code, the emitted files and the counts of
  `--extendedDiagnostics`. It runs 4 checkers, as Go does. The language server and the API give Go's
  answers. [Conformance](#conformance) has the tests and the few exceptions.
- **Faster.** On 11 projects and 16 vCPUs, the default mode is 4.0 times as fast as `tsc` 7,
  and `--fast` is 8.9 times as fast (geometric mean). See
  [the benchmark](#benchmark-real-world-apps).
- **Less memory.** In the same runs, the peak memory of the default mode is 43% to 55% of the
  peak of `tsc` 7.
- **Smaller.** `tsc` for Linux x64 has 12.1 MB. The one of `typescript@7.2.0-dev.20261208.1` has 26.7 MB.
  See [Size](#size).

## The fast mode

`tsc-rs --fast` (or `GOPORT_FAST=1`) checks with more threads, and all of them share one store of types.
It is off by default. In the default mode each of the 4 checkers makes its own copy of the types that it
needs, as in `tsc` 7. With `--fast`, a type, a signature or a relation that one thread has made is there
for all threads. [How `--fast` works](#how---fast-works) tells more.

**The default mode is the reference.** It does what `tsc` 7 does, step by step. `--fast` has one aim:
the same errors and the same files in less time, and the same text on each run. We test this, but we
have not proved it. When `--fast` and a run without it do not agree, the run without it is right.

**What we measured** with this build:

- We ran `--fast` on the 1,372 configurations of 79 real projects, 4 times each (an older commit,
  `2a5ef8dd5`, 2026-12-16). Each run had the errors of `tsc` 7.
- On the 11 projects of [the benchmark](#benchmark-real-world-apps), 220 of 220 runs had the errors of
  `tsc` 7.
- We have 702 small programs that were hard for an older build, from our own tests and from random
  generators (measured with commit `d1046ee0e`). In many of them, types refer to each other in circles
  over several files, or are very deep. The default mode is right in all of them. Most are too small for
  the shared store, so in this test a switch turns it on. There, `--fast` gives an answer that `tsc` 7
  does not give in 34 of them, in some or all of 30 runs each. In 21 its text changes from run to run.

**What is still wrong.** In rare programs `--fast` prints an error too many, loses an error, or prints
another text of an error. We know these cases in this build (2026-12-16). They come from random
generators and from our own tests:

- A parameter with a binding pattern and a default value, when another file uses the function. An error
  is lost, is false, or shows another type. Correct code can get an error, too:
  `const size = ({ range = big ? tup : {} } = {}) => range` gets a false TS2322 when `tup` has a tuple
  type.
- JavaScript files whose functions and classes need the inferred types of each other in circles. An
  error is lost or is false.
- A tuple type alias whose elements need an interface that extends this alias. In some runs TS4110 is
  lost, or TS2430 shows another type.
- A comparison with a type like `Exclude<keyof T, symbol>`, when another file uses this type first.
  TS2322 is lost.
- Two chains of generic types that one file compares, when other files have compared parts of them.
  TS2322 is there in place of TS2345.
- Generic types that need each other in circles over several files. One of our programs got a false
  TS2322 in 2 of 600 runs. About 1 of 3,000 to 6,000 very dense random programs got a false error.
- The text of an error is different, and the error itself is right. It has the name of a type alias in
  place of the type, or two properties in another order. For a type guard it can have `boolean`, where
  `tsc` 7 prints `value is string` with 1 to 5 checkers, and `boolean` with 6 or more.

Please report a program where the two modes do not agree.

**When Go has more than one answer.** The errors of `tsc` 7 can change with the value of `--checkers` or
with the order of the files. There, `--fast` prints one of Go's answers. The default mode can print
another one. We aim at the same text on each run of `--fast`, but in a few of these programs it can
still change. The counts of `--extendedDiagnostics` are other ones with `--fast`, and they change from
run to run.

**When it checks as the default mode does.** In these cases the 4 checkers of Go do the work, and
`--fast` saves no time:

- A small program: its files have fewer than 20,000 syntax nodes. Declaration files do not count.
- A program in which one file has more than a quarter of these nodes.
- A run with one file to check, with `--singleThreaded`, with `--checkers 1` or with `--generateTrace`.
- In `tsc -b`, a project of fewer than 200,000 syntax nodes that builds at the same time as others.
- Most runs after an edit, when there is build state of an earlier run: see the next point.
- With the Effect rule `apiStabilityLeak`, which looks at what the same checker did before.

**What an edit costs.** With `--incremental`, `composite`, `tsc -b` or `--watch`, `tsc` 7 often prints
the declarations of a changed file before it checks the others. This order decides which errors it
finds, so `--fast` uses the checkers of Go there. After one edit in a file that many files import, it
then needs the time of the default mode. We measured a check after such an edit with an older commit
(`98a1802e4`, 2026-12-16): 2.41 s in VS Code, 2.14 s in Sentry and 0.92 s in T3 Code `apps/web`. With
the shared store it was 1.01 s, 0.77 s and 0.33 s, but some errors were lost. The speed of `--fast`
stays for the first run, for a full build, and for a run without an edit. It also stays with `noEmit` in
a program of more than 32 files, when at most 32 files import the changed one.

**Where it is slower.** We measured both modes on the 1,372 configurations of 79 real projects (an older
commit, `bc5097362`, 2026-12-16, 16 vCPUs). The sum is 264 s with `--fast` and 278 s without it. By more
than 5% and 3 ms, 481 configurations were faster with `--fast` and 277 were slower. A part of these
differences is noise. In two scans of an earlier commit (`162a8c517`), 129 configurations were slower
each time. Most of these are in xstate, Prisma, Drizzle ORM, TanStack Router and zod. The usual reason
is that files are checked again: see the rules in [How `--fast` works](#how---fast-works). In a build of
many small projects it saves nothing or takes longer: see [Builds and watch
mode](#builds-and-watch-mode).

**Time, CPU and memory.** On 16 vCPUs, with `--fast` and without it: VS Code 0.760 s and 1.90 s, Sentry
0.611 s and 1.63 s, T3 Code `apps/server` 0.313 s and 1.19 s. `--fast` needs 0.97 to 1.34 times the CPU
time of the default mode on our 11 projects, and 0.76 to 1.02 times its peak memory.

Details:

- It is an option of the command line only. `--help` does not show it, `tsconfig.json` and response
  files cannot have it, and `--Fast` is an error. With `tsc -b`, `-b` must come first, as in Go.
- It also works with emit, `--incremental`, `--composite`, `--watch` and the Effect rules.
- The language server, the API and the WebAssembly module do not have it.
- It starts one worker (a thread that checks files) for each hardware thread that the process can use,
  at most 16. CPU affinity and cgroup limits count. A small program gets fewer workers. With
  `--checkers N` it starts N.

## Other options for speed

They are off by default, too.

- **`--checkers N`** (Go's option; the default is 4) sets the number of checkers of the default mode.
  The output is the same as Go's with the same `N`. Each checker makes its own types, so more checkers
  need more CPU time and more memory. Go's own output can change with `N`.
- **`GOPORT_FAST_NEVER_ORDER=1`** checks some intersection types in a faster order. With the core of
  an older version, the test project of mongodb went from 8.9 s to 1.6 s. The counts of
  `--extendedDiagnostics` are then lower than Go's. Diagnostics and emit stay the same as Go's, except
  near the TS2589 limit (5,000,000 type instantiations): there, a TS2589 that Go reports can go away.
  `--fast` does not turn it on.

`GOPORT_LAZY_MEMBERS` and `GOPORT_FAST_STEAL`, two switches of 0.8.0, are gone: they do nothing now.
In 0.8.0, `GOPORT_FAST=1` also changed the language server. Now it does not.

## Size

The size of the file `tsc` (`tsc.exe`) in the npm package of each platform, in bytes. All are release
builds of commit `a04476180`.

| Platform | `tsc` 7 (Go) | `tsc-rs` | Share |
| --- | ---: | ---: | ---: |
| Linux x64 | 26,718,368 | 12,147,488 | 45.5% |
| Linux arm64 | 25,100,448 | not measured yet |  |
| macOS arm64 | 26,222,930 | not measured yet |  |
| macOS x64 | 27,692,288 | not measured yet |  |
| Windows x64 | 27,131,192 | not measured yet |  |
| Windows arm64 | 25,227,576 | not measured yet |  |

- The lib files (`lib.*.d.ts`) are not in these numbers. They are separate files in both packages.
- Go's `tsc` has the messages of 13 languages inside. `tsc-rs` reads them from files next to it
  (`loc`, 1,157,470 bytes). With these files, the share on Linux x64 is 49.8%.
- Packed with `gzip -9`, `tsc` for Linux x64 has 6,344,572 bytes, and Go's has 10,454,244 (60.7%).
- The WebAssembly module has 2,245,014 bytes, 1,020,652 with gzip and 884,307 with brotli. The one of
  Go, which upstream calls experimental, has 53,591,910 bytes (13,434,578 and 9,708,015). It has the
  language server and the messages of all languages too, and ours does not. Our own module before the
  new core had 5,100,700 bytes (1,786,106 with brotli).

Why it is smaller than our old core:

- One heap with one set of table code replaces many generic copies, and a handle to an object has 4 bytes.
- Code that seldom runs is built for size, and the standard library is built with the compiler.
- The binary has no second copy of the parsed lib files.

## Conformance

Results of commit `a04476180` against Go at the pin `37bcb0e907ba` (`typescript@7.2.0-dev.20261208.1`).
These checks run on our own machines, not in GitHub CI. "Same" is: the same text, the same exit code and
the same bytes in each written file. A "known difference" is on a list, and somebody has looked at each
one.

| Check | What it compares with Go | Result |
| --- | --- | --- |
| Test cases and command line | 88,612 runs of `tsc`: 15,796 configurations of all test cases of TypeScript in 5 modes, the build and watch scenarios of Go, 13 languages, 18 real projects | 88,511 same, 81 with the lines in another order, 20 known differences, 0 others |
| Test cases with `--fast` | 104,431 runs with 16 threads, and again with 2 threads. All of them use the shared store, also the small programs | With 16 threads 104,271 same, 112 with the lines in another order, 48 known differences, 0 others. With 2 threads 104,271 same, 0 others |
| Real projects | **[real.projects: not measured yet]** open-source repositories, **[real.configs: not measured yet]** configurations, **[real.compares: not measured yet]** comparisons: check, strict, emit, `.d.ts`, incremental and `tsc -b` | **[real.result: not measured yet]** |
| Real projects with `--fast` | The same configurations, **[real.fast_compares: not measured yet]** comparisons: check, strict and `.d.ts`, several runs each | **[real.fast_result: not measured yet]** |
| Benchmark projects with `--fast` | The errors of 11 projects, 20 runs each | 220 of 220 runs right |
| Counts | The files, symbols, types and instantiations of `--extendedDiagnostics` on the same projects, with 1, 4 and 16 checkers | Same |
| Random programs | Test cases with random changes, random code and small random projects, in the default mode and with other numbers of checkers: **[fuzz.exact: not measured yet]** | **[fuzz.result: not measured yet]** |
| Test suite | Go's tests and baselines (ported), and our own tests | 192,792 pass, 0 fail |
| API client tests | The tests of `packages/typescript` | 1,265 of 1,267 pass. The other 2 fail with `tsc` 7 from npm too: they need the lib files inside of the binary |
| Language server | 231,334 requests on Query core, Hono, zod and Effect, and in the editor tests of TypeScript | 230,018 same, 1,186 not judged (Go has more than one answer), 130 known differences |
| API | 189,136 requests on the same projects | 189,132 same, 0 not judged (Go has more than one answer), 4 known differences |
| Types, builds, editor | The type and symbol of each node of 5 projects, `tsc -b` in up to 52 steps on 5 repositories, 12 editor sessions | 255 of 255 items same |
| `tsc -b --fast` | The same build steps | 229 of 229 steps same |
| WebAssembly | The package tests, and the test cases of TypeScript with emit against the native `tsc-rs` | **[wasm.result: not measured yet]** |

What is behind these results:

- Test cases: 17 of the 20 known differences are in the build info (`.tsbuildinfo`) of real projects:
  see [Known problems](#known-problems). In 2 runs of a very deep program Go stops with a stack
  overflow, and `tsc-rs` checks it. In 1 run a line of `--traceResolution` says that an answer comes
  from the cache. In 81 runs our lines have another order than Go's, or a trace has other words about
  cached lookups. Go's own output changes there from run to run.
- Test cases with `--fast`: 21 of the 48 known differences are the ones of the default mode. 5 are other
  counts of symbols. In the other 22 runs (8 test cases) the answer of Go depends on the number of
  checkers or on the order of the files. There, `--fast` gives an answer that Go gives with another
  number. Many of these cases are Go's own tests for this.
- Real projects: **[real.known: not measured yet]** comparisons have a known difference.
  **[real.known_info: not measured yet]** of them are the build info after an edit. The other
  **[real.known_other: not measured yet]** are a count of `--extendedDiagnostics`, a line about a file,
  or lines of a trace. **[real.skipped: not measured yet]**
- Language server: the 130 known differences are the Effect rules and refactors, which Go does not have.
- API: `tsc-rs` asks the file system of the client for a few files more than Go. An id is the number that
  the server gives to a type or a symbol.
- The recordings have 17,539 more requests for the language server and 517,064 for the API. We did not send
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

**[effect.table: not measured yet]**

**[effect.text: not measured yet]**

**Without Effect diagnostics**

| Checker | Time | Relative time | Speed vs `tsc` 7 |
| --- | ---: | --- | ---: |
| `tsc-rs --fast` | 0.95s | ██ | 11.74× |
| `bun check` | 2.10s | ████▌ | 5.32× |
| `tsrs --fast` | 2.28s | ████▉ | 4.89× |
| `tsc-rs` | 2.63s | █████▋ | 4.26× |
| `tsrs` | 3.91s | ████████▍ | 2.86× |
| `tsc` 7 | 11.18s | ████████████████████████ | baseline |

What the tools report with Effect diagnostics:

**[effect.diags: not measured yet]**

The tools for `tsc` 7 and `tsc-rs` have the same Effect rules, and the JavaScript plugin of `tsc` 6 has
other ones. 26 of the other lines are TS2790. The last one is a TS2322 in `apps/server`. `tsc` 7 at our pin
reports it too. The Effect compiler does not, because it is built on an older TypeScript.

Method: **[effect.method: not measured yet]**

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

**16 vCPUs (AMD EPYC), 32 GB, a cloud machine** (`tsc-rs` is commit `a04476180`)

| Project | `tsc` 7 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [VS Code](https://github.com/microsoft/vscode/tree/3f07e1aba32acacb8b08ae91bfdc954b580ad1fd) | 7.20 | 1.90 | **0.760** | 2.80 | 1.07 | 1.47 |
| [Sentry (frontend)](https://github.com/getsentry/sentry/tree/8294650589dbd26f230c73f4ab26b62a68aede8f) | 6.85 | 1.63 | **0.611** | 2.97 | 1.06 | 2.97 |
| [Playwright](https://github.com/microsoft/playwright/tree/d469960fdfc461e2d5795a3fa48a58a52a91ecaf) | 0.642 | 0.176 | **0.091** | 0.241 | 0.130 | 0.180 |
| [TypeORM](https://github.com/typeorm/typeorm/tree/c64a1f052fc39f6688b6b73b83d065d7147ba8bb) | 0.505 | 0.129 | **0.064** | 0.202 | 0.114 | 0.116 |
| [Excalidraw](https://github.com/excalidraw/excalidraw/tree/53973c3a423fbd75a4ce68107786b4fcb90e4968) | 0.740 | 0.187 | **0.066** | 0.274 | 0.137 | 0.211 |
| [tRPC (server package)](https://github.com/trpc/trpc/tree/d756e591a5e37ef20b8d75ecd4d736c195497289) | 0.135 | 0.037 | **0.034** | 0.053 | 0.046 | 0.079 |
| [T3 Code `apps/server`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/server) | 5.64 | 1.19 | **0.313** | 1.89 | 0.696 | 0.903 |
| [T3 Code `apps/web`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/web) | 2.44 | 0.645 | **0.331** | 0.877 | 0.713 | 0.588 |
| [T3 Code `apps/mobile`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/mobile) | 1.62 | 0.426 | **0.137** | 0.605 | 0.504 | 0.295 |
| [T3 Code `client-runtime`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/client-runtime) | 0.941 | 0.243 | **0.099** | 0.332 | 0.260 | 0.198 |
| [T3 Code `shared`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/shared) | 0.536 | 0.125 | **0.072** | 0.199 | 0.112 | 0.118 |
| **Speed, `tsc` 7 = 1** (geometric mean) | **1.0×** | **4.0×** | **8.9×** | **2.7×** | **4.7×** | **3.9×** |

`tsc-rs --fast` is the fastest tool on all 11 projects. On average (geometric mean) it needs 0.52 of the
time of `tsrs --fast`, 0.44 of the time of `bun check`, and 0.11 of the time of `tsc` 7. The default
mode of `tsc-rs` needs 0.67 of the time of the default mode of `tsrs`.

`tsrs` is another port of TypeScript 7 to Rust ([oxc-project/tsrs](https://github.com/oxc-project/tsrs), the
npm package `tsrs`). `bun check` is the type checker of [Bun](https://bun.sh).

The tools do not do the same work:

- `tsc-rs`, `tsc-rs --fast`, `tsrs`, `tsrs --fast` and `bun check` report the errors of `tsc` 7: 1 in
  Sentry (frontend) and 1 in T3 Code `apps/server`, and none in the other projects.
- `tsrs` 7.1.0-rc.5 and Bun follow TypeScript 7.1.1-rc (`tsrs --version` and `process.versions` of Bun tell
  it). That is an older version than the pin of `tsc-rs`, so the work is not exactly the same.

[docs/benchmarks/results.md](docs/benchmarks/results.md) has the CPU time and the peak memory of each
tool, the versions, the changes that we made to the configs, and the commands.

### Builds and watch mode

`tsc -b --force` builds each project again. With `tsc -w`, the time is from an edit to the next result.
Commit `**[modes.v.commit: not measured yet]**`, **[modes.v.date: not measured yet]**, **[modes.v.vcpu:
not measured yet]** vCPUs, median of **[modes.runs: not measured yet]**, in seconds:

**[modes.times: not measured yet]**

- The builds with `--fast`, against the default mode: **[modes.fast: not measured yet]**.
- In these builds `tsc-rs` gives the text, the exit code and each written file of `tsc` 7, byte for
  byte, with `--fast` too. The number of files is **[modes.files: not measured yet]**.
- `bun check -b` only checks. It writes no `.js` and no `.d.ts` files.
- The first edit of a file takes as long as a new export, also when it is a comment. `tsc` 7 and
  `tsc-rs` have no declarations of the file to compare with then, so they check all files that import
  it. The row of the comment is the time of the later edits.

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
   nothing checks the file again, as Go does. First it checks the files that one checker of Go has
   before this one.
4. A type that needs itself (a circle) can have another error where the check enters the circle. So a
   file with a circle is checked again from its last statement to its first. The order decides when that
   finds other errors, or when the check of one file finds an error of a circle in another file. Then
   the files with a circle in this part of the program are checked again, as in rule 3.
5. Some questions have the answer that the first file with this question gets. When the files do not get
   the same answer, new checkers ask in the order of Go.
6. A value that is right only for one file (because of a circle, a limit or the order) stays with the
   worker that made it. The others do not get it.
7. Sometimes the whole program is checked again, as in the default mode. This is so when a limit such as
   TS2589 decides an error, or when too many files have a sign. It is also so when the files keep too
   many values of their own, or when an output of a file changes with the order. This second check
   starts early when threads are free. All the same, such a run mostly takes longer than a run without
   `--fast`.

The aim of these rules is that the answer does not depend on which worker checks which file. The default
mode does none of this: it keeps the 4 checkers and the order of Go.

## Known problems

- **`--fast` can print a wrong error in rare programs, and it is slower in some projects.** The default
  mode does not have these problems. [The fast mode](#the-fast-mode) tells what we know.
- **Newer Effect plugins have more rules.** Ours are the ones of 0.51.1: see [Effect
  diagnostics](#effect-diagnostics).
- After an edit, the build info (`.tsbuildinfo`) of a project with `noEmit` is not the same as Go's. Go
  stores a hash of the `.d.ts` text of a file. In a project of more than 32 files, `tsc-rs` stores the
  hash of the file itself. The reason is time: the `.d.ts` text takes longer to make than the check. Go
  also notes there a few `package.json` files that only this step looks for. The errors of the next run
  are the same. **[walk.text: not measured yet]**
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
- The type of a private member has a number in its text (`C["\uFFFD#1@#secret"]`). `tsc -b` and `tsc -w`
  check more than one program in a process. There the number depends on the order of the checks, as in
  `tsc`. So it can change between runs.
- On Linux 5.9 or newer, `tsc-rs` ends before its memory is free. A small helper process gives the
  memory back to the system and then ends by itself. We measured 6 to 11 ms for tRPC, 80 to 154 ms for
  Sentry and 134 to 234 ms for VS Code. The times in our tables do not contain it. The helper starts
  only when the first process of the system or container is one that collects such processes (`systemd`,
  `init`, `tini`, `bash` and some others). Elsewhere the same work is a part of the run, which then
  takes 10 to 250 ms longer.
- `tsc-rs --version` prints the TypeScript version that it ports (7.2.0-dev.20261208.1), not the npm
  version. The compiler matches `typesVersions` against it.

In the editor, the memory grows a little in a long session. In sessions of 1,000 edits on Query core and
Hono, the language server grew by 1 to 7 MiB between edit 200 and the end. It then had 116 and 118 MiB
on Query core (Go: 219 and 221) and 163 and 164 MiB on Hono (Go: 331 and 333). We have not run longer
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
