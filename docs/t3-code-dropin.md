# tsc-rs as the `typescript` package in T3 Code

T3 Code typechecked with tsc-rs but still installed `typescript` 7.0.2 and `@effect/tsgo` 0.51.1 for
VS Code, and its `prepare` ran `effect-tsgo patch`, which rewrites
`@typescript/typescript-<platform>/lib/tsc`. Under pnpm's global virtual store that file is shared
by every project on the machine. `@tsc-rs/typescript` replaces both packages. Checked on
2026-10-21 against T3 Code main 9179178fd (state notes `e2e-dev21-2026-10-21` and
`final-bench-2026-10-21`).

## The package

`@tsc-rs/typescript` ([npm/typescript-readme.md](../npm/typescript-readme.md)) is Go's `typescript`
package (bin `tsc`, `lib/tsc.js`, Go's `lib/getExePath.js`, `lib/version.cjs`, `dist`, `schemas`,
`vendor`, the same `exports`) with the tsc-rs binary. Its optional dependencies install the
`@tsc-rs/<os>-<arch>` platform packages under the names `@typescript/typescript-<os>-<arch>`. Go's
`getExePath.js` and the VS Code TypeScript 7 extension (`resolveTsdkPathToExe`) both resolve that
name from the package dir, so an install as `"typescript": "npm:@tsc-rs/typescript@<v>"` finds the
binary in the CLI and in VS Code (`js/ts.tsdk.path: node_modules/typescript/lib`, started with
`--lsp --stdio`, version from `package.json`). `require("typescript").version` is the TypeScript
version that `tsc` reports (7.1.0-beta on `main`; 7.1.0-dev up to tsc-rs 0.8.0).

## The T3 Code change

- `pnpm-workspace.yaml`: catalog `typescript: npm:@tsc-rs/typescript@<v>`; remove the
  `@effect/tsgo` catalog entry; `allowBuilds` `"@tsc-rs/typescript": true` in place of `tsc-rs`
  (its postinstall makes `tsc` start without Node and writes only its own `bin/tsc`);
  `peerDependencyRules.allowAny` adds `typescript`; `minimumReleaseAgeExclude` drops `tsc-rs`
  (`"@tsc-rs/*"` stays).
- Root `package.json`: `prepare` is `vp config --no-agent` (no `effect-tsgo patch`); remove the
  `@effect/tsgo` and `tsc-rs` devDependencies.
- Typecheck scripts and the vite-plus typecheck tasks: `tsc-rs --noEmit` becomes `tsc --noEmit`.
- Docs (`docs/operations/development.md`, AGENTS.md): `typescript` is the tsc-rs drop-in.
- `.pnpmfile.cjs`: a `readPackage` hook sets vite-plus-core's `typescript` peer range to `*`.
  Without it, pnpm gave the vite-plus that `@effect/vitest` imports apps/marketing's
  `typescript@6.0.3`, and every test job failed with two vitest copies (T3 Code CI on #23023).
- `.vscode/settings.json`: no change.

The npm version (0.8.x) does not satisfy `typescript` peer ranges. pnpm then resolves those peers
(msw, one vite-plus-core copy) to apps/marketing's own `typescript@6.0.3`, and npm stops with
ERESOLVE unless `"overrides": { "typescript": "$typescript" }`. T3 Code aliases `vite` the same way.

Result with a locally packed 0.8.0-dev.21: `vp i` (also with `enableGlobalVirtualStore`: no
lifecycle script writes outside its own package), `vp run typecheck` 32 of 32, `npx tsc --noEmit -p
apps/server` runs the tsc-rs binary with the same output as tsc-rs 0.7.0, knip and lint pass, and
VS Code 1.139.1 with the TypeScript 7 extension starts the tsc-rs server and shows the same 62 Effect
diagnostics as the CLI. A workspace tsdk needs the extension's one-time "Allow", as before.

## Effect editor features

tsc-rs `--lsp` gives the same answers as effect-tsgo 0.51.1 for the Effect diagnostics (CLI output
byte-equal on apps/server and apps/web), quick fixes (the rule fixes and the disable comments),
refactors (all 21, kind `refactor.rewrite.effect.<name>`, listed in `initialize`), completions
(the `Effect.` snippets), hover (the Effect type parameter block, `yield*`, the Layer graph links),
the document symbol tree (Layers, Services, Errors, Schemas), inlay hints and the auto-import style
(`namespaceImportPackages`). The differences come from the TypeScript version (7.0.2 against
7.1.0-dev), not from Effect.

What T3 Code loses: only the parts of the `@effect/tsgo` package outside the language server. The
`effect-tsgo diagnostics`, `setup` and `config` commands, its tsconfig `schema.json` (completion of
the plugin options in tsconfig.json) and its oxlint presets. T3 Code uses none of them.

## Incremental runs

With `incremental: true`, the run after an edit makes the d.ts text of the changed file. When the text
is new, it makes the text of each file that imports the changed file, and so on. This shows how far the
edit goes. Go makes the texts one after another. tsc-rs makes all texts of one step at the same time,
on its checker threads. The build info is the same as Go's.

T3 Code setup, release builds, seconds (median of 5 runs):

| Edit | Project | Go: cold | Go: after the edit | tsc-rs: cold | tsc-rs: after the edit |
|---|---|---|---|---|---|
| server `config.ts`, about 200 importers | apps/server | 15.4 | 17.6 | 3.3 | 3.1 |
| contracts field | packages/contracts | 1.4 | 3.6 | 0.24 | 0.95 |
| contracts `ThreadId` brand | packages/contracts | 1.1 | 3.9 | 0.25 | 0.89 |
| `HostedBrowserWebview.tsx`, a file of the global scope | apps/web | 5.0 | 5.2 | 1.4 | 1.5 |
| contracts field | apps/server | 11.2 | 7.0 | 2.4 | 2.5 |
| contracts field | apps/web | 4.7 | 4.8 | 1.3 | 1.4 |
| contracts field | client-runtime | 1.9 | 1.8 | 0.46 | 0.43 |
| contracts field | shared | 0.86 | 0.72 | 0.18 | 0.13 |

In packages/contracts nearly all of the time is the d.ts text of `orchestrationV2.ts`: two of its
inferred types are longer than the compiler prints (TS7056). An earlier rule skipped the d.ts texts in
large `noEmit` programs. That run took 0.17 s, but its build info had file versions where Go has d.ts
hashes.

Other projects reach `@t3tools/contracts` through `node_modules`, as external files, so a contracts
edit does not walk their files.

Repro: `scripts/goport/t3-incremental-bench.sh -t -n 5 -c contracts-field <t3code> <tsc>...`.
Package checks: `scripts/goport/npm-alias-test.sh`.
