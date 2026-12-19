# Conformance

This page has the results of commit `8165fdbc5` against Go at the pin `37bcb0e907ba`
(`typescript@7.2.0-dev.20261208.1`).

- "Same" is: the same text, the same exit code and the same bytes in each written file.
- A "known difference" is on a list, and somebody has looked at each one.
- We ran these checks on our own machines with Linux x64. GitHub CI has fewer checks: see
  [What this does not show](#what-this-does-not-show).

| Check | What it compares with Go | Result |
| --- | --- | --- |
| Test cases and command line | 88,612 runs of `tsc`: 15,796 configurations of all test cases of TypeScript in 5 modes, the build and watch scenarios of Go, 13 languages, 18 real projects | 88,512 same, 80 with the lines in another order, 20 known differences, 0 others |
| Test cases with `--fast` | 104,431 runs with 16 threads, and again with 2 threads. A switch turns the shared store on for small programs, too | With 16 threads: 104,291 same, 111 with the lines in another order, 29 known differences, 0 others. With 2 threads: 104,292 same, 110 with the lines in another order, 29 known differences, 0 others. |
| Real projects | 78 open-source repositories, 1,370 configurations, 15,370 comparisons: check, strict, emit, `.d.ts`, incremental and `tsc -b` | 14,994 same, 35 one of Go's answers, 341 known differences, 0 others |
| Real projects with `--fast` | The same configurations, 4,104 comparisons: check, strict and `.d.ts`, several runs each | 4,104 same, 0 one of Go's answers, 0 others |
| Benchmark projects with `--fast` | The errors of 11 projects, 20 runs each | 220 of 220 runs right |
| Counts | The files, symbols, types and instantiations of `--extendedDiagnostics` on the same projects, with 1, 4 and 16 checkers | Same. In `typeorm` the number of symbols of `tsc` 7 itself changes from run to run (372,912 or 372,914). Ours was the one of 27 of 30 runs |
| Random programs | Test cases with random changes, random code and small random projects, in the default mode and with other numbers of checkers: 180,935 random programs. In 1,876 of all 288,480 programs there was nothing to compare: `tsc` 7 crashed, did not end, needed too much memory, or had more than one answer | No difference |
| Random programs with `--fast` | The same generators, other programs: 107,545 random programs: 2 wrong | 2 differ |
| Small programs that were hard for an older build | 2,692 programs: the default mode once, and `--fast` with 1, 2, 4 and 16 threads, 3 runs each | The default mode is wrong in 0, and `--fast` in 84 |
| Test suite | Go's tests and baselines (ported), and our own tests | 192,830 pass, 0 fail |
| API client tests | The tests of `packages/typescript` | 1,265 of 1,267 pass. The other 2 fail with `tsc` 7 from npm too: they need the lib files inside of the binary |
| Language server | 231,334 requests on Query core, Hono, zod and Effect, and in the editor tests of TypeScript | 230,018 same, 1,186 not judged (Go has more than one answer), 130 known differences |
| API | 189,136 requests on the same projects | 189,132 same, 4 known differences |
| Types, builds, editor | The type and symbol of each node of 5 projects, `tsc -b` in up to 52 steps on 4 repositories and one small project of our own, 12 editor sessions | 255 of 255 items same |
| `tsc -b --fast` | The same build steps. Most of these projects are small, so `--fast` works as the default mode there | 229 of 229 steps same |
| WebAssembly | The package tests, and the test cases of TypeScript with emit against the native `tsc-rs` | 20 of 20 package tests pass. All test cases are the same, but 7 print another path for a lib file |

## The known differences

- **Test cases.** There are 20:
  - 17 are in the build info (`.tsbuildinfo`) of real projects: see [Known
    problems](../README.md#known-problems). Without this shortcut (a switch for tests), all of them are
    the same as Go's.
  - In 2 runs of a very deep program Go stops with a stack overflow, and `tsc-rs` checks it.
  - In 1 run a line of `--traceResolution` says that an answer comes from the cache.
- **Lines in another order.** In 80 more runs our lines have another order than Go's, or a trace has
  other words about cached lookups. Go's own output changes there from run to run.
- **Test cases with `--fast`.** There are 29. 21 are of the kinds above. In 5 runs only the counts of
  `--extendedDiagnostics` and `--diagnostics` are other ones. In 3 runs of the test case
  `clonedTypeParameterUnionOrder.ts` the answer of Go depends on the number of checkers or on the order
  of the files. There, `--fast` gives an answer that Go gives with another number or order.
- **Real projects.** 341 comparisons have a known difference. All of them are in the build info, nearly
  all after an edit. 31 comparisons did not run. In 21 of them Go needs more than 27 GB of memory, and
  in 10 the configuration has no source file to edit.
- **Language server.** The 130 known differences are the Effect rules and refactors, which Go does not have.
- **API.** `tsc-rs` asks the file system of the client for a few files more than Go.
- **Requests that we did not send.** The recordings have 17,539 more requests for the language server
  and 517,064 for the API. Each one needs an item of an earlier answer, and that answer has none.
- **Builds.** 13 steps on Hono are "same", but their build info has the known difference of a project
  with `noEmit`. In 1 editor session, some completion lists have an import from another module: Go's
  list changes there from run to run too.
- **Small programs.** `--fast` gives an answer that `tsc` 7 does not give in 84 of them, in some or all
  of 12 runs each. The default mode does that in none. We left out 71 more, because `tsc` 7 does not end
  in 30 s or crashes there. [The fast mode](fast-mode.md#what-is-still-wrong) has the kinds.

## What this does not show

- **Timing.** `--fast` can depend on the timing of the threads. A test finds a wrong order only when it
  happens. So we run the same program many times, also with random pauses.
- **Runs that work as the default mode.** `--fast` does not use its shared store in a small program, in
  a run with a trace, and after most edits ([the list](fast-mode.md#when-it-works-as-the-default-mode)).
  Many configurations of the real projects are small. In the test cases of TypeScript and in the small
  programs, a switch turns the store on.
- **`--fast` in the servers.** The language server, the API, the type dump and the editor sessions run
  without `--fast`, because they do not have it.
- **macOS, Windows and Linux arm64.** GitHub CI runs the unit tests and Go's baselines there, but not
  the compiler test cases (about 12,700). On Windows it also compares some runs with Go's `tsc`. On
  macOS it leaves out 10 tests of the language server that do not pass there. We did not run the other
  checks of this page on these systems.
