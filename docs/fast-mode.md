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
  error, prints another text, or writes a `.d.ts` file with another text.
- When the two modes do not agree, the run without `--fast` is right: it has the answer of `tsc` 7 with
  the same options. Please [report](https://github.com/pingdotgg/ts-rust/issues) such a program.

## What we measured

- **Real projects.** In the 1,370 configurations of real projects that we compare, it gave an answer of
  `tsc` 7 in each run.
- **The projects of [the benchmark](../README.md#benchmark-real-world-apps).** 220 of 220 runs had the
  errors of `tsc` 7.
- **Small programs that were hard for an older build.** There are 2,692 of them, from our own tests and
  from random generators. In many of them, types refer to each other in circles over several files, or
  are very deep. Most are too small for the shared store, so in this test a switch turns it on. `--fast`
  gives an answer that `tsc` 7 does not give in 84 of them, in some or all of 12 runs each. The default
  mode does that in none. We left out 71 more, because `tsc` 7 does not end in 30 s or crashes there.
- **Random programs.** We ran 107,545 random programs with `--fast`, each one time. `--fast` gave an
  answer that `tsc` 7 never gives in 2 of them.

## What is still wrong

Each wrong answer is rare. There can be more cases that we do not know.

In code that a person could write, we know these in commit `8165fdbc5` (2026-12-18):

- **The lines below a TS2322 or TS2345 of generic types that need each other.** The error is right, but
  these lines tell another reason, for example another property.
- **JavaScript files with `checkJs`** whose functions and classes need the inferred types of each other
  in circles. An error is lost or false.
- **A type alias that gives itself to another alias**, as in
  `type Tree<T> = { items: T; next: Keys<Tree<T>> }`. An assignment to such a type can get a false
  TS2322. `tsc` 7 prints such an error only when the files have another order.
- **The order of the members of a union.** `B | A` can stand in the place of `A | B`, in a message or in
  a `.d.ts` file. The types mean the same, but the lines below an error can name another member. One
  form is a generic function that copies a value of a union type and returns the copy, as in
  `const seen = { ...state, at: Date.now() }`.
- **Functions without a written return type that return each other, in a program with `declaration`.**
  The union in the `.d.ts` file can have fewer members. For example, `--fast` writes
  `() => typeof finish` where `tsc` 7 writes `() => typeof wait | typeof finish`.

In random programs and in programs that we made to break it, we know these:

- **Random modules that re-export each other in circles** with `export *`. A TS2308, TS1362 or TS2339
  can be false or lost, and an import can be missing in an output file or stay there.
- **The text of an error is different**, and the error itself is right. It has the name of a type alias
  in place of the type, another type, two properties in another order, or other lines below the first
  line. With `--pretty`, the second place of a TS2313
  (`Circularity originates in type at this location.`) can be missing.
- **A type parameter that needs itself through `Awaited`**, as in `A extends Awaited<Map<A, A>>`. Its
  TS2313 can be lost when another file uses `Awaited`, too. `tsc` 7 also loses it when the files have
  another order.
- **Random programs with very deep types, or with many types that need each other.** An error can be
  false or lost, and an output file can be different.
- **A check that takes much longer.** Some random programs take more than 3 times as long as in the
  default mode, in some or in all runs. The slowest one takes 11 s.
- **Very dense random programs**: generic types that need each other in circles over several files.
  About 1 of 3,000 to 6,000 of them got a false error (an older commit, 2026-12-16).
- **A TS2589 for a very large type can be lost.** `tsc` 7 stops an expression after 5,000,000 type
  instantiations. With `--fast`, the work of another thread on the same types does not count. We know
  one such program, and we made it to test this limit (commit `7414ec694`, 2026-12-17).
- **An assignment that is wrong only at a great depth.** When `tsc` 7 writes the text of an error, it
  compares the types again. For very deep types it can then change a "no" into a "yes", and it does not
  report later errors of these types. `--fast` reports them. We know this only from random programs
  (commit `eaf397ac9`, 2026-12-18).
- **An import that is not needed can stay in the output.** We know one such program: it has errors, and
  two of its modules import each other with `import * as` and `import type`, one with `export =`. In
  some runs its `.cjs` file has one more `require`.

## When Go has more than one answer

For some programs, the errors of `tsc` 7 change with the value of `--checkers` or with the order of the
files. Such a program has two or more answers of `tsc` 7.

- There, `--fast` can print one answer in one run and another answer in the next run. We aim at one
  answer for all runs, but we do not always reach it.
- The answer can be another one than the answer of the default mode. In 57 of the small programs above,
  `--fast` printed an answer that `tsc` 7 gives only with another value of `--checkers`, or a mix of
  such answers. We do not count these as wrong.
- The counts of `--extendedDiagnostics` are other ones with `--fast`, and they change from run to run.

## When it works as the default mode

In these cases the checkers of the default mode do the work, and `--fast` saves no time:

- A process that can use 4 or fewer CPUs (hardware threads), as on a small CI machine. CPU affinity and
  cgroup limits count. `--checkers N` with N over 1 turns this rule off: see [Where it is
  slower](#where-it-is-slower).
- A small program: its files have fewer than 20,000 syntax nodes. That is about 5,000 lines. Declaration
  files do not count.
- A program in which one file has more than a quarter of these nodes.
- A run with `--singleThreaded`, with `--checkers 1` or with `--generateTrace`.
- In `tsc -b`, a project of fewer than 200,000 syntax nodes (about 50,000 lines), when four or more
  projects can build at the same time.
- Most runs after an edit: see the next section.
- A program with a syntax error, or with an error in its options. `tsc` does not check the types there.
- With the Effect rule `apiStabilityLeak`, or with the plugin option `skipDisabledOptimization`. Their
  results depend on what the same checker did before.

## What an edit costs

After an edit, `--fast` mostly needs the time of the default mode.

With `--incremental`, `composite`, `tsc -b` or `--watch`, `tsc` 7 often prints the declarations of a
changed file before it checks the other files. This order decides which errors it finds. So the checkers
of the default mode do this work, also with `--fast`.

We measured one edit in a file that many files import, with 16 vCPUs and an older commit (`98a1802e4`,
2026-12-16, TypeScript 7.1.0-beta). The last column shows why we do not use the store there: it is
faster, but it lost some errors.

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

We measured both modes on 1,370 configurations of 78 real projects (commit `8165fdbc5`, 2026-12-18, 16
vCPUs). A time is the fastest of 3 runs. 458 of them use the shared store. The others are too small for
it, so `--fast` is the default mode there. Of the 458, 172 take more than 10% longer with `--fast`, 75
more than 50%, and 10 more than two times as long. The largest ratio is the one of
`tanstack-table/core.decl`: 0.294 s with `--fast` and 0.111 s without it. The projects that lose the
most time are drizzle-orm, xstate, prisma, arktype and apollo-client. The sum of all is 129.7 s with
`--fast` and 126.8 s without it. In 126 of them the whole program is checked again: 74.2 s with `--fast`
and 56.4 s without it.

- **The whole program is checked again** in some projects (rule 7 [below](#how-it-works)). This is the
  usual reason. With 8 CPUs, this was so in 64 of 292 configurations (commit `d48b95c44`, 2026-12-17).
  They took 54.1 s with `--fast` and 40.8 s without it. The other 228 took 74.6 s and 94.0 s.
- **With fewer CPUs, `--fast` saves less.** The table has the sums for real projects that are large
  enough for the store, on 2026-12-17. A time is the fastest run of a mode. Compare only inside a row:
  the configurations are not the same ones.
- **With 4 or fewer CPUs, `--fast` works as the default mode,** because the store costs more than it
  saves there. Some projects are an exception: the five projects of T3 Code use many types of Effect,
  and took 22 to 32% less time with the store (commit `1c4a9634e`, 2026-12-17). For such a project, use
  `--fast --checkers 4`.
- **A build of many small projects** takes about the same time in both modes. With 200 projects of 6
  files, both are slower than `tsc` 7: see [Many small projects](../README.md#many-small-projects).

| CPUs | Configurations | With the store | Without it | More than 10% slower with it | Commit |
| ---: | ---: | ---: | ---: | ---: | --- |
| 8 | 292 | 128.7 s | 134.8 s | 102 | `d48b95c44` |
| 6 | 240 | 73.1 s | 65.1 s | 80 | `d48b95c44` |
| 4 | 314 | 138.8 s | 110.5 s | 124 | `edf09fe08`, `fcf106167` |

## CPU time and memory

These numbers are of the 11 projects of the benchmark, with 16 vCPUs. `--fast` needs 1.07 to 1.36 times
the CPU time of the default mode. Its peak memory is 0.77 to 1.01 times the one of the default mode.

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

1. The order of the threads must not decide. Sometimes Go asks which of two types is newer. A worker
   uses that order only when it made both types itself, for the file that it checks.
2. When something of another file decides, two answers are possible. `--fast` looks if both end in the
   same result. Then that is the result.
3. If not, the file has a sign: its answer can depend on other files. Then a new checker that shares
   nothing checks the file again, as Go does. First it checks the files that one checker of Go has
   before this one. In a program of 100,000 syntax nodes or more (about 25,000 lines) these can be too
   many. Then it checks only some of them. When the answer is another one then, rule 7 applies. These
   tries have a limit of work for each file. After it, the file has the sign, too.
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
   - when a limit decides: a limit of `tsc` 7 (such as TS2589), or the limit of `--fast` for one very
     large comparison
   - when a file with a sign gets another answer, and not all files before it were checked (rule 3)
   - when too many files have a sign, or keep too many values of their own
   - when an output of a file changes with the order

   This second check starts early when threads are free. All the same, such a run mostly takes longer
   than a run without `--fast`.

8. In a program with more than 16 source files, `--fast` does not look for the order in three rare
   cases: a type parameter whose constraints form a long chain, a constraint that a file needs before it
   is known, and two types of which neither contains the other. A test of them would check many files of
   large projects two times. So a wrong answer is possible there. We know no program that has one for
   this reason.

The aim of these rules is that the answer does not depend on which worker checks which file. The default
mode does none of this: it keeps the 4 checkers and the order of Go. The rules for people who change the
code are in [PORTING.md](../crates/ts_goport/PORTING.md#the-store-of---fast).
