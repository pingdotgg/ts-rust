# @tsc-rs/typescript

[tsc-rs](https://www.npmjs.com/package/tsc-rs) under the name `typescript`. tsc-rs is a Rust port of the TypeScript 7
compiler, which Microsoft writes in Go. This package replaces the `typescript` package of TypeScript 7. It has the same
parts:

- the command `tsc`
- the JS API of TypeScript 7: `typescript/sync`, `typescript/async` and the other `typescript/*` modules. One does not
  work: `typescript/wasm` needs the WebAssembly module of Go
- the platform packages in which VS Code looks for `tsc`

It does not replace TypeScript 6 or older. A tool that needs their JS API (`ts.createProgram`, for example `ts-node`) does
not work with TypeScript 7, and not with this package.

This is an early release. Report problems at https://github.com/pingdotgg/ts-rust/issues.

## Use

```sh
npm install -D typescript@npm:@tsc-rs/typescript
npx tsc -p tsconfig.json
```

This writes `"typescript": "npm:@tsc-rs/typescript@^<version>"` into `package.json`. `pnpm add -D` and `bun add -d` take
the same name. **pnpm 11 and newer also need `allowBuilds`: see [The install script](#the-install-script).**

- In a pnpm catalog (`pnpm-workspace.yaml`), with `"typescript": "catalog:"` in each `package.json`:

  ```yaml
  catalog:
    typescript: npm:@tsc-rs/typescript@<version>
  allowBuilds:
    "@tsc-rs/typescript": true
  ```

- To replace the `typescript` of your dependencies too, use the same value in `overrides`. npm has them in `package.json`,
  and pnpm in `pnpm-workspace.yaml`.

`tsc` takes the same options as the `tsc` of TypeScript 7, and
[`--fast`](https://www.npmjs.com/package/tsc-rs#faster-with---fast).

`tsc --version` prints the TypeScript version that tsc-rs ports (7.2.0-dev.20261208.1), and so does
`require("typescript").version`. The compiler matches `typesVersions` against that version. The npm version of this package
is the version of tsc-rs.

## The install script

The package has a small install script. With it, `tsc` starts without Node on Linux and macOS, about 20 ms faster. Without
it, `tsc` works too. Package managers run it only when you allow it:

- **pnpm 11 and newer** install the package, but the command ends with exit code 1 (`ERR_PNPM_IGNORED_BUILDS`). This is
  so until `pnpm-workspace.yaml` names the package:

  ```yaml
  allowBuilds:
    "@tsc-rs/typescript": true
  ```

- **npm 12**: `npm install-scripts approve @tsc-rs/typescript`, then `npm rebuild`. The first command writes
  `allowScripts` into `package.json`.
- **bun**: put `"trustedDependencies": ["typescript", "@tsc-rs/typescript"]` into `package.json` before the install.
  bun 1.3 reads the first name, and bun 1.4.5 the second one.

## Peer dependencies

Some packages have a peer dependency on `typescript`. They see the npm version of this package (for example 0.8.0), not
7.2. So npm stops with ERESOLVE, also for an optional peer. pnpm prints a warning. In a workspace, pnpm can also give such a
package another `typescript`, and then install the package two times.

For npm, add this to `package.json`:

```json
{ "overrides": { "typescript": "$typescript" } }
```

For pnpm, add this to `.pnpmfile.cjs`. It lets each package take each version of `typescript`:

```js
module.exports = {
  hooks: {
    readPackage(pkg) {
      if (pkg.peerDependencies?.typescript) pkg.peerDependencies.typescript = "*";
      return pkg;
    },
  },
};
```

## VS Code

Install the TypeScript 7 extension
([TypeScriptTeam.native-preview](https://marketplace.visualstudio.com/items?itemName=TypeScriptTeam.native-preview)),
and point it at the package in `.vscode/settings.json`:

```json
{ "js/ts.tsdk.path": "node_modules/typescript/lib" }
```

Allow it when VS Code asks. The extension starts the tsc-rs language server and shows the npm
version of this package.

## Effect diagnostics

tsc-rs has the [Effect](https://effect.website) language service diagnostics built in (codes
377xxx), so an Effect project needs no second compiler and no patch. They come from the same check
as the TypeScript diagnostics, and the language server shows them too. They run only when the
tsconfig has the plugin, as with `@effect/language-service`:

```json
{ "compilerOptions": { "plugins": [{ "name": "@effect/language-service" }] } }
```

The rules, options and `@effect-diagnostics` comments are a port of
[Effect-TS/tsgo](https://github.com/Effect-TS/tsgo) 0.51.1. Newer plugins have more rules (0.76.2 has 156, and 0.51.1
has 119). tsc-rs does not have the newer ones yet. See the
[page of tsc-rs](https://www.npmjs.com/package/tsc-rs#effect-diagnostics).

## Platforms

- Linux x64 and arm64 (static, any distribution)
- macOS arm64 (Apple silicon) and x64 (Intel)
- Windows x64 and arm64

npm, pnpm and bun install only the platform package of your platform: `@tsc-rs/<os>-<arch>`. It gets two names,
`@tsc-rs/typescript-<os>-<arch>` and `@typescript/typescript-<os>-<arch>`, because the versions of the VS Code extension
look for one or the other. npm makes two copies of it, so this package then takes about 39 MB on the disk. With pnpm and
bun it takes about 22 MB. The `typescript` package of the same version takes 35 MB. `tsc-rs` and this package use the same
platform packages.

## License

MIT. The port keeps the licenses and notices of TypeScript (Apache-2.0, Copyright (c) Microsoft
Corporation) and Go (BSD-3-Clause). See NOTICE.txt.
