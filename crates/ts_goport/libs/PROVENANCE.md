# Bundled lib provenance

The 116 `lib*.d.ts` files here are exact copies of `tsc/internal/bundled/libs`
in microsoft/TypeScript at `37bcb0e907ba5311a7f012e9d105a3fbe6da7922`
(2026-12-08, typescript@7.2.0-dev.20261208.1). They are also the files of the
npm package `@typescript/typescript-linux-x64` of that version. Since #63993 that
directory is the lib source: the TypeScript submodule is gone, and the files
are edited in place.

This is the only lib dir. `src/frontend/bundled/embed.rs` embeds every file
here (`bundled_lib!`), and `crates/ts_goport/scripts/copy-libs.sh` copies them next to the
binaries for a noembed build.

The upstream contents are licensed under Apache-2.0 and retain Microsoft's
copyright notice in every generated declaration file.

## At a pin bump

1. Replace the files with `internal/bundled/libs` of the new pin (`<go>` is the
   `tsc` directory of the pin's checkout):
   `rm crates/ts_goport/libs/lib*.d.ts && cp <go>/internal/bundled/libs/lib*.d.ts crates/ts_goport/libs/`.
2. Update the pin above.
3. When a file is added or removed, change the `bundled/embed.rs` entries and
   the `LIB_NAMES` list in `bundled.rs` (Go `embed_generated.go` and
   `libs_generated.go`), and check the `LibMap` in `tsoptions/enum_maps.rs`
   (Go `tsoptions/enummaps.go`): a lib file refers to other libs by those
   names.
