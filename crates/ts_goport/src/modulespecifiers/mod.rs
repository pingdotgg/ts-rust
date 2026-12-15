//! Port of internal/modulespecifiers (compare.go, preferences.go,
//! specifiers.go, types.go, util.go).
//!
//! The package also needs small parts of internal/core, internal/stringutil
//! and internal/symlinks. The parts that only modulespecifiers calls are in
//! `deps.rs` and `symlinks.rs`. `host.rs` holds the Go `compiler.Program` methods that
//! implement `ModuleSpecifierGenerationHost`.

pub mod compare;
pub mod deps;
pub mod entrypoint_ending;
pub mod host;
pub mod preferences;
pub mod specifiers;
pub mod symlinks;
pub mod types;
pub mod util;

pub use compare::*;
pub use entrypoint_ending::*;
pub use host::ProgramHost;
pub use preferences::*;
pub use specifiers::*;
pub use types::*;
pub use util::*;

pub use crate::frontend::{semver, tspath};
