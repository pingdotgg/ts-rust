# @tsc-rs/typescript

[tsc-rs](https://www.npmjs.com/package/tsc-rs) as the `typescript` package. tsc-rs is a Rust port
of the TypeScript 7 compiler, which Microsoft writes in Go. This package has the layout of the
TypeScript 7 `typescript` package: the `tsc` bin, the JS API (`typescript/sync`, `typescript/async`
and the other `typescript/*` modules) and the platform packages that VS Code finds. Install it
under the name `typescript`, and the tools that use `typescript` run tsc-rs.

This is an early release. Report problems at https://github.com/pingdotgg/ts-rust/issues.

## Use

In `package.json`:

```json
{ "devDependencies": { "typescript": "npm:@tsc-rs/typescript@<version>" } }
```

Or in a pnpm catalog (`pnpm-workspace.yaml`), with `"typescript": "catalog:"` in each
`package.json`:

```yaml
catalog:
  typescript: npm:@tsc-rs/typescript@<version>
```

To also replace the `typescript` that other packages depend on, use `overrides` (npm, in
`package.json`, or pnpm, in `pnpm-workspace.yaml`) with the same value.

Then run `npx tsc -p tsconfig.json`. `tsc` takes the same options as TypeScript 7's `tsc`, and
[`--fast`](https://www.npmjs.com/package/tsc-rs#faster-with---fast).

`tsc --version` prints the TypeScript version that tsc-rs ports (7.2.0-dev.20261208.1), and so does
`require("typescript").version`. The compiler matches `typesVersions` against that version. The
npm version of this package is the tsc-rs version.

The postinstall makes `tsc` start without Node on Linux and macOS, about 20 ms faster per run.
Package managers run it only when you allow it:

- pnpm: `allowBuilds` in `pnpm-workspace.yaml`:

  ```yaml
  allowBuilds:
    "@tsc-rs/typescript": true
  ```

- npm 12: `npm install-scripts approve @tsc-rs/typescript` (it writes `allowScripts` in
  `package.json`).
- bun: `"trustedDependencies": ["typescript", "@tsc-rs/typescript"]` in `package.json`. bun 1.3 reads
  the install name, bun 1.4.5 the package name.

Without it, `tsc` still works through Node.

## Peer dependencies

A package with a peer dependency on `typescript` sees the npm version of this package (for example
0.8.0), not 7.2. npm then stops the install with ERESOLVE, also for an optional peer. pnpm warns.
To accept it, add to `package.json` for npm:

```json
{ "overrides": { "typescript": "$typescript" } }
```

and to `pnpm-workspace.yaml` for pnpm:

```yaml
peerDependencyRules:
  allowAny:
    - typescript
```

`allowAny` only hides the warning. When a package's peer range does not take the npm version,
pnpm can resolve that peer to another `typescript` in the workspace, and then install that
package twice. In T3 Code, vite-plus-core (`typescript: ^5 || ^6 || ^7`) got a second copy with
another workspace package's TypeScript 6, and the tests loaded two vitest copies. A `readPackage`
hook in `.pnpmfile.cjs` widens the range (`packageExtensions` does not change an existing one):

```js
module.exports = {
  hooks: {
    readPackage(pkg) {
      if (pkg.name === "@voidzero-dev/vite-plus-core" && pkg.peerDependencies?.typescript) {
        pkg.peerDependencies.typescript = "*";
      }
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
[Effect-TS/tsgo](https://github.com/Effect-TS/tsgo) 0.51.1. Newer plugins have more rules, which tsc-rs
does not have yet. See the [tsc-rs README](https://www.npmjs.com/package/tsc-rs#effect-diagnostics).

## Platforms

- Linux x64 and arm64 (static, any distribution)
- macOS arm64 (Apple silicon) and x64 (Intel)
- Windows x64 and arm64

npm, pnpm and bun install only the platform package of your platform: `@tsc-rs/<os>-<arch>`, under
the names `@tsc-rs/typescript-<os>-<arch>` and `@typescript/typescript-<os>-<arch>`. The versions of
the VS Code extension look for one or the other. tsc-rs and @tsc-rs/typescript use the same platform
packages.

## License

MIT. The port keeps the licenses and notices of TypeScript (Apache-2.0, Copyright (c) Microsoft
Corporation) and Go (BSD-3-Clause). See NOTICE.txt.
