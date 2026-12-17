# npm packages

Local npm packages for the port, in the layout of the Go packages at the pin, and the port's own
published sets `tsc-rs` and `@tsc-rs/typescript` (see "tsc-rs releases" below).

- `typescript`: Go's JS launcher (`bin/tsc.js`, `lib/tsc.js`, `lib/getExePath.js`), JS API (`dist`,
  `enums`) and `schemas`.
- `@typescript/typescript-linux-x64`: `lib/tsc` (a noembed build) and the lib files next to it.
- `wasm` (`ts-rust-wasm`): the WebAssembly build for Node, Deno, Bun and browsers. See
  [wasm/README.md](wasm/README.md).

The port adds one file to Go's layout: `install.js`, the postinstall (`lib/install.js`). On POSIX it
rewrites `bin/tsc.js` as a sh and JS polyglot. sh runs it as an exec of the platform package's
`lib/tsc` by a relative path, so `tsc` runs without Node, which saves about 20 ms on every run.
Node (`node node_modules/typescript/bin/tsc.js`) runs it as Go's JS launcher. The exec keeps the real
path of the binary in the platform package, where it reads the lib files. When the rewrite cannot
happen, `bin/tsc.js` stays Go's JS launcher, which still works.

The relative path is fixed at install. pnpm keeps a postinstall's result in its store (the
side-effects cache) and gives it to a later install of the same package in another layout
(hoisted, isolated or the global virtual store), where the path can name no file. Then `bin/tsc.js`
runs Go's JS launcher with Node, as Go's package does, about 20 ms slower per run.

Files:

- `pack.mjs` writes the package dirs. It follows the Go checkout's `Herebyfile.mjs`
  (`buildMainTypeScriptPackage`, `buildTypeScriptPlatform`).
- `install.js` is the postinstall.
- `getExePath.js` and `tsc-rs-readme.md` replace Go's launcher lookup and README in `tsc-rs`.
- `typescript-readme.md` is the README of `@tsc-rs/typescript`.

Build, test and time (see the header of each script):

```sh
scripts/run-cargo-capped.sh build --release -p ts_goport --bin tsgo --features noembed
scripts/goport/npm-pack.sh <out>/rs target/release/tsgo
scripts/goport/npm-pack.sh --go 7.2.0-dev.20261208.1 <out>/go
scripts/goport/npm-test.sh <out>/rs <out>/test-rs
scripts/goport/perf-npm.sh <label> <out>/test-rs/proj <out>/test-go/proj   # on a quiet host
```

A shipped build uses `RELEASE_VERSION=<v> crates/ts_goport/scripts/build-release.sh <out>` (noembed,
PGO) in place of the cargo line, and `<out>/bin/tsgo`.

## Linux libc

The platform package has no `libc` field, as Go's has none, so npm installs it on glibc and musl
systems alike. Go's tsc is static and starts on both. The published `tsc-rs` packages are static
too: build-release.sh builds the Linux tsc as static musl, non-PIE. So it starts on any x64 or arm64
Linux, Alpine included.

## tsc-rs releases

`tsc-rs` is the same set under the port's own names: the main package `tsc-rs` (bin `tsc-rs`, so it
does not clash with the `tsc` of a `typescript` install) and one platform package per platform,
`@tsc-rs/linux-x64`, `@tsc-rs/linux-arm64`, `@tsc-rs/darwin-arm64`, `@tsc-rs/darwin-x64`,
`@tsc-rs/win32-x64` and `@tsc-rs/win32-arm64` (the Windows tsc is `lib/tsc.exe`). Its
`lib/getExePath.js` finds `@tsc-rs/<platform>-<arch>`.

The npm version (`--package-version`) is the port's own. The tsc is not stamped with it: it reports
the TypeScript version of the source (`7.2.0-dev.20261208.1`), because the compiler matches `typesVersions`
against that version. A tsc that reported 0.1.0 picked the `<=5.6` typings of zod's dependencies
and lost 2 of Go's 21 zod errors. The main package records the tsc version as `tscVersion` for the
postinstall check.

`@tsc-rs/typescript` is the drop-in for the `typescript` package: a project installs it under that
name, `"typescript": "npm:@tsc-rs/typescript@<v>"` (in `package.json`, a pnpm catalog or
overrides). It is Go's main package (bin `tsc`, Go's `lib/getExePath.js` unchanged, the JS API and
Go's `exports`), with the port's metadata, its postinstall, `npm/typescript-readme.md` and two
changes:

- Its `optionalDependencies` alias each tsc-rs platform package under two names:
  `"@tsc-rs/typescript-linux-x64": "npm:@tsc-rs/linux-x64@<v>"` and
  `"@typescript/typescript-linux-x64": "npm:@tsc-rs/linux-x64@<v>"`. Go's `getExePath.js` and the
  VS Code extension's resolver (`resolveTsdkPathToExe` in microsoft/TypeScript
  `packages/vscode-typescript/src/util.ts`) take the scope and the name of the platform package
  from package.json `name`, here `@tsc-rs/typescript-<platform>-<arch>`, and look for it from the
  package dir. Before 2fcf9bb83 (November 9, 2026) the scope was always `@typescript`. The stable
  extension 1.0.2 is older than that, so it needs the second name. A newer extension does not find
  the tsc of tsc-rs 0.8.0 and older, which have only the second name. Remove the second name when
  the old extension is gone: npm installs one more copy of the platform package for it (pnpm and
  bun link the same files). npm, pnpm and bun install only the aliases of the current platform.
- `lib/version.cjs` exports `tscVersion` as `version` (Go's exports package.json `version`), so
  `require("typescript").version` is the TypeScript version that tools compare. package.json
  `version` stays the npm version, which the VS Code extension shows.

Both sets have the same platform packages, byte for byte (the release workflow compares the
tarballs), and the release publishes them once. A package with a peer dependency on `typescript`
sees the npm version: npm stops with ERESOLVE (also for an optional peer) and pnpm warns.
`npm/typescript-readme.md` gives the overrides that accept it.

The release workflow (`.github/workflows/release.yml`) makes a release:

1. Push a tag `v<version>`, for example `git tag v0.1.0 && git push origin v0.1.0`. The npm
   version is the tag without the `v`.
2. It builds the tsc of each platform from the same source. Each is a PGO build trained on its own
   platform (see below).
   - Linux x64 and Linux arm64: static musl, non-PIE. So it starts on any Linux of its arch. Each builds
     on a Blacksmith runner of that arch.
   - macOS arm64 and macOS x64: both build on an arm64 Mac.
   - Windows x64 and Windows arm64: Rust's `gnullvm` target. The tsc.exe needs only DLLs of Windows 10.
     Blacksmith has no arm64 Windows runner, so win32-arm64 builds on GitHub's `windows-11-arm`.
3. It packs the set with `npm-pack.sh --name tsc-rs --package-version <v> --also linux-arm64=<tsc> --also darwin-arm64=<tsc> --also darwin-x64=<tsc> --also win32-x64=<tsc.exe> --also win32-arm64=<tsc.exe>`,
   and `@tsc-rs/typescript` with the same line and `--name @tsc-rs/typescript` (its platform
   packages must be the same bytes), makes one archive per platform (the tsc, the lib files,
   LICENSE and NOTICE.txt; a .tar.gz, and a .zip for Windows) and installs the packages in a fresh
   project on each platform (GitHub-hosted `ubuntu-latest`, `ubuntu-24.04-arm`, `macos-latest`,
   `macos-15-intel`, `windows-latest` and `windows-11-arm`): `tsc-rs`, and `@tsc-rs/typescript`
   under the name `typescript`.
4. It publishes the platform packages, then `tsc-rs` and `@tsc-rs/typescript`, and creates a
   GitHub release with the archives, the .tgz files and `SHA256SUMS`. A stable version goes to the dist-tag `latest` and a
   normal release. A version with a prerelease part (`0.2.0-beta.1`) goes to `next` and a GitHub
   prerelease. The publish uses npm
   trusted publishing (see below), so there is no npm token in the repo.

Pull requests that change the release files run steps 2 and 3 with the version `0.0.0-ci.<run>`.
To make a prerelease the default after a check of `npx tsc-rs@next` on each platform, run
`npm dist-tag add tsc-rs@<v> latest`, and the same for `@tsc-rs/typescript` and each platform
package.

The CI builds are PGO builds of `crates/ts_goport/scripts/build-release.sh`. The script trains the tsc of each
platform on the set of `scripts/goport/pgo-train.sh`. In the same step it builds the standard library from
source. The job fails unless this tsc gives the same output as a plain build on that set. The Linux x64 tsc
links `crates/ts_goport/scripts/memfast.c` in place of musl's memcpy, memmove, memcmp, bcmp and memchr
(`memfast.sh`). The plain build keeps musl's.

To make the Linux x64 tsc by hand, use `crates/ts_goport/scripts/build-release.sh <out>/linux-x64`. Its header
says what it needs: Linux needs `sudo` with no password. Then pack and test it:

```sh
scripts/goport/npm-pack.sh --name tsc-rs --package-version <v> \
  --also linux-arm64=<linux-arm64 tsc from the release workflow> \
  --also darwin-arm64=<darwin-arm64 tsc from the release workflow> \
  --also darwin-x64=<darwin-x64 tsc from the release workflow> \
  --also win32-x64=<win32-x64 tsc.exe from the release workflow> \
  --also win32-arm64=<win32-arm64 tsc.exe from the release workflow> <out>/pkg <out>/linux-x64/bin/tsgo
scripts/goport/npm-test.sh --name tsc-rs <out>/pkg <out>/test
```

`@tsc-rs/typescript` packs into the same `<out>/pkg` with the same line and `--name
@tsc-rs/typescript` (each run replaces only its own packages). `npm-test.sh --name
@tsc-rs/typescript <out>/pkg <out>/test-ts` tests it from the tarballs.
`scripts/goport/npm-alias-test.sh <out>/pkg <out>/alias` (on a boat sandbox) publishes the set to
a local registry and installs it as `typescript` with npm, pnpm (isolated, hoisted, the global
virtual store) and bun. It also runs a copy of the VS Code resolver and an LSP initialize, and
checks the install for another platform.

### Trusted publishing

npm trusts the workflow file `release.yml` of `pingdotgg/ts-rust`, in the GitHub environment
`npm`, to publish each of the 8 packages (OIDC, no token). Set it up once with
`npm/trust-setup.sh`, logged in to npm with 2FA and npm 11.15.0 or later. It publishes a
`0.0.0-placeholder` version of a package that is not on npm yet, because npm can only trust a
workflow for a package that exists. The workflow refuses `0.0.x` tags, so a release never
collides with a placeholder. npm drops a new trust that publishes nothing in 2 days, so run it
shortly before the first tag. Add required reviewers to the `npm` environment (repo settings,
Environments) to approve each publish by hand.

The first publish binds each trust to the repo's GitHub ID, not only its name. After the repo is
recreated, run `npm/trust-setup.sh --relink`: it revokes the old trusts and creates new ones for
the new repo. The 2026-10-07 recreation needs no relink: v0.1.0 already published from the new
repo. To add a package (a platform, or `@tsc-rs/typescript` before its first release), run plain
`npm/trust-setup.sh` shortly before the next tag: it publishes the new package's placeholder, adds
its trust and leaves the other packages as they are.

The repo is public, so npm adds provenance to each publish by itself.

The packages carry the port's MIT LICENSE and a NOTICE.txt. `pack.mjs` makes NOTICE.txt from `NOTICE.md` and
`licenses/` at the repo root. It has the notices of all code that the port has from others.
