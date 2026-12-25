# tsc-rs as the `typescript` package in T3 Code

**T3 Code has changed since this test. Do not follow the steps of October 2026 today.** The first section tells the
state of 2026-12-16. The other sections are a record of October.

## State of 2026-12-16

We read the files of T3 Code `main` (`a542d9c372d8`). We did not run tsc-rs with this version.

- T3 Code needs `@effect/tsgo` 0.76.2. `vp run check` starts `effect-tsgo vp check`. The hook for staged files
  (`scripts/lint-staged.ts`) and the check of changed files (`scripts/check-changed.ts`) start `effect-tsgo` too.
  Without the package all three fail.
- The type check is a part of `vp check` (Vite+ 1.9.0). It uses `tsrs` 7.1.0-beta.tsrs7, a port of TypeScript
  7.1.0-beta.
- The editor uses `tsrs` 7.1.0-rc.2, a port of TypeScript 7.1.1-rc (`.vscode/tsdk`).
- tsc-rs follows TypeScript 7.2.0-dev.20261208.1. That is 7.1.1-rc and 17 more changes. So its errors can be other
  ones than the errors of the check of T3 Code.
- The Effect rules of T3 Code are lint rules now (`effecttsgo/*` in `vite.config.ts`). `tsconfig.effect.json` has
  `"diagnostics": false` for the plugin. So tsc-rs reports no Effect rule there, until somebody removes this line.
- The Effect rules of tsc-rs were the ones of 0.51.1 then. Since 2026-12-25 tsc-rs has `--lint headless` and all rules that
  T3 Code turns on ([scripts/lint](../scripts/lint/README.md)).

To try tsc-rs there, add `tsc-rs` as a package of its own, and run `tsc-rs -p <config>` beside `vp check`. That changes
no other package. It needs `tsc-rs: true` in `allowBuilds` of `pnpm-workspace.yaml`
([why](../npm/tsc-rs-readme.md#use)).

## The package

`@tsc-rs/typescript` ([npm/typescript-readme.md](../npm/typescript-readme.md)) is Go's `typescript` package with the
binary of tsc-rs. It has the same files (`bin/tsc.js`, `lib/tsc.js`, `lib/getExePath.js`, `lib/version.cjs`, `dist`,
`enums`, `schemas`, `vendor`) and the same `exports`.

- Its optional dependencies install the platform package `@tsc-rs/<os>-<arch>` under two names:
  `@tsc-rs/typescript-<os>-<arch>` and `@typescript/typescript-<os>-<arch>`.
- Go's `getExePath.js` and the VS Code extension for TypeScript 7 (`resolveTsdkPathToExe`) look for one of these names.
  The stable extension 1.0.2 looks for the second one. Builds after November 9, 2026 look for the first one. tsc-rs 0.8.0
  and older have only the second one.
- So `"typescript": "npm:@tsc-rs/typescript@<v>"` works on the command line and in VS Code
  (`js/ts.tsdk.path: node_modules/typescript/lib`). VS Code starts the binary with `--lsp --stdio`, and takes the version
  from `package.json`.
- `require("typescript").version` is the TypeScript version that `tsc` reports: 7.2.0-dev.20261208.1, and 7.1.0-dev up to
  tsc-rs 0.8.0.

## The change of October 2026

T3 Code checked its types with tsc-rs at that time. For VS Code it still installed `typescript` 7.0.2 and `@effect/tsgo`
0.51.1. Its `prepare` ran `effect-tsgo patch`, which writes a new `lib/tsc` into `@typescript/typescript-<platform>`. With
the global virtual store of pnpm, all projects on the machine share this file. `@tsc-rs/typescript` replaced both packages.
We checked it on 2026-10-21 against T3 Code main 9179178fd (state notes `e2e-dev21-2026-10-21` and
`final-bench-2026-10-21`).

The steps, for the T3 Code of that day:

- `pnpm-workspace.yaml`:
  - Catalog: `typescript: npm:@tsc-rs/typescript@<v>`. Remove the entry `@effect/tsgo`.
  - `allowBuilds`: `"@tsc-rs/typescript": true` in place of `tsc-rs`. Its postinstall makes `tsc` start without Node. It
    writes only its own `bin/tsc.js`.
  - `peerDependencyRules.allowAny`: add `typescript`.
  - `minimumReleaseAgeExclude`: remove `tsc-rs`. `"@tsc-rs/*"` stays.
- Root `package.json`: `prepare` is `vp config --no-agent`, without `effect-tsgo patch`. Remove the devDependencies
  `@effect/tsgo` and `tsc-rs`.
- The scripts and the Vite+ tasks that check types: `tsc --noEmit` in place of `tsc-rs --noEmit`.
- Docs (`docs/operations/development.md`, AGENTS.md): `typescript` is the drop-in of tsc-rs.
- `.pnpmfile.cjs`: a `readPackage` hook sets the `typescript` peer range of vite-plus-core to `*`. Without it, pnpm gave
  one copy of vite-plus the `typescript@6.0.3` of apps/marketing. Then every test job failed with two copies of vitest
  (T3 Code CI on #23023).
- `.vscode/settings.json`: no change.

The npm version (0.8.x) is not in the `typescript` peer ranges of other packages. So pnpm gives these peers (msw, one copy
of vite-plus-core) the `typescript@6.0.3` of apps/marketing. npm stops with ERESOLVE, unless `package.json` has
`"overrides": { "typescript": "$typescript" }`. T3 Code gives `vite` another name in the same way.

The result with a local pack of 0.8.0-dev.21:

- `vp i` works, also with `enableGlobalVirtualStore`. No lifecycle script writes outside of its own package.
- `vp run typecheck`: 32 of 32. `npx tsc --noEmit -p apps/server` runs the binary of tsc-rs, with the output of tsc-rs
  0.7.0. knip and lint pass.
- VS Code 1.139.1 with the extension for TypeScript 7 starts the server of tsc-rs. It shows the same 62 Effect diagnostics
  as the command line. The extension asks one time to allow a tsdk of the workspace, as before.

## Effect editor features

We measured this on 2026-10-21. `tsc-rs --lsp` gives the same answers as effect-tsgo 0.51.1 for:

- the Effect diagnostics (the command line gives the same bytes on apps/server and apps/web)
- quick fixes: the fixes of the rules, and the comments that turn a rule off
- all 21 refactors (kind `refactor.rewrite.effect.<name>`, in the answer to `initialize`)
- completions: the `Effect.` snippets
- hover: the type parameters of an Effect, `yield*`, and the links to the Layer graph
- document symbols: Layers, Services, Errors and Schemas
- inlay hints, and the auto-import style (`namespaceImportPackages`)

The differences came from the TypeScript version (7.0.2 against 7.1.0-dev), not from Effect.

`@effect/tsgo` also has parts outside of the language server. tsc-rs does not have them:

- the commands `effect-tsgo diagnostics`, `setup` and `config`
- the `schema.json` for the plugin options in tsconfig.json
- the presets for Oxlint

In October T3 Code used none of them. Now its lint runs through `effect-tsgo`.

## Incremental runs

With `incremental: true`, a run after an edit of an exported type was slower than a cold run. For `config.ts` of apps/server,
which about 200 files import, it took 1.45 times as long with 0.7.0. Go wants to know if the change spreads. So it
prints the `.d.ts` text of each file that imports the changed one (`collectFilesAffectedBy`). At that time it took one file
after the other, and tsc-rs did the same.

With `noEmit`, Go checks all these files again in any case. So tsc-rs now skips this walk in a `noEmit` program of more than
32 files. It also skips the `.d.ts` text of the changed file itself, when three things are true:

- At most 32 files import it.
- None of these files changes the global scope.
- The emit that is still to do stays the one of Go.

The details are in `crates/ts_goport/PORTING.md` (`skips_dts_walk`). `GOPORT_DTS_WALK_FALLBACK=0` brings Go's walk back.

The errors are the same, with one exception: after a file is deleted, Go can print an old error that a run without build info
does not have, and tsc-rs does not print it. The build info has the version of a file where Go has a hash of its `.d.ts` text.

The setup of T3 Code, 5 runs, time after an edit / time of a cold run, 0.7.0 and 0.8.0-dev.21 (2026-10-21):

| Edit | Project | 0.7.0 | 0.8.0-dev.21 |
|---|---|---|---|
| contracts field | packages/contracts | 2.87 | 0.86 |
| contracts field | apps/server, apps/web, client-runtime, shared | 0.79 to 1.02 | 0.76 to 1.00 |
| contracts ThreadId brand | packages/contracts | 3.84 | 0.97 |
| contracts ThreadId brand | apps/server, apps/web, client-runtime, shared | 0.98 to 1.05 | 0.98 to 1.02 |
| server config.ts | apps/server | 1.45 | 0.82 |

The other projects get `@t3tools/contracts` from `node_modules`, as external files. So an edit of contracts does not walk
their files.

Known: an edit of a file that changes the global scope takes about 2 times as long as a cold run, with both versions
(measured with `HostedBrowserWebview.tsx` of apps/web). Go does this step on several threads, and tsc-rs on one.

With `--fast`, a run after an edit mostly takes the time of a run without it ([the fast mode](fast-mode.md#what-an-edit-costs)).

To repeat it: `scripts/goport/t3-incremental-bench.sh -t -n 5 -c contracts-field <t3code> <tsc>...`.
The checks of the package: `scripts/goport/npm-alias-test.sh`.
