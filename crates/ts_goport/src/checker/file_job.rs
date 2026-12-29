//! What belongs to the check of a file. Not in Go.
//!
//! A checker of Go keeps its errors, and its marks for the checks that run
//! once, for all files that it checks. So what it says about a file can
//! depend on the files before. In exact mode one `FileJob` does the same for
//! all files of a checker.
//!
//! The workers of one start (`checker/worker.rs`) take the files one by one,
//! and each file is a job of its own (`begin_file`, `end_file`). The result
//! is what Go says with one checker for each file:
//! - the job starts with the errors that the start found in the file;
//! - a computation can find work for the job of another file: a node to
//!   check later (`ForeignNodes`);
//! - a job can find an error in another file (`Reach`);
//! - a use of a private member in another file counts only when Go checks
//!   that file first, with the same checker (`ForeignNodes::hidden_uses`).
//!
//! # The errors of a fact
//!
//! Who reads a public fact does not meet the errors of its computation. So they
//! are a part of what it gives away: each waits among the private values
//! (`Report`), and it is public when the values are. From then on it stays,
//! also when a computation around the fact is lost. After the last job the
//! program adds it to the errors of its file (`fast_check::Pass`). The check of
//! that file needs the fact too, so in Go it finds the error.
//!
//! When two threads compute a fact, both can keep its error: equal ones are
//! dropped at the end. A fact stays private when its error is not the same for
//! all jobs: an error of a cycle or of a limit, one that only who asks finds,
//! or one that belongs to the first place in a file (`Checker::only_for_job`).

use crate::checker::checker_p18::repeated_export_error;
use crate::checker::costs::{FOUND_CALLBACK, FOUND_DROPPED, FOUND_ERROR};
use crate::checker::frames::{Found, Report, Reported};
use crate::checker::store_stats::Stats;
use crate::checker::worker::keep_heap;
use crate::effect::RelationError;
use crate::effect::flow_types::FlowTypes;
use crate::gostd::context;
use crate::prelude::*;
use goport_cell::index_map::Entry;
use goport_cell::list::Word;
use goport_cell::once::OnceLock;
use goport_cell::store_only::StoreOnly;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What the check of a file makes, and what it has checked.
#[derive(Default)]
pub struct FileJob {
    pub diagnostics: DiagnosticsCollection,
    /// Who needs each error of `diagnostics`, in a store.
    reach: Vec<Reach>,
    pub suggestion_diagnostics: DiagnosticsCollection,
    pub deferred_diagnostic_callbacks: Vec<Callback>,
    /// The reach of the callback that runs. All its errors have it.
    callback: Option<Reach>,
    /// The errors of this callback that all need. When the callback has ended:
    /// it can be lost.
    reported: Vec<usize>,
    /// The number of `Report`s.
    reports: u32,
    /// The public errors that a lost computation has left (`undo`), and that
    /// were not found again.
    kept: Vec<usize>,
    /// Who needs the errors of the code that runs, when their file does not
    /// find each of them (`Checker::report_to_reader`, `report_first`).
    special: Option<Reach>,
    pub renamed_binding_elements_in_types: Vec<Node>,
    pub reported_unreachable_nodes: FxIndexSet<Node>,
    /// Go `AssertionLinks.exprType`, for `check_assertion_deferred`: the last
    /// type of the expression that was found. It can come from an inference
    /// that runs. So another job must not see it, but in a public fact
    /// (`AssertedType`).
    pub assertion_types: FxHashMap<Node, TypeId>,
    /// In a store: the types of `assertion_types` that come from the first
    /// pass over the arguments of a call. They count only when the call fails.
    pub early_assertion_types: FxHashMap<Node, TypeId>,
    /// The number of errors before each check.
    checked: FxIndexMap<(Once, u32), usize>,
    /// How many errors in other files the job has found that were not public at
    /// once.
    errors: usize,
    /// How often the job has found an error or added a callback, also one that
    /// it had before. It only grows.
    pub(super) finds: u32,
    /// How often `only_for_job` was called.
    only_for_job: Cell<u32>,
    files: FileLinks,
    /// Effect-TS/tsgo patches 002 and 004 `SourceFileLinks.relationErrors`:
    /// the relation errors of each source file, for Effect rules. Kept only
    /// when the program has Effect diagnostics options.
    pub relation_errors: FxHashMap<Node, Vec<RelationError>>,
    pub flow_types: FlowTypes,
    /// How many of the nodes in `ForeignNodes` this job has.
    taken: usize,
    /// How to take back each change of a running computation, in a store.
    // The lists of nodes that the file must check later stay: the deferred
    // nodes, the ones for the check of unused names and the renamed elements.
    // A fact that has added one can be public now, so nobody computes it
    // again. A second entry does nothing: equal errors are dropped.
    log: Vec<Undo>,
    /// Each list of statements is checked from its end
    /// (`fast_check::check_backwards`).
    pub(super) backwards: bool,
    /// The flow loops with a trail that the job has met (`flow_order.rs`).
    met_loops: FxIndexSet<FlowLoopKey>,
    /// The check of the file must begin again (`Ended::AllLost`).
    pub(super) is_lost: bool,
    /// The check of the file can lose an error that others find: in a print
    /// inside of a print, of a callback that a callback has added, or in the
    /// body of a `with` statement.
    pub hides_errors: bool,
    /// A computation that has lost an error in this way is lost itself. When it
    /// runs again, it can report the error: Go keeps the value of the first run.
    has_lost_hidden: bool,
    /// The job has dropped an error in a print inside of a print.
    pub(crate) drops_errors: bool,
    /// Nodes that other jobs have left came last here (`take_foreign_nodes`). Go
    /// checks them between the others.
    pub(crate) has_late_nodes: bool,
    pub(crate) doubts: RefCell<Vec<FileDoubt>>,
    /// How many facts were computed when each of the open texts began
    /// (`serialization_level`).
    pub(super) texts: Vec<usize>,
    /// The files for which the facts of this job have found something.
    found_for: FxHashSet<Node>,
    /// A circle goes through a function in the body of another function of this
    /// file. Go defers its check when it checks the outer one. That is earlier
    /// when a statement asks for the return type of the outer one first, and this
    /// job does not see it when another job has made that type. So the circle can
    /// start at another place, and `backwards` does not show it.
    pub(crate) has_inner_cycle: bool,
    /// The functions of other files whose return type this job has made.
    pub(crate) asked_returns: Vec<Node>,
    /// A value needs itself, and no error tells it.
    pub(super) has_silent_cycle: bool,
    /// `expect_cycle_error` was called, and no error of a cycle came after it.
    expects_cycle_error: bool,
    /// A callback of a public fact has read what only this job knows. In Go who
    /// needs the fact makes that text itself. So it also finds there what only a
    /// reader finds (`report_to_reader`).
    pub(crate) has_private_text: bool,
    /// For `Checker::ask_module_exports`.
    pub(super) asked_exports: Vec<SymbolId>,
    /// `Checker::report_first` has reported an error.
    has_first_place: bool,
    /// `Checker::end_check` was called.
    has_ended: bool,
    /// The next use of a name is in a text (`Checker::resolve_printed_name`).
    pub(super) prints_name: bool,
    outputs: StoreOnly<Outputs>,
}

/// What the job of a file in a store needs to make the outputs of the file.
#[derive(Default)]
pub(crate) struct Outputs {
    /// The file of the job. `Checker::checking_file` is it only while the check
    /// of the file runs.
    pub(super) file: Node,
    /// The checkers that have checked the file again, in another order or as
    /// Go. They do not run. When there is one, the outputs of the file can
    /// depend on what is checked before (`file_jobs::answer_in_job`).
    pub others: Others,
    /// The types that the outputs of a file without a check have asked for.
    questions: Vec<Question>,
    /// A print has lost the values of the check (`Ended::AllLost`).
    pub(super) is_check_lost: bool,
    pub(super) visible: Visible,
    /// `FileJob::emits`.
    pub(super) is_emitting: bool,
}

/// Checkers beside the one of the thread. The heap of a worker holds objects
/// that all use, so also a panic does not free it.
#[derive(Default)]
pub(crate) struct Others(pub Vec<Box<Checker>>);

impl Drop for Others {
    fn drop(&mut self) {
        let others = self.0.drain(..);
        others
            .filter(|other| other.has_frames())
            .for_each(keep_heap);
    }
}

/// A type that an output needs.
#[derive(Clone, Copy)]
pub(super) enum Question {
    Declaration(Node),
    ReturnType(Node),
    Expression(Node),
}

/// What an emit knows about the declarations. An export of another file can
/// make one visible, and it must not depend on time if this file sees that
/// (`Checker::make_visible`).
#[derive(Clone, Default)]
pub(super) struct Visible {
    /// Go `DeclarationLinks.isVisible`.
    pub nodes: FxHashMap<Node, bool>,
    /// Go `DeclarationFileLinks.aliasesMarked` of the file of the job.
    pub aliases_marked: bool,
}

/// Go `sourceFileLinks`.
#[derive(Default)]
struct FileLinks {
    places: FxHashMap<Node, usize>,
    links: Vec<SourceFileLinks>,
    /// The file of the last `get`, and its place.
    // PERF: nearly all calls are for the file of the call before.
    last: (Node, usize),
}

impl FileLinks {
    fn get(&mut self, file: Node) -> &mut SourceFileLinks {
        if self.last.0 != file || self.links.is_empty() {
            let place = *self.places.entry(lasting(file)).or_insert(self.links.len());
            if place == self.links.len() {
                self.links.push(SourceFileLinks::default());
            }
            self.last = (file, place);
        }
        &mut self.links[self.last.1]
    }

    fn find(&self, file: Node) -> Option<&SourceFileLinks> {
        Some(&self.links[*self.places.get(&file)?])
    }
}

/// Who needs an error of a job, or what a callback reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    /// This job. When the error is in another file, the job of that file finds
    /// it itself, because each fact that has met it is private.
    Job,
    /// A statement has found it: also the file of the error, when it comes
    /// after the file of this job. In Go it shows when one checker has both
    /// files: the errors of a file are taken right after its check.
    #[default]
    Later,
    /// The file of the error in any case: a public fact has met it.
    All,
}

/// Why the check of another file can have another result than its job. The job
/// does not see it when it takes the fact from this one.
#[derive(Clone, Debug)]
pub(crate) enum FileDoubt {
    /// The file has an error from a callback of this job, with a text that only
    /// this job knows. The text in Go is the one of its own check.
    Text(Node),
    /// The text of such an error has met this one. So who needs the first one
    /// has both.
    Error(Diagnostic),
    /// This declaration has a use in a text, or in an expression that the check
    /// of the file leaves to the readers (`Checker::symbol_referenced`).
    Use(Node),
    /// Go drops an error of the first file when the check of the second one is
    /// the first that needs its fact. No second one: that can be any file.
    Dropped(Node, Node),
}

/// The files for which the computation of a fact has found something
/// (`Checker::note_in_facts`).
#[derive(Clone, Default)]
struct FoundInFact {
    /// For the errors: how many texts of other errors of the computation they
    /// have been in. Go drops the ones in two and more.
    errors: [FxHashSet<Node>; 3],
    /// For the callbacks. Go drops them when another callback is the first to ask
    /// for the fact.
    callbacks: FxHashSet<Node>,
}

impl FoundInFact {
    /// `texts` of this computation have read what has found `other`.
    fn add_errors(&mut self, other: &FoundInFact, texts: usize) {
        for (at, errors) in other.errors.iter().enumerate() {
            self.errors[(at + texts).min(2)].extend(errors);
        }
    }
}

/// Go `deferredDiagnosticCallbacks`. It belongs to the computation that has
/// added it, as an error does.
pub struct Callback {
    run: Rc<dyn Fn(&mut Checker)>,
    reach: Reach,
}

/// The errors of a cycle. A checker reports a cycle where it enters it, so the
/// place depends on what it has checked before.
pub(crate) const CYCLE_CODES: [i32; 14] = [
    1062, 2303, 2310, 2313, 2456, 2502, 2506, 2577, 2716, 4109, 4110, 7022, 7023, 7024,
];

/// The `CYCLE_CODES` that Go reports only with `noImplicitAny`
/// (`Checker::reports_circles`).
pub(crate) const IMPLICIT_ANY_CODES: [i32; 3] = [7022, 7023, 7024];

/// The step that takes back one change of a job.
#[derive(Clone, Copy, Debug)]
enum Undo {
    /// A new error. In a file that is checked: `FileJob::errors`.
    Error,
    ErrorCount,
    Suggestion,
    /// The error at this place in the list has more related information. It
    /// had this many before.
    MoreText(usize, usize),
    /// The error at this place was found again (`FileJob::has_kept`).
    Kept(usize),
    Callback,
    UnreachableNode,
    Check,
    MetLoop,
    /// The requested and the missing helpers of the file.
    Helpers(Node, ExternalEmitHelpers, ExternalEmitHelpers),
    /// A new relation error in the file.
    RelationError(Node),
    /// An error that Go loses (`Checker::keeps_error`).
    Hidden,
    /// The signature of a function has got more from the context. It had these
    /// type parameters and this `this` before (`FileJob::late_signatures`).
    Signature(SignatureId, List<TypeId>, SymbolId),
}

/// A check that runs once for each symbol or node.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Once {
    /// Go `DeclaredTypeLinks.typeParametersChecked`.
    TypeParameters,
    /// Go `DeclaredTypeLinks.indexSignaturesChecked`.
    IndexSignatures,
    /// Go `DeclaredTypeLinks.interfaceChecked`.
    Interface,
    /// Go `DeclaredTypeLinks.enumChecked`.
    Enum,
    /// Go `ModuleSymbolLinks.exportsChecked`.
    Exports,
    /// Go `Checker.mergedExportsChecked` (ts#64566).
    MergedExports,
    /// Go `Checker.constructorOrFunctionChecked` (ts#64739).
    FunctionOrConstructor,
    /// Go `NodeCheckFlagsTypeChecked`, and `Checker.nonExistentProperties`,
    /// which says the same of the name of a property.
    Node,
    /// `Node`, for a callback that reports for all. It must report also what
    /// the job has reported only for itself.
    PublicNode,
    /// Go `SourceFileLinks.externalHelpersModule` has a value.
    HelpersModule,
    /// Go `NodeLinks.hasReportedStatementInAmbientContext`.
    AmbientStatement,
    /// Not in Go, and no check: the job has asked for the variances of the
    /// symbol before those of the other types of its group.
    Variances,
    /// The signature of a function expression (checker.go:10430).
    Signature,
    /// Not in Go: the job has marked what the alias `import a = b` leads to
    /// (`mark_alias_symbol_as_referenced`).
    AliasTarget,
}

/// The nodes that a thread found in the files of other jobs, by the index of
/// the file. The job of the file checks them.
pub(crate) struct ForeignNodes {
    /// `None`: the program does not check the file.
    // PERF: most files have none, so their memory comes with the first one. To
    // write it for all files took 1 ms for VS Code, before the first check.
    files: Vec<Option<OnceLock<Box<Mutex<NodesOfFile>>>>>,
    /// True for each of `files` that the running pass does not check, as the
    /// ones that an incremental check leaves out.
    without_job: Vec<AtomicBool>,
    /// The facts that have found something, by `Slot::code`.
    found: Mutex<FxHashMap<u64, FoundInFact>>,
    /// A fact has asked for the type of the `exports` of a JS file
    /// (`Checker::ask_module_exports`).
    asks_for_exports: AtomicBool,
}

#[derive(Default)]
struct NodesOfFile {
    nodes: FxIndexSet<Node>,
    /// The job has ended, and `nodes` are all nodes that it has checked later.
    has_ended: bool,
    /// The nodes for the check of unused names, and the renamed elements in
    /// types. The job of the file finds the ones of its statements itself.
    unused_names: Vec<Node>,
    renamed_elements: Vec<Node>,
    /// The private members of the classes here that another file uses, with the
    /// index of that file.
    uses: FxHashSet<(SymbolId, usize)>,
    /// The private members that are not used here. Each has an error.
    unused: FxHashSet<SymbolId>,
    /// The errors here of public facts that no check has found.
    errors: Vec<Diagnostic>,
    /// What `Checker::leave_repeated_export` got.
    repeated_exports: FxHashSet<(Node, Node, Name)>,
}

impl ForeignNodes {
    /// With the nodes that the start found.
    pub fn new(start: &FileJob) -> Self {
        let files = crate::program::checked_files();
        let mut nodes = Vec::new();
        for &file in &files {
            let index = file.file_index();
            if nodes.len() <= index {
                nodes.resize_with(index + 1, || None);
            }
            nodes[index] = Some(OnceLock::new());
        }
        let nodes = Self {
            without_job: nodes.iter().map(|_| AtomicBool::new(false)).collect(),
            files: nodes,
            found: Mutex::default(),
            asks_for_exports: AtomicBool::new(false),
        };
        for file in files {
            if let Some(links) = start.files.find(file)
                && !links.deferred_nodes.is_empty()
                && let Some(mut found) = nodes.of(file)
            {
                found.nodes = links.deferred_nodes.clone();
            }
        }
        nodes
    }

    fn found(&self) -> MutexGuard<'_, FxHashMap<u64, FoundInFact>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A pass starts that checks the files with a `has_job` of true. Each of its
    /// workers calls this before its first job.
    pub fn begin_pass(&self, has_job: impl Fn(usize) -> bool) {
        for (file, without_job) in self.without_job.iter().enumerate() {
            without_job.store(!has_job(file), Ordering::Relaxed);
        }
    }

    fn has_job(&self, file: Node) -> bool {
        let without_job = self.without_job.get(file.file_index());
        without_job.is_none_or(|without_job| !without_job.load(Ordering::Relaxed))
    }

    fn of(&self, file: Node) -> Option<MutexGuard<'_, NodesOfFile>> {
        let nodes = self.files.get(file.file_index())?.as_ref()?;
        let nodes = nodes.get_or_init(Box::default);
        Some(nodes.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn keep_errors(&self, job: &FileJob) {
        for (error, is_public) in job.shared_errors() {
            if is_public
                && error.file().is_some()
                && let Some(mut found) = self.of(error.file())
            {
                found.errors.push(error.clone());
            }
        }
    }

    /// The errors of the public facts that jobs have found before or after the
    /// check of their file. The check of the file of the error does not find
    /// them again.
    pub fn errors(&self) -> Vec<Diagnostic> {
        let files = self.files.iter().flatten().filter_map(OnceLock::get);
        files
            .flat_map(|found| {
                let found = found.lock().unwrap_or_else(PoisonError::into_inner);
                found.errors.clone()
            })
            .collect()
    }

    /// The errors of `Checker::leave_repeated_export`, each one time.
    pub fn repeated_exports(&self) -> Vec<Diagnostic> {
        let mut errors = Vec::new();
        for found in self.files.iter().flatten().filter_map(OnceLock::get) {
            let found = found.lock().unwrap_or_else(PoisonError::into_inner);
            for &(node, star, name) in &found.repeated_exports {
                errors.push(repeated_export_error(node, star, name));
            }
        }
        errors
    }

    /// The unused private members that another file uses: the index of that file,
    /// and each declaration of the member.
    pub fn hidden_uses(&self) -> Vec<(usize, Node)> {
        let mut hidden = Vec::new();
        for found in self.files.iter().flatten().filter_map(OnceLock::get) {
            let found = found.lock().unwrap_or_else(PoisonError::into_inner);
            let uses = found.uses.iter();
            for &(member, user) in uses.filter(|(member, _)| found.unused.contains(member)) {
                // Go reports each declaration of a member.
                let declarations = member.declarations().into_iter();
                hidden.extend(declarations.map(|declaration| (user, declaration)));
            }
        }
        hidden
    }
}

impl FileJob {
    fn note_doubt(&self, doubt: FileDoubt) {
        self.doubts.borrow_mut().push(doubt);
    }

    /// True when Go can report another error than the job, because it does the
    /// same work in another order: one that the job has dropped, or one of
    /// `report_first` at another place.
    pub(crate) fn drops_other_errors(&self) -> bool {
        self.has_lost_hidden || self.has_first_place || self.drops_errors && self.has_late_nodes
    }

    /// The caller has a value that is in a cycle. It reports that at once, or
    /// nobody does.
    pub(super) fn expect_cycle_error(&mut self) {
        self.has_silent_cycle |= self.expects_cycle_error;
        self.expects_cycle_error = true;
    }

    /// True when the errors of the job do not tell each cycle.
    pub(crate) fn has_silent_cycle(&self) -> bool {
        self.has_silent_cycle || self.expects_cycle_error
    }

    pub(crate) fn outputs(&mut self) -> &mut Outputs {
        if !self.outputs.is_some() {
            self.outputs = StoreOnly::new(true, Outputs::default);
        }
        self.outputs.get_mut().expect("a program with a store")
    }

    /// The outputs of the file are made now (`Checker::begin_emit`). Go does
    /// that after the check of all files, so nobody sees an error of it.
    pub(crate) fn emits(&self) -> bool {
        self.outputs
            .get()
            .is_some_and(|outputs| outputs.is_emitting)
    }

    /// True for the first question of this job for the type of `symbol`, the
    /// `module` or the `exports` of a JS file.
    pub(super) fn asks_for_exports(&mut self, symbol: SymbolId) -> bool {
        let is_first = !self.asked_exports.contains(&symbol);
        if is_first {
            self.asked_exports.push(symbol);
        }
        is_first
    }

    pub fn with_errors(errors: impl IntoIterator<Item = Diagnostic>) -> Self {
        let mut job = Self::default();
        job.add_public_errors(errors);
        job
    }

    /// Adds errors that their file has in any case.
    fn add_public_errors(&mut self, errors: impl IntoIterator<Item = Diagnostic>) {
        for error in errors {
            let count = self.diagnostics.all().len();
            let at = self.diagnostics.add_at(error);
            if at == count {
                self.log.push(Undo::Error);
            }
            self.reach.resize(self.diagnostics.all().len(), Reach::Job);
            self.reach[at] = Reach::All;
        }
    }

    /// The errors that other jobs need, and true for each that its file has in
    /// any case (`Reach::All`). The others are for a file that comes later. Go
    /// checks no file twice or backwards, so what only a statement of the other
    /// checkers has found does not count.
    pub(crate) fn shared_errors(&self) -> impl Iterator<Item = (&Diagnostic, bool)> {
        let own = self.errors_from(Reach::Later);
        let others = self.outputs.get().into_iter();
        let others = others.flat_map(|outputs| &outputs.others.0);
        own.chain(others.flat_map(|other| other.job.errors_from(Reach::All)))
    }

    fn errors_from(&self, from: Reach) -> impl Iterator<Item = (&Diagnostic, bool)> {
        (self.diagnostics.all().iter().zip(&self.reach))
            .filter(move |&(_, &reach)| reach >= from)
            .map(|(error, &reach)| (error, reach == Reach::All))
    }

    /// The `shared_errors` that their files have in any case.
    pub(crate) fn public_errors(&self) -> impl Iterator<Item = (&Diagnostic, bool)> {
        self.shared_errors().filter(|&(_, is_public)| is_public)
    }

    /// The fact that has found an error or added a callback is public.
    pub(super) fn make_public(&mut self, found: Found) {
        match found {
            Found::Error(at) => self.reach[at] = Reach::All,
            Found::Callback(at) => self.deferred_diagnostic_callbacks[at].reach = Reach::All,
        }
    }

    /// A deferred callback runs. What it adds is dropped, as in Go.
    pub(super) fn is_in_callback(&self) -> bool {
        self.callback.is_some()
    }

    /// Moves when the running computation finds something for the list of a file.
    pub(super) fn found(&self) -> (u32, u32) {
        (self.finds, self.only_for_job.get())
    }

    /// The number of changes that `undo` can take back. Each computation keeps
    /// the one of its start. A memo that `undo` does not know keeps nothing of
    /// a call that has moved it.
    #[inline(always)]
    pub(crate) fn changes(&self) -> u32 {
        self.log.len() as u32
    }

    /// The signatures that have got more from a context since `changes` was
    /// `mark`, with the type parameters and the `this` that they had before.
    pub(super) fn late_signatures(&self, mark: u32) -> Vec<(SignatureId, List<TypeId>, SymbolId)> {
        let changes = self.log.iter().skip(mark as usize);
        let late = changes.filter_map(|change| match *change {
            Undo::Signature(signature, type_parameters, this) => {
                Some((signature, type_parameters, this))
            }
            _ => None,
        });
        late.collect()
    }

    /// No computation runs, so nothing is taken back any more.
    pub(super) fn keep_changes(&mut self) {
        self.log.clear();
    }

    /// Takes back all changes but the first `mark` ones, and not what a public
    /// fact has reported: nobody computes it again. Returns how many errors are
    /// gone.
    pub(super) fn undo(&mut self, mark: u32) -> usize {
        let mark = mark as usize;
        if self.log.len() <= mark {
            return 0;
        }
        let errors = self.diagnostics.all().len();
        let (mut kept, mut suggestions) = (errors, self.suggestion_diagnostics.all().len());
        let mut callbacks = self.deferred_diagnostic_callbacks.len();
        for undo in self.log.split_off(mark).into_iter().rev() {
            match undo {
                Undo::Error => kept -= 1,
                Undo::ErrorCount => self.errors -= 1,
                Undo::Suggestion => suggestions -= 1,
                Undo::MoreText(at, related) => {
                    let error = self.diagnostics.at_mut(at);
                    let related = error.related_information()[..related].to_vec();
                    error.set_related_info(related);
                }
                Undo::Callback => callbacks -= 1,
                Undo::UnreachableNode => {
                    let nodes = &mut self.reported_unreachable_nodes;
                    nodes.truncate(nodes.len() - 1);
                }
                Undo::Kept(at) => self.kept.push(at),
                Undo::Check => self.checked.truncate(self.checked.len() - 1),
                Undo::MetLoop => self.met_loops.truncate(self.met_loops.len() - 1),
                Undo::Helpers(file, requested, missing) => {
                    let links = self.files.get(file);
                    links.requested_external_emit_helpers = requested;
                    links.missing_external_emit_helpers = missing;
                }
                Undo::RelationError(file) => {
                    self.relation_errors.entry(file).or_default().pop();
                }
                Undo::Hidden => self.has_lost_hidden = true,
                // `Checker::undo_changes` has done it.
                Undo::Signature(..) => {}
            }
        }
        let public = (kept..errors).filter(|&at| self.reach.get(at) == Some(&Reach::All));
        let public: Vec<_> = public
            .map(|at| self.diagnostics.all()[at].clone())
            .collect();
        self.diagnostics.truncate(kept);
        self.reach.truncate(kept);
        self.kept.retain(|&at| at < kept);
        self.add_public_errors(public);
        self.kept.extend(kept..self.diagnostics.all().len());
        for callback in self.deferred_diagnostic_callbacks.split_off(callbacks) {
            if callback.reach == Reach::All {
                self.deferred_diagnostic_callbacks.push(callback);
                self.log.push(Undo::Callback);
            }
        }
        self.suggestion_diagnostics.truncate(suggestions);
        errors - self.diagnostics.all().len()
    }
}

impl FileJob {
    /// True when a lost computation has found this error and left it here. So
    /// it is not a second one, as when Go finds it twice.
    pub(super) fn has_kept(&mut self, error: &Diagnostic) -> bool {
        let errors = self.diagnostics.all();
        let is_same = |&at: &usize| equal_diagnostics(&errors[at], error);
        let Some(found) = self.kept.iter().position(is_same) else {
            return false;
        };
        let at = self.kept.swap_remove(found);
        self.log.push(Undo::Kept(at));
        true
    }
}

/// The place of a deferred node in the list of Go: the start of the statement,
/// the variable, the parameter or the class member that it is in. None in code
/// that is deferred itself: such a node comes when Go checks that code.
pub(super) fn deferred_place(node: Node) -> Option<i32> {
    let mut place = None;
    let mut at = node;
    loop {
        let parent = at.parent();
        if parent.is_nil() {
            return place;
        }
        let is_member = is_class_like(parent);
        let is_piece = is_member
            || is_statement(at)
            || is_variable_declaration(at)
            || at.kind() == SyntaxKind::Parameter;
        if is_piece && place.is_none() {
            place = Some(at.pos());
        }
        at = parent;
        let is_deferred = is_function_expression_or_arrow_function(at)
            || is_class_expression(at)
            || is_object_literal_expression(at.parent()) && is_method_or_accessor(at)
            || matches!(
                at.kind(),
                SyntaxKind::JsxElement | SyntaxKind::JsxSelfClosingElement
            );
        if is_deferred {
            return None;
        }
    }
}

/// Adds `node` to `mine`, and before it the functions around it that are in
/// `nodes`. Go meets a function before the ones in it. Other jobs can leave the
/// inner one first (`Checker::finds_alone`), and a check that starts there
/// resolves the call around it inside of itself.
fn add_after_outer(mine: &mut FxIndexSet<Node>, nodes: &FxIndexSet<Node>, node: Node) {
    let mut outer = get_containing_function(node);
    while outer.is_some() {
        if nodes.contains(&outer) && !mine.contains(&outer) {
            add_after_outer(mine, nodes, outer);
            break;
        }
        outer = get_containing_function(outer);
    }
    mine.insert(node);
}

impl Checker {
    /// The job of `file` starts.
    pub(crate) fn begin_file(&mut self, file: Node) {
        #[cfg(debug_assertions)]
        {
            self.recheck = super::recheck::Recheck::new();
        }
        goport_cell::stress::pause_at(goport_cell::stress::Place::Job);
        let errors = self.start_errors.iter();
        let errors = errors.filter(|error| error.file == file).cloned();
        self.job = FileJob::with_errors(errors);
        if self.has_frames() {
            self.job.outputs().file = file;
            self.drop_ended_resolutions();
            #[cfg(debug_assertions)]
            self.check_rest();
        }
        self.begin_order(file);
        let has_rules = self.has_frames() && self.compiler_options.effect.is_some();
        self.job.flow_types = FlowTypes::new(has_rules, FxHashMap::default);
    }

    /// A job starts with nothing of the last one on the stacks: the values there
    /// are gone with their job.
    #[cfg(debug_assertions)]
    fn check_rest(&self) {
        for (name, left) in [
            ("open_iifes", self.open_iifes.len()),
            ("open_tables", self.open_tables.len()),
            ("open_members", self.open_members.len()),
            ("resolving_object_types", self.resolving_object_types.len()),
            ("instantiation_stack", self.instantiation_stack.len()),
            ("in_check_identifier", self.in_check_identifier.len()),
            (
                "contextual_binding_patterns",
                self.contextual_binding_patterns.len(),
            ),
            ("type_resolutions", self.type_resolutions.len()),
            ("variance_stack", self.variance_stack.len()),
            ("variance_group", self.variance_group.len()),
            ("call_resolution_stack", self.call_resolution_stack.len()),
            ("flow_loop_stack", self.flow_loop_stack.len()),
            ("contextual_infos", self.contextual_infos.len()),
            (
                "inference_context_infos",
                self.inference_context_infos.len(),
            ),
            ("awaited_type_stack", self.awaited_type_stack.len()),
            (
                "reverse_mapped_source_stack",
                self.reverse_mapped_source_stack.len(),
            ),
            (
                "reverse_mapped_target_stack",
                self.reverse_mapped_target_stack.len(),
            ),
            ("active_mappers", self.active_mappers.len()),
            ("shared_flows", self.shared_flows.len()),
            ("antecedent_types", self.antecedent_types.len()),
            (
                "conditional_constraint_depth",
                self.conditional_constraint_depth as usize,
            ),
            ("generic_mapped_depth", self.generic_mapped_depth as usize),
            ("constant_depth", self.constant_depth as usize),
            ("inline_level", self.inline_level as usize),
            ("serialization_level", self.serialization_level as usize),
            ("members_in_progress", self.members_in_progress as usize),
            ("resolution_start", self.resolution_start as usize),
            (
                "is_inference_partially_blocked",
                usize::from(self.is_inference_partially_blocked),
            ),
            (
                "within_unreachable_code",
                usize::from(self.within_unreachable_code),
            ),
            ("was_canceled", usize::from(self.was_canceled)),
            (
                "flow_analysis_disabled",
                usize::from(self.flow_analysis_disabled),
            ),
        ] {
            assert!(left == 0, "a job has left {name}: {left}");
        }
    }

    /// As `begin_file`, for a file that has been checked and has these errors.
    pub(crate) fn begin_checked_file(&mut self, file: Node, diagnostics: DiagnosticsCollection) {
        self.job = FileJob {
            diagnostics,
            ..FileJob::default()
        };
        let links = self.source_file_links(file);
        links.type_checked = true;
        links.unused_checked = true;
        links.effect_checked = true;
    }

    /// As `begin_file`, for a check of the file of `first` from its end
    /// (`fast_check::check_backwards`). Nobody reports what it finds, so no other
    /// job gets a fact with an error from it.
    pub(crate) fn begin_file_backwards(&mut self, file: Node, first: &FileJob) {
        self.begin_file_again(file, first);
        self.job.backwards = true;
        self.job.special = Some(Reach::Job);
    }

    /// An output asks for a type. A job without a check keeps the question for
    /// `ask_backwards`.
    pub(super) fn note_question(&mut self, question: Question) {
        let (Question::Declaration(node) | Question::ReturnType(node) | Question::Expression(node)) =
            question;
        let _ = lasting(node);
        if self.has_frames() && !self.has_checked_file() {
            self.job.outputs().questions.push(question);
        }
    }

    /// As `begin_file`, for the outputs of the file of `first`, which is not
    /// checked. It finds the types that `first` has asked for, from the last to
    /// the first.
    // Not the check of the file: Go does not run it then, and it could have no
    // end.
    pub(crate) fn ask_backwards(&mut self, file: Node, first: &mut FileJob) {
        self.begin_file_backwards(file, first);
        let questions = std::mem::take(&mut first.outputs().questions);
        for question in questions.into_iter().rev() {
            self.run_statement(|c| match question {
                Question::Declaration(declaration) => {
                    let symbol = c.get_symbol_of_declaration(declaration);
                    if symbol.is_some() {
                        c.get_type_of_symbol(symbol);
                    }
                }
                Question::ReturnType(declaration) => {
                    let signature = c.get_signature_from_declaration(declaration);
                    c.get_return_type_of_signature(signature);
                }
                Question::Expression(expression) => {
                    c.get_regular_type_of_expression(expression);
                }
            });
        }
    }

    /// As `begin_file`, for a check of the file of `first` in which the types of
    /// other jobs are nested where only their order decides
    /// (`fast_check::check_in_other_order`).
    pub(crate) fn begin_file_in_other_order(&mut self, file: Node, first: &Checker) {
        self.begin_file_again(file, &first.job);
        self.job.special = Some(Reach::Job);
        self.type_ids.join_job(&first.type_ids);
        self.job_order.join_trials(&first.job_order);
        self.job_order.in_other_order = true;
        (self.job_order.went_on).clone_from(&first.job_order.went_on);
    }

    /// As `begin_file`, for the second check of the file of `first`. The facts
    /// of the first check are there, so it does not find their errors.
    fn begin_file_again(&mut self, file: Node, first: &FileJob) {
        self.begin_file(file);
        let errors = first.public_errors().map(|(error, _)| error.clone());
        self.job.add_public_errors(errors);
    }

    /// The check of `file` is lost. It begins again, and finds the values of the
    /// other threads.
    #[cold]
    pub(super) fn begin_lost_file(&mut self, file: Node) {
        self.begin_lost_job(file);
        let foreign = self.foreign_nodes.get();
        if let Some(mut found) = foreign.and_then(|foreign| foreign.of(file)) {
            found.has_ended = false;
            found.unused.clear();
        }
    }

    /// This job has checked its file. It can print the file without that
    /// (`FileJobs::run_rest`).
    pub(super) fn has_checked_file(&self) -> bool {
        let outputs = self.job.outputs.get();
        let links = outputs.and_then(|outputs| self.find_source_file_links(outputs.file));
        links.is_some_and(|links| links.type_checked)
    }

    /// A print has lost the values of the check of its file. Some of them are
    /// right only when the check makes them, so the file is checked again. Its
    /// errors are known. When it finds others, the order of the jobs decides.
    #[cold]
    pub(super) fn check_lost_file(&mut self) {
        if !self.has_checked_file() || self.is_canceled() {
            return;
        }
        let file = self.job.outputs().file;
        let ctx = context::background();
        let errors = self.get_diagnostics_exported(&ctx, file).len();
        let outputs = std::mem::take(self.job.outputs());
        // The first check has told its signs. In this one, a loop that the first
        // one has walked counts as a loop of another job.
        let limit = self.limit_decides.get();
        let (first, cycle) = (self.first_file_decides.get(), self.cycle_decides);
        let has_open_order = self.has_open_order.get();
        let open_imports = self.job_order.open_imports.take();
        self.begin_lost_job(file);
        let again = self.get_diagnostics_exported(&ctx, file).len();
        self.limit_decides.set(limit);
        self.first_file_decides.set(first || again != errors);
        self.cycle_decides = cycle;
        self.has_open_order.set(has_open_order);
        self.job_order.open_imports.replace(open_imports);
        *self.job.outputs() = outputs;
    }

    fn begin_lost_job(&mut self, file: Node) {
        Stats::add(|stats| &stats.lost_files, 1);
        let mut old = std::mem::take(&mut self.job);
        self.end_file();
        self.was_canceled = false;
        self.begin_file_again(file, &old);
        self.job.backwards = old.backwards;
        self.job.special = old.special;
        self.job.has_ended = old.has_ended;
        self.job.has_lost_hidden = old.has_lost_hidden || old.hides_errors;
        // The facts that they are about can be public.
        self.job.doubts = std::mem::take(&mut old.doubts);
        // As for a lost statement (`FileJob::undo`, `FileJob::log`).
        let callbacks = old.deferred_diagnostic_callbacks.into_iter();
        let callbacks = callbacks.filter(|callback| callback.reach == Reach::All);
        self.job.deferred_diagnostic_callbacks.extend(callbacks);
        self.job.renamed_binding_elements_in_types = old.renamed_binding_elements_in_types;
        let links = old.files.get(file);
        let deferred_nodes = std::mem::take(&mut links.deferred_nodes);
        let identifier_check_nodes = std::mem::take(&mut links.identifier_check_nodes);
        let mine = self.source_file_links(file);
        mine.deferred_nodes = deferred_nodes;
        mine.identifier_check_nodes = identifier_check_nodes;
        self.forget_signs();
    }

    /// The check of the file is over, and the job makes its outputs now. Go does
    /// that after the check of all files, so nobody sees an error of it. A fact
    /// with one is only for this job: a check that needs the fact, too, must find
    /// the error.
    pub(crate) fn end_check(&mut self) {
        self.job.has_ended = true;
    }

    /// The job has worked for a file before or after the check of the file. So
    /// this keeps the errors of the facts that are public now, for the check of
    /// their files (`ForeignNodes::errors`).
    pub(crate) fn keep_errors(&mut self) {
        for other in &mut self.job.outputs().others.0 {
            other.produce_deferred_diagnostics();
        }
        self.produce_deferred_diagnostics();
        if let Some(foreign) = self.foreign_nodes.get() {
            foreign.keep_errors(&self.job);
        }
    }

    /// The job ends. Nothing that only this job can know stays in the checker.
    pub(crate) fn end_file(&mut self) {
        self.job = FileJob::default();
        self.open_variances = OpenVariances::default();
        self.frames.drop_private_values();
        // PERF: `infer_memo`, `union_calls` and `applicable_index_infos` stay.
        // They keep only what comes from final values.
        self.infer_memo.end_job();
        self.flow_type_cache.clear();
        self.resolved_specifiers.clear();
        self.aliases_in_exports.clear();
        self.popped_contextual_info = Default::default();
        // It keeps the texts of types. Who prints a type asks for the types of
        // its parts, and what comes after that can depend on it. It also has
        // the module specifiers of the texts, and each job must look them up
        // itself (`modulespecifiers::host::Lookups`).
        self.forget_node_builder();
    }

    /// The running computation needs something that each job must find itself.
    // A checker that is no worker has one job for all its files, and no
    // `end_file`. There each such value would stay private until the end.
    pub(crate) fn only_for_job(&self) {
        if self.foreign_nodes.is_some() {
            let calls = &self.job.only_for_job;
            calls.set(calls.get() + 1);
            self.never_final();
        }
    }

    /// Runs a check that reports only the first place of its file, and what is
    /// first depends on the job. So each job must find these errors itself.
    pub(crate) fn report_first<T>(&mut self, check: impl FnOnce(&mut Self) -> T) -> T {
        let errors = self.job.diagnostics.all().len();
        let result = self.with_special_errors(Reach::Job, check);
        if self.job.diagnostics.all().len() > errors {
            self.job.has_first_place = true;
        } else {
            self.is_not_first();
        }
        result
    }

    /// As `report_first`, for a place that is not the first one of this job. The
    /// nodes that other jobs have left come last here, and Go checks them
    /// between the others. So this place can be the first one in Go.
    pub(crate) fn is_not_first(&mut self) {
        if self.job.has_first_place && self.job.taken > 0 {
            self.first_decides();
        }
    }

    /// Runs code with errors in the file of a declaration that only who uses
    /// the declaration finds, not each check of that file. So each job that
    /// needs the fact must find them.
    pub(crate) fn report_to_reader<T>(&mut self, compute: impl FnOnce(&mut Self) -> T) -> T {
        self.with_special_errors(Reach::Later, compute)
    }

    /// A walk over the exports of another module has found an error in this one:
    /// `node`, an `export *`, has an export `name` that `star` has, too
    /// (`repeated_export_error`). The check of the file finds others when the walk
    /// has left out modules that it had before. So this is no error of the job. The
    /// file is checked again when it does not have it (`Pass::results`). False in a
    /// checker of Go, which has all errors itself.
    // Not `report_to_reader`: each job then makes the exports of the module
    // again, and 6,000 files that import from a large one need 14 GB.
    pub(crate) fn leave_repeated_export(&self, node: Node, star: Node, name: Name) -> bool {
        let Some(foreign) = self.foreign_nodes.get() else {
            return false;
        };
        if let Some(mut found) = foreign.of(get_source_file_of_node(node)) {
            found.repeated_exports.insert((node, star, name));
        }
        true
    }

    /// True when only this job finds that `symbol`, of another file, is used: in
    /// a text, or in what only a reader evaluates (`report_to_reader`). Then it
    /// is a doubt about that file.
    pub(crate) fn leaves_use(&mut self, symbol: SymbolId, meaning: SymbolFlags) -> bool {
        let is_printed = std::mem::take(&mut self.job.prints_name);
        // `job.special` is set without a store, too, and there nobody evaluates
        // the declaration again.
        if !is_printed && (self.job.special != Some(Reach::Later) || !self.has_frames())
            || self.reference_kinds(symbol).contains(meaning)
        {
            return false;
        }
        let declarations = symbol.declarations();
        let first = declarations.first().copied();
        let first = first.filter(|&it| get_source_file_of_node(it) != self.checking_file);
        let Some(declaration) = first else {
            return false;
        };
        self.job.note_doubt(FileDoubt::Use(declaration));
        if !is_printed {
            self.only_for_job();
        }
        true
    }

    /// True when only this job finds what the running code finds in `file`,
    /// another one (`report_to_reader`). The emit of a file that was not checked
    /// (it has a syntax error) is a job of this file, too.
    pub(crate) fn finds_for_reader(&self, file: Node) -> bool {
        self.job.special == Some(Reach::Later)
            && file != self.checking_file
            && file != self.job_order.file
    }

    /// `resolve` looks for a name of a node that a text or an output copies. When
    /// it is a name of another file, the check of that file does not count the
    /// use, because it does not make this text.
    pub(crate) fn resolve_printed_name(
        &mut self,
        resolve: impl FnOnce(&mut Self) -> SymbolId,
    ) -> SymbolId {
        self.job.prints_name = self.has_frames();
        let symbol = resolve(self);
        self.job.prints_name = false;
        symbol
    }

    /// Go asks for the type of a comment on an assignment, a property or an
    /// export, and does not check the type node. So only who needs the members of
    /// that type evaluates the nodes in a function type or a literal in it.
    pub(crate) fn is_type_for_reader(&self, node: Node) -> bool {
        if get_source_file_of_node(node) == self.checking_file {
            return false;
        }
        let (mut node, mut is_in_members) = (node, false);
        loop {
            let parent = node.parent();
            match parent.kind() {
                SyntaxKind::BinaryExpression
                | SyntaxKind::PropertyAssignment
                | SyntaxKind::ShorthandPropertyAssignment
                | SyntaxKind::ExportAssignment => {
                    return is_in_members && parent.type_() == node;
                }
                SyntaxKind::FunctionType
                | SyntaxKind::ConstructorType
                | SyntaxKind::TypeLiteral
                | SyntaxKind::MappedType => is_in_members = true,
                _ if parent.is_nil()
                    || is_statement(parent)
                    || is_declaration_statement(parent) =>
                {
                    return false;
                }
                _ => {}
            }
            node = parent;
        }
    }

    /// Runs `check` for the initializer of a parameter or of a part of its
    /// pattern. Without a body the check of the parameter ends before it needs
    /// the type (`check_variable_like_declaration`).
    pub(crate) fn check_part_of_parameter<T>(
        &mut self,
        declaration: Node,
        check: impl FnOnce(&mut Self) -> T,
    ) -> T {
        if self.has_frames() && node_is_missing(get_containing_function(declaration).body()) {
            self.report_to_reader(check)
        } else {
            check(self)
        }
    }

    /// Runs `report` for the type of `declaration`. When the check of its file
    /// does not ask for this type, only who uses the declaration finds the error.
    pub(crate) fn report_declaration(&mut self, declaration: Node, report: impl FnOnce(&mut Self)) {
        if self.has_frames() && self.only_readers_ask(declaration) {
            self.report_to_reader(report);
        } else {
            report(self);
        }
    }

    /// The check of a file asks for the type of the member that a parameter
    /// property declares. That is not the one of the parameter when the member
    /// has another declaration before this one. For a binding pattern it asks
    /// only for the types of the parts, and it leaves out a parameter with an
    /// initializer in a function without a body (checker.go:6038 to 6072). The
    /// check of `Object.defineProperty(exports, "a", ..)` is the one of a call.
    fn only_readers_ask(&mut self, declaration: Node) -> bool {
        if is_call_expression(declaration) {
            return true;
        }
        if is_binary_expression(declaration) {
            return false;
        }
        if is_parameter_property_declaration(declaration, declaration.parent())
            && (self.get_symbol_of_declaration(declaration)).value_declaration() != declaration
        {
            return true;
        }
        is_binding_pattern(declaration.name())
            || declaration.initializer().is_some()
                && is_part_of_parameter_declaration(declaration)
                && node_is_missing(get_containing_function(declaration).body())
    }

    /// Runs a trial (`try_out`): Go does not always do this work here. So no
    /// other job gets a fact with an error, a callback or a node for its file.
    pub(super) fn find_alone<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        self.with_special_errors(Reach::Job, run)
    }

    /// `find_alone` or `report_first` runs.
    fn finds_alone(&self) -> bool {
        self.job.special == Some(Reach::Job)
    }

    fn with_special_errors<T>(&mut self, reach: Reach, run: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.job.special.replace(reach);
        let result = run(self);
        self.job.special = outer;
        result
    }

    /// True when the job did not run this check of a symbol or node before.
    pub(crate) fn first_check(&mut self, mut check: Once, object: impl Word) -> bool {
        let job = &mut self.job;
        let object = object.to_bits();
        if check == Once::Node {
            if job.callback == Some(Reach::All) {
                check = Once::PublicNode;
            } else if job.checked.contains_key(&(Once::PublicNode, object)) {
                return false;
            }
        }
        match job.checked.entry((check, object)) {
            Entry::Vacant(entry) => {
                entry.insert(job.errors);
                self.log_change(Undo::Check);
                true
            }
            Entry::Occupied(entry) => {
                // An error of the check belongs to each fact that needs the
                // check, and this one does not find it.
                if *entry.into_mut() != job.errors {
                    self.only_for_job();
                }
                // The values of the check can be gone, and with them the circle
                // that it has closed.
                if self.is_lost() {
                    self.never_final();
                }
                false
            }
        }
    }

    /// `first_check` was called before. A read, so it leaves no note.
    pub(crate) fn has_checked(&self, check: Once, object: impl Word) -> bool {
        self.job.checked.contains_key(&(check, object.to_bits()))
    }

    /// Go `sourceFileLinks.Get(file)`.
    pub fn source_file_links(&mut self, file: Node) -> &mut SourceFileLinks {
        self.job.files.get(file)
    }

    /// Go `sourceFileLinks.TryGet(file)`.
    #[must_use]
    pub fn find_source_file_links(&self, file: Node) -> Option<&SourceFileLinks> {
        self.job.files.find(file)
    }

    /// Go `c.diagnostics.Add(diagnostic)`.
    pub(crate) fn add_error(&mut self, diagnostic: Diagnostic) -> &mut Diagnostic {
        self.job.finds += 1;
        let errors = self.job.diagnostics.all().len();
        let at = self.job.diagnostics.add_at(diagnostic);
        if at == errors {
            self.log_change(Undo::Error);
        } else {
            self.log_more_text(at);
        }
        if self.foreign_nodes.is_some() {
            self.share_error(at);
        }
        self.job.diagnostics.at_mut(at)
    }

    /// Decides who needs error `at`, which the running computation has found.
    #[inline(never)]
    fn share_error(&mut self, at: usize) {
        let error = &self.job.diagnostics.all()[at];
        let (file, code) = (error.file(), error.code);
        self.job.expects_cycle_error &= !CYCLE_CODES.contains(&code);
        // PERF: nobody looks for the errors of a library that is not checked,
        // and one of them can keep most types private.
        let is_checked = file.is_nil() || !crate::program::skip_type_checking(file, false);
        if is_checked {
            self.find_in_facts(file, |found, texts| {
                found.errors[texts.min(2)].insert(file);
            });
        }
        let job = &mut self.job;
        job.reach.resize(job.diagnostics.all().len(), Reach::Job);
        if job.reach[at] == Reach::All || !is_checked {
            return;
        }
        let is_foreign = file.is_some() && file != self.checking_file;
        // Each checker of Go that needs a missing global type has the error. A
        // job that is lost must not have it, when nobody else needs the type.
        let special = if job.has_ended || file.is_nil() || CYCLE_CODES.contains(&code) {
            Some(Reach::Job)
        } else if self.serialization_level > 0 {
            // The text of an error can need the fact, and the check of its own
            // file does not. In a text inside of a text the error is lost.
            job.special.or(Some(Reach::Later))
        } else {
            job.special
        };
        let in_statement = self.frames.runs_only_statements();
        // The file of this job has all its errors. But it must find each one
        // of the first place again when the computation around it is lost.
        if let Some(reach) = special.filter(|&reach| is_foreign || reach == Reach::Job) {
            job.reach[at] = job.reach[at].max(reach);
            if is_foreign && job.callback == Some(Reach::All) {
                let error = job.diagnostics.all()[at].clone();
                job.note_doubt(FileDoubt::Error(error));
            }
            self.only_for_job();
        } else if in_statement && job.callback == Some(Reach::All) {
            job.reported.push(at);
            if is_foreign && self.has_read_unfinished() {
                self.job.note_doubt(FileDoubt::Text(file));
            }
            return;
        } else if in_statement && is_foreign {
            job.reach[at] = job.reach[at].max(job.callback.unwrap_or_default());
            self.only_for_job();
        } else {
            self.wait_to_share(Found::Error(at));
        }
        if is_foreign && self.job.reach[at] != Reach::All {
            self.job.errors += 1;
            self.log_change(Undo::ErrorCount);
        }
    }

    /// Is it an error when a value without a type annotation needs itself? In a
    /// store always: only the error tells where the circle starts. Without
    /// `noImplicitAny` nobody shows it (`IMPLICIT_ANY_CODES`).
    pub(crate) fn reports_circles(&self) -> bool {
        self.no_implicit_any || self.has_frames()
    }

    /// `source` and `target` are identical in one direction only, because one
    /// of them is the type of `[]` (relater.go:3857). Go keeps one result for
    /// both directions, so the file that asks first decides it.
    pub(crate) fn asks_one_direction(&mut self, source: TypeId, target: TypeId) {
        self.never_final();
        let is_ordered = source.bits() < target.bits();
        let types = if is_ordered {
            (source, target)
        } else {
            (target, source)
        };
        self.note_first(types, source);
    }

    /// Adds an error that Go has one time for each name: the first one. The mark
    /// of the name goes out with the error. So who takes the fact from another
    /// job, and checks the name again with another type, is silent.
    pub(crate) fn report_once(&mut self, name: Node, report: impl FnOnce(&mut Self)) {
        let mark = Reported(name);
        if self.has_frames() && self.get(mark) != NodeCheckFlags::NONE {
            self.job.finds += 1;
            return self.find_again(mark);
        }
        let reports = self.job.reports;
        report(self);
        if self.has_frames() && self.job.reports != reports {
            self.keep_finds(mark);
            let _ = self.set(mark, NodeCheckFlags::TYPE_CHECKED);
        }
    }

    /// Who meets `mark` has found what the running fact has.
    fn keep_finds(&self, mark: Reported) {
        self.is_new_slot(mark.code());
        let fact = self.frames.values.running_codes().last();
        if let (Some(foreign), Some(fact)) = (self.foreign_nodes.get(), fact) {
            let mut all = foreign.found();
            if let Some(found) = all.get(&fact).cloned() {
                all.insert(mark.code(), found);
            }
        }
    }

    /// The running code meets `mark` in place of an error.
    fn find_again(&self, mark: Reported) {
        if self.is_new_slot(mark.code()) || self.who_drops().is_nil() {
            self.meet_finds(&[mark.code()]);
        }
        let foreign = self.foreign_nodes.get();
        let found = foreign.and_then(|foreign| foreign.found().get(&mark.code()).cloned());
        if let Some(found) = found {
            self.note_in_facts(|fact, texts| {
                fact.add_errors(&found, texts);
                fact.callbacks.extend(&found.callbacks);
            });
        }
    }

    /// `found` belongs to the running computation, and is public when that one
    /// is. Also in a statement: it can have set a value that is public then, and
    /// so it would not find the error again.
    // Each time in a new place: a fact inside of this one can have found the
    // same error, and it can be public before this one.
    fn wait_to_share(&mut self, found: Found) {
        // An error of such a type is there or not by who asks first. So each
        // file has only the ones that its own check finds.
        if self.can_know_loop() {
            self.only_for_job();
        }
        self.job.reports += 1;
        let _ = self.set(Report(self.job.reports), found);
    }

    /// Go `c.suggestionDiagnostics.Add(diagnostic)`.
    pub(crate) fn add_suggestion(&mut self, diagnostic: Diagnostic) -> &mut Diagnostic {
        let suggestions = self.job.suggestion_diagnostics.all().len();
        let at = self.job.suggestion_diagnostics.add_at(diagnostic);
        if at == suggestions {
            self.log_change(Undo::Suggestion);
        }
        self.job.suggestion_diagnostics.at_mut(at)
    }

    /// Go `c.diagnostics.Lookup(diagnostic)`, for a caller that adds related
    /// information.
    pub(crate) fn find_error(&mut self, diagnostic: &Diagnostic) -> Option<&mut Diagnostic> {
        let at = self.job.diagnostics.position(diagnostic)?;
        self.log_more_text(at);
        Some(self.job.diagnostics.at_mut(at))
    }

    /// Keeps a relation error in `file` for the Effect rules.
    // They run in the job of the file. So it must compute the fact itself, also
    // when nothing reports the error. In Go only the first file that needs the
    // fact finds the error. When that is another file, the check of `file`
    // drops the error (`check_source_file_once`).
    pub(crate) fn add_relation_error(&mut self, file: Node, error: RelationError) {
        if !crate::program::skip_type_checking(file, false) {
            self.note_dropped(file);
            self.only_for_job();
        }
        let errors = self.job.relation_errors.entry(lasting(file));
        errors.or_default().push(error);
        self.log_change(Undo::RelationError(file));
    }

    /// The running facts have found something for `file`.
    fn find_in_facts(&mut self, file: Node, note: impl Fn(&mut FoundInFact, usize)) {
        if self.foreign_nodes.is_some() && !self.frames.runs_only_statements() {
            self.job.found_for.insert(file);
            self.note_in_facts(note);
        }
    }

    /// Who takes one of the running facts from this job meets there what it has
    /// found (`meet_finds`). `note` gets the number of texts of the fact that it is
    /// in.
    fn note_in_facts(&self, note: impl Fn(&mut FoundInFact, usize)) {
        if let Some(foreign) = self.foreign_nodes.get()
            && !self.frames.runs_only_statements()
        {
            let mut all = foreign.found();
            for (at, fact) in self.frames.values.running_codes().enumerate() {
                let texts = self.job.texts.iter().filter(|&&facts| facts > at);
                note(all.entry(fact).or_default(), texts.count());
            }
            drop(all);
            self.note(FOUND_ERROR);
        }
    }

    /// The bits for the cost of a fact.
    pub(super) fn finds_of_fact(&self, slot: u64) -> Option<u32> {
        let all = self.foreign_nodes.get()?.found();
        let found = all.get(&slot)?;
        let bit = |bit, files: &FxHashSet<Node>| if files.is_empty() { 0 } else { bit };
        let [errors, in_text, dropped] = &found.errors;
        let errors = bit(FOUND_ERROR, errors) | bit(FOUND_ERROR, in_text);
        let finds = errors | bit(FOUND_DROPPED, dropped);
        Some(finds | bit(FOUND_CALLBACK, &found.callbacks)).filter(|&finds| finds != 0)
    }

    /// A text or a callback reads a value. `slots`: the ones that it was made of,
    /// whose computations have found something.
    pub(super) fn read_in_text(&self, slots: impl FnOnce() -> Vec<u64>) {
        let is_in_fact = self.job.texts.iter().any(|&facts| facts > 0);
        let is_for_all = self.who_drops().is_nil();
        let Some(foreign) = self.foreign_nodes.get() else {
            return;
        };
        if !is_in_fact && !is_for_all {
            return;
        }
        let slots = slots();
        if is_in_fact {
            let all = foreign.found();
            let found = slots.iter().filter_map(|slot| all.get(slot).cloned());
            let found: Vec<FoundInFact> = found.collect();
            drop(all);
            self.note_in_facts(|fact, texts| {
                if texts > 0 {
                    found.iter().for_each(|found| fact.add_errors(found, texts));
                }
            });
        }
        if is_for_all {
            // What this job knows says nothing about that file.
            self.meet_finds(&slots);
        }
    }

    /// The first time that somebody (`who_drops`) needs `slots`, whose
    /// computations have found something. A checker of Go computes them here, and
    /// drops what it finds in a text inside of a text, or a callback in a callback.
    pub(super) fn meet_finds(&self, slots: &[u64]) {
        let Some(foreign) = self.foreign_nodes.get().filter(|_| !slots.is_empty()) else {
            return;
        };
        let reader = self.who_drops();
        let texts = 2_usize.saturating_sub(self.job.texts.len());
        let all = foreign.found();
        for found in slots.iter().filter_map(|slot| all.get(slot)) {
            let callbacks = self.job.callback.map(|_| &found.callbacks);
            let dropped = found.errors[texts..].iter().chain(callbacks);
            for &file in dropped.flatten() {
                self.job.note_doubt(FileDoubt::Dropped(file, reader));
            }
        }
    }

    /// A callback of a public fact has read a value that only this job knows. In
    /// Go who needs the fact runs it, and can make the value there. So all that
    /// this job has found or met can be in a text inside of a text then.
    fn doubt_all_finds(&self) {
        let mut files = self.job.found_for.clone();
        if let Some(foreign) = self.foreign_nodes.get() {
            let all = foreign.found();
            for found in (self.frames.costs.borrow().met.iter()).filter_map(|slot| all.get(slot)) {
                files.extend(found.errors.iter().flatten());
                files.extend(&found.callbacks);
            }
        }
        let doubts = files.into_iter();
        let doubts = doubts.map(|file| FileDoubt::Dropped(file, Node::NIL));
        self.job.doubts.borrow_mut().extend(doubts);
    }

    /// Does Go drop something that is found now? The text of an error drops what
    /// a text in it finds, and a callback the callbacks that it adds.
    pub(super) fn is_in_text(&self) -> bool {
        self.serialization_level > 0 || self.job.callback.is_some()
    }

    /// The file whose check drops what is found now. Nobody when the callback
    /// belongs to a public fact: any file can be the first that needs it.
    fn who_drops(&self) -> Node {
        if self.job.callback == Some(Reach::All) {
            Node::NIL
        } else {
            self.checking_file
        }
    }

    pub(super) fn note_exports_in_fact(&self) {
        if let Some(foreign) = self.foreign_nodes.get()
            && !self.frames.runs_only_statements()
        {
            foreign.asks_for_exports.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn asks_for_exports_in_fact(&self) -> bool {
        let foreign = self.foreign_nodes.get();
        foreign.is_some_and(|foreign| foreign.asks_for_exports.load(Ordering::Relaxed))
    }

    /// The caller drops `error`, as Go does. Each job must have the chance to
    /// report it.
    pub(super) fn hide_error(&mut self, error: &Diagnostic) {
        self.job.drops_errors = true;
        self.note_dropped(error.file());
        self.only_for_job();
        self.log_change(Undo::Hidden);
    }

    /// This job has dropped something of `file`, as Go does. The job of `file`
    /// finds it.
    fn note_dropped(&mut self, file: Node) {
        if self.is_for_other_job(file) {
            let doubt = FileDoubt::Dropped(file, self.who_drops());
            self.job.note_doubt(doubt);
        }
    }

    fn log_more_text(&mut self, at: usize) {
        let related = self.job.diagnostics.all()[at].related_information();
        self.log_change(Undo::MoreText(at, related.len()));
    }

    #[inline]
    fn log_change(&mut self, undo: Undo) {
        if self.has_frames() {
            self.job.log.push(undo);
        }
    }

    /// `signature` gets type parameters or a `this` from the context of its
    /// function. It can be older than the running computation.
    pub(super) fn change_signature(&mut self, signature: SignatureId) {
        self.log_change(Undo::Signature(
            signature,
            signature.type_parameters(),
            signature.this_parameter(),
        ));
    }

    // Go: checker/checker.go:14284 addDeferredDiagnostic
    // PORT: `place` is not in Go, the node that gets the error.
    pub fn add_deferred_diagnostic(&mut self, place: Node, callback: Rc<dyn Fn(&mut Checker)>) {
        self.job.finds += 1;
        let file = get_source_file_of_node(place);
        // Go drops a callback that another one adds. So who needs the same fact
        // in a statement must add it again.
        let is_lost = self.job.callback.is_some();
        if is_lost {
            self.note_dropped(file);
        } else {
            self.find_in_facts(file, |found, _| {
                found.callbacks.insert(file);
            });
        }
        let at = self.job.deferred_diagnostic_callbacks.len();
        let in_statement = self.frames.runs_only_statements();
        // As an error in the text of another error (`share_error`).
        let in_statement = in_statement || self.serialization_level > 0;
        self.job.deferred_diagnostic_callbacks.push(Callback {
            run: callback,
            reach: if in_statement {
                Reach::Later
            } else {
                Reach::Job
            },
        });
        self.log_change(Undo::Callback);
        if in_statement || is_lost || self.job.has_ended || self.finds_alone() {
            self.only_for_job();
        } else if self.foreign_nodes.is_some() {
            self.wait_to_share(Found::Callback(at));
        }
    }

    // Go: checker/checker.go:14288 produceDeferredDiagnostics
    pub fn produce_deferred_diagnostics(&mut self) {
        self.job.keep_changes();
        let callbacks = std::mem::take(&mut self.job.deferred_diagnostic_callbacks);
        // First the ones that report for all (`first_check`).
        let (public, others): (Vec<_>, Vec<_>) = callbacks
            .into_iter()
            .partition(|callback| callback.reach == Reach::All);
        let mut callbacks = public.into_iter().chain(others);
        while let Some(callback) = callbacks.next() {
            self.job.callback = Some(callback.reach);
            let is_private = Cell::new(false);
            self.run_statement(|c| {
                c.job.reported.clear();
                (callback.run)(c);
                is_private.set(c.has_read_unfinished());
            });
            if self.job.is_lost {
                // The next round needs them (`begin_lost_job`).
                let rest = std::iter::once(callback).chain(callbacks);
                self.job.deferred_diagnostic_callbacks = rest.collect();
                break;
            }
            for at in std::mem::take(&mut self.job.reported) {
                self.job.reach[at] = Reach::All;
            }
            if is_private.get() && callback.reach == Reach::All {
                self.job.has_private_text = true;
                self.doubt_all_finds();
            }
        }
        self.job.callback = None;
        if self.job.is_lost {
            return;
        }
        // The errors that these callbacks added are lost, as in Go.
        let lost = std::mem::take(&mut self.job.deferred_diagnostic_callbacks);
        self.job.hides_errors |= !lost.is_empty();
    }

    /// True when the job meets the loop for the first time (`flow_order.rs`).
    pub(super) fn is_new_loop(&mut self, key: FlowLoopKey) -> bool {
        let is_new = self.job.met_loops.insert(key);
        if is_new {
            self.log_change(Undo::MetLoop);
        }
        is_new
    }

    pub(crate) fn add_unreachable_node(&mut self, node: Node) {
        if self.job.reported_unreachable_nodes.insert(node) {
            self.log_change(Undo::UnreachableNode);
        }
    }

    // Go: checker/checker.go:7265 registerForUnusedIdentifiersCheck
    pub fn register_for_unused_identifiers_check(&mut self, node: Node) {
        let file = get_source_file_of_node(node);
        if !self.is_for_other_job(file) {
            self.source_file_links(file)
                .identifier_check_nodes
                .push(node);
        } else if !is_function_expression_or_arrow_function(node)
            && !is_object_literal_method(node)
            && let Some(mut found) = self.nodes_of_other_job(file)
        {
            // A type in an assertion. The signature of a function is checked by
            // the job of the file, too (`Once::Signature`).
            found.unused_names.push(node);
        }
    }

    /// Go `c.renamedBindingElementsInTypes = append(...)`.
    pub(crate) fn add_renamed_element(&mut self, node: Node) {
        let file = get_source_file_of_node(node);
        if !self.is_for_other_job(file) {
            self.job.renamed_binding_elements_in_types.push(node);
        } else if let Some(mut found) = self.nodes_of_other_job(file) {
            found.renamed_elements.push(node);
        }
    }

    /// The nodes of `file` that this job finds are for another one: only a fact
    /// has brought it there, and the job of the file finds only the fact.
    pub(super) fn is_for_other_job(&self, file: Node) -> bool {
        self.foreign_nodes.is_some() && file != self.checking_file
    }

    fn nodes_of_other_job(&self, file: Node) -> Option<std::sync::MutexGuard<'_, NodesOfFile>> {
        self.foreign_nodes.get()?.of(file)
    }

    /// The file has asked for these helpers. `are_missing`: with an error.
    pub(crate) fn add_helpers(
        &mut self,
        file: Node,
        helpers: ExternalEmitHelpers,
        are_missing: bool,
    ) {
        let links = self.source_file_links(file);
        let requested = links.requested_external_emit_helpers;
        let missing = links.missing_external_emit_helpers;
        links.requested_external_emit_helpers |= helpers;
        if are_missing {
            links.missing_external_emit_helpers |= helpers;
        }
        self.log_change(Undo::Helpers(file, requested, missing));
    }

    /// Leaves `node` to the job of `file`. False when this checker does it.
    pub(crate) fn leave_to_job(&self, file: Node, node: Node) -> bool {
        let Some(foreign) = self.foreign_nodes.get() else {
            return false;
        };
        if !self.is_for_other_job(file) {
            return false;
        }
        if node.flags().intersects(NodeFlags::IN_WITH_STATEMENT) && foreign.has_job(file) {
            // The job does not come to this code (`check_with_statement`).
            self.stop_workers("a file needs the body of a `with` statement");
        }
        if (self.can_know_loop() || self.finds_alone()) && foreign.has_job(file) {
            // As for an error (`wait_to_share`). PERF: nobody looks for the
            // errors of a file without a job, and one such node keeps the type
            // of a whole function private.
            self.only_for_job();
        } else if let Some(mut found) = foreign.of(file)
            && found.nodes.insert(node)
            && found.has_ended
        {
            // The node comes late: the job of its file has ended, and it did
            // not check the node. It has the same facts, so the running
            // computation has another answer than that job: in a cycle, a call
            // can be right for one and wrong for the other (`m0.f0(m3.c2)` in
            // area8/programs/late-call). No fact that brings such a node may be
            // public: then its file must have checked it.
            self.only_for_job();
        }
        true
    }

    /// Leaves the use of the private `member` at `node` to the job of its class.
    /// False when that is this job or the file of `node`, or without a store.
    pub(crate) fn leave_use(&self, member: SymbolId, node: Node) -> bool {
        let Some(foreign) = self.foreign_nodes.get() else {
            return false;
        };
        let user = get_source_file_of_node(node);
        let file = get_source_file_of_node(member.value_declaration());
        if user == file || self.checking_file == file {
            return false;
        }
        if self.compiler_options.no_unused_locals.is_true()
            && self.reference_kinds(member).is_empty()
            && let Some(mut found) = foreign.of(file)
        {
            found.uses.insert((member, user.file_index()));
            // The check of the class counts a use that it finds itself.
            self.only_for_job();
        }
        true
    }

    /// The job gives an error for the private `member`: its file does not use it.
    pub(crate) fn note_unused(&self, member: SymbolId) {
        if self.compiler_options.no_unused_locals.is_true()
            && let Some(foreign) = self.foreign_nodes.get()
            && let Some(mut found) = foreign.of(self.checking_file)
        {
            found.unused.insert(member);
        }
    }

    /// Puts the nodes that other jobs have left so far where Go has them. The
    /// order can decide which error of a circle the file has.
    pub(crate) fn place_foreign_nodes(&mut self, file: Node) {
        let Some(foreign) = self.foreign_nodes.get().cloned() else {
            return;
        };
        let Some(found) = foreign.of(file) else {
            return;
        };
        let mine = &mut self.source_file_links(file).deferred_nodes;
        let others = found.nodes.iter().filter(|&node| !mine.contains(node));
        let others = others.filter_map(|&node| Some((deferred_place(node)?, node)));
        let mut others: Vec<_> = others.collect();
        drop(found);
        if others.is_empty() {
            return;
        }
        // The nodes of one place keep their order: the other job has done the
        // same work.
        others.sort_by_key(|&(place, _)| place);
        // From the end. Each one comes after the last own node that is before it
        // in the file: a check can need a later variable early.
        let own = std::mem::take(mine);
        let mut nodes = Vec::with_capacity(own.len() + others.len());
        for &node in own.iter().rev() {
            let place = deferred_place(node).unwrap_or_else(|| node.pos());
            while let Some((_, other)) = others.pop_if(|&mut (at, _)| at >= place) {
                nodes.push(other);
            }
            nodes.push(node);
        }
        nodes.extend(others.into_iter().rev().map(|(_, other)| other));
        *mine = nodes.into_iter().rev().collect();
    }

    /// Adds the nodes that other threads have left to the job of `file` since
    /// the last call. False when there is no new one: then the job has checked
    /// all of its nodes, and it gives them away.
    // A thread adds a node before it publishes the fact that needs the check.
    // So the job, which has all facts of its statements now, finds each node
    // that it did not add itself. Another node comes late (`leave_to_job`).
    pub(crate) fn take_foreign_nodes(&mut self, file: Node) -> bool {
        let Some(foreign) = self.foreign_nodes.get().cloned() else {
            return false;
        };
        let Some(mut found) = foreign.of(file) else {
            return false;
        };
        let taken = std::mem::replace(&mut self.job.taken, found.nodes.len());
        let mine = &mut self.source_file_links(file).deferred_nodes;
        let old = mine.len();
        for &node in found.nodes.iter().skip(taken) {
            add_after_outer(mine, &found.nodes, node);
        }
        if mine.len() > old {
            self.job.has_late_nodes = true;
            return true;
        }
        found.nodes = std::mem::take(mine);
        found.has_ended = true;
        // Some are there twice. Equal errors are dropped.
        let names = &mut self.source_file_links(file).identifier_check_nodes;
        names.extend_from_slice(&found.unused_names);
        let elements = &mut self.job.renamed_binding_elements_in_types;
        elements.extend_from_slice(&found.renamed_elements);
        false
    }
}
