# Benchmark results

These are the full tables of the benchmark in [README.md](../../README.md#benchmark-real-world-apps).
Each number is the median of the timed runs of one tool on one project. Compare numbers only inside one
table: the machines are not the same.

## Machines and versions

|  | 16 vCPUs | Quiet machine |
| --- | --- | --- |
| Machine | 16 vCPUs (AMD EPYC), 32 GB, a cloud machine | 6 cores, 12 threads (AMD EPYC 4245P), a machine with no other work |
| Date | 2026-12-16 | 2026-12-15 |
| Timed runs of each tool | 7 | 7 |
| `tsc-rs` | commit `9422afea8` | commit `9422afea8` |
| `tsc` 7 | 7.1.0-beta | 7.1.0-beta |
| `tsc-rs` from npm | 0.8.0 | 0.8.0 |
| `tsrs` | 7.1.0-rc.5 | 7.1.0-rc.5 |
| Bun | 1.5.0-canary.1+cf142b07c | 1.5.0-canary.1+07641907c |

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

### CPU time in seconds

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 51.0 | 22.0 | 25.8 | 8.8 | 10.3 | 11.3 | 12.2 | 19.0 |
| Sentry (frontend) | 49.0 | 19.5 | 33.5 | 7.3 | 8.2 | 9.8 | 12.1 | 25.4 |
| Playwright | 4.9 | 1.7 | 2.6 | 0.8 | 0.9 | 1.0 | 1.3 | 1.8 |
| TypeORM | 4.3 | 1.7 | 2.0 | 0.7 | 1.0 | 0.9 | 1.0 | 1.6 |
| Excalidraw | 9.1 | 2.9 | 6.1 | 0.9 | 1.0 | 1.1 | 1.5 | 1.9 |
| tRPC (server package) | 1.1 | 0.4 | 0.4 | 0.2 | 0.2 | 0.2 | 0.2 | 0.5 |
| T3 Code `apps/server` | 39.7 | 13.0 | 20.7 | 5.2 | 4.8 | 6.5 | 8.3 | 9.5 |
| T3 Code `apps/web` | 21.2 | 7.1 | 16.6 | 3.2 | 3.5 | 3.9 | 8.1 | 5.3 |
| T3 Code `apps/mobile` | 14.7 | 5.1 | 13.6 | 2.3 | 2.2 | 2.6 | 6.5 | 3.5 |
| T3 Code `client-runtime` | 9.5 | 2.8 | 6.9 | 1.2 | 1.7 | 1.4 | 3.1 | 2.1 |
| T3 Code `shared` | 3.5 | 1.1 | 1.4 | 0.5 | 0.5 | 0.5 | 0.7 | 1.1 |

### Peak memory in MB

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 6,299 | 5,681 | 6,479 | 2,587 | 2,542 | 1,940 | 2,102 | 1,465 |
| Sentry (frontend) | 4,878 | 3,785 | 5,438 | 1,825 | 1,655 | 1,502 | 1,968 | 1,242 |
| Playwright | 792 | 727 | 1,096 | 338 | 296 | 334 | 426 | 291 |
| TypeORM | 681 | 524 | 649 | 244 | 236 | 231 | 251 | 198 |
| Excalidraw | 1,489 | 633 | 965 | 319 | 281 | 351 | 398 | 268 |
| tRPC (server package) | 231 | 216 | 207 | 107 | 105 | 121 | 118 | 134 |
| T3 Code `apps/server` | 4,594 | 3,747 | 5,083 | 1,507 | 1,153 | 1,236 | 1,470 | 901 |
| T3 Code `apps/web` | 2,615 | 2,094 | 4,065 | 1,020 | 794 | 845 | 1,524 | 655 |
| T3 Code `apps/mobile` | 1,866 | 1,568 | 3,492 | 750 | 559 | 627 | 1,326 | 454 |
| T3 Code `client-runtime` | 1,249 | 967 | 1,885 | 452 | 344 | 372 | 701 | 276 |
| T3 Code `shared` | 616 | 503 | 553 | 231 | 204 | 216 | 235 | 200 |

### Errors

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 10 | 10 | 10 | 10 | 10 | 0 | 0 | 0 |
| Sentry (frontend) | 2 | 2 | 2 | 2 | 2 | 1 | 1 | 1 |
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

`tsc-rs` is commit `9422afea8`. The columns of `tsc` 7 and `tsc-rs` 0.8.0 are from a run on another
machine of the same type, some hours before. The times of `tsrs` and Bun in the two runs differ by less
than 3%.

### Time in seconds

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

### CPU time in seconds

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 34.0 | 15.1 | 23.1 | 7.1 | 9.5 | 9.0 | 13.3 | 16.6 |
| Sentry (frontend) | 34.0 | 13.6 | 26.7 | 5.1 | 6.8 | 7.2 | 12.5 | 25.3 |
| Playwright | 3.3 | 1.3 | 2.5 | 0.6 | 0.6 | 0.8 | 1.3 | 1.4 |
| TypeORM | 2.8 | 1.1 | 1.6 | 0.5 | 0.7 | 0.6 | 0.9 | 1.2 |
| Excalidraw | 5.8 | 2.1 | 6.0 | 0.7 | 0.8 | 0.9 | 1.5 | 1.6 |
| tRPC (server package) | 0.7 | 0.3 | 0.3 | 0.2 | 0.2 | 0.2 | 0.2 | 0.3 |
| T3 Code `apps/server` | 28.8 | 8.8 | 16.2 | 3.8 | 3.8 | 5.1 | 8.6 | 8.1 |
| T3 Code `apps/web` | 14.5 | 5.3 | 14.2 | 2.5 | 1.9 | 3.1 | 8.0 | 4.1 |
| T3 Code `apps/mobile` | 10.2 | 3.6 | 11.4 | 1.7 | 1.2 | 2.0 | 6.4 | 2.7 |
| T3 Code `client-runtime` | 5.9 | 2.1 | 6.8 | 1.0 | 0.7 | 1.2 | 3.5 | 1.6 |
| T3 Code `shared` | 2.3 | 0.8 | 1.2 | 0.4 | 0.3 | 0.4 | 0.5 | 0.9 |

### Peak memory in MB

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 6,357 | 5,745 | 6,334 | 2,607 | 2,572 | 1,935 | 2,052 | 1,384 |
| Sentry (frontend) | 5,241 | 3,803 | 4,994 | 1,844 | 1,678 | 1,487 | 1,856 | 1,208 |
| Playwright | 782 | 725 | 1,011 | 349 | 303 | 330 | 397 | 281 |
| TypeORM | 675 | 522 | 609 | 252 | 251 | 227 | 235 | 192 |
| Excalidraw | 1,524 | 632 | 854 | 331 | 296 | 347 | 369 | 254 |
| tRPC (server package) | 221 | 212 | 206 | 117 | 115 | 111 | 108 | 128 |
| T3 Code `apps/server` | 4,546 | 3,755 | 4,554 | 1,519 | 1,173 | 1,224 | 1,409 | 868 |
| T3 Code `apps/web` | 2,592 | 2,090 | 3,404 | 1,036 | 762 | 836 | 1,303 | 627 |
| T3 Code `apps/mobile` | 1,878 | 1,564 | 2,809 | 764 | 528 | 619 | 1,144 | 438 |
| T3 Code `client-runtime` | 1,249 | 967 | 1,715 | 466 | 307 | 368 | 655 | 265 |
| T3 Code `shared` | 606 | 501 | 553 | 243 | 210 | 214 | 231 | 193 |

### Errors

| Project | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` 0.8.0 `--fast` | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| VS Code | 10 | 10 | 10 | 10 | 10 | 0 | 0 | 0 |
| Sentry (frontend) | 2 | 2 | 2 | 2 | 2 | 1 | 1 | 1 |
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

16 vCPUs (AMD EPYC, family 26 model 2), 32 GB, 2026-12-16, `tsc-rs` commit `9422afea8`, `tsrs` 7.1.0-rc.5,
Bun 1.5.0-canary.1+cf142b07c. The medians are in [README.md](../../README.md#builds-and-watch-mode).

### Fastest and slowest run in seconds

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 1.62 to 1.78 | 1.40 to 1.53 | 0.512 to 0.620 | 0.619 to 0.687 | 0.529 to 0.550 | 0.423 to 0.448 | 0.517 to 0.542 |
| `-b`, Effect | 12.23 to 14.58 | 5.75 to 6.29 | 2.58 to 2.81 | 3.12 to 3.49 | 3.21 to 3.57 | 3.24 to 3.65 | 3.04 to 3.20 |
| `-b`, T3 Code | 14.17 to 14.85 | 4.62 to 5.14 | 1.80 to 2.08 | 0.963 to 1.05 | 2.55 to 2.88 | 2.17 to 2.71 | 1.69 to 1.77 |
| `-w`, a new export | 13.57 to 14.53 | 2.65 to 2.91 | 1.15 to 1.23 | 0.286 to 0.307 | 2.19 to 2.33 | 1.11 to 1.20 | no `-w` |
| `-w`, a new comment | 0.108 to 0.108 | 0.091 to 0.091 | 0.048 to 0.048 | 0.042 to 0.042 | 0.025 to 0.025 | 0.395 to 0.395 | no `-w` |

### CPU time in seconds

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 19.2 | 8.2 | 4.2 | 5.1 | 4.7 | 4.2 | not measured |
| `-b`, Effect | 87.5 | 35.3 | 16.8 | 22.1 | 20.7 | 22.3 | not measured |
| `-b`, T3 Code | 100.6 | 33.5 | 14.4 | 13.2 | 17.0 | 28.1 | not measured |

### Peak memory in MB

|  | `tsc` 7 | `tsc-rs` 0.8.0 | `tsc-rs` | `tsc-rs --fast` | `tsrs` | `tsrs --fast` | `bun check -b` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `-b`, TanStack Query | 1,494 | 708 | 444 | 515 | 403 | 460 | 749 |
| `-b`, Effect | 6,285 | 4,001 | 2,060 | 2,360 | 1,776 | 2,139 | 1,564 |
| `-b`, T3 Code | 8,123 | 5,191 | 2,448 | 1,976 | 1,877 | 2,857 | 1,620 |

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
- Bun: `bun check -b --force --no-pretty --all --no-script`, with a config that names the same projects.
- `tsc` 7 reports these errors: 751 in TanStack Query, 0 in Effect and 1 in T3 Code. Bun reports 751 in
  TanStack Query, 0 in Effect and 1 in T3 Code.
- `-w`: `<tool> -w -p apps/server/tsconfig.noeffect.json --noEmit`, one session for each tool. A script
  adds one line to `apps/server/src/config.ts`. It takes the time until the tool prints "Watching for
  file changes." and then prints nothing for one second. This second is not in the time. There are 7
  edits with a comment and 7 with an export, in turn.
- The first edit of a session takes about as long as an edit with an export, in all tools except `tsrs`. The
  median does not show this.
