//! Shared handles and stores for the Go port. Read `PORTING.md` first.
//!
//! Every Go pointer to a shared object becomes a `Copy` handle. Handle value
//! zero is Go `nil`, so Go `x == nil` ports to `x.is_nil()`.

use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::sync::Arc;

/// `IndexMap` with the Fx hasher. Keys are small ids or short names, so Fx
/// is faster than SipHash. Iteration order is still insertion order.
pub type FxIndexMap<K, V> = IndexMap<K, V, FxBuildHasher>;
/// `IndexSet` with the Fx hasher.
pub type FxIndexSet<K> = indexmap::IndexSet<K, FxBuildHasher>;

use crate::flags::{CheckFlags, FlowFlags, NodeFlags, SymbolFlags};

macro_rules! handle {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Debug)]
        pub struct $name(pub u32);

        impl $name {
            /// Go `nil`.
            pub const NIL: Self = Self(0);

            #[must_use]
            pub const fn is_nil(self) -> bool {
                self.0 == 0
            }

            #[must_use]
            pub const fn is_some(self) -> bool {
                self.0 != 0
            }

            /// Arena index. Arenas keep a dummy entry at index 0.
            #[must_use]
            pub const fn index(self) -> usize {
                self.0 as usize
            }

            /// Returns `None` for nil.
            #[must_use]
            pub const fn get(self) -> Option<Self> {
                if self.0 == 0 { None } else { Some(self) }
            }
        }
    };
}

handle!(
    /// Go `*InferenceContext`: an index into `Checker::inference_contexts`.
    InferenceContextId
);

/// Go `*ast.Node` (and every alias: `*ast.Expression`, `*ast.TypeNode`,
/// `*ast.SourceFile`, ...). High 32 bits: file id in the file registry
/// (`ast/store.rs`). For a ported-parser file this is also its store id.
/// Low 32 bits: `crate::astdata::NodeId::index() + 1`. Zero is nil.
/// Node methods (kind, parent, fields, binder data) live in `crate::ast`.
#[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Debug)]
pub struct Node(pub u64);

goport_cell::scalar_newtype!(Node: u64;);

impl Node {
    pub const NIL: Self = Self(0);

    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0 != 0
    }

    #[must_use]
    pub const fn get(self) -> Option<Self> {
        if self.0 == 0 { None } else { Some(self) }
    }

    #[inline]
    #[must_use]
    pub fn new(file: usize, node: crate::astdata::NodeId) -> Self {
        // After freeze, a store file resolves every child id with no store
        // borrow: an alias-free store gives the slot 0 value for id 0 and
        // the raw handle `(file << 32) | (id + 1)` for any other id, with no
        // table load; a store with alias slots reads the record of the id.
        // The synthetic file has no store, so it takes the slow path.
        if let Some(n) = crate::ast::frozen_resolve_store_id(file, node) {
            return n;
        }
        Self::new_slow(file, node)
    }

    #[inline(never)]
    fn new_slow(file: usize, node: crate::astdata::NodeId) -> Self {
        // Child ids inside factory-made nodes live in the synthetic id space.
        if file == crate::ast::SYNTHETIC_NODE_FILE {
            return crate::ast::resolve_synthetic_id(node);
        }
        Self::new_store_slow(file, node)
    }

    /// `new_slow` for a file that is not the synthetic file.
    // PERF: synthread1. Out of line, so the synthetic read in `new_slow`
    // has a small frame (2 saved registers in the goport tsgo, 5 on R237)
    // and reads the slot with no call: the emit transforms resolve a child
    // id of factory data there for most child reads (uprobes on R237, VS
    // Code `--singleThreaded`: 16M more `new_slow` calls with emit than
    // with `--noEmit`).
    #[inline(never)]
    fn new_store_slow(file: usize, node: crate::astdata::NodeId) -> Self {
        // Child ids inside nodes of a ported-parser file are store slots.
        if let Some(n) = crate::ast::try_resolve_store_id(file, node) {
            return n;
        }
        Self(((file as u64) << 32) | (node.index() as u64 + 1))
    }

    /// File id in the file registry (`crate::ast::go_file`).
    #[must_use]
    pub const fn file_index(self) -> usize {
        (self.0 >> 32) as usize
    }

    #[must_use]
    pub fn node_id(self) -> crate::astdata::NodeId {
        crate::astdata::NodeId::new(((self.0 & 0xffff_ffff) - 1) as u32)
    }
}

mod links;
mod symbols;
pub use goport_cell::heap::live_bytes;
pub use links::{LinkStore, NodeIndex};
pub use symbols::*;

/// Go `ast.PatternAmbientModule`.
#[derive(Clone, Debug)]
pub struct PatternAmbientModule {
    pub pattern_prefix: String,
    pub pattern_suffix: String,
    pub symbol: SymbolId,
}

/// Binder output for one node. Go stores these on the node itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeBindData {
    pub symbol: SymbolId,
    pub local_symbol: SymbolId,
    pub locals: SymbolTable,
    pub next_container: Node,
    pub flow_node: FlowNodeId,
    pub end_flow_node: FlowNodeId,
    pub return_flow_node: FlowNodeId,
    /// Go `NodeFlags` bits the binder ORs into `node.Flags`.
    pub added_flags: NodeFlags,
}

/// AST node records, step 2: the binder fields of one node that are not in
/// its `NodeRecord` (`ast/store.rs`, which holds the symbol, the added
/// flags and, for a node with no entry here, the flow node). Most nodes
/// have none of them: only locals containers, exported declarations and
/// function-like nodes do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeBindExtra {
    pub local_symbol: SymbolId,
    pub locals: SymbolTable,
    pub next_container: Node,
    pub end_flow_node: FlowNodeId,
    pub return_flow_node: FlowNodeId,
    /// Go `FlowNodeData().FlowNode` of the node: astmem1 P3, its record
    /// has the extras index in place of the flow node (`ast::BIND_EXTRA`).
    /// The bind sets it (`binder::NodeBindRecords`); `of` leaves it nil.
    pub flow_node: FlowNodeId,
}

impl NodeBindExtra {
    /// The fields of `data` that are not in the record, with a nil flow
    /// node.
    #[inline]
    #[must_use]
    pub fn of(data: &NodeBindData) -> Self {
        NodeBindExtra {
            local_symbol: data.local_symbol,
            locals: data.locals,
            next_container: data.next_container,
            end_flow_node: data.end_flow_node,
            return_flow_node: data.return_flow_node,
            flow_node: FlowNodeId::NIL,
        }
    }

    /// The empty fields: a node with no extras entry.
    pub const NONE: Self = NodeBindExtra {
        local_symbol: SymbolId::NIL,
        locals: SymbolTable::NIL,
        next_container: Node::NIL,
        end_flow_node: FlowNodeId::NIL,
        return_flow_node: FlowNodeId::NIL,
        flow_node: FlowNodeId::NIL,
    };
}

/// AST node records, step 2: the binder fields of the nodes of one bound
/// file that are not in their records (`NodeBindExtra`). The `bind` word of
/// a record holds the index + 1 of its entry with `ast::BIND_EXTRA`, or a
/// flow node (`FileNodeBind::extra`).
/// The bind makes the entries (`binder::NodeBindRecords`).
#[derive(Debug, Default)]
pub struct FileNodeBind {
    extras: Box<[NodeBindExtra]>,
}

impl FileNodeBind {
    /// The extras entries that the install made.
    #[must_use]
    pub fn new(extras: Vec<NodeBindExtra>) -> Self {
        FileNodeBind {
            extras: extras.into_boxed_slice(),
        }
    }

    /// The extras entry whose index + 1 is `extra`: the `bind` word of a
    /// record that has `ast::BIND_EXTRA`, with that bit cleared (never 0).
    #[inline]
    #[must_use]
    pub fn extra(&self, extra: u32) -> &NodeBindExtra {
        &self.extras[extra as usize - 1]
    }

    /// The extras entries.
    #[must_use]
    pub fn extras(&self) -> &[NodeBindExtra] {
        &self.extras
    }
}

/// Binder output for one source file. Go stores these on `ast.SourceFile`.
#[derive(Default)]
pub struct FileBindData {
    /// The memory of the symbols, tables and flow nodes of the file.
    pub heap: goport_cell::heap::Pages,
    /// The flow nodes by `FlowNodeId::index`.
    pub flow_nodes: Vec<FlowNodeId>,
    pub bind_diagnostics: Vec<Diagnostic>,
    pub symbol_count: i32,
    // PORT: Go also keeps `ClassifiableNames` here. Nothing reads it, so the
    // binder does not collect it.
    pub pattern_ambient_modules: Vec<PatternAmbientModule>,
    pub global_exports: SymbolTable,
    /// Go `JSGlobalAugmentations`.
    pub js_global_augmentations: SymbolTable,
    /// Go `SourceFile.CommonJSModuleIndicator` (set by the binder).
    pub common_js_module_indicator: Node,
    /// Rust-only: the binder gave an expando assignment (Go
    /// `bindDeferredExpandoAssignment`) a symbol. When false, no node of the
    /// file has an `ASSIGNMENT` symbol, so the declaration transformer skips
    /// its expando walk (`transform_source_file`).
    pub has_expando_assignments: bool,
    /// Rust-only: the class-like nodes in which the binder named a private
    /// identifier declaration (`get_symbol_name_for_private_identifier`),
    /// in the order of the first such name in each. Go's binder gives the
    /// class symbol its id there (binder.go:375); the port gives these ids
    /// after the bind (`program::bind_all`).
    pub private_name_classes: Vec<Node>,
}

/// Go `*ast.Diagnostic`. Positions are Go positions (UTF-8 byte offsets).
/// `file` is the source file node, or nil for a global diagnostic.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub file: Node,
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
    pub related_information: Vec<Diagnostic>,
    pub reports_unnecessary: bool,
    pub reports_deprecated: bool,
    /// Go `skippedOnNoEmit`: dropped from semantic diagnostics when noEmit is set.
    pub skipped_on_no_emit: bool,
    /// Go `repopulateInfo`: lets an incremental build recompute a module
    /// resolution diagnostic chain. `Arc` because diagnostics cross the
    /// checker threads.
    pub repopulate_info: Option<std::sync::Arc<crate::ast::RepopulateDiagnosticInfo>>,
}

/// Go `...any` diagnostic arguments. Go formats each with `%v`; we use
/// `ToString`. Example: `args![self.type_to_string(t), count]`.
#[macro_export]
macro_rules! args {
    ($($arg:expr),* $(,)?) => { vec![$(::std::string::ToString::to_string(&$arg)),*] };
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

/// One version of a loaded source file: one per file id. The file registry
/// (`ast/store.rs`) owns it from `publish_file_stores` on, or the
/// `FileVersion` of a freeable file version (lsshells M3b); read it with
/// `crate::ast::go_file` (a `FileRef` guard) or `crate::ast::with_go_file`.
/// Program versions that share a file version share this value. Parser
/// data is ready when the file is published. The binder fills the
/// `OnceLock` fields once per file version.
pub struct GoFile {
    /// The `SourceFile` node. Its nodes live in a node store (`ast::store`).
    pub root: Node,
    /// Go `node.Flags` from the parser for each node, indexed by
    /// `NodeId::index()`. It includes the Go parser context flags.
    pub parser_flags: Vec<NodeFlags>,
    /// Go `ast.SourceFile` fields that the parser and program set.
    pub info: crate::program::SourceFileInfo,
    /// The binder fields of the nodes that are not in their node records
    /// (`ast/store.rs`, `NodeRecord`): set by the install with the records.
    pub node_bind: std::sync::OnceLock<FileNodeBind>,
    pub file_bind: std::sync::OnceLock<FileBindData>,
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
    // The file order of the program (`source_file_order`) is in its tables,
    // so a release frees it (lsshells M2c).
    /// Program state (`program::state()`). Set once, after the files are
    /// published.
    // PORT: the shell (this struct with its state) stays leaked, because
    // checker code keeps `&'static GoProgram` borrows. It holds only small
    // values; the per-version data is in the tables.
    pub(crate) state: std::sync::OnceLock<crate::program::ProgramState>,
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
static DEFAULT: std::sync::OnceLock<&'static GoProgram> = std::sync::OnceLock::new();

/// Set by `register_program_version`. Then `set_prog` panics.
static MULTI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True in a multi-program process (watch, language server, tests): a
/// program version was registered, and `release_program` can free checkers.
#[inline]
pub fn is_multi_program() -> bool {
    MULTI.load(std::sync::atomic::Ordering::Relaxed)
}

/// Installs the program of a one-program process and makes it current on
/// this thread. Call once. The caller publishes the files of the program
/// first (`crate::ast::publish_file_stores`).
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
// Without it the value is Go's default, as in the pinned reference build.
pub(crate) const VERSION: &str = match option_env!("GOPORT_BUILD_VERSION") {
    Some(version) => version,
    None => "7.1.0-beta",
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
