# The fast mode

`tsc-rs --fast` checks with more threads, and all of them share one store of types. It is off by
default. This page tells what it promises, what is still wrong, when it saves time, and how it works.

```sh
npx tsc-rs -p tsconfig.json --fast
npx tsc-rs -b --fast
```

## What it promises

- **The default mode is the reference.** It does what `tsc` 7 does, step by step.
- `--fast` has one aim: the same errors and the same files in less time, and the same text on each run.
- We test this, but we have not proved it. In rare programs `--fast` prints a wrong error, loses an
  error, or prints another text.
- When the two modes do not agree, the run without `--fast` is right. Please
  [report](https://github.com/pingdotgg/ts-rust/issues) such a program.

## What we measured

- **Real projects.** We ran `--fast` on 1,370 configurations of 78 real projects, 4 times each (an older
  commit, `2a5ef8dd5`, 2026-12-16). Each run had the errors of `tsc` 7.
- **The projects of [the benchmark](../README.md#benchmark-real-world-apps).** 220 of 220 runs had the
  errors of `tsc` 7.
- **Small programs that were hard for an older build.** There are 2,141 of them, from our own tests and
  from random generators (measured with commit `9ad382833`). In many of them, types refer to each other
  in circles over several files, or are very deep. Most are too small for the shared store, so in this
  test a switch turns it on. `--fast` gives an answer that `tsc` 7 does not give in 51 of them, in some
  or all of 12 runs each. The default mode does that in 6: see [Known
  problems](../README.md#known-problems).

## What is still wrong

Each case is rare. There can be more cases that we do not know.

In code that a person could write, we know these in commit `9ad382833` (2026-12-16):

- **A loop in a `finally` block**, in a function without a written return type that another file uses.
  Correct code can get a false TS2339 or TS2367, or an error is lost.
- **Generic types that need each other in a circle**, with other type arguments on the way: for example
  `interface Repo<A, B> { table: Table<B, B>; parent?: Repo<B, A> }` and
  `interface Table<A, B> { makeRepo(): Repo<A, A> }`. TS2345 or TS2322 can be false or lost, and a type
  in a `.d.ts` file can be another one.
- **A parameter with a binding pattern and a default value**, as in
  `function f({ p, title } = options ?? {})`. An error about a name of the pattern can be lost or false,
  or its text shows another type.
- **A variable without a written type that a loop assigns**, as in
  `let x; do { x = maybe() ? pick(1, x) : {}; } while (maybe());`. Its type can be `number | {}` where
  `tsc` 7 has `{}`. Then an error has another text, or there is an error more or less.
- **Fragments (`<>..</>`) in a project with its own fragment factory** (`jsxFragmentFactory`). When the
  factory is not in scope, the TS2879 can be lost.
- **JavaScript files with `checkJs`** whose functions and classes need the inferred types of each other
  in circles. An error is lost or false.
- **A tuple type alias whose elements need an interface that extends this alias.** TS4110 can be lost,
  or TS2430 shows another type.
- **Memory for `export *`.** When two modules behind an `export *` have the same name, each thread makes
  its own table of the exports. A test with 200 modules and 1,000 files that import them needs 925 MB
  with `--fast`, 85 MB without it and 172 MB with `tsc` 7.

In random programs and in programs that we made to break it, we know these:

- **Random modules that re-export each other in circles** with `export *`. A TS2308, TS1362 or TS2339
  can be false or lost.
- **The text of an error is different**, and the error itself is right. It has the name of a type alias
  in place of the type, two properties in another order, or other lines below the first line. In one of
  these programs an error of the next line was lost too.
- **A chain of 9 or more types in which each type is larger than the one before**, when the code names
  the last type first. An example is
  `type Step<N, Path> = { next: N extends 12 ? End : Step<Next[N], [...Path, N]> }`. A TS2322 can be
  lost, or correct code gets a false TS2571.
- **Random programs with very deep types, or with many types that need each other.** An error can be
  false or lost, and an output file can be different.
- **A check that takes much longer.** Some random programs take more than 3 times as long as in the
  default mode, in some or in all runs. The slowest one takes more than 30 s.
- **Very dense random programs**: generic types that need each other in circles over several files.
  About 1 of 3,000 to 6,000 of them got a false error (an older commit, 2026-12-16).

## When Go has more than one answer

The errors of `tsc` 7 can change with the value of `--checkers` or with the order of the files. There,
`--fast` prints one of Go's answers, and the default mode can print another one.

- We aim at the same text on each run of `--fast`, but in a few of these programs it can still change.
- Some files are checked again (see [How it works](#how-it-works)). In a program of 100,000 syntax nodes
  or more (about 25,000 lines), such a file gets an answer of `tsc` 7 with 16 or more checkers. With
  `--checkers N` it gets the answer of N checkers.
- The counts of `--extendedDiagnostics` are other ones with `--fast`, and they change from run to run.

## When it works as the default mode

In these cases the checkers of the default mode do the work, and `--fast` saves no time:

- A small program: its files have fewer than 20,000 syntax nodes. That is about 5,000 lines. Declaration
  files do not count.
- A program in which one file has more than a quarter of these nodes.
- A run with `--singleThreaded`, with `--checkers 1` or with `--generateTrace`.
- In `tsc -b`, a project of fewer than 200,000 syntax nodes (about 50,000 lines), when four or more
  projects can build at the same time.
- Most runs after an edit: see the next section.
- With the Effect rule `apiStabilityLeak`, or with the plugin option `skipDisabledOptimization`. Their
  results depend on what the same checker did before.

## What an edit costs

After an edit, `--fast` mostly needs the time of the default mode.

With `--incremental`, `composite`, `tsc -b` or `--watch`, `tsc` 7 often prints the declarations of a
changed file before it checks the other files. This order decides which errors it finds. So the checkers
of the default mode do this work, also with `--fast`.

We measured one edit in a file that many files import, with 16 vCPUs and an older commit (`98a1802e4`,
2026-12-16). The last column shows why we do not use the store there: it is faster, but it lost some
errors.

| Project | `--fast`, after the edit | The same with the shared store |
| --- | ---: | ---: |
| VS Code | 2.41 s | 1.01 s |
| Sentry | 2.14 s | 0.77 s |
| T3 Code `apps/web` | 0.92 s | 0.33 s |

`--fast` saves time in these runs:

- the first run, and each full build
- a run without an edit
- a run after an edit with `noEmit`, in a program of more than 32 files, when at most 32 files import
  the changed file. Files that import it through other files count, too.

## Where it is slower

We measured both modes on 1,370 configurations of 78 real projects (an older commit, `162a8c517`,
2026-12-16, 16 vCPUs). `--fast` is slower in about 1 of 10 of them, and 60 of these are in xstate,
Prisma, Drizzle ORM, TanStack Router and zod. The sum of all is 261 s with `--fast` and 278 s without
it. The two sums are close, because about two thirds of the configurations are small, and `--fast` works
as the default mode there.

The usual reason is that files are checked again: see the rules below. A build of many small projects
also takes the same time or longer: see [Builds and watch mode](../README.md#builds-and-watch-mode).

## CPU time and memory

These numbers are of the 11 projects of the benchmark, with 16 vCPUs. `--fast` needs 0.97 to 1.34 times
the CPU time of the default mode. Its peak memory is 0.76 to 1.02 times the one of the default mode.

## Details

- `GOPORT_FAST=1` does the same as `--fast`.
- `--fast` is an option of the command line only. `--help` does not show it. `tsconfig.json` and
  response files cannot have it, and `--Fast` is an error. With `tsc -b`, `-b` must come first, as in
  Go.
- It also works with emit, `--incremental`, `--composite`, `--watch` and the Effect rules.
- The language server, the API and the WebAssembly module do not have it.
- It starts one worker (a thread that checks files) for each hardware thread that the process can use,
  at most 16. CPU affinity and cgroup limits count. A small program gets fewer workers. With
  `--checkers N` it starts N.

## How it works

`tsc` 7 starts 4 checkers and gives each one its files before the check starts. Each checker makes its
own copy of the types that it needs. So more checkers repeat more work.

`--fast` has one store of types for all threads. Each thread is a worker: it takes the next file when it
is ready. Most types, signatures and relations are computed one time and published, and each other
worker reads them without a lock. When two workers compute the same value at the same time, one result
stays and the other one is dropped.

The difficult part is the order. Some answers of Go depend on what was checked before: which of two
types is newer, or where a circle of types starts. In `tsc` 7 the order of a checker is always the same.
With one store and many threads the order changes from run to run. So `--fast` has these rules:

1. The order of the threads never decides. Sometimes Go asks which of two types is newer. A worker uses
   that order only when it made both types itself, for the file that it checks.
2. When something of another file decides, two answers are possible. `--fast` looks if both end in the
   same result. Then that is the result.
3. If not, the file has a sign: its answer can depend on other files. Then a new checker that shares
   nothing checks the file again, as Go does. First it checks the files that one checker of Go has
   before this one.
4. A type that needs itself (a circle) can have another error where the check enters the circle. So a
   file with a circle is checked again from its last statement to its first. When that finds other
   errors, the order decides. Then the files with a circle in this part of the program are checked
   again, as in rule 3. The same is true when the check of one file finds an error of a circle in
   another file.
5. Some questions have the answer that the first file with this question gets. When the files do not get
   the same answer, new checkers ask in the order of Go.
6. A value that is right only for one file (because of a circle, a limit or the order) stays with the
   worker that made it. The others do not get it.
7. Sometimes the whole program is checked again, as in the default mode:
   - when a limit such as TS2589 decides an error
   - when too many files have a sign, or keep too many values of their own
   - when an output of a file changes with the order

   This second check starts early when threads are free. All the same, such a run mostly takes longer
   than a run without `--fast`.

The aim of these rules is that the answer does not depend on which worker checks which file. The default
mode does none of this: it keeps the 4 checkers and the order of Go. The rules for people who change the
code are in [PORTING.md](../crates/ts_goport/PORTING.md#the-store-of---fast).
