//! Shared types and the link stores of the Go port. Read `PORTING.md` first.
//!
//! A Go pointer to a shared object is a `Copy` handle here. Handle value
//! zero is Go `nil`, so Go `x == nil` is `x.is_nil()`.

/// The hasher of an `IndexMap` is always Fx, so these are other names for it.
pub use goport_cell::index_map::{IndexMap as FxIndexMap, IndexSet as FxIndexSet};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::sync::Arc;

use crate::flags::{CheckFlags, FlowFlags, NodeFlags, SymbolFlags};

pub use crate::ast::node::Node;

mod links;
mod symbols;
pub use goport_cell::heap::live_bytes;
pub use links::LinkStore;
pub use symbols::*;

/// Go `ast.PatternAmbientModule`.
#[derive(Clone, Debug)]
pub struct PatternAmbientModule {
    pub pattern_prefix: String,
    pub pattern_suffix: String,
    pub symbol: SymbolId,
}

/// Binder output for one source file. Go stores these on `ast.SourceFile`.
#[derive(Debug, Default)]
pub struct FileBindData {
    /// The memory of the symbols, tables and flow nodes of the file.
    pub heap: goport_cell::heap::Pages,
    /// Rust-only: the number of flow nodes (`checker/flow_skip.rs`).
    pub flow_count: u32,
    pub bind_diagnostics: Vec<Diagnostic>,
    pub symbol_count: i32,
    // PORT: Go also keeps `ClassifiableNames` here. Nothing reads it, so the
    // binder does not collect it.
    pub pattern_ambient_modules: Vec<PatternAmbientModule>,
    pub global_exports: SymbolTable,
    /// Rust-only: the binder gave an expando assignment (Go
    /// `bindDeferredExpandoAssignment`) a symbol. When false, no node of the
    /// file has an `ASSIGNMENT` symbol, so the declaration transformer skips
    /// its expando walk (`transform_source_file`).
    pub has_expando_assignments: bool,
    /// Rust-only: the class-like nodes in which the binder named a private
    /// identifier declaration (`Binder::get_private_name`),
    /// in the order of the first such name in each. Go's binder gives the
    /// class symbol its id there (binder.go:375); the port gives these ids
    /// after the bind (`program::bind_all`).
    pub private_name_classes: FxIndexSet<Node>,
    /// Rust-only: the nodes that assign to an expression, and the export
    /// specifiers, by position (`Checker::mark_node_assignments`).
    pub assignments: Vec<(i32, Node)>,
}

/// Go `*ast.Diagnostic`. Positions are Go positions (UTF-8 byte offsets).
/// `file` is the source file node, or nil for a global diagnostic.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub file: Node,
    /// The name of `file`, "" for nil. The compares read it: a checker of the
    /// API can keep a diagnostic longer than the file version lives.
    pub file_name: &'static str,
    pub pos: i32,
    pub end: i32,
    pub code: i32,
    pub category: crate::diagnostics::Category,
    /// Go `source` (tsgo#4712). When non-empty, a custom prefix (e.g. a
    /// content mapper's name) shown instead of "TS" before the code. It
    /// marks the diagnostic as coming from an external source whose ranges
    /// point into the file's original, untransformed text.
    pub source: String,
    /// Go `message`. The Go nil message is `crate::ast::NIL_MESSAGE`.
    pub message: &'static crate::diagnostics::Message,
    /// Go `messageText` (tsgo#4712): an already-localized message used when
    /// the message is nil, e.g. a diagnostic deserialized from an external
    /// process that owns its own localization.
    pub message_text: String,
    pub message_args: Vec<String>,
    pub message_chain: Vec<Diagnostic>,
    pub related_information: RelatedDiagnostics,
    pub reports_unnecessary: bool,
    pub reports_deprecated: bool,
    /// Go `skippedOnNoEmit`: dropped from semantic diagnostics when noEmit is set.
    pub skipped_on_no_emit: bool,
    /// Go `repopulateInfo`: lets an incremental build recompute a module
    /// resolution diagnostic chain. `Arc` because diagnostics cross the
    /// checker threads.
    pub repopulate_info: Option<std::sync::Arc<crate::ast::RepopulateDiagnosticInfo>>,
}

/// The related information of a diagnostic. All levels of a message chain have the
/// same list, as in Go, where they have the same slice: a chain can have thousands
/// of levels and as many related diagnostics. A change makes a copy for its owner.
#[derive(Clone, Default)]
pub struct RelatedDiagnostics(Option<std::sync::Arc<Vec<Diagnostic>>>);

impl From<Vec<Diagnostic>> for RelatedDiagnostics {
    fn from(list: Vec<Diagnostic>) -> Self {
        RelatedDiagnostics((!list.is_empty()).then(|| list.into()))
    }
}

// An empty list is the same as none.
impl PartialEq for RelatedDiagnostics {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl std::fmt::Debug for RelatedDiagnostics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl std::ops::Deref for RelatedDiagnostics {
    type Target = Vec<Diagnostic>;
    fn deref(&self) -> &Vec<Diagnostic> {
        static NONE: Vec<Diagnostic> = Vec::new();
        self.0.as_deref().unwrap_or(&NONE)
    }
}

impl std::ops::DerefMut for RelatedDiagnostics {
    fn deref_mut(&mut self) -> &mut Vec<Diagnostic> {
        std::sync::Arc::make_mut(self.0.get_or_insert_default())
    }
}

/// Go `...any` diagnostic arguments. Go formats each with `%v`; we use
/// `ToString`. Example: `args![self.type_to_string(t), count]`.
#[macro_export]
macro_rules! args {
    () => { $crate::core::no_args() };
    ($($arg:expr),* $(,)?) => {
        $crate::core::args_list([$($crate::core::Arg::text($arg)),*])
    };
}

/// A value of `args!`. A `String` moves into the list.
pub trait Arg {
    fn text(self) -> String;
}

impl Arg for String {
    fn text(self) -> String {
        self
    }
}

impl<T: ToString + ?Sized> Arg for &T {
    fn text(self) -> String {
        self.to_string()
    }
}

macro_rules! arg_texts {
    ($($t:ty),*) => {
        $(impl Arg for $t {
            fn text(self) -> String {
                self.to_string()
            }
        })*
    };
}
arg_texts!(
    u8,
    i32,
    u32,
    i64,
    usize,
    char,
    bool,
    crate::jsnum::Number,
    Name,
    goport_cell::atom::Known,
    std::borrow::Cow<'_, str>
);

/// `args![]`.
// SIZE: a call in the module. About 600 places write an empty list.
#[cfg_attr(not(target_family = "wasm"), inline(always))]
#[cfg_attr(target_family = "wasm", inline(never))]
#[must_use]
pub fn no_args() -> Vec<String> {
    Vec::new()
}

/// The list of `args!`. A function, so that the 850 places with arguments are
/// small.
#[inline(never)]
pub fn args_list<const N: usize>(args: [String; N]) -> Vec<String> {
    args.into()
}

// Go panics and unported hits: `gopanic.rs` in goport_util.
pub use goport_util::core::*;

/// Runs `f` and returns the text of the Go panic that it raises. Fails the
/// test when `f` does not panic or raises a plain Rust panic. Tests of the
/// Go `debug.*` sites (`gostd::debug`) use it. Not `cfg(test)`: the api
/// tests in ts_goport use it too, and `cfg(test)` is per crate.
#[doc(hidden)]
pub fn go_panic_text(f: impl FnOnce()) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("no panic");
    match payload.downcast::<GoPanic>() {
        Ok(p) => p.message,
        Err(_) => panic!("not a GoPanic"),
    }
}

/// Go `Program` as the checker sees it: one per program version (Go makes a
/// new `Program` for each edit). Read the current one with `prog()`. Its
/// files live in the file registry (`crate::ast::go_file`), and versions
/// share the file versions they have in common.
pub struct GoProgram {
    /// Unique in the process, from `next_program_id`. It keys the checker
    /// pool and the frontend of the program on the loading thread.
    pub id: u32,
    /// One leaked copy per distinct options value
    /// (`program::intern_compiler_options`), so program versions with the
    /// same options share it.
    pub options: &'static crate::options::CompilerOptions,
    /// Go `Program.SingleThreaded` (`NewProgram::single_threaded`).
    pub single_threaded: bool,
    /// Program state (`program::state()`). Set once, when the program is
    /// loaded. It has the tables of the version, which a release frees.
    // PORT: the shell (this struct with its state) stays leaked, because
    // checker code keeps `&'static GoProgram` borrows. It holds only small
    // values; the per-version data is in the tables.
    pub(crate) state: goport_cell::once::OnceLock<crate::program::ProgramState>,
    /// Fast mode is off for this program (`fast_mode::check_as_go`).
    pub(crate) checks_as_go: std::sync::atomic::AtomicBool,
    /// Three other projects of the build are checked at the same time
    /// (`Orchestrator::note_busy_depths`).
    pub(crate) shares_cores: std::sync::atomic::AtomicBool,
    /// A first check has given ids to the symbols (`program::restart_checkers`).
    pub(crate) checks_again: std::sync::atomic::AtomicBool,
    /// See `run_context`.
    pub(crate) run_context: goport_cell::once::OnceLock<crate::gostd::context::Context>,
    /// The number of checkers, when the owner of the program chose one
    /// (`program::set_checker_count`).
    pub(crate) checker_count: goport_cell::once::OnceLock<usize>,
    /// `program::set_checker_gate`.
    pub(crate) checker_gate: goport_cell::once::OnceLock<crate::program::CheckerGate>,
    /// Programs on other threads can have the files too (`SharedLoads`).
    pub(crate) shares_files: bool,
}

impl GoProgram {
    /// The context of the compile, build or watch that made this program. Go
    /// passes it to each call of the program (ts#64085). It is the background
    /// context for a program of another owner (the language server, the API),
    /// whose calls take a context of their own.
    #[must_use]
    pub fn run_context(&self) -> crate::gostd::context::Context {
        let context = self.run_context.get().cloned();
        context.unwrap_or_else(crate::gostd::context::background)
    }

    /// Go `ctx.Err() != nil` for `run_context`. It is one atomic load.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.run_context
            .get()
            .is_some_and(|ctx| ctx.err().is_some())
    }

    /// Sets `run_context`. The owner calls it once, before the program is used.
    pub fn set_run_context(&self, ctx: &crate::gostd::context::Context) {
        let _ = self.run_context.set(ctx.clone());
    }
}

static NEXT_PROGRAM_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// A new `GoProgram::id`: 1 for the first program of the process, then 2, 3...
#[must_use]
pub fn next_program_id() -> u32 {
    NEXT_PROGRAM_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// The current program of this thread. Const init with no destructor,
    /// so `prog()` reads it with one thread-local load.
    static CURRENT: std::cell::Cell<Option<&'static GoProgram>> =
        const { std::cell::Cell::new(None) };
}

/// The program of a one-program process (`set_prog`). A thread with no
/// current program reads it. A multi-program process never sets it, so a
/// missed `enter_program` panics and does not read the wrong program.
static DEFAULT: goport_cell::once::OnceLock<&'static GoProgram> =
    goport_cell::once::OnceLock::new();

/// Set by `register_program_version`. Then `set_prog` panics.
static MULTI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True in a multi-program process (watch, language server, tests): a
/// program version was registered, and `release_program` can free checkers.
#[inline]
pub fn is_multi_program() -> bool {
    MULTI.load(std::sync::atomic::Ordering::Relaxed)
}

/// Installs the program of a one-program process and makes it current on
/// this thread. Call once.
pub fn set_prog(program: &'static GoProgram) {
    assert!(
        !MULTI.load(std::sync::atomic::Ordering::SeqCst),
        "set_prog in a multi-program process"
    );
    assert!(DEFAULT.set(program).is_ok(), "GoProgram already installed");
    CURRENT.set(Some(program));
}

/// Registers a program version of a multi-program process (watch, language
/// server, tests). It does not make `program` current; use `enter_program`.
pub fn register_program_version(program: &'static GoProgram) {
    MULTI.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        DEFAULT.get().is_none(),
        "program version {} registered in a one-program process",
        program.id
    );
}

/// Sets the current program of this thread with no restore. Only for thread
/// setup (`program::WorkerSeed` on checker and bind threads).
pub fn set_thread_program(program: Option<&'static GoProgram>) {
    CURRENT.set(program);
}

/// Makes `program` current on this thread until the scope drops. `None`
/// clears it, for example while the frontend parses a new version.
#[must_use = "the program is current only while the scope lives"]
pub fn enter_program(program: Option<&'static GoProgram>) -> ProgramScope {
    ProgramScope {
        previous: CURRENT.replace(program),
        _not_send: std::marker::PhantomData,
    }
}

/// From `enter_program`. On drop it restores the previous current program.
/// It is `!Send`, so it drops on the thread that made it.
pub struct ProgramScope {
    previous: Option<&'static GoProgram>,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Drop for ProgramScope {
    fn drop(&mut self) {
        CURRENT.set(self.previous);
    }
}

/// The current program of this thread, or `None`. The ported parser reads
/// nodes before the program exists.
#[inline]
#[must_use]
pub fn try_prog() -> Option<&'static GoProgram> {
    CURRENT.get().or_else(default_prog)
}

/// `try_prog` on a thread with no current program.
#[cold]
#[inline(never)]
fn default_prog() -> Option<&'static GoProgram> {
    DEFAULT.get().copied()
}

/// The current program of this thread. Go code reads nodes without a
/// context; this is how node accessors reach the AST.
#[inline]
#[must_use]
pub fn prog() -> &'static GoProgram {
    try_prog().expect("no current program; use core::enter_program")
}

// Go: core/version.go:8 version
// This is a var so it can be overridden by ldflags.
// PORT: Go release builds set it with `-ldflags -X ...core.version=<v>`
// (Herebyfile.mjs getReleaseBuildFlags). The port reads the build-time env
// var GOPORT_BUILD_VERSION instead (build-release.sh: RELEASE_VERSION).
// Without it the value is the one of the npm build of the pinned commit
// (Go's default is `7.2.0-dev`).
pub(crate) const VERSION: &str = match option_env!("GOPORT_BUILD_VERSION") {
    Some(version) => version,
    None => "7.2.0-dev.20261208.1",
};

// Go: core/version.go:10 Version
pub fn version() -> &'static str {
    VERSION
}

// Go: core/version.go:14 versionMajorMinor
// PORT: a const, so a GOPORT_BUILD_VERSION with no second '.' stops the
// build where Go panics at start.
const VERSION_MAJOR_MINOR: &str = {
    let bytes = VERSION.as_bytes();
    let mut seen_major = false;
    let mut i = 0;
    loop {
        assert!(i < bytes.len(), "invalid version string");
        if bytes[i] == b'.' {
            if seen_major {
                break;
            }
            seen_major = true;
        }
        i += 1;
    }
    VERSION.split_at(i).0
};

// Go: core/version.go:31 VersionMajorMinor
pub fn version_major_minor() -> &'static str {
    VERSION_MAJOR_MINOR
}
