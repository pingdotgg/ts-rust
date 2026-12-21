# Benchmark results

These are the full tables of the benchmark in [README.md](../../README.md#benchmark-real-world-apps).
Each number is the median of the timed runs of one tool on one project. Compare numbers only inside one
table: the machines are not the same.

## Machines and versions

|  | 16 vCPUs | Quiet machine |
| --- | --- | --- |
| Machine | 16 vCPUs (AMD EPYC), 32 GB, a cloud machine | 6 cores, 12 threads (AMD EPYC 4245P), a machine with no other work |
| Date | 2026-12-18 | 2026-12-18 |
| Timed runs of each tool | 7 | 9 |
| `tsc-rs` | commit `4d6c5b57f` | commit `4d6c5b57f` |
| `tsc` 7 | 7.2.0-dev.20261208.1 | 7.2.0-dev.20261208.1 |
| `tsc-rs` from npm | 0.8.0 | 0.8.0 |
| `tsrs` | 7.1.0 | 7.1.0 |
| Bun | 1.5.0-canary.1+086e1593d | 1.5.0-canary.1+086e1593d |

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
([oxc-project/tsrs](https://github.com/oxc-project/tsrs)). `npm install @tsrs/linux-x64-gnu@7.1.0` gives
the binary that we measured.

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

### CPU time in seconds

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 112.5 | 53.6 | 53.6 | 15.1 | 18.2 | 20.9 | 23.6 | 42.2 |
| Sentry (frontend) | 50.4 | 28.9 | 49.1 | 9.5 | 12.2 | 14.0 | 20.6 | 44.3 |
| Playwright | 8.7 | 3.4 | 5.4 | 1.4 | 1.6 | 1.7 | 2.3 | 3.6 |
| TypeORM | 4.5 | 2.1 | 3.0 | 0.9 | 1.2 | 1.1 | 1.5 | 2.3 |
| Excalidraw | 5.9 | 3.6 | 9.4 | 1.0 | 1.3 | 1.4 | 2.3 | 2.9 |
| tRPC (server package) | 1.2 | 0.5 | 0.5 | 0.2 | 0.3 | 0.3 | 0.3 | 0.6 |
| T3 Code `apps/server` | 62.7 | 23.9 | 39.8 | 8.1 | 8.7 | 10.9 | 15.6 | 17.6 |
| T3 Code `apps/web` | 23.7 | 10.8 | 27.9 | 4.2 | 4.9 | 5.9 | 14.1 | 8.5 |
| T3 Code `apps/mobile` | 12.2 | 5.8 | 18.1 | 2.4 | 2.5 | 3.1 | 9.7 | 4.7 |
| T3 Code `client-runtime` | 7.0 | 3.2 | 8.4 | 1.2 | 1.6 | 1.7 | 3.8 | 2.4 |
| T3 Code `shared` | 2.7 | 1.4 | 1.5 | 0.5 | 0.5 | 0.6 | 0.7 | 1.3 |

### Peak memory in MB

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 4,953 | 5,682 | 6,486 | 2,562 | 2,573 | 1,930 | 2,088 | 1,457 |
| Sentry (frontend) | 3,571 | 3,807 | 5,450 | 1,771 | 1,688 | 1,490 | 1,962 | 1,241 |
| Playwright | 629 | 727 | 1,097 | 346 | 317 | 334 | 425 | 287 |
| TypeORM | 484 | 524 | 648 | 238 | 241 | 230 | 247 | 198 |
| Excalidraw | 686 | 634 | 965 | 306 | 282 | 350 | 396 | 268 |
| tRPC (server package) | 183 | 216 | 208 | 107 | 108 | 120 | 116 | 134 |
| T3 Code `apps/server` | 2,862 | 3,757 | 5,098 | 1,472 | 1,187 | 1,234 | 1,456 | 890 |
| T3 Code `apps/web` | 1,864 | 2,094 | 4,067 | 991 | 821 | 845 | 1,515 | 650 |
| T3 Code `apps/mobile` | 1,414 | 1,569 | 3,494 | 730 | 560 | 624 | 1,297 | 448 |
| T3 Code `client-runtime` | 818 | 967 | 1,885 | 437 | 341 | 372 | 694 | 275 |
| T3 Code `shared` | 409 | 504 | 554 | 228 | 206 | 215 | 232 | 199 |

### Errors

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 0 | 10 | 10 | 0 | 0 | 0 | 0 | 0 |
| Sentry (frontend) | 1 | 2 | 2 | 1 | 1 | 1 | 1 | 1 |
| Playwright | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| TypeORM | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Excalidraw | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| tRPC (server package) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `apps/server` | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| T3 Code `apps/web` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `apps/mobile` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `client-runtime` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `shared` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

## Quiet machine

`tsc-rs` is commit `4d6c5b57f`.

### Time in seconds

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

### CPU time in seconds

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 26.6 | 15.1 | 23.0 | 6.9 | 9.7 | 9.0 | 13.3 | 16.5 |
| Sentry (frontend) | 23.4 | 13.5 | 26.5 | 5.0 | 7.1 | 7.2 | 12.4 | 25.1 |
| Playwright | 2.5 | 1.3 | 2.5 | 0.6 | 0.8 | 0.8 | 1.3 | 1.4 |
| TypeORM | 2.2 | 1.1 | 1.6 | 0.5 | 0.7 | 0.6 | 0.9 | 1.2 |
| Excalidraw | 3.0 | 2.1 | 5.9 | 0.7 | 0.8 | 0.9 | 1.5 | 1.6 |
| tRPC (server package) | 0.6 | 0.3 | 0.3 | 0.2 | 0.2 | 0.2 | 0.2 | 0.3 |
| T3 Code `apps/server` | 17.8 | 8.7 | 16.1 | 3.5 | 4.4 | 5.1 | 8.5 | 8.1 |
| T3 Code `apps/web` | 10.1 | 5.2 | 14.1 | 2.4 | 2.7 | 3.1 | 7.9 | 4.0 |
| T3 Code `apps/mobile` | 6.9 | 3.6 | 11.3 | 1.6 | 1.8 | 2.0 | 6.3 | 2.6 |
| T3 Code `client-runtime` | 4.1 | 2.1 | 6.7 | 0.9 | 1.1 | 1.2 | 3.5 | 1.5 |
| T3 Code `shared` | 1.7 | 0.8 | 1.1 | 0.4 | 0.4 | 0.4 | 0.5 | 0.9 |

### Peak memory in MB

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 4,929 | 5,746 | 6,334 | 2,575 | 2,602 | 1,927 | 2,049 | 1,392 |
| Sentry (frontend) | 3,500 | 3,805 | 4,996 | 1,788 | 1,713 | 1,484 | 1,852 | 1,207 |
| Playwright | 648 | 727 | 1,011 | 358 | 331 | 330 | 395 | 280 |
| TypeORM | 485 | 522 | 607 | 248 | 255 | 227 | 235 | 191 |
| Excalidraw | 706 | 632 | 854 | 319 | 297 | 347 | 370 | 254 |
| tRPC (server package) | 187 | 214 | 206 | 117 | 122 | 110 | 108 | 128 |
| T3 Code `apps/server` | 2,838 | 3,755 | 4,554 | 1,481 | 1,219 | 1,221 | 1,399 | 876 |
| T3 Code `apps/web` | 1,829 | 2,088 | 3,404 | 1,005 | 832 | 839 | 1,301 | 629 |
| T3 Code `apps/mobile` | 1,420 | 1,562 | 2,810 | 745 | 595 | 617 | 1,141 | 439 |
| T3 Code `client-runtime` | 814 | 963 | 1,715 | 449 | 356 | 368 | 654 | 265 |
| T3 Code `shared` | 409 | 501 | 552 | 239 | 221 | 212 | 231 | 193 |

### Errors

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 0 | 10 | 10 | 0 | 0 | 0 | 0 | 0 |
| Sentry (frontend) | 1 | 2 | 2 | 1 | 1 | 1 | 1 | 1 |
| Playwright | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| TypeORM | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Excalidraw | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| tRPC (server package) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `apps/server` | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| T3 Code `apps/web` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `apps/mobile` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `client-runtime` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| T3 Code `shared` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

## Builds and watch mode

16 vCPUs (AMD EPYC 9575F 64-Core Processor, family 26 model 2), 32 GB, 2026-12-18, `tsc-rs` commit
`4d6c5b57f`, `tsrs` 7.1.0, Bun 1.5.0-canary.1+086e1593d. The medians are in
[README.md](../../README.md#builds-and-watch-mode).

### Fastest and slowest run in seconds

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 1.62 to 2.10 | 1.77 to 3.14 | 0.686 to 0.948 | 0.649 to 1.21 | 0.643 to 0.968 | 0.518 to 0.664 | 0.604 to 0.796 |
| `-b`, Effect | 10.32 to 14.65 | 6.87 to 10.67 | 3.05 to 4.00 | 3.43 to 5.34 | 3.99 to 5.35 | 3.85 to 5.74 | 3.78 to 4.79 |
| `-b`, T3 Code | 10.74 to 14.66 | 6.04 to 12.73 | 2.17 to 2.85 | 1.08 to 1.54 | 3.09 to 4.47 | 2.92 to 4.41 | 1.92 to 2.37 |
| `-b`, 200 small projects | 0.902 to 1.25 | 2.80 to 3.52 | 1.16 to 1.66 | 1.22 to 1.59 | 0.526 to 0.879 | 0.555 to 0.676 | 0.327 to 0.450 |
| `-w`, a new export | 8.29 to 11.18 | 3.72 to 4.25 | 1.59 to 1.77 | 1.69 to 1.83 | 3.29 to 3.56 | 1.85 to 1.98 | no `-w` |
| `-w`, a new comment | 0.120 to 10.50 | 0.103 to 4.31 | 0.056 to 1.50 | 0.065 to 1.76 | 0.035 to 0.045 | 0.587 to 0.652 | no `-w` |

### CPU time in seconds

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 18.3 | 11.1 | 4.7 | 4.7 | 6.0 | 5.3 | 8.6 |
| `-b`, Effect | 80.7 | 49.9 | 21.1 | 26.0 | 27.7 | 30.4 | 33.7 |
| `-b`, T3 Code | 100.5 | 52.8 | 18.4 | 17.0 | 25.4 | 44.3 | 25.2 |
| `-b`, 200 small projects | 9.2 | 8.3 | 2.7 | 2.6 | 4.7 | 4.7 | 4.3 |

### Peak memory in MB

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 1,071 | 716 | 443 | 440 | 405 | 465 | 721 |
| `-b`, Effect | 4,663 | 4,020 | 1,996 | 2,105 | 1,685 | 2,165 | 1,517 |
| `-b`, T3 Code | 5,912 | 5,230 | 2,387 | 2,021 | 1,903 | 2,950 | 1,592 |
| `-b`, 200 small projects | 153 | 357 | 136 | 136 | 190 | 197 | 253 |

### Method

- `-b`: `<tool> -b --force --pretty false <configs>`. One run of each tool that does not count: we
  compare its text, exit code and files with `tsc` 7. Then 7 rounds. Each round runs each tool one time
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
  file changes." and then prints nothing for one second. This second is not in the time. There are 7
  edits with a comment and 7 with an export, in turn.
- The first edit of a session takes about as long as an edit with an export, in all tools except `tsrs`. The
  median does not show this.
