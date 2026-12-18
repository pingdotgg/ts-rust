# Benchmark results

These are the full tables of the benchmark in [README.md](../../README.md#benchmark-real-world-apps).
Each number is the median of the timed runs of one tool on one project. Compare numbers only inside one
table: the machines are not the same.

## Machines and versions

|  | 16 vCPUs |
| --- | --- |
| Machine | 16 vCPUs (AMD EPYC), 32 GB, a cloud machine |
| Date | 2026-12-16 |
| Timed runs of each tool | 7 |
| `tsc-rs` | commit `a04476180` |
| `tsc` 7 | 7.2.0-dev.20261208.1 |
| `tsc-rs` from npm | 0.8.0 |
| `tsrs` | 7.1.0-rc.5 |
| Bun | 1.5.0-canary.1+25b69b447 |

On the machine with 16 vCPUs other machines share the hardware, so its times change more from run to
run. All tools are direct native binaries. `tsc-rs` is the release build
(`crates/ts_goport/scripts/build-release.sh`).

## Method

- One run of each tool before the timing. Its errors are counted and compared with `tsc` 7.
- Then rounds: each round runs each tool one time, and each round starts with another tool.
- Flags: `--noEmit --incremental false --pretty false`, and `--composite false` in T3 Code. Bun:
  `bun check --noEmit --no-pretty --all`. Default thread counts for all tools.
- CPU time is user and system time. Peak memory is the largest resident size that Linux reports.
- A time ends when the process ends. On Linux, a helper process gives the memory of `tsc-rs` back after that
  ([Known problems](../../README.md#known-problems)). Its work is not in the times.
- The scripts that make these tables are not in the repository yet.
  [scripts/bench-apps](../../scripts/bench-apps) measures the same projects, but without `tsrs`.

`tsrs` is another port of TypeScript 7 to Rust
([oxc-project/tsrs](https://github.com/oxc-project/tsrs)). `npm install @tsrs/linux-x64-gnu@7.1.0-rc.5`
gives the binary that we measured.

## Projects

The commits are in the links of the table in [README.md](../../README.md#benchmark-real-world-apps). We
changed some inputs, for all tools in the same way:

- Excalidraw: no `baseUrl`, because native TypeScript does not support it any more.
- TypeORM: `nodenext` module resolution.
- VS Code: the Electron types, which its postinstall adds.
- Playwright: the generated sources, which its build adds.
- T3 Code: copies of the configs without the Effect plugin. The Effect table of the README uses the
  configs as they are.

[scripts/bench-apps](../../scripts/bench-apps) prepares the projects in this way.

## 16 vCPUs

### Time in seconds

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

### CPU time in seconds

| Project | `tsc` 7 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 41.2 | 9.2 | 11.1 | 12.2 | 14.4 | 21.6 |
| Sentry (frontend) | 33.0 | 6.3 | 8.5 | 10.3 | 13.8 | 27.8 |
| Playwright | 3.6 | 0.8 | 1.0 | 0.9 | 1.5 | 1.8 |
| TypeORM | 3.0 | 0.6 | 0.8 | 0.8 | 1.0 | 1.4 |
| Excalidraw | 4.0 | 0.8 | 0.8 | 1.0 | 1.5 | 1.8 |
| tRPC (server package) | 0.8 | 0.2 | 0.2 | 0.2 | 0.2 | 0.4 |
| T3 Code `apps/server` | 25.0 | 4.3 | 4.3 | 6.4 | 8.4 | 10.0 |
| T3 Code `apps/web` | 13.3 | 2.8 | 3.1 | 3.6 | 8.9 | 5.0 |
| T3 Code `apps/mobile` | 9.5 | 1.9 | 1.9 | 2.5 | 6.9 | 3.2 |
| T3 Code `client-runtime` | 5.1 | 1.0 | 1.2 | 1.3 | 2.8 | 1.8 |
| T3 Code `shared` | 2.6 | 0.5 | 0.6 | 0.7 | 0.6 | 1.0 |

### Peak memory in MB

| Project | `tsc` 7 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 4,867 | 2,558 | 2,548 | 1,948 | 2,101 | 1,460 |
| Sentry (frontend) | 3,538 | 1,776 | 1,804 | 1,503 | 1,978 | 1,244 |
| Playwright | 652 | 349 | 314 | 339 | 435 | 294 |
| TypeORM | 481 | 238 | 239 | 235 | 254 | 200 |
| Excalidraw | 710 | 306 | 276 | 356 | 401 | 270 |
| tRPC (server package) | 196 | 107 | 107 | 125 | 120 | 135 |
| T3 Code `apps/server` | 2,946 | 1,491 | 1,167 | 1,241 | 1,473 | 901 |
| T3 Code `apps/web` | 1,840 | 990 | 878 | 852 | 1,514 | 657 |
| T3 Code `apps/mobile` | 1,419 | 731 | 556 | 631 | 1,315 | 455 |
| T3 Code `client-runtime` | 822 | 437 | 336 | 377 | 704 | 279 |
| T3 Code `shared` | 416 | 229 | 204 | 220 | 238 | 205 |

### Errors

| Project | `tsc` 7 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 0 | 0 | 0 | 0 | 0 | 0 |
| Sentry (frontend) | 1 | 1 | 1 | 1 | 1 | 1 |
| Playwright | 0 | 0 | 0 | 0 | 0 | 0 |
| TypeORM | 0 | 0 | 0 | 0 | 0 | 0 |
| Excalidraw | 0 | 0 | 0 | 0 | 0 | 0 |
| tRPC (server package) | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `apps/server` | 1 | 1 | 1 | 1 | 1 | 1 |
| T3 Code `apps/web` | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `apps/mobile` | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `client-runtime` | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `shared` | 0 | 0 | 0 | 0 | 0 | 0 |

## Builds and watch mode

16 vCPUs (AMD EPYC, family 26 model 68), 32 GB, 2026-12-17, `tsc-rs` commit `e1c74cadb`, `tsrs` 7.1.0-rc.5,
Bun 1.5.0-canary.1+25b69b447. The medians are in [README.md](../../README.md#builds-and-watch-mode).

### Fastest and slowest run in seconds

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 1.56 to 1.90 | 1.83 to 2.38 | 0.915 to 1.01 | 0.721 to 1.02 | 0.730 to 0.907 | 0.601 to 0.809 | 0.742 to 0.999 |
| `-b`, Effect | 12.55 to 13.09 | 6.29 to 9.39 | 2.99 to 4.34 | 3.60 to 3.74 | 3.88 to 4.36 | 4.12 to 4.39 | 3.74 to 3.99 |
| `-b`, T3 Code | 11.99 to 31.84 | 8.91 to 10.39 | 3.34 to 4.62 | 1.89 to 3.06 | 5.69 to 7.08 | 5.21 to 7.26 | 3.62 to 3.80 |
| `-b`, 200 small projects | 0.914 to 1.57 | 3.05 to 4.15 | 1.37 to 1.74 | 1.40 to 1.62 | 0.576 to 0.772 | 0.537 to 0.675 | 0.572 to 0.701 |
| `-w`, a new export | 9.29 to 10.06 | 2.96 to 4.10 | 1.24 to 1.48 | 1.14 to 1.60 | 2.47 to 2.80 | 1.33 to 1.37 | no `-w` |
| `-w`, a new comment | 0.128 to 8.18 | 0.143 to 4.81 | 0.049 to 1.37 | 0.056 to 1.21 | 0.028 to 0.036 | 0.462 to 0.501 | no `-w` |

### CPU time in seconds

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 18.1 | 11.7 | 5.9 | 5.3 | 6.1 | 5.5 | 9.5 |
| `-b`, Effect | 90.7 | 44.0 | 19.3 | 24.6 | 24.8 | 28.4 | 33.7 |
| `-b`, T3 Code | 188.2 | 64.3 | 27.8 | 29.3 | 38.2 | 69.4 | 45.1 |
| `-b`, 200 small projects | 9.0 | 8.6 | 3.0 | 2.9 | 4.0 | 4.1 | 6.3 |

### Peak memory in MB

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 1,057 | 709 | 455 | 447 | 403 | 477 | 734 |
| `-b`, Effect | 5,083 | 4,260 | 1,986 | 2,049 | 1,757 | 2,155 | 1,537 |
| `-b`, T3 Code | 5,996 | 5,102 | 2,444 | 2,001 | 1,880 | 2,891 | 1,618 |
| `-b`, 200 small projects | 159 | 357 | 136 | 136 | 192 | 192 | 295 |

### Method

- `-b`: `<tool> -b --force --pretty false <configs>`. One run of each tool that does not count: we
  compare its text, exit code and files with `tsc` 7. Then 3 rounds. Each round runs each tool one time
  and starts with another tool.
- TanStack Query: `packages/*/tsconfig.json`. We installed it without its install scripts. So it has
  errors, the same ones with each tool.
- Effect: `tsconfig.packages.json`. We renamed the plugin `@effect/language-service` in its configs, so
  no tool runs the Effect rules.
- T3 Code: the 5 configs without the Effect plugin, on one command line. They have no references. The tools
  write only the build info.
- The 200 small projects: a script makes them. Each one has 6 files, `composite` and at most 4
  references to others. The table [Many small projects](../../README.md#many-small-projects) is of
  another run, so its times are other ones.
- Bun: `bun check -b --force --no-pretty --all --no-script`, with a config that names the same projects.
- `tsc` 7 reports these errors: 751 in TanStack Query, 0 in Effect, 1 in T3 Code and 0 in 200 small
  projects. Bun reports 751 in TanStack Query, 0 in Effect, 1 in T3 Code and 0 in 200 small projects.
- `-w`: `<tool> -w -p apps/server/tsconfig.noeffect.json --noEmit`, one session for each tool. A script
  adds one line to `apps/server/src/config.ts`. It takes the time until the tool prints "Watching for
  file changes." and then prints nothing for one second. This second is not in the time. There are 3
  edits with a comment and 3 with an export, in turn.
- The first edit of a session takes about as long as an edit with an export, in all tools except `tsrs`. The
  median does not show this.
