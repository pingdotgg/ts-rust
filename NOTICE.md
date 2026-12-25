# Notices

ts-rust is licensed under the [MIT License](LICENSE).

ts-rust is a port of other projects. Those parts keep their original licenses and notices, so the
crates and npm packages say `MIT AND Apache-2.0`. In the npm packages this file is the first part of
NOTICE.txt. The license texts of `licenses/` that a package needs come after it.

## TypeScript

Copyright (c) Microsoft Corporation. Licensed under the Apache License, Version 2.0.

- The compiler source in `crates/` is a Rust port of the native TypeScript compiler (Go), from
  [microsoft/TypeScript](https://github.com/microsoft/TypeScript) and
  [microsoft/typescript-go](https://github.com/microsoft/typescript-go). We changed it: it is
  rewritten in Rust. [UPSTREAM.md](UPSTREAM.md) records the upstream revision.
- The lib files (`crates/ts_goport/libs`), the localized diagnostic messages
  (`crates/ts_goport/data/loc`) and the JS launcher and JS API in the npm packages are copied from
  TypeScript without change.

- The AST schema (`tools/ts_ast_codegen/spec`) is copied from TypeScript, with edits for the Rust
  code generator ([PROVENANCE.md](tools/ts_ast_codegen/spec/PROVENANCE.md)).

License: [licenses/TypeScript-LICENSE.txt](licenses/TypeScript-LICENSE.txt). Third-party notices
of TypeScript: [licenses/TypeScript-NOTICE.txt](licenses/TypeScript-NOTICE.txt).

## Language Server Protocol meta model

Copyright (c) Microsoft Corporation. Licensed under the MIT License.

`crates/ts_goport/src/lsp/lsproto/_generate/metaModelSchema.mts` is from
[microsoft/vscode-languageserver-node](https://github.com/microsoft/vscode-languageserver-node),
as TypeScript uses it.

License: [licenses/vscode-languageserver-node-LICENSE.txt](licenses/vscode-languageserver-node-LICENSE.txt).

## Go

Copyright (c) 2009 The Go Authors. Licensed under the BSD 3-Clause License.

`crates/ts_goport/src/gostd` ports parts of the Go standard library and `golang.org/x/text` that
the compiler uses.

License: [licenses/Go-LICENSE.txt](licenses/Go-LICENSE.txt).

## Unicode data

Copyright (c) Unicode, Inc. Licensed under the Unicode License v3.

The collation and normalization tables in `crates/ts_goport/src/gostd/data` and
`crates/ts_goport/src/gostd/unicode_tables.rs` come from Unicode and CLDR data, through the Go
packages above.

License: [licenses/Unicode-LICENSE.txt](licenses/Unicode-LICENSE.txt).

## memfast

Copyright (c) 2026 Theo Browne. Licensed under the MIT License.

`crates/ts_goport/scripts/memfast.c` is `src/runtime/memfast.c` of
[t3dotgg/lust-lang](https://github.com/t3dotgg/lust-lang) (commit 6ced2b86fd), without change
below its header. The linux-x64 tsc links it in place of musl's memcpy, memmove, memcmp, bcmp and
memchr.

License: [licenses/memfast-LICENSE.txt](licenses/memfast-LICENSE.txt).

## MinGW-w64

Copyright (c) 2009 to 2013 by the mingw-w64 project, and others.

The Windows tsc has parts of the MinGW-w64 runtime linked in, and LLVM's libunwind (Apache License,
Version 2.0, with the LLVM exception).

License: [licenses/MinGW-w64-LICENSE.txt](licenses/MinGW-w64-LICENSE.txt).

## hashbrown and rustc-hash

hashbrown: Copyright (c) 2016 Amanieu d'Antras. rustc-hash: by The Rust Project Developers. Both
are licensed under the [MIT License](#mit-license) or the Apache License, Version 2.0.

`crates/vendor` has a changed copy of the two crates. Its
[README](https://github.com/pingdotgg/ts-rust/blob/main/crates/vendor/README.md) tells what we changed.

## Effect-TS/tsgo

Copyright (c) 2026 Effect. Licensed under the [MIT License](#mit-license).

`crates/ts_goport/src/effect` and the messages in `crates/ts_goport/src/diagnostics/effect_catalog.rs`
are a port of [Effect-TS/tsgo](https://github.com/Effect-TS/tsgo) 0.76.2 (the quick fixes and the API
stability rules of 0.51.1). Its test cases are in `crates/ts_goport/tests`.

## Rust standard library

By The Rust Project Developers. Licensed under the [MIT License](#mit-license) or the Apache License,
Version 2.0. Its notices are in [COPYRIGHT](https://github.com/rust-lang/rust/blob/main/COPYRIGHT) of
[rust-lang/rust](https://github.com/rust-lang/rust).

Each binary has the standard library linked in, built from its source. The WebAssembly module has a
changed copy: `scripts/wasm/std.patch` has all changes.

## MIT License

This is the license text of hashbrown, rustc-hash, Effect-TS/tsgo and the Rust standard library. Their
copyright lines are above.

> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
> associated documentation files (the "Software"), to deal in the Software without restriction,
> including without limitation the rights to use, copy, modify, merge, publish, distribute,
> sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or
> substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
> NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
> NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
> DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
> OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
