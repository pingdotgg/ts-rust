//! Crate root of `goport_core`: the port below the language service (binder,
//! checker, parser, emitter, `execute`, `effect`, ...). It is everything of
//! `ts_goport` but `api`, `cmd`, `format`, `ls`, `lsp` and `project`, which
//! stay in `ts_goport` (crate split step 2). An edit on either side rebuilds
//! only that side and the crates above it.
//! Its files stay in `crates/ts_goport/src` and keep their module paths.
//! `ts_goport` re-exports each module at its old path, so `crate::` paths in
//! these files and `ts_goport::` paths outside do not change.

#![allow(
    dead_code,
    unused_imports,
    unused_variables,
    unused_mut,
    clippy::pedantic,
    clippy::all,
    non_snake_case
)]
// `switch::Threads` has no value on wasm, so no code after one can run.
#![cfg_attr(target_family = "wasm", allow(unreachable_code))]

#[macro_use(panic)]
extern crate goport_util;

/// The global allocator of the binaries.
pub use goport_cell::alloc;
pub mod ast;
pub use goport_util::astdata;
pub mod baseline;
pub mod binder;
pub mod checker;
// Go `internal/contentmapper` and `internal/spanmap` (tsgo#4712).
pub mod contentmapper;
pub mod core;
pub mod declarations;
// Native Effect diagnostics (Effect-TS/tsgo port).
pub mod effect;
pub use goport_util::diag;
pub use goport_util::diagnostics;
pub mod diagnostics_loc;
pub mod emitter;
pub mod evaluator;
pub mod execute;
/// The opt-in fast mode (`--fast`, `GOPORT_FAST=1`). Not in Go.
pub mod fast_mode;
pub mod flags;
/// `go_enum!` and `go_flags!` (`#[macro_export]` in goport_util).
mod flags_macros {
    pub(crate) use goport_util::{go_enum, go_flags};
}
pub mod frontend;
// Go `internal/ipc` (tsgo#4712).
pub mod ipc;
pub use goport_util::jsnum;
// The type-aware lint of Oxlint (`--lint headless`). Not in Go. The wasm module
// has no command line for it.
#[cfg(not(target_family = "wasm"))]
pub mod lint;
pub use goport_util::locale;
pub mod modulespecifiers;
pub mod options;
// The JSON form of `core.CompilerOptions`.
pub mod options_json;
pub mod pprof;
pub mod prelude;
pub mod printer;
pub mod program;
pub mod pseudochecker;
pub mod scanner_util;
pub mod sourcemap;
pub mod spanmap;
pub mod tracing;
pub mod transformers;
pub mod transpile;

// Macros that goport_util exports. `crate::go_assert` and the others
// keep working.
pub use goport_util::switch;
pub use goport_util::{go_assert, read_once, unported};

pub mod astnav;
pub use goport_util::{fswatch, gostd, jsonrpc};
