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
//! - an error in another file is dropped. The job of that file finds it, too,
//!   because a fact with an error is never final (`Checker::add_error`);
//! - a computation can find work for the job of another file: a node to
//!   check later (`ForeignNodes`);
//! - a use of a private member in another file counts only when Go checks
//!   that file first, with the same checker (`ForeignNodes::hidden_uses`).

use crate::checker::store_stats::Stats;
use crate::prelude::*;
use goport_cell::index_map::Entry;
use goport_cell::list::Word;
use std::sync::{Arc, Mutex, PoisonError};

/// What the check of a file makes, and what it has checked.
#[derive(Default)]
pub struct FileJob {
    pub diagnostics: DiagnosticsCollection,
    pub suggestion_diagnostics: DiagnosticsCollection,
    pub deferred_diagnostic_callbacks: Vec<Rc<dyn Fn(&mut Checker)>>,
    pub renamed_binding_elements_in_types: Vec<Node>,
    pub reported_unreachable_nodes: FxIndexSet<Node>,
    /// Go `AssertionLinks.exprType`, for `check_assertion_deferred`: the last
    /// type of the expression that was found. It can come from an inference
    /// that runs. So another thread of a store must not see it.
    pub assertion_types: FxHashMap<Node, TypeId>,
    /// The number of errors before each check.
    checked: FxIndexMap<(Once, u32), usize>,
    /// How many errors the job has given in all files that are checked.
    pub(crate) errors: usize,
    /// Go `sourceFileLinks`.
    files: FxHashMap<Node, SourceFileLinks>,
    /// How many of the nodes in `ForeignNodes` this job has.
    taken: usize,
    /// How to take back each change of a running computation, in a store.
    // The lists of nodes that the file must check later stay: the deferred
    // nodes, the ones for the check of unused names and the renamed elements.
    // A fact that has added one can be public now, so nobody computes it
    // again. A second entry does nothing: equal errors are dropped.
    log: Vec<Undo>,
    /// Each list of statements is checked from its end
    /// (`Pass::is_same_backwards`).
    pub backwards: bool,
    /// The flow loops with a trail that the job has met (`flow_order.rs`).
    met_loops: FxIndexSet<FlowLoopKey>,
    /// The check of the file must begin again (`Ended::AllLost`).
    pub(super) is_lost: bool,
}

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
    Callback,
    UnreachableNode,
    Check,
    MetLoop,
    /// The requested and the missing helpers of the file.
    Helpers(Node, ExternalEmitHelpers, ExternalEmitHelpers),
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
    /// Go `NodeLinks.hasReportedStatementInAmbientContext`.
    AmbientStatement,
    /// The signature of a function expression (checker.go:10430).
    Signature,
}

/// The nodes that a thread found in the files of other jobs, by the index of
/// the file. The job of the file checks them.
pub(crate) struct ForeignNodes(Vec<Option<Mutex<NodesOfFile>>>);

#[derive(Default)]
struct NodesOfFile {
    nodes: FxIndexSet<Node>,
    /// The job has ended, and `nodes` are all nodes that it has checked later.
    has_ended: bool,
    /// The private members of the classes here that another file uses, with the
    /// index of that file.
    uses: FxHashSet<(SymbolId, usize)>,
    /// The private members that are not used here. Each has an error.
    unused: FxHashSet<SymbolId>,
}

impl ForeignNodes {
    /// With the nodes that the start found. A file that is not checked has
    /// no list.
    pub fn new(program: &'static GoProgram, start: &FileJob) -> Self {
        let mut nodes = Vec::new();
        for file in program.source_files().map(|file| file.root) {
            if crate::program::skip_type_checking(file, false) {
                continue;
            }
            let index = file.file_index();
            if nodes.len() <= index {
                nodes.resize_with(index + 1, || None);
            }
            let found = start.files.get(&file);
            let found = found.map(|links| links.deferred_nodes.clone());
            nodes[index] = Some(Mutex::new(NodesOfFile {
                nodes: found.unwrap_or_default(),
                ..NodesOfFile::default()
            }));
        }
        Self(nodes)
    }

    fn of(&self, file: Node) -> Option<std::sync::MutexGuard<'_, NodesOfFile>> {
        let nodes = self.0.get(file.file_index())?.as_ref()?;
        Some(nodes.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The files with an unused private member that another file uses: the
    /// index of the other file, then the one of the class.
    pub fn hidden_uses(&self) -> Vec<(usize, usize)> {
        let mut hidden = Vec::new();
        for (file, found) in self.0.iter().enumerate() {
            let Some(found) = found else { continue };
            let found = found.lock().unwrap_or_else(PoisonError::into_inner);
            let uses = found.uses.iter();
            let uses = uses.filter(|(member, _)| found.unused.contains(member));
            hidden.extend(uses.map(|&(_, user)| (user, file)));
        }
        hidden
    }
}

impl FileJob {
    pub fn with_errors<'a>(errors: impl Iterator<Item = &'a Diagnostic>) -> Self {
        let mut job = Self::default();
        for error in errors {
            job.diagnostics.add(error.clone());
        }
        job
    }

    /// The number of changes that `undo` can take back. Each
    /// computation keeps the one of its start.
    #[inline(always)]
    pub(super) fn changes(&self) -> u32 {
        self.log.len() as u32
    }

    /// No computation runs, so nothing is taken back any more.
    pub(super) fn keep_changes(&mut self) {
        self.log.clear();
    }

    /// Takes back all changes but the first `mark` ones. Returns how many
    /// errors these were.
    pub(super) fn undo(&mut self, mark: u32) -> usize {
        let mark = mark as usize;
        if self.log.len() <= mark {
            return 0;
        }
        let errors = self.diagnostics.all().len();
        let (mut kept, mut suggestions) = (errors, self.suggestion_diagnostics.all().len());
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
                Undo::Callback => {
                    self.deferred_diagnostic_callbacks.pop();
                }
                Undo::UnreachableNode => {
                    let nodes = &mut self.reported_unreachable_nodes;
                    nodes.truncate(nodes.len() - 1);
                }
                Undo::Check => self.checked.truncate(self.checked.len() - 1),
                Undo::MetLoop => self.met_loops.truncate(self.met_loops.len() - 1),
                Undo::Helpers(file, requested, missing) => {
                    let links = self.files.entry(file).or_default();
                    links.requested_external_emit_helpers = requested;
                    links.missing_external_emit_helpers = missing;
                }
            }
        }
        self.diagnostics.truncate(kept);
        self.suggestion_diagnostics.truncate(suggestions);
        errors - kept
    }
}

impl Checker {
    /// The job of `file` starts.
    pub(crate) fn begin_file(&mut self, file: Node) {
        #[cfg(debug_assertions)]
        {
            self.recheck = super::recheck::Recheck::new();
        }
        let errors = self.start_errors.iter();
        self.job = FileJob::with_errors(errors.filter(|error| error.file == file));
    }

    /// The job of `file` is lost. It begins again, and finds the values of the
    /// other threads.
    #[cold]
    pub(super) fn begin_file_again(&mut self, file: Node) {
        Stats::add(|stats| &stats.lost_files, 1);
        let mut old = std::mem::take(&mut self.job);
        self.end_file();
        self.begin_file(file);
        self.job.backwards = old.backwards;
        // As for a lost statement (`FileJob::log`).
        self.job.renamed_binding_elements_in_types = old.renamed_binding_elements_in_types;
        if let Some(links) = old.files.remove(&file) {
            let mine = self.source_file_links(file);
            mine.deferred_nodes = links.deferred_nodes;
            mine.identifier_check_nodes = links.identifier_check_nodes;
        }
        self.was_canceled = false;
        self.limit_decides.set(false);
        self.first_file_decides = false;
        self.cycle_decides = false;
        let foreign = self.foreign_nodes.get();
        if let Some(mut found) = foreign.and_then(|foreign| foreign.of(file)) {
            found.has_ended = false;
            found.unused.clear();
        }
    }

    /// The job ends. Nothing that only this job can know stays in the checker.
    pub(crate) fn end_file(&mut self) {
        self.job = FileJob::default();
        self.frames.drop_private_values();
        // These memos can have types of the private values.
        self.flow_type_cache.clear();
        self.union_calls = Default::default();
        self.infer_memo = Default::default();
        self.resolved_specifiers.clear();
        self.aliases_in_exports.clear();
        self.applicable_index_infos.clear();
        self.popped_contextual_info = Default::default();
    }

    /// The running computation needs something that each job must find itself:
    /// an error, or work for the end of the file.
    // A checker that is no worker has one job for all its files, and no
    // `end_file`. There each such value would stay private until the end.
    pub(crate) fn only_for_job(&self) {
        if self.foreign_nodes.is_some() {
            self.never_final();
        }
    }

    /// True when the job did not run this check of a symbol or node before.
    pub(crate) fn first_check(&mut self, check: Once, object: impl Word) -> bool {
        let job = &mut self.job;
        match job.checked.entry((check, object.to_bits())) {
            Entry::Vacant(entry) => {
                entry.insert(job.errors);
                self.log_change(Undo::Check);
                true
            }
            Entry::Occupied(entry) => {
                // An error of the check belongs to each fact that needs the
                // check (`add_error`).
                if *entry.into_mut() != job.errors {
                    self.only_for_job();
                }
                false
            }
        }
    }

    /// Go `sourceFileLinks.Get(file)`.
    pub fn source_file_links(&mut self, file: Node) -> &mut SourceFileLinks {
        self.job.files.entry(file).or_default()
    }

    /// Go `sourceFileLinks.TryGet(file)`.
    #[must_use]
    pub fn find_source_file_links(&self, file: Node) -> Option<&SourceFileLinks> {
        self.job.files.get(&file)
    }

    /// Go `c.diagnostics.Add(diagnostic)`.
    // The thread that checks the file of the error must find it. So it must
    // compute the fact itself.
    pub(crate) fn add_error(&mut self, diagnostic: Diagnostic) -> &mut Diagnostic {
        // PERF: nobody looks for the errors of a library that is not checked,
        // and one of them can keep most types private.
        let file = diagnostic.file();
        if file.is_nil() || !crate::program::skip_type_checking(file, false) {
            self.only_for_job();
            self.job.errors += 1;
            self.log_change(Undo::ErrorCount);
        }
        let errors = self.job.diagnostics.all().len();
        let at = self.job.diagnostics.add_at(diagnostic);
        if at == errors {
            self.log_change(Undo::Error);
        } else {
            self.log_more_text(at);
        }
        self.job.diagnostics.at_mut(at)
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

    pub(crate) fn add_callback(&mut self, callback: Rc<dyn Fn(&mut Checker)>) {
        self.job.deferred_diagnostic_callbacks.push(callback);
        self.log_change(Undo::Callback);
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

    // Go: checker/checker.go:7238 registerForUnusedIdentifiersCheck
    pub fn register_for_unused_identifiers_check(&mut self, node: Node) {
        let file = get_source_file_of_node(node);
        self.source_file_links(file)
            .identifier_check_nodes
            .push(node);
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
        if file == self.checking_file {
            return false;
        }
        if let Some(mut found) = foreign.of(file)
            && found.nodes.insert(node)
            && found.has_ended
        {
            self.come_late(node);
        }
        true
    }

    /// The job of the file of `node` has ended, and it did not check `node`.
    // It has the same facts, so the running computation has another answer than
    // that job: in a cycle, a call can be right for one and wrong for the other
    // (`m0.f0(m3.c2)` in area8/programs/late-call). No fact that brings such a
    // node may be public: then its file must have checked it.
    #[cold]
    fn come_late(&self, node: Node) {
        // The job checks each type node where it is. Others leave the ones of
        // another file to its job (`check_source_element`).
        if !is_type_node(node) {
            self.never_final();
        }
    }

    /// Leaves the use of the private `member` at `node` to the job of its class.
    /// False when that is the file of `node`, or without a store.
    pub(crate) fn leave_use(&self, member: SymbolId, node: Node) -> bool {
        let Some(foreign) = self.foreign_nodes.get() else {
            return false;
        };
        let user = if node.is_some() {
            get_source_file_of_node(node)
        } else {
            self.checking_file
        };
        let file = get_source_file_of_node(member.value_declaration());
        if user == file {
            return false;
        }
        if let Some(mut found) = foreign.of(file) {
            found.uses.insert((member, user.file_index()));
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

    /// Adds the nodes that other threads have left to the job of `file` since
    /// the last call. False when there is no new one: then the job has checked
    /// all of its nodes, and it gives them away.
    // A thread adds a node before it publishes the fact that needs the check.
    // So the job, which has all facts of its statements now, finds each node
    // that it did not add itself. Another node comes late (`come_late`).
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
        mine.extend(found.nodes.iter().skip(taken).copied());
        if mine.len() > old {
            return true;
        }
        found.nodes = std::mem::take(mine);
        found.has_ended = true;
        false
    }
}
