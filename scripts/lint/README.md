# Checks of `--lint headless`

T3 Code runs its 130 type-aware rules through the lint mode of tsrs. tsc-rs has to give the same frames. 100 of the 130 rules
report nothing on T3 Code, so equal output there says nothing about them. These tools put small seed files with findings and
type errors into a real checkout of T3 Code, so that each rule has something to report.

```sh
scripts/lint/verify.py <binary>                 # all of it, 25 to 60 s. The last line is PASS or FAIL with the counts
scripts/lint/verify.py <binary> --only seeds    # only the seeds: 1 s
scripts/lint/verify.py <binary> --repeat 20     # the same bytes in each run
scripts/lint/seeds.py try <tree> <binary> <word># what a binary says about the seeds with <word> in the name
scripts/lint/cmpframes.py A ROOT_A B ROOT_B     # two outputs, by rule
scripts/lint/effect_cases.py <projects> <reference> <binary>  # the cases of Effect-TS/tsgo in lint form (its head says how)
scripts/lint/bench.py <tree> --cpus 4,8 a=<binary> b=<binary>   # wall and CPU time and peak memory, the binaries in turn
```

## The checkout

A worktree of T3 Code at 01468ea622e that nothing else uses: verify.py writes files into it and takes them out again.

```sh
git -C ~/t3code worktree add --detach ~/.cache/ts-rust-t3tsrs/t3code-seed 01468ea622e
cd ~/.cache/ts-rust-t3tsrs/t3code-seed && pnpm install --frozen-lockfile --ignore-scripts
```

Another place: `--tree DIR` or `T3CODE_SEED=DIR`. The expected output has no absolute path in it.

## Files

| File | What |
|---|---|
| `seeds/*.txt` | the seeds. The head of `seeds.py` has the format. For each rule: two or more `bad` files that report it, and an `ok` file, a near miss, that does not. `types.txt`: 45 files with type errors. `comments.txt`: comments, and a type error and a finding at one place. `programs.txt`: other options and broken configs. `edits.txt`: changes of T3 Code files whose errors show in other files |
| `expected/request.txt` | the request that Oxlint sent for T3 Code, without the root (`remap.py`) |
| `expected/<request>.txt` | the output of the reference as text (`cmpframes.py` has the format) |
| `expected/<request>.pin.txt` | files where TypeScript at our pin gives another answer (`pin.py`). For these files both answers are right. Also a file where the reference loses findings because of the order of the files |
| `expected/rules.txt` | in how many seed files each rule reports |

## Real code with mistakes

`mutate.py` answers another question: is one of us wrong when the code of T3 Code itself is not clean? A round makes 25 to 2,500 random
edits in real files (a lost `yield*`, a wrong name, swapped arguments, a deleted file, a broken tsconfig.json, ..), runs the reference
and the binary on the whole request, and asks the Go tsc about each file with other frames. Its head has the modes and the verdicts.

```sh
git -C ~/t3code worktree add --detach ~/.cache/ts-rust-t3tsrs/t3code-mut 01468ea622e   # and pnpm install, as above
export TSRS_NEW=<tsrs 7.1.0>                                          # the judge of the 7 rules that Go does not have
scripts/lint/mutate.py <binary> --rounds 20 --edits 2500              # about 60 s for each round
scripts/lint/mutate.py <binary> --mode hub --rounds 20                # 25 edits in files that many others import
scripts/lint/mutate.py --summary                                      # all rounds so far, by kind of difference
scripts/lint/mutate.py --replay <out>/cases/<name>.json <binary>      # one small case again
```

`MISSED` is the verdict that matters: the reference and Go report it and the binary does not. These differences are known and right:

| Verdict | What |
|---|---|
| `version` | TypeScript 7.1.0-beta against our pin: the order of names in "missing the following properties", TS2769 for an overload in place of TS2345, "Did you mean" |
| `newer` | `missing-effect-error`, `missing-effect-context`, `missing-layer-context`: 0.76.2 loses a finding when the check of another file comes first. 0.80.0 and tsc-rs keep it |
| `split` | errors after a circular type (TS7022, which every side reports): they depend on the files that a checker saw before. Go splits the files over four checkers as tsc-rs does, the reference does it in another way |
| `reference` | the category of TS1450, TS1261 in place of TS1149, and a few errors after a syntax error that only the reference loses |

One kind of `MISSED` came up, 2 times in 225,300 edits, and its case is a seed now (`any-unknown-in-error-context.bad3.ts`): the rules must read the
types that the check of the file has made, not ask for them again.

## The reference

The reference is the tsrs of `@effect/tsgo` 0.76.2, which T3 Code runs. It is in the checkout:
`node_modules/.pnpm/@effect+tsgo-linux-x64@0.76.2/node_modules/@effect/tsgo-linux-x64/artifacts/tsrs/7.1.0-beta.tsrs7/tsrs`
(sha256 `c3c982a30056`). After a change of a seed: `verify.py <that file> --write`, then `pin.py <tree>`. `--write` runs each request
two times and stops when the bytes differ, a `bad` seed does not report, an `ok` seed reports, or a rule seed has a type error.
Do not make the expected files from another binary. When T3 Code gets a new `@effect/tsgo` or a new commit: capture a new
request (`remap.py --capture`), change `COMMIT` in `verify.py`, and do the same.

tsrs 7.1.0 (`@effect/tsgo` 0.80.0) gives 2 + 11 + 15 other frames (captured, seeds, whole). The Go tsc with the rules of 0.76.2 at our pin
agrees with the reference on each Effect rule of this list, so these stay as they are:

| Where | tsrs 7.1.0 |
|---|---|
| `process-env-in-effect` in `SpawnWorker.test.ts` | 2 less |
| `error-payload-shadows-name` | another range |
| `catch-tag-to-catch-reason`, `timeout-catch-tag-to-timeout-or-else` | 1 more each: `f(self, ..)` calls |
| `missing-effect-error`, `missing-effect-context` in `CliTokenManager.ts` (whole) | 1 more each, as tsc-rs. The reference gives them only for the file alone |
| `no-array-delete` with a text key | none |
| TS2345, TS2739, TS2375 in 4 files | TS2769, another order of names: as our pin, so both are right |
