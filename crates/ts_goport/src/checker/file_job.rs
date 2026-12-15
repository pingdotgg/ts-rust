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
//!   check later (`ForeignNodes`).

use crate::prelude::*;
use goport_cell::list::Word;
use indexmap::map::Entry;
use std::sync::{Arc, Mutex, PoisonError};

/// What the check of a file makes, and what it has checked.
#[derive(Default)]
pub struct FileJob {
    pub diagnostics: DiagnosticsCollection,
    pub suggestion_diagnostics: DiagnosticsCollection,
    pub deferred_diagnostic_callbacks: Vec<Rc<dyn Fn(&mut Checker)>>,
    pub renamed_binding_elements_in_types: Vec<Node>,
    pub reported_unreachable_nodes: FxIndexSet<Node>,
    /// The number of errors before each check.
    checked: FxIndexMap<(Once, u32), usize>,
    /// How many errors the job has given in all files that are checked.
    errors: usize,
    /// Go `sourceFileLinks`.
    files: FxHashMap<Node, SourceFileLinks>,
    /// How many of the nodes in `ForeignNodes` this job has.
    taken: usize,
    /// Each list of statements is checked from its end
    /// (`Pass::is_same_backwards`).
    pub backwards: bool,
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
}

/// The place in a job where a statement started.
#[derive(Clone, Copy)]
#[must_use]
pub(crate) struct Mark {
    diagnostics: usize,
    suggestions: usize,
    callbacks: usize,
    renamed: usize,
    unreachable: usize,
    checked: usize,
    unused: usize,
    helpers: ExternalEmitHelpers,
}

/// The nodes that a thread found in the files of other jobs, by the index of
/// the file. The job of the file checks them.
pub(crate) struct ForeignNodes(Vec<Option<Mutex<FxIndexSet<Node>>>>);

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
            nodes[index] = Some(Mutex::new(found.unwrap_or_default()));
        }
        Self(nodes)
    }

    fn of(&self, file: Node) -> Option<std::sync::MutexGuard<'_, FxIndexSet<Node>>> {
        let nodes = self.0.get(file.file_index())?.as_ref()?;
        Some(nodes.lock().unwrap_or_else(PoisonError::into_inner))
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
        self.settled_callees = Default::default();
        self.settled_property_types = Default::default();
        self.settled_optional_types = Default::default();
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
                true
            }
            Entry::Occupied(entry) => {
                // An error of the check belongs to each fact that needs the
                // check (`add_error`).
                if *entry.get() != job.errors {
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
        }
        self.job.diagnostics.add(diagnostic)
    }

    /// Leaves `node` to the job of `file`. False when this checker does it.
    pub(crate) fn leave_to_job(&self, file: Node, node: Node) -> bool {
        let Some(foreign) = &self.foreign_nodes else {
            return false;
        };
        if file == self.checking_file {
            return false;
        }
        if let Some(mut nodes) = foreign.of(file) {
            nodes.insert(node);
        }
        true
    }

    /// Adds the nodes that other threads have left to the job of `file` since
    /// the last call. False when there is no new one.
    // A thread adds a node before it publishes the fact that needs the check.
    // So the job, which has all facts of its statements now, finds each node
    // that it did not add itself.
    pub(crate) fn take_foreign_nodes(&mut self, file: Node) -> bool {
        let Some(foreign) = self.foreign_nodes.clone() else {
            return false;
        };
        let Some(nodes) = foreign.of(file) else {
            return false;
        };
        let taken = std::mem::replace(&mut self.job.taken, nodes.len());
        let mine = &mut self.source_file_links(file).deferred_nodes;
        let old = mine.len();
        mine.extend(nodes.iter().skip(taken));
        mine.len() > old
    }

    pub(crate) fn mark_job(&mut self) -> Mark {
        let file = self.checking_file;
        let links = self.find_source_file_links(file);
        let job = &self.job;
        Mark {
            diagnostics: job.diagnostics.all().len(),
            suggestions: job.suggestion_diagnostics.all().len(),
            callbacks: job.deferred_diagnostic_callbacks.len(),
            renamed: job.renamed_binding_elements_in_types.len(),
            unreachable: job.reported_unreachable_nodes.len(),
            checked: job.checked.len(),
            unused: links.map_or(0, |links| links.identifier_check_nodes.len()),
            helpers: links.map_or(ExternalEmitHelpers::default(), |links| {
                links.requested_external_emit_helpers
            }),
        }
    }

    /// Forgets what the job found since `mark`: the statement runs again.
    // The deferred nodes are a set, so they can stay.
    pub(crate) fn undo_job(&mut self, mark: Mark) {
        let job = &mut self.job;
        job.diagnostics.truncate(mark.diagnostics);
        job.suggestion_diagnostics.truncate(mark.suggestions);
        job.deferred_diagnostic_callbacks.truncate(mark.callbacks);
        job.renamed_binding_elements_in_types.truncate(mark.renamed);
        job.reported_unreachable_nodes.truncate(mark.unreachable);
        job.checked.truncate(mark.checked);
        let links = self.source_file_links(self.checking_file);
        links.identifier_check_nodes.truncate(mark.unused);
        links.requested_external_emit_helpers = mark.helpers;
    }
}
