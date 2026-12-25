//! The memory of synthetic nodes.
//!
//! Go's garbage collector frees a node that nothing reaches. Here a node is
//! freed with the memory that was current on its thread when a factory made
//! it. That is the first of these that exists:
//!
//! 1. the memory of the factory (`NodeFactory::with_memory`): the emit of a
//!    file;
//! 2. the print memory, for the factory of a to-string call of the checker
//!    (`enter_print_scope`). The end of the call frees it;
//! 3. the memory of the innermost open scope: the lazy JSDoc and the tokens of
//!    a file (`with_node_memory`), or `enter_base_synthetic_owner`;
//! 4. the memory of the current language server program version
//!    (`open_synthetic_owner`);
//! 5. the memory of the thread (`free_synthetic_nodes`).
//!
//! All threads can read all nodes. After the memory is freed a new node can
//! get the handle of an old one, so a map that lives longer than its nodes
//! uses `Node::id` as the key. The parser does not use this file: its nodes
//! are in the memory of the parsed file (`NodeFactory::for_file`).

use super::source_file::forget_factory_files;
use crate::prelude::*;
use goport_cell::heap::Mark;
use std::marker::PhantomData;

/// A `NodeMemory` that is the current one of this thread at some time. A
/// clone is the same memory.
#[derive(Clone, Default)]
struct NodeHeap(Rc<NodeMemory>);

/// The memory of synthetic nodes. The drop frees the nodes.
pub struct NodeMemory {
    pub(super) nodes: Bump,
    /// The nodes of the to-string calls that ran while this memory was the
    /// current one. A call frees its nodes at its end, unless it is pinned.
    print: Bump,
    /// The factory SourceFiles of `nodes`: their data is not in it.
    files: RefCell<Vec<Node>>,
}

impl Default for NodeMemory {
    fn default() -> Self {
        Self::with_owner(0)
    }
}

impl NodeMemory {
    /// The memory of a parsed file (`goport_cell::heap::owner`).
    pub(super) fn with_owner(owner: u32) -> Self {
        Self::of(Bump::with_owner(owner))
    }

    /// The memory of an emit, which ends before the checker does
    /// (`goport_cell::heap::is_of_job`).
    #[must_use]
    pub fn of_job() -> Self {
        Self::of(Bump::of_job())
    }

    fn of(nodes: Bump) -> Self {
        Self {
            nodes,
            print: Bump::of_job(),
            files: RefCell::default(),
        }
    }

    /// Moves the nodes to a new `NodeMemory`, for example to give them to
    /// another thread. This one is empty then.
    #[must_use]
    pub fn take(&self) -> Self {
        Self {
            nodes: self.nodes.take(),
            print: self.print.take(),
            files: RefCell::new(self.files.take()),
        }
    }

    /// This thread uses the memory from now on, and the one that had it does
    /// not (`goport_cell::writers`).
    pub(crate) fn give_to_thread(&self) {
        self.nodes.give_to_thread();
        self.print.give_to_thread();
    }

    /// Frees the nodes. The next nodes take their memory.
    pub fn clear(&mut self) {
        forget_factory_files(&self.files.take());
        self.nodes.clear();
        self.print.clear();
    }

    /// Notes a new factory SourceFile of this memory.
    pub(super) fn note_factory_file(&self, file: Node) {
        self.files.borrow_mut().push(file);
    }
}

impl std::fmt::Debug for NodeMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NodeMemory({} bytes)", self.nodes.bytes())
    }
}

impl Drop for NodeMemory {
    fn drop(&mut self) {
        forget_factory_files(self.files.get_mut());
    }
}

#[derive(Default)]
struct Heaps {
    thread: NodeHeap,
    scope: Option<NodeHeap>,
    /// By `GoProgram::id`.
    programs: FxHashMap<u32, NodeHeap>,
    print: Option<PrintCall>,
}

/// The open to-string call.
struct PrintCall {
    heap: NodeHeap,
    start: Mark,
    /// The nodes of the call.
    nodes: Vec<Node>,
    depth: u32,
    pinned: bool,
}

thread_local! {
    static HEAPS: RefCell<Heaps> = RefCell::default();
}

impl Heaps {
    fn current(&self) -> &NodeHeap {
        if let Some(heap) = &self.scope {
            return heap;
        }
        // PERF: empty in the CLI.
        if !self.programs.is_empty()
            && let Some(program) = crate::core::try_prog()
            && let Some(heap) = self.programs.get(&program.id)
        {
            return heap;
        }
        &self.thread
    }
}

/// Runs `f` on the memory for a new synthetic node, list or text. `print`: the
/// factory is one of a to-string call (`NodeFactory::set_print_owned`).
#[inline]
pub(super) fn with_synthetic_heap<R>(print: bool, f: impl FnOnce(&Bump) -> R) -> R {
    HEAPS.with(|heaps| {
        let heaps = heaps.borrow();
        match &heaps.print {
            Some(call) if print => f(&call.heap.0.print),
            _ => f(&heaps.current().0.nodes),
        }
    })
}

/// Notes a new factory SourceFile of the current memory of the thread.
pub(super) fn note_factory_file(file: Node) {
    HEAPS.with(|heaps| heaps.borrow().current().0.note_factory_file(file));
}

// ── Scopes ────────────────────────────────────────────────────────────

impl NodeHeap {
    /// The new synthetic nodes of this thread go to this memory while the
    /// guard lives.
    fn enter(&self) -> NodeHeapScope {
        let outer = HEAPS.with(|heaps| heaps.borrow_mut().scope.replace(self.clone()));
        NodeHeapScope {
            outer,
            not_send: PhantomData,
        }
    }
}

/// From `enter_base_synthetic_owner`.
#[must_use = "new nodes go to the memory only while the scope lives"]
pub struct NodeHeapScope {
    outer: Option<NodeHeap>,
    not_send: PhantomData<*const ()>,
}

impl Drop for NodeHeapScope {
    fn drop(&mut self) {
        let outer = self.outer.take();
        HEAPS.with(|heaps| heaps.borrow_mut().scope = outer);
    }
}

/// Runs `f`. The synthetic nodes that it makes on this thread go to
/// `memory`, also when it panics.
pub(super) fn with_node_memory<R>(memory: &mut NodeMemory, f: impl FnOnce() -> R) -> R {
    struct GiveBack<'a>(&'a mut NodeMemory, NodeHeap);
    impl Drop for GiveBack<'_> {
        fn drop(&mut self) {
            *self.0 = self.1.0.take();
        }
    }
    let heap = NodeHeap(Rc::new(memory.take()));
    let _back = GiveBack(memory, heap.clone());
    let _scope = heap.enter();
    // The memory of a file: a lock keeps the threads apart.
    goport_cell::writers::allow(f)
}

/// The new synthetic nodes of this thread go to the memory of the thread
/// while the guard lives. Open it around code whose nodes a cache keeps
/// across program versions.
pub fn enter_base_synthetic_owner() -> NodeHeapScope {
    let thread = HEAPS.with(|heaps| heaps.borrow().thread.clone());
    thread.enter()
}

/// The synthetic nodes that this thread makes while program version `id` is
/// current go to memory of their own, until `free_synthetic_owner(id)`. The
/// language server calls it for each program version.
pub fn open_synthetic_owner(id: u32) {
    HEAPS.with(|heaps| {
        let old = heaps.borrow_mut().programs.insert(id, NodeHeap::default());
        assert!(old.is_none(), "synthetic owner {id} is opened twice");
    });
}

/// Frees the synthetic nodes of program version `id` on this thread, after
/// the answer to the client when that is better
/// (`gostd::local::drop_after_pause`).
pub fn free_synthetic_owner(id: u32) {
    let heap = HEAPS.with(|heaps| heaps.borrow_mut().programs.remove(&id));
    if let Some(heap) = heap {
        crate::gostd::local::drop_after_pause(Box::new(heap));
    }
}

/// Frees all synthetic nodes of this thread.
pub fn free_synthetic_nodes() {
    drop(HEAPS.take());
}

/// Keeps all synthetic nodes of this thread until the process ends: it ends
/// soon, and freeing takes time.
pub fn forget_synthetic_nodes() {
    std::mem::forget(HEAPS.take());
}

/// The bytes of the synthetic nodes of this thread that are not freed, in
/// whole pages.
#[must_use]
pub fn synthetic_live_bytes() -> usize {
    HEAPS.with(|heaps| {
        let heaps = heaps.borrow();
        [&heaps.thread]
            .into_iter()
            .chain(&heaps.scope)
            .chain(heaps.programs.values())
            .map(|heap| heap.0.nodes.bytes() + heap.0.print.bytes())
            .sum()
    })
}

// ── To-string calls ───────────────────────────────────────────────────

/// Opens a to-string call of the checker on this thread (Go
/// `getNodeBuilder`, whose callers defer its `release`). While it is open,
/// the nodes of a to-string factory (`NodeFactory::set_print_owned`) go to
/// the print memory. A nested call joins the open one. `exit_print_scope`
/// closes it.
pub fn enter_print_scope() {
    HEAPS.with(|heaps| {
        let heaps = &mut *heaps.borrow_mut();
        if let Some(call) = &mut heaps.print {
            call.depth += 1;
            return;
        }
        let heap = heaps.current().clone();
        heaps.print = Some(PrintCall {
            start: heap.0.print.mark(),
            heap,
            nodes: Vec::new(),
            depth: 1,
            pinned: false,
        });
    });
}

/// Keeps the nodes of the open to-string call: a cache that a later call
/// reads has one of them, or the call returns one. Does nothing outside a
/// call.
pub fn pin_print_scope() {
    HEAPS.with(|heaps| {
        if let Some(call) = &mut heaps.borrow_mut().print {
            call.pinned = true;
        }
    });
}

/// Notes a node of a to-string factory.
pub(super) fn note_print_node(node: Node) {
    HEAPS.with(|heaps| {
        if let Some(call) = &mut heaps.borrow_mut().print {
            call.nodes.push(node);
        }
    });
}

/// True when `node` is a node of the open to-string call.
#[must_use]
pub fn is_print_node(node: Node) -> bool {
    HEAPS.with(|heaps| match &heaps.borrow().print {
        Some(call) => call.heap.0.print.made_after(call.start, node.bits()),
        None => false,
    })
}

/// Closes a to-string call. At the end of the outermost call, it gives the
/// nodes of the call to `forget`, which removes them from the maps that have
/// them as keys, and then frees the nodes. It frees nothing for a pinned call
/// and during a panic.
pub fn exit_print_scope(forget: impl FnOnce(&[Node])) {
    let call = HEAPS.with(|heaps| {
        let print = &mut heaps.borrow_mut().print;
        let call = print.as_mut()?;
        call.depth -= 1;
        if call.depth > 0 { None } else { print.take() }
    });
    let Some(call) = call else { return };
    if call.pinned || std::thread::panicking() {
        return;
    }
    forget(&call.nodes);
    call.heap.0.print.rewind(call.start);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{GoProgram, enter_program, next_program_id};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    fn to_string_factory() -> NodeFactory {
        let factory = NodeFactory::new();
        factory.set_print_owned();
        factory
    }

    /// The nodes that the end of a to-string call frees.
    fn exit() -> Option<Vec<Node>> {
        let mut freed = None;
        exit_print_scope(|nodes| freed = Some(nodes.to_vec()));
        freed
    }

    // The end of a to-string call frees the nodes of the to-string factory
    // only. The next call uses the same memory, and `Node::id` never gives
    // an id twice.
    #[test]
    fn print_scope_frees_the_nodes_of_its_call() {
        let printer = to_string_factory();
        let plain = NodeFactory::new();
        let before = printer.new_identifier("before");

        enter_print_scope();
        let a = printer.new_identifier("a");
        let block = printer.new_block(printer.new_node_list(&[a, before]), false);
        let other = plain.new_identifier("other");
        assert!(is_print_node(a) && is_print_node(block));
        assert!(!is_print_node(before) && !is_print_node(other));
        assert_eq!(block.statements().to_vec(), vec![a, before]);
        let id = a.id();
        assert_eq!(exit(), Some(vec![a, block]));
        assert_eq!((before.text(), other.text()), ("before", "other"));

        enter_print_scope();
        let b = printer.new_identifier("b");
        assert_eq!(b, a);
        assert_eq!((b.text(), b.known_id()), ("b", 0));
        assert_ne!(b.id(), id);
        exit();
        assert!(!is_print_node(printer.new_identifier("after")));
    }

    #[test]
    fn a_pinned_print_scope_keeps_its_nodes() {
        let printer = to_string_factory();
        enter_print_scope();
        let kept = printer.new_identifier("kept");
        let list = printer.new_node_list(&[kept]);
        pin_print_scope();
        assert_eq!(exit(), None);
        assert!(!is_print_node(kept));
        enter_print_scope();
        let next = printer.new_identifier("next");
        assert_eq!(exit(), Some(vec![next]));
        assert_eq!(kept.text(), "kept");
        assert_eq!(list.nodes().to_vec(), vec![kept]);
    }

    #[test]
    fn nested_print_scopes_free_at_the_outermost_end() {
        let printer = to_string_factory();
        enter_print_scope();
        let outer = printer.new_identifier("outer");
        enter_print_scope();
        let inner = printer.new_identifier("inner");
        assert_eq!(exit(), None);
        assert_eq!(inner.text(), "inner");
        let late = printer.new_identifier("late");
        assert_eq!(exit(), Some(vec![outer, inner, late]));
    }

    #[test]
    fn a_print_scope_that_unwinds_keeps_its_nodes() {
        struct Scope;
        impl Drop for Scope {
            fn drop(&mut self) {
                assert_eq!(exit(), None);
            }
        }
        let printer = to_string_factory();
        let mut made = Node::NIL;
        let caught = catch_unwind(AssertUnwindSafe(|| {
            enter_print_scope();
            let _scope = Scope;
            made = printer.new_identifier("made");
            panic!("in a to-string call");
        }));
        assert!(caught.is_err());
        assert_eq!(made.text(), "made");
    }

    fn new_program() -> &'static GoProgram {
        Box::leak(Box::new(GoProgram {
            id: next_program_id(),
            options: Box::leak(Box::default()),
            single_threaded: false,
            state: goport_cell::once::OnceLock::new(),
            checks_as_go: Default::default(),
            shares_cores: Default::default(),
            checks_again: Default::default(),
            run_context: Default::default(),
            checker_count: Default::default(),
            checker_gate: Default::default(),
            shares_files: false,
        }))
    }

    // The nodes that a thread makes while a program version is current go
    // with it. The nodes from before stay.
    #[test]
    fn program_owner_frees_its_entries() {
        let program = new_program();
        let f = NodeFactory::new();
        let base = f.new_identifier("base");
        let before = synthetic_live_bytes();
        open_synthetic_owner(program.id);
        {
            let _program = enter_program(Some(program));
            let block = f.new_block(f.new_node_list(&[base]), false);
            assert_eq!(block.statements().to_vec(), vec![base]);
            assert!(synthetic_live_bytes() > before);
        }
        free_synthetic_owner(program.id);
        assert_eq!(synthetic_live_bytes(), before);
        assert_eq!(base.text(), "base");
    }

    // After a client pause the memory of a program version goes with the
    // next `drop_garbage`, after the answer to the client.
    #[test]
    fn owner_chunks_wait_for_drop_garbage_after_a_client_pause() {
        use crate::gostd::local;
        let program = new_program();
        local::keep_garbage();
        local::note_message_gap(std::time::Duration::from_millis(20));
        open_synthetic_owner(program.id);
        let owned = {
            let _program = enter_program(Some(program));
            NodeFactory::new().new_identifier("owned")
        };
        free_synthetic_owner(program.id);
        assert_eq!(synthetic_live_bytes(), 0);
        assert_eq!((local::garbage_len(), owned.text()), (1, "owned"));
        local::drop_garbage(|| false);
        assert_eq!(local::garbage_len(), 0);
    }

    // The nodes that a scope makes go with its memory. The nodes from before
    // and after are in the memory of the thread. A panic keeps the nodes that
    // the memory had.
    #[test]
    fn with_node_memory_keeps_the_nodes_of_its_scope() {
        let f = NodeFactory::new();
        let base = f.new_identifier("base");
        let live = synthetic_live_bytes();
        let mut memory = NodeMemory::default();
        let first = with_node_memory(&mut memory, || f.new_identifier("first"));
        let caught = catch_unwind(AssertUnwindSafe(|| {
            with_node_memory(&mut memory, || {
                let _ = f.new_identifier("second");
                panic!("in the scope");
            })
        }));
        assert!(caught.is_err());
        let after = f.new_identifier("after");
        assert_eq!(synthetic_live_bytes(), live);
        assert!(memory.nodes.bytes() > 0);
        assert_eq!(first.text(), "first");
        drop(memory);
        assert_eq!((base.text(), after.text()), ("base", "after"));
    }
}
