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

## What actually is this?

ts-rust is a direct port of Microsoft's native TypeScript compiler, which is written in Go
([microsoft/TypeScript](https://github.com/microsoft/TypeScript), formerly
[typescript-go](https://github.com/microsoft/typescript-go)). It keeps Go's algorithms and behavior and
has the same command line (`tsc`), language server and API. Two things are different: the form of the
data in memory, and there are more caches ([Development](#development)). On this page, "Go" and "`tsc`
7" are that native compiler.

## Install

```sh
npm install -D tsc-rs
npx tsc-rs -p tsconfig.json
```

**With pnpm 11 or newer**, allow the install script of the package in `pnpm-workspace.yaml`. Without
this, `pnpm add` and `pnpm install` end with an error (`ERR_PNPM_IGNORED_BUILDS`):

```yaml
allowBuilds:
  tsc-rs: true
```

npm 12 and bun do not run the script. `tsc-rs` works without it, and starts about 20 ms slower. The
[page of the package](npm/tsc-rs-readme.md#use) tells how to allow it.

`tsc-rs` takes the same options as `tsc`. The npm package is `tsc-rs` so that it does not clash with the
`typescript` package. To use it in the place of `typescript`, install
[@tsc-rs/typescript](npm/typescript-readme.md) under that name. It has the command `tsc`, the JS API of
TypeScript 7, and what the TypeScript 7 extension of VS Code needs:

```sh
npm install -D typescript@npm:@tsc-rs/typescript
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
[Effect-TS/tsgo](https://github.com/Effect-TS/tsgo) 0.76.2. It has 156 rules, and `tsc-rs` has 143 of them:
[the missing 13](docs/effect-diagnostics.md#missing-rules). The language server also has the editor
features: hover (with the Layer summary), inlay hints, quick fixes, document symbols, completions,
refactors and the auto-import style. The quick fixes are the ones of 0.51.1. The lightbulb, the quick
fix menu and the editor's Refactor menu show the Effect refactors.

The API stability rules read the `@stability` JSDoc tags of Effect 4.
`unstableApiUsage` (TS377136) and `experimentalApiUsage` (TS377135) report each use of an
`unstable` or `experimental` API, as warnings by default. `allowedUnstableApis` and
`allowedExperimentalApis` in the plugin entry allow a module (`effect/cli`) or one export
(`effect/cli/Command#make`). `apiStabilityLeak` (TS377137, off by default) is for library
maintainers. So a project on `effect@4` gets TS377136 warnings for its unstable imports, as with
effect-tsgo. See [the Effect diagnostics doc](docs/effect-diagnostics.md#api-stability-rules).

## The lint of T3 Code

`tsc-rs --lint headless` is the type-aware part of [Oxlint](https://oxc.rs): it reads a request on stdin
and writes the findings to stdout, as `tsgolint` and `tsrs` do. It has the rules that
[T3 Code](https://github.com/pingdotgg/t3code) turns on: 7 typed rules and 123 Effect rules. A request with
another rule or with rule options ends with an error. It sends no fixes. See
[scripts/lint](scripts/lint/README.md) for the checks against `tsrs`.

## Status

tsc-rs follows TypeScript 7.2.0-dev.20261208.1. That is 7.1.1-rc and 17 more changes. T3 Code checks
with 7.1.0-beta and its editor uses 7.1.1-rc.

`typescript@7.2.0-dev.20261208.1` is the commit
[`37bcb0e907ba`](https://github.com/microsoft/TypeScript/commit/37bcb0e907ba5311a7f012e9d105a3fbe6da7922)
of microsoft/TypeScript (2026-12-08).

To compare, use `typescript@7.2.0-dev.20261208.1`, not 7.0.x or `@typescript/native-preview`. A
difference that this build also shows is behavior of `tsc` 7. It goes away when the port moves to a
newer commit. [UPSTREAM.md](UPSTREAM.md) has the commits of this port and of the earlier releases.

This page describes the source in this repository. The releases up to 0.8.0 have the old core: they are
slower and larger, and their `--fast` works in another way. The tables below show 0.8.0 as a tool of its
own.

- **Same results.** On our test sets, the default mode of `tsc-rs` gives the same bytes as `tsc`
  7.2.0-dev.20261208.1. This is so for the text, the exit code, the emitted files and the counts of
  `--extendedDiagnostics`. The language server and the API give Go's answers.
  [Conformance](#conformance) has the results, and [Known problems](#known-problems) has the exceptions.
- **Faster.** On 11 projects and a quiet machine with 6 cores, the default mode is 3.7 times as fast as
  `tsc` 7, and `--fast` is 6.7 times as fast (geometric mean). On a cloud machine with 16 vCPUs,
  `--fast` was 8.8, 9.6 and 10.0 times as fast in three runs of commit `4d6c5b57f`: the times change
  much there. See [the benchmark](#benchmark-real-world-apps). This is not so for `tsc -b` with many
  small projects: with 200 of them `tsc` 7 is faster than `tsc-rs`, and `tsrs` is faster than both. See
  [Many small projects](#many-small-projects).
- **Less memory.** On these projects, with 16 vCPUs, the peak memory of the default mode is 45% to 59%
  of the peak of `tsc` 7.
- **Smaller.** `tsc` for Linux x64 has 12.2 MB. The one of `typescript@7.2.0-dev.20261208.1` has 26.7 MB.
  See [Size](#size).

## The fast mode

`tsc-rs --fast` checks with more threads, and all of them share one store of types. It is off by default.

```sh
npx tsc-rs -p tsconfig.json --fast
npx tsc-rs -b --fast
```

- **Use it for the full check of a large project.** With 16 vCPUs, VS Code needs 1.38 s with `--fast`
  and 3.44 s without it.
- **It saves no time with 4 or fewer CPUs, in a small project, and in most runs after an edit.** It
  works as the default mode there. With 4 CPUs, `--fast --checkers 4` turns the shared store on.
- **The default mode is the reference.** `--fast` has one aim: the same errors and the same files. We
  test this, but we have not proved it. In rare programs it prints a wrong error, loses one, or writes
  another text into an error or a `.d.ts` file. When the two modes do not agree, use the run without
  `--fast`: it has the answer of `tsc` 7 with the same options. Please
  [report](https://github.com/pingdotgg/ts-rust/issues) such a program.
- **For some programs `tsc` 7 has more than one answer**: it changes with `--checkers`, or with the
  order of the files. There `--fast` can print another one than the default mode, and another one in the
  next run ([details](docs/fast-mode.md#when-go-has-more-than-one-answer)).

`tsc` 7 has 4 checkers, and each one makes its own copy of the types that it needs. With `--fast`, most
types are computed one time for all threads. When an answer can depend on the order of the threads, the
file is checked again in an order of Go.

[docs/fast-mode.md](docs/fast-mode.md) tells [what is still
wrong](docs/fast-mode.md#what-is-still-wrong), [when it saves no
time](docs/fast-mode.md#when-it-works-as-the-default-mode), [where it is
slower](docs/fast-mode.md#where-it-is-slower) and [how it works](docs/fast-mode.md#how-it-works).

## Other options for speed

They are off by default, too.

- **`--checkers N`** (Go's option; the default is 4) sets the number of checkers of the default mode.
  The output is the same as Go's with the same `N`. Each checker makes its own types, so more checkers
  need more CPU time and more memory. Go's own output can change with `N`.
- **`GOPORT_FAST_NEVER_ORDER=1`** checks some intersection types in a faster order. In 0.8.0 it helped
  the test project of mongodb, which has very large ones. The counts of `--extendedDiagnostics` are then
  lower than Go's. Diagnostics and emit stay the same as Go's, except near the TS2589 limit (5,000,000
  type instantiations): there, a TS2589 that Go reports can go away.

**When you come from 0.8.0:**

- `--fast` does not turn on `GOPORT_FAST_NEVER_ORDER` any more. So a project that this switch makes
  faster can be slower with the new `--fast`. Set the variable too.
- `GOPORT_LAZY_MEMBERS` and `GOPORT_FAST_STEAL` do nothing now.
- `GOPORT_FAST=1` does not change the language server and the API server any more.

## Size

The size of the file `tsc` (`tsc.exe`) in the npm package of each platform, in bytes. Linux x64: commit
`4d6c5b57f`. macOS arm64, macOS x64, Linux arm64, Windows arm64 and Windows x64: commit `b96ce551d`.

| Platform | `tsc` 7 (Go) | `tsc-rs` | Share |
| --- | ---: | ---: | ---: |
| Linux x64 | 26,718,368 | 12,190,176 | 45.6% |
| Linux arm64 | 25,100,448 | 11,331,480 | 45.1% |
| macOS arm64 | 26,222,930 | 11,729,352 | 44.7% |
| macOS x64 | 27,692,288 | 12,783,896 | 46.2% |
| Windows x64 | 27,131,192 | 12,456,448 | 45.9% |
| Windows arm64 | 25,227,576 | 11,766,784 | 46.6% |

- The lib files (`lib.*.d.ts`) are not in these numbers. They are separate files in both packages.
- Go's `tsc` has the messages of 13 languages inside. `tsc-rs` reads them from files next to it
  (`loc`, 1,157,470 bytes). With these files, the share on Linux x64 is 50.0%.
- On the disk, `tsc-rs` takes about 22 MB on Linux x64, and `typescript` 7 takes 35 MB. The lib files
  and the JS API are in both. `@tsc-rs/typescript` takes about 39 MB with npm, because npm makes two
  copies of its platform package. With pnpm and bun it takes the same as `tsc-rs`.
- Packed with `gzip -9`, `tsc` for Linux x64 has 6,340,284 bytes, and Go's has 10,454,244 (60.6%).
- The WebAssembly module has 2.3 MB, 0.99 MB with gzip and 0.86 MB with brotli. The one of
  Go, which upstream calls experimental, has 53.6 MB (13.4 and 9.7). It has the language server and
  the messages of all languages too, and ours does not. Our own module before the new core had
  5.1 MB (1.79 with brotli).

Why it is smaller than our old core:

- One heap with one set of table code replaces many generic copies, and a handle to an object has 4 bytes.
- Code that seldom runs is built for size, and the standard library is built with the compiler.
- The binary has no second copy of the parsed lib files.

## Conformance

We compare commit `4d6c5b57f` with `typescript@7.2.0-dev.20261208.1`. "Same" means: the same text, the
same exit code and the same bytes in each written file.

| What we compare | Default mode | `--fast` |
| --- | --- | --- |
| All test cases of TypeScript, builds, watch mode, 13 languages | 88,612 runs: 20 known differences, 0 others | 104,431 runs with 16 threads and again with 2: 29 and 29 known differences, 0 and 0 others |
| 1,370 configurations of 78 open-source projects | 15,370 comparisons: 341 known differences, 0 others | 4,104 comparisons: 0 known differences, 0 others |
| The 11 projects of the benchmark | The counts of `--extendedDiagnostics`: same | 220 of 220 runs right |
| Random programs | 180,935 random programs: no difference | 107,545 random programs: 2 wrong |
| Language server and API | 420,470 requests: 134 known differences, 1,186 not judged (Go has more than one answer), 0 others | they do not have it |
| The tests of Go and our own tests | 192,830 pass, 0 fail | |

[docs/conformance.md](docs/conformance.md) has each check, the known differences, and what these checks
do not show. All of them ran on Linux x64.

## Benchmark: T3 Code

Full type check of [T3 Code](https://github.com/pingdotgg/t3code) at
[`cd41c4ad`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c),
with and without Effect diagnostics. Each time is the **sum of the medians** for `apps/server`,
`apps/web`, `apps/mobile`, `packages/client-runtime` and `packages/shared`. Lower is faster. Bar
length is in proportion to time.

**With Effect diagnostics**

| Checker | Time | Relative time | Speed vs `tsc` 7 |
| --- | ---: | --- | ---: |
| `tsc-rs --fast` | 3.23s | ▏ | 18.16× |
| `tsc-rs` | 6.40s | ▍ | 9.15× |
| `tsc-rs` 0.8.0 `--fast` | 11.40s | ▋ | 5.14× |
| `tsc-rs` 0.8.0 | 16.17s | ▉ | 3.62× |
| `tsc` 7 (Effect) | 58.58s | ███ | baseline |
| `bun check` + `effect-tsgo` | 99.54s | █████▎ | 0.59× |
| `tsc` 6 (Effect plugin) | 459.64s | ████████████████████████ | 0.13× |

`tsc-rs --fast` is 18.2 times as fast as `tsc` 7 with the Effect patch, and the default mode 9.2 times.
`bun check` has no Effect diagnostics, so `effect-tsgo diagnostics` runs after it. Its time is in the
row.

**Without Effect diagnostics**

| Checker | Time | Relative time | Speed vs `tsc` 7 |
| --- | ---: | --- | ---: |
| `tsc-rs --fast` | 1.46s | █▋ | 14.63× |
| `bun check` | 3.31s | ███▊ | 6.43× |
| `tsrs --fast` | 3.49s | ████ | 6.09× |
| `tsc-rs` | 4.28s | ████▉ | 4.97× |
| `tsrs` | 6.24s | ███████ | 3.41× |
| `tsc-rs` 0.8.0 `--fast` | 9.82s | ███████████ | 2.17× |
| `tsc-rs` 0.8.0 | 12.16s | █████████████▊ | 1.75× |
| `tsc` 7 | 21.30s | ████████████████████████ | baseline |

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

- `tsc` 7 (Effect) and `tsc-rs` have the same Effect rules. The JavaScript plugin of `tsc` 6 has other ones.
- `tsc-rs` has 27 other lines: 26 TS2790, and one TS2322 in `apps/server`.
  `typescript@7.2.0-dev.20261208.1` reports the TS2322 too. `tsc` 7 (Effect) does not: it is
  `@effect/tsgo` 0.51.1, which is built on TypeScript 7.0.2.

Method: `tsc-rs` is commit `4d6c5b57f`. 2026-12-18, 16 vCPUs (AMD EPYC 9555P 64-Core Processor), 32 GB.
Each tool runs in turn, and a time is the median of 5 runs (3 for `tsc` 6). The flags are
`--noEmit --incremental false --composite false`, with default thread counts. `@effect/tsgo` 0.51.1
gives the patched `tsc` 7 (TypeScript 7.0.2, not our pin). `tsc` 6 is 6.0.3 with
`@effect/language-service` 0.87.4, on Node 26.13.1 with 16 GB of heap. Bun is 1.5.0-canary.1+086e1593d.
The table without Effect is from the benchmark below, and its configs have no Effect plugin.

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

**16 vCPUs (AMD EPYC), 32 GB, a cloud machine** (`tsc-rs` is commit `4d6c5b57f`)

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [VS Code](https://github.com/microsoft/vscode/tree/3f07e1aba32acacb8b08ae91bfdc954b580ad1fd) | 16.10 | 10.72 | 4.96 | 3.44 | **1.38** | 5.31 | 1.73 | 2.93 |
| [Sentry (frontend)](https://github.com/getsentry/sentry/tree/8294650589dbd26f230c73f4ab26b62a68aede8f) | 10.54 | 8.22 | 4.44 | 2.29 | **0.884** | 3.79 | 1.51 | 4.66 |
| [Playwright](https://github.com/microsoft/playwright/tree/d469960fdfc461e2d5795a3fa48a58a52a91ecaf) | 1.36 | 0.795 | 0.524 | 0.305 | **0.164** | 0.435 | 0.251 | 0.372 |
| [TypeORM](https://github.com/typeorm/typeorm/tree/c64a1f052fc39f6688b6b73b83d065d7147ba8bb) | 0.778 | 0.502 | 0.308 | 0.183 | **0.099** | 0.262 | 0.163 | 0.181 |
| [Excalidraw](https://github.com/excalidraw/excalidraw/tree/53973c3a423fbd75a4ce68107786b4fcb90e4968) | 1.13 | 0.896 | 0.739 | 0.242 | **0.097** | 0.363 | 0.207 | 0.324 |
| [tRPC (server package)](https://github.com/trpc/trpc/tree/d756e591a5e37ef20b8d75ecd4d736c195497289) | 0.214 | 0.123 | 0.118 | **0.053** | **0.053** | 0.078 | 0.067 | 0.129 |
| [T3 Code `apps/server`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/server) | 13.20 | 7.02 | 4.98 | 2.36 | **0.696** | 3.39 | 1.22 | 1.47 |
| [T3 Code `apps/web`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/web) | 4.09 | 2.66 | 2.30 | 0.971 | **0.389** | 1.47 | 1.09 | 0.957 |
| [T3 Code `apps/mobile`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/mobile) | 2.13 | 1.28 | 1.45 | 0.535 | **0.186** | 0.754 | 0.723 | 0.450 |
| [T3 Code `client-runtime`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/client-runtime) | 1.28 | 0.768 | 0.758 | 0.290 | **0.127** | 0.454 | 0.345 | 0.274 |
| [T3 Code `shared`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/shared) | 0.594 | 0.424 | 0.332 | 0.122 | **0.058** | 0.176 | 0.120 | 0.157 |
| **Speed, `tsc` 7 = 1** (geometric mean) | **1.0×** | **1.6×** | **2.1×** | **4.5×** | **10.0×** | **3.0×** | **5.1×** | **3.9×** |

`tsc-rs --fast` is the fastest tool on 10 of the 11 projects. Faster there: `tsc-rs` on tRPC (server
package). On average (geometric mean) it needs 0.51 of the time of `tsrs --fast`, 0.39 of the time of
`bun check`, and 0.10 of the time of `tsc` 7. The default mode of `tsc-rs` needs 0.67 of the time of the
default mode of `tsrs`.

<details>
<summary><strong>6 cores, 12 threads (AMD EPYC 4245P), a machine with no other work</strong></summary>

`tsc-rs` is commit `4d6c5b57f`.

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [VS Code](https://github.com/microsoft/vscode/tree/3f07e1aba32acacb8b08ae91bfdc954b580ad1fd) | 4.89 | 3.65 | 2.56 | 1.48 | **0.865** | 2.05 | 1.17 | 1.44 |
| [Sentry (frontend)](https://github.com/getsentry/sentry/tree/8294650589dbd26f230c73f4ab26b62a68aede8f) | 5.00 | 4.10 | 2.90 | 1.27 | **0.638** | 2.03 | 1.13 | 2.80 |
| [Playwright](https://github.com/microsoft/playwright/tree/d469960fdfc461e2d5795a3fa48a58a52a91ecaf) | 0.469 | 0.345 | 0.260 | 0.143 | **0.083** | 0.188 | 0.131 | 0.158 |
| [TypeORM](https://github.com/typeorm/typeorm/tree/c64a1f052fc39f6688b6b73b83d065d7147ba8bb) | 0.385 | 0.274 | 0.205 | 0.107 | **0.070** | 0.166 | 0.113 | 0.115 |
| [Excalidraw](https://github.com/excalidraw/excalidraw/tree/53973c3a423fbd75a4ce68107786b4fcb90e4968) | 0.582 | 0.560 | 0.566 | 0.157 | **0.079** | 0.229 | 0.143 | 0.193 |
| [tRPC (server package)](https://github.com/trpc/trpc/tree/d756e591a5e37ef20b8d75ecd4d736c195497289) | 0.112 | 0.071 | 0.073 | 0.035 | **0.034** | 0.045 | 0.038 | 0.068 |
| [T3 Code `apps/server`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/server) | 4.31 | 2.45 | 2.19 | 0.967 | **0.391** | 1.47 | 0.780 | 0.802 |
| [T3 Code `apps/web`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/web) | 1.87 | 1.37 | 1.40 | 0.529 | **0.254** | 0.736 | 0.727 | 0.489 |
| [T3 Code `apps/mobile`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/apps/mobile) | 1.26 | 0.872 | 1.05 | 0.358 | **0.165** | 0.490 | 0.563 | 0.297 |
| [T3 Code `client-runtime`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/client-runtime) | 0.781 | 0.518 | 0.641 | 0.212 | **0.105** | 0.293 | 0.323 | 0.214 |
| [T3 Code `shared`](https://github.com/pingdotgg/t3code/tree/cd41c4ada0c70cc2eec95ecd7266f3dab010c58c/packages/shared) | 0.372 | 0.244 | 0.237 | 0.091 | **0.047** | 0.124 | 0.089 | 0.105 |
| **Speed, `tsc` 7 = 1** (geometric mean) | **1.0×** | **1.4×** | **1.5×** | **3.7×** | **6.7×** | **2.6×** | **3.5×** | **3.2×** |

`tsc-rs --fast` is the fastest tool on all 11 projects. On average (geometric mean) it needs 0.52 of the
time of `tsrs --fast`, 0.47 of the time of `bun check`, and 0.15 of the time of `tsc` 7. The default
mode of `tsc-rs` needs 0.71 of the time of the default mode of `tsrs`.

</details>

`tsrs` is another port of TypeScript 7 to Rust ([oxc-project/tsrs](https://github.com/oxc-project/tsrs), the
npm package `tsrs`). `bun check` is the type checker of [Bun](https://bun.sh).

The tools do not do the same work:

- `tsc-rs`, `tsc-rs --fast`, `tsrs`, `tsrs --fast` and `bun check` report the errors of `tsc` 7: 1 in
  Sentry (frontend) and 1 in T3 Code `apps/server`, and none in the other projects. `tsc-rs` 0.8.0 and
  `tsc-rs` 0.8.0 `--fast` report other errors. In VS Code they report 10, and `tsc` 7 reports 0. In
  Sentry (frontend) they report 2, and `tsc` 7 reports 1.
- `tsrs` 7.1.0 and Bun follow TypeScript 7.1.1-rc (`tsrs --version` and `process.versions` of Bun tell
  it). That is an older version than the pin of `tsc-rs`, so the work is not exactly the same.
- `tsc-rs` 0.8.0 has the old core and the pin of 2026-10-08.

[docs/benchmarks/results.md](docs/benchmarks/results.md) has the CPU time and the peak memory of each
tool, the versions, the changes that we made to the configs, and the commands.

### Builds and watch mode

`tsc -b --force` builds each project again. With `tsc -w`, the time is from an edit to the next result.
Commit `4d6c5b57f`, 2026-12-18, 16 vCPUs, median of 7, in seconds:

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, [TanStack Query](https://github.com/TanStack/query/tree/6a85e7fcc91f1502a9180b47033bab60c2cc4559), 28 projects | 1.70 | 1.99 | 0.771 | 0.696 | 0.722 | **0.618** | 0.683 |
| `-b`, [Effect](https://github.com/Effect-TS/effect/tree/6a4c7095b8fa6e34465b08fabd220cdad589c3c2), 53 projects | 11.54 | 7.96 | **3.51** | 4.10 | 4.43 | 4.75 | 4.05 |
| `-b`, T3 Code, the 5 projects above | 12.88 | 7.67 | 2.50 | **1.29** | 3.98 | 3.45 | 2.15 |
| `-w`, T3 Code `apps/server`, a new export in a file that about 200 files import | 8.81 | 4.06 | **1.68** | 1.77 | 3.40 | 1.93 | no `-w` |
| `-w`, the same file, a new comment | 0.133 | 0.122 | 0.066 | 0.073 | **0.039** | 0.612 | no `-w` |

- The builds with `--fast`, against the default mode: 10% less time in TanStack Query, 17% more time in
  Effect, 49% less time in T3 Code and about the same time in 200 small projects.
- In these builds `tsc-rs` gives the text, the exit code and each written file of `tsc` 7, byte for
  byte, with `--fast` too. The number of files is 1,638 in TanStack Query, 6,021 in Effect, 5 in T3 Code
  and 5,000 in 200 small projects.
- `bun check -b` only checks. It writes no `.js` and no `.d.ts` files.
- The first edit of a file takes as long as a new export, also when it is a comment. `tsc` 7 and
  `tsc-rs` have no declarations of the file to compare with then, so they check all files that import
  it. The row of the comment is the time of the later edits.

[docs/benchmarks/results.md](docs/benchmarks/results.md#builds-and-watch-mode) tells how we measured this.

### Many small projects

`tsc -b` after `tsc -b --clean`, and each project is small. Commit `4d6c5b57f`, 2026-12-18, 16 vCPUs,
median of 9 runs, in milliseconds:

|  | `tsc` 7 | `tsc-rs` | `tsc-rs --fast` | `tsc-rs` 0.8.0 | `tsrs` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, 60 folders of 4 projects | 211 | 256 | 266 | 599 | **144** | 302 |
| `-b`, 200 projects of 6 files | 971 | 1794 | 1691 | 3231 | 649 | **535** |
| `-b`, 10 projects of 80 files | 282 | 153 | 167 | 306 | 200 | **125** |

- **200 projects of 6 files:** `tsc` 7 is faster than `tsc-rs`, with and without `--fast`, and `tsrs` is
  faster than both.
- **60 folders of 4 projects:** `tsrs` is the fastest that writes files, then `tsc` 7, then `tsc-rs`.
- **10 projects of 80 files:** `tsc-rs` is the fastest that writes files.
- `bun check -b` only checks and writes no files. The times change by 20% and more from run to run: most
  of the work is on the disk.

## Known problems

With `--fast`:

- **It can print a wrong error in rare programs, and it is slower in some projects.** The default mode
  does not have these problems. [What is still wrong](docs/fast-mode.md#what-is-still-wrong) has the
  cases that we know, and [Where it is slower](docs/fast-mode.md#where-it-is-slower) has the times.

With and without `--fast`:

- **13 rules of effect-tsgo 0.76.2 are missing**, and the Effect quick fixes are the ones of 0.51.1: see
  [Effect diagnostics](#effect-diagnostics).
- **The build info after an edit is not the one of `tsc` 7** in a project with `incremental` and
  `noEmit` and more than 32 source files. This is so after an edit that changes the declarations of a
  file with importers. `tsc` 7 stores a hash of the `.d.ts` text for each file that imports it. `tsc-rs`
  stores the hash of the file itself, because the `.d.ts` text takes longer to make than the check. The
  errors are the same, but after a file is deleted `tsc` 7 can print an old error that a run without
  build info does not have. The file is right for the next run of `tsc-rs` and of `tsc`.
  `GOPORT_DTS_WALK_FALLBACK=0` turns this off.
- **`tsc -b` with many small projects takes longer than with `tsc` 7**: with 200 projects 1794 ms, and
  971 ms with `tsc` 7. `tsrs` takes 649 ms. See [Many small projects](#many-small-projects). One thread
  makes all programs and writes their files.
- **`tsc -b` without a project reference.** When one project imports the output of another project and
  has no reference to it, the two can build at the same time. Then the time decides if `tsc` reads the
  old or the new output, so its result changes between runs. `tsc-rs` writes the outputs of a project
  together when the project ends. So it can read old or missing output where `tsc` reads new output, or
  the reverse. Mostly only hashes in the `.tsbuildinfo` are different. Sometimes there is an error, such
  as TS2305, TS2307 or TS2322. Add the reference to fix it.
- **Source files that a program reaches in two ways**, through `node_modules` and through a direct
  import, as in some monorepos. `tsc-rs` can write output for more of these files than `tsc` does, and
  report TS6059 (file is not under `rootDir`) for them. The result of `tsc` changes between runs there.
  `tsc-rs` gives the same result in each run (the one of TypeScript 6).
- **The type of a private member has a number in its text** (`C["\uFFFD#1@#secret"]`). In `tsc -b` and
  `tsc -w` the number depends on the order of the checks, as in `tsc`. So it can change between runs.
- **A program can use at most 32 GiB for its types and syntax trees.** Then `tsc-rs` ends with an error
  and exit code 2. `tsc` 7 has no such limit.
- **For a few rare inputs `tsc` 7 ends with a panic, and `tsc-rs` has an answer.** An example is the import
  `"./a https://example.com/?x/y"`: `tsc-rs` reports that it does not find this module.
  [The list](crates/ts_goport/PORTING.md#where-go-stops-and-the-port-goes-on) has the inputs that we know.
- **The language server and the API do all requests on one thread**, and only parts of the work use
  more. `tsc` 7 can answer several requests at the same time. When two API sessions share one language
  server, a client must not wait for an answer of one session before it answers a callback of the other
  one: it waits without an end. [The limits](crates/ts_goport/PORTING.md#not-ported) are in the rules
  for the port.
- **On macOS, the file watcher gets no event for a folder whose name has another case than on the
  disk**, as after `cd ~/code` for `~/Code`. So `tsc -w` can miss each change there. Go into the folder
  with its right name.
- **On Linux, `tsc-rs` ends before its memory is free.** A small helper process gives the memory back
  and then ends by itself, so you can see it for a moment. The times in our tables do not contain this
  work.
- **`tsc-rs --version` prints the TypeScript version** that it ports (7.2.0-dev.20261208.1), not the npm
  version. The compiler matches `typesVersions` against it.
- **In the editor, a type that never ends can block the language server for minutes.** `tsc` 7 stops
  with a stack overflow after about 14 seconds for our test program. `tsc-rs` took more than 240 seconds
  until its stack overflow, because its stack holds more levels.
- **In the editor, the memory grows a little in a long session.** In sessions of 1,000 edits on Query
  core and Hono, the language server grew by 1 to 7 MiB between edit 200 and the end. It then had 115
  MiB on Query core (Go: 204 and 221) and 158 and 161 MiB on Hono (Go: 287 and 299). We have not run
  longer sessions with this core.

## Development

`crates/ts_goport` is the compiler. It has five parts crates in `crates/ts_goport/parts`:
`goport_core` (everything below the language service), `goport_util` and `goport_lsproto`. Their
files stay in `crates/ts_goport/src`. The fourth, `goport_cell`, is the kernel: the heap of the
nodes, symbols and types, the allocator, the shared containers, and all `unsafe` code of the compiler. The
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
tests need a checkout of [microsoft/TypeScript](https://github.com/microsoft/TypeScript) at the commit of
[UPSTREAM.md](UPSTREAM.md):
`TS_GO_REPO=/path/to/TypeScript/tsc ./scripts/run-cargo-capped.sh test -p ts_goport --test go_baselines`.

- Port rules: [crates/ts_goport/PORTING.md](crates/ts_goport/PORTING.md)
- Measurement and gate scripts: [scripts/goport](scripts/goport/README.md)
- npm packages and releases: [npm/README.md](npm/README.md)
- Typechecker work rules: [AGENTS.md](AGENTS.md), the
  [accountability rules](docs/typechecker-accountability.md) and the
  [saved state](docs/typechecker-state/current.json)
- How the project started: [docs/history.md](docs/history.md)

### The release build

`crates/ts_goport/scripts/build-release.sh` builds the `tsc` that we ship. Its header has the steps.

- It builds the compiler two times. The first build counts what runs in a training on 8 projects. The
  training has checks (the default mode, one thread and `--fast`), emits, `tsc -b`, a watch run and 4
  editor sessions. The second build uses these counts: hot functions are built for speed, all others for
  size. On Linux it counts one more time in between.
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
