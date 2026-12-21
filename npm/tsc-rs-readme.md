# tsc-rs

A Rust port of the TypeScript 7 compiler (`tsc`).

It is a direct port of Microsoft's native TypeScript compiler, which is written in Go. On the
projects we test, it gives the same diagnostics and output as that compiler. It is faster on most of them, but not in
`tsc -b` with 200 small projects. The [repository](https://github.com/pingdotgg/ts-rust#status) has the numbers.

This is an early release. Report problems at https://github.com/pingdotgg/ts-rust/issues.

## Use

```sh
npm install -D tsc-rs
npx tsc-rs -p tsconfig.json
```

`tsc-rs` takes the same options as `tsc`. `tsc-rs --version` prints the TypeScript version that it
ports (7.2.0-dev.20261208.1), not the npm version.

The package has a small install script. With it, `tsc-rs` starts without Node on Linux and macOS, about 20 ms
faster. Without it, `tsc-rs` works too.

- **pnpm 11 and newer** install the package, but the command ends with exit code 1 (`ERR_PNPM_IGNORED_BUILDS`).
  This is so until `pnpm-workspace.yaml` names the package:

  ```yaml
  allowBuilds:
    tsc-rs: true
  ```

- **npm 12** does not run the script, and prints a warning. To run it: `npm install-scripts approve tsc-rs`, then
  `npm rebuild`.
- **bun** does not run it either. To run it, put `"trustedDependencies": ["tsc-rs"]` into `package.json` before the
  install.

## Faster with `--fast`

```sh
npx tsc-rs -p tsconfig.json --fast
```

`--fast` checks with more threads, and all of them share one store of types. It starts one worker for each
hardware thread, at most 16. It is an option of `tsc-rs` only, and it is off by default.

- It works in a new way since this version. Its aim is the same errors and files as without it, in less time. We test
  this, but we have not proved it. In rare programs it prints a wrong error, loses one, or writes another text into an
  error or a `.d.ts` file. When the two runs do not agree, the one without `--fast` is right: it has the answer of `tsc` 7.
- For some programs, `tsc` 7 has more than one answer, for example with another value of `--checkers`. There, `--fast` can
  print one or the other, also from run to run.
- It saves time in the full check of a large program. A small program takes the time of a run without it. So do most
  runs after an edit with `--incremental`, `tsc -b` or `--watch`. Some projects take longer with it.
- With 4 or fewer CPUs it works as a run without it, because most projects would take longer. `--fast --checkers 4` turns the
  shared store on there, too.
- The counts of `--extendedDiagnostics` are different.
- With `tsc -b`, put `-b` first: `tsc-rs -b --fast`. The language server and the API do not have `--fast`.

More: [what it promises, when it saves time, and what is still wrong](https://github.com/pingdotgg/ts-rust/blob/main/docs/fast-mode.md),
and [the times](https://github.com/pingdotgg/ts-rust#benchmark-real-world-apps).

## Effect diagnostics

`tsc-rs` has the [Effect](https://effect.website) language service diagnostics built in (codes
377xxx), so an Effect project needs no second compiler. They come from the same check as the
TypeScript diagnostics, and the language server shows them too. They run only when the tsconfig has
the plugin, as with `@effect/language-service`:

```json
{ "compilerOptions": { "plugins": [{ "name": "@effect/language-service" }] } }
```

The rules, options and `@effect-diagnostics` comments are a port of
[Effect-TS/tsgo](https://github.com/Effect-TS/tsgo) 0.51.1. The language server also has its editor
features: the Effect hover (with the Layer summary), inlay hints, the auto-import style, quick fixes,
document symbols, completions and refactors. All the editor features of 0.51.1 are ported. The lightbulb,
the quick fix menu and the editor's Refactor menu show the Effect refactors.

Newer plugins have more rules: 0.76.2 has 156, and 0.51.1 has 119. `tsc-rs` does not have the newer ones yet. See
[Effect diagnostics](https://github.com/pingdotgg/ts-rust#effect-diagnostics) in the repository.

The API stability rules of 0.51.1 read the `@stability` JSDoc tags of Effect 4.
`unstableApiUsage` (TS377136) and `experimentalApiUsage` (TS377135) report each use of an
`unstable` or `experimental` API, as warnings by default. `allowedUnstableApis` and
`allowedExperimentalApis` in the plugin entry allow a module (`effect/cli`) or one export
(`effect/cli/Command#make`). `apiStabilityLeak` (TS377137, off by default) is for library
maintainers. So a project on `effect@4` gets TS377136 warnings for its unstable imports, as with
effect-tsgo 0.51.1. See [the Effect diagnostics doc](https://github.com/pingdotgg/ts-rust/blob/main/docs/effect-diagnostics.md#api-stability-rules).

## VS Code

The TypeScript 7 extension looks for the `typescript` package, so it does not find `tsc-rs` by
itself. The simple way is the drop-in
[@tsc-rs/typescript](https://www.npmjs.com/package/@tsc-rs/typescript). It is tsc-rs under the name `typescript`:

```sh
npm install -D typescript@npm:@tsc-rs/typescript
```

Then set this in `.vscode/settings.json`, and allow it when VS Code asks:

```json
{ "js/ts.tsdk.path": "node_modules/typescript/lib" }
```

When only `tsc-rs` is installed, the path is the `lib` folder of the platform package. With npm:

```json
{ "js/ts.tsdk.path": "node_modules/@tsc-rs/linux-x64/lib" }
```

- pnpm has it in another place: `node_modules/.pnpm/node_modules/@tsc-rs/linux-x64/lib`.
- On Linux arm64, use `@tsc-rs/linux-arm64`. On macOS, use `@tsc-rs/darwin-arm64` (Apple silicon) or
  `@tsc-rs/darwin-x64` (Intel). On Windows, use `@tsc-rs/win32-x64` or `@tsc-rs/win32-arm64`.
- When there is no `tsc` at the path, the extension runs its own TypeScript 7 and gives no error. So look at the path
  of the server in the output of the extension.

## Platforms

- Linux x64 (static, any distribution)
- Linux arm64 (static, any distribution)
- macOS arm64 (Apple silicon)
- macOS x64 (Intel)
- Windows x64
- Windows arm64

## Known problems

- In some monorepos, the source files of a workspace package are reachable both through
  `node_modules` and through a direct import. There, `tsc-rs` can write output for more of those
  files than `tsc` does. (The set from `tsc` also changes from run to run there.)
- In `tsc -b`, when one project imports the output of another project without a project reference,
  `tsc-rs` can report TS2307 (cannot find module) where `tsc` happens to build the other project
  first. Add the reference to fix it.
- `tsc -b` with 200 small projects takes longer than with `tsc` 7. See
  [the times](https://github.com/pingdotgg/ts-rust#many-small-projects).
- `--fast` can print a wrong error, or lose one. Please report it when `--fast` and a run without it do not agree.

The [repository](https://github.com/pingdotgg/ts-rust#known-problems) has the full list.

## License

MIT. The port keeps the licenses and notices of TypeScript (Apache-2.0, Copyright (c) Microsoft
Corporation) and Go (BSD-3-Clause). See NOTICE.txt.
