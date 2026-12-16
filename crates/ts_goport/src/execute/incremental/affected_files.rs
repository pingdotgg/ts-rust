//! Port of execute/incremental/affectedfileshandler.go.
//!
//! PORT: Go runs `getFilesAffectedBy` and `handleDtsMayChangeOfAffectedFile`
//! on work groups, with `SyncMap`s and mutexes for the shared state. Here
//! they run one after another on the loading thread, in the order Go queues
//! them, so the handler state is plain fields. Go `dtsMayChange` maps are
//! shared by reference between the list and the queued call; here the call
//! gets the index of its map in the list.
//!
//! PORT: the d.ts emits for the signatures are the slow part. They run in
//! batches (`update_shape_signatures`), each file on the thread of its
//! checker. Go makes the emits of one walk one after another.

use super::checker_access::*;
use super::hash::FileInfo;
use super::hash::*;
use super::program::{Program, SignatureUpdateKind};
use super::snapshot::*;
use crate::emitter::emitter::EmitOnly;
use crate::emitter::program_emit::{EmitOptions, WriteFile, WriteFileData, emit_batch};
use crate::frontend::prelude::*;
use std::sync::{Arc, Mutex};

// Go: incremental/affectedfileshandler.go:18 dtsMayChange
pub type DtsMayChange = FxIndexMap<Path, FileEmitKind>;

// Go: incremental/affectedfileshandler.go:24 updatedSignature
// PORT: Go `mu` guards the parallel computation; there is none here.
#[derive(Clone, Debug, Default)]
pub struct UpdatedSignature {
    pub signature: String,
    pub kind: SignatureUpdateKind,
}

// Go: incremental/affectedfileshandler.go:30 affectedFilesHandler
// PORT: Go `ctx` is dropped (the port has no cancellation).
pub struct AffectedFilesHandler<'a> {
    program: &'a Program,
    has_all_files_excluding_default_library_file: bool,
    updated_signatures: FxIndexMap<Path, UpdatedSignature>,
    dts_may_change: Vec<DtsMayChange>,
    files_to_remove_diagnostics: FxIndexSet<Path>,
    cleaned_diagnostics_of_lib_files: bool,
    seen_file_and_references: FxHashMap<Path, bool>,
}

/// Go `file.Path()`.
pub(super) fn path_of(file: Node) -> Path {
    source_file_info(file).path().clone()
}

/// The callback of `forEachFileReferencedBy`: `(queueForFile, fastReturn)`.
type ReferencedByCallback<'c, 'a> =
    dyn FnMut(&mut AffectedFilesHandler<'a>, Node, &Path) -> (bool, bool) + 'c;

impl<'a> AffectedFilesHandler<'a> {
    #[must_use]
    pub fn new(program: &'a Program) -> Self {
        AffectedFilesHandler {
            program,
            has_all_files_excluding_default_library_file: false,
            updated_signatures: FxIndexMap::default(),
            dts_may_change: Vec::new(),
            files_to_remove_diagnostics: FxIndexSet::default(),
            cleaned_diagnostics_of_lib_files: false,
            seen_file_and_references: FxHashMap::default(),
        }
    }

    // Go: incremental/affectedfileshandler.go:41 getDtsMayChange
    // PORT: returns the index of the new map in `dts_may_change`.
    fn get_dts_may_change(
        &mut self,
        affected_file_path: Path,
        affected_file_emit_kind: FileEmitKind,
    ) -> usize {
        let mut result = DtsMayChange::default();
        result.insert(affected_file_path, affected_file_emit_kind);
        self.dts_may_change.push(result);
        self.dts_may_change.len() - 1
    }

    // Go: incremental/affectedfileshandler.go:47 isChangedSignature
    fn is_changed_signature(&self, path: &Path) -> bool {
        let new_signature = self
            .updated_signatures
            .get(path)
            .expect("isChangedSignature: signature is updated");
        // This method is called after updating signatures of that path, so signature is present in updatedSignatures
        // And is already calculated, so no need to lock and unlock mutex on the entry
        let snapshot = self.program.snapshot.borrow();
        let old_info = snapshot
            .file_infos
            .get(path)
            .expect("isChangedSignature: file info");
        new_signature.signature != old_info.signature
    }

    // Go: incremental/affectedfileshandler.go:55 removeSemanticDiagnosticsOf
    fn remove_semantic_diagnostics_of(&mut self, path: Path) {
        self.files_to_remove_diagnostics.insert(path);
    }

    // Go: incremental/affectedfileshandler.go:59 removeDiagnosticsOfLibraryFiles
    fn remove_diagnostics_of_library_files(&mut self) {
        if self.cleaned_diagnostics_of_lib_files {
            return;
        }
        self.cleaned_diagnostics_of_lib_files = true;
        for file in source_files() {
            let path = path_of(file);
            if is_source_file_default_library(&path) && !skip_type_checking(file, true) {
                self.remove_semantic_diagnostics_of(path);
            }
        }
    }

    // Go: incremental/affectedfileshandler.go:69 computeDtsSignature
    // PORT: of many files at once. A file without d.ts output has an empty
    // signature. `WriteFile` runs on another thread, so the signatures come
    // back through a shared list.
    fn compute_dts_signatures(&self, files: &[Node]) -> Vec<String> {
        let done = self.program.begin_nested_emit();
        let signatures = Arc::new(Mutex::new(vec![String::new(); files.len()]));
        let hash_with_text = self.program.snapshot.borrow().hash_with_text;
        let targets = files.iter().enumerate().map(|(index, &file)| {
            let signatures = Arc::clone(&signatures);
            let write_file: WriteFile = Arc::new(
                move |file_name: &str, text: &str, data: &mut WriteFileData| {
                    if !is_declaration_file_name(file_name) {
                        panic!(
                            "File extension for signature expected to be dts, got : {file_name}"
                        );
                    }
                    let signature =
                        compute_signature_with_diagnostics(file, text, data, hash_with_text);
                    signatures.lock().expect("signature lock")[index] = signature;
                    Ok(())
                },
            );
            EmitOptions {
                // #4699: Go `core.SingleElementSlice(file)`; `file` is not nil.
                target_source_files: Some(vec![file]),
                // #4849: renamed from Go `EmitOnlyForcedDts`.
                emit_only: EmitOnly::BuilderSignature,
                write_file: Some(write_file),
                ..EmitOptions::default()
            }
        });
        emit_batch(targets.collect());
        let result = std::mem::take(&mut *signatures.lock().expect("signature lock"));
        // Go: defer done()
        done();
        result
    }

    // Go: incremental/affectedfileshandler.go:87 updateShapeSignature (ts#64026)
    // PORT: of many files at once. Returns the files with a new signature.
    fn update_shape_signatures(
        &mut self,
        files: &[Node],
        use_file_version_as_signature: bool,
    ) -> Vec<Node> {
        // If we have cached the result for this file, that means hence forth we should assume file shape is uptodate
        let mut paths = Vec::new();
        let mut dts_files = Vec::new();
        for &file in files {
            let path = path_of(file);
            if self.updated_signatures.contains_key(&path) {
                continue;
            }
            self.updated_signatures
                .insert(path.clone(), UpdatedSignature::default());
            // JSON files have no declaration output from which to compute a shape
            // signature, so use the file version to conservatively invalidate dependents.
            let has_dts = !source_file_info(file).is_declaration_file
                && !is_json_source_file(file)
                && !use_file_version_as_signature;
            if has_dts {
                dts_files.push(file);
            }
            paths.push((file, path, has_dts));
        }
        let mut signatures = if dts_files.is_empty() {
            Vec::new()
        } else {
            self.compute_dts_signatures(&dts_files)
        }
        .into_iter();

        let snapshot = self.program.snapshot.borrow();
        let mut changed = Vec::new();
        for (file, path, has_dts) in paths {
            let info = snapshot
                .file_infos
                .get(&path)
                .expect("updateShapeSignature: file info");
            let mut update = UpdatedSignature::default();
            if has_dts {
                update.signature = signatures.next().expect("one signature per file");
            }
            // Default is to use file version as signature
            if update.signature.is_empty() {
                update.signature = info.version.clone();
                update.kind = SignatureUpdateKind::UsedVersion;
            }
            if update.signature != info.signature {
                changed.push(file);
            }
            self.updated_signatures.insert(path, update);
        }
        changed
    }

    // Go: incremental/affectedfileshandler.go:114 getFilesAffectedBy
    // PORT: for all changed files. Go starts one job per changed file at the
    // same time, so nearly each run computes the own signature of a changed
    // file in its own job, and not in the walk of another one. That counts
    // for a file that affects the global scope. So the own signatures come
    // first here, and then one walk for all.
    fn get_files_affected_by(&mut self, changed_files: &[Path]) -> FxIndexSet<Node> {
        let mut result: FxIndexSet<Node> = changed_files
            .iter()
            .map(get_source_file_by_path)
            .filter(|file| file.is_some())
            .collect();
        let files: Vec<Node> = result.iter().copied().collect();
        let changed = self.update_shape_signatures(&files, false);

        let program = self.program;
        let snapshot = &program.snapshot;
        let global_file = changed.iter().copied().find(|&file| {
            let snapshot = snapshot.borrow();
            let info = snapshot.file_infos.get(&path_of(file));
            info.expect("getFilesAffectedBy: file info")
                .affects_global_scope
        });
        if let Some(file) = global_file {
            self.has_all_files_excluding_default_library_file = true;
            let snapshot = snapshot.borrow();
            let files = snapshot.get_all_files_excluding_default_library_file(file);
            result.extend(files.iter().copied());
            return result;
        }

        if snapshot.borrow().options.isolated_modules.is_true() {
            return result;
        }

        // Now we need to if each file in the referencedBy list has a shape change as well.
        // Because if so, its own referencedBy files need to be saved as well to make the
        // emitting result consistent with files on disk.
        let referenced_by = |files: Vec<Node>| -> Vec<Path> {
            let snapshot = snapshot.borrow();
            let references = files
                .into_iter()
                .map(|file| snapshot.referenced_map.get_referenced_by(&path_of(file)));
            references.flat_map(|paths| paths.to_vec()).collect()
        };
        let single_threaded = program.program().single_threaded();
        let mut queue = referenced_by(changed);
        while !queue.is_empty() {
            // PORT: Go takes the last file of the queue. With more threads
            // here all files of the queue go at the same time: the files that
            // the walk reaches are the same.
            let start = if single_threaded { queue.len() - 1 } else { 0 };
            let files: Vec<Node> = queue
                .drain(start..)
                .map(|path| get_source_file_by_path(&path))
                .filter(|&file| file.is_some() && result.insert(file))
                .collect();
            // If the current file is not nil and has a shape change, we need to queue it for processing
            queue.extend(referenced_by(self.update_shape_signatures(&files, false)));
        }
        result
    }

    // Go: incremental/affectedfileshandler.go:152 forEachFileReferencedBy
    fn for_each_file_referenced_by(
        &mut self,
        file: Node,
        fn_: &mut ReferencedByCallback<'_, 'a>,
    ) -> FxIndexMap<Path, Node> {
        // Now we need to if each file in the referencedBy list has a shape change as well.
        // Because if so, its own referencedBy files need to be saved as well to make the
        // emitting result consistent with files on disk.
        let mut seen_file_names_map: FxIndexMap<Path, Node> = FxIndexMap::default();
        // Start with the paths this file was referenced by
        seen_file_names_map.insert(path_of(file), file);
        let mut queue = self
            .program
            .snapshot
            .borrow()
            .referenced_map
            .get_referenced_by(&path_of(file))
            .to_vec();
        while let Some(current_path) = queue.pop() {
            if !seen_file_names_map.contains_key(&current_path) {
                let current_file = get_source_file_by_path(&current_path);
                seen_file_names_map.insert(current_path.clone(), current_file);
                let (queue_for_file, fast_return) = fn_(self, current_file, &current_path);
                if fast_return {
                    return seen_file_names_map;
                }
                if queue_for_file {
                    let refs = self
                        .program
                        .snapshot
                        .borrow()
                        .referenced_map
                        .get_referenced_by(&path_of(current_file));
                    // PORT: perf (t3inc1). Go queues every referencer; a
                    // path already seen is skipped when it comes off the
                    // queue, so leaving it out keeps the order of visits.
                    queue.extend(
                        refs.iter()
                            .filter(|path| !seen_file_names_map.contains_key(*path))
                            .cloned(),
                    );
                }
            }
        }
        seen_file_names_map
    }

    // Go: incremental/affectedfileshandler.go:182 handleDtsMayChangeOfAffectedFile (ts#64691)
    // Handles semantic diagnostics and dts emit for affectedFile and files, that are referencing modules that export entities from affected file
    // This is because even though js emit doesnt change, dts emit / type used can change resulting in need for dts emit and js change
    fn handle_dts_may_change_of_affected_file(
        &mut self,
        dts_may_change: usize,
        affected_file: Node,
    ) {
        let affected_path = path_of(affected_file);
        self.remove_semantic_diagnostics_of(affected_path.clone());

        // If affected files is everything except default library, then nothing more to do
        if self.has_all_files_excluding_default_library_file {
            self.remove_diagnostics_of_library_files();
            // PORT: `collectAllAffectedFiles` updated the signatures of all files.
            return;
        }

        let options = self.program.snapshot.borrow().options;
        if options
            .assume_changes_only_affect_direct_dependencies
            .is_true()
        {
            return;
        }

        // Iterate on referencing modules that export entities from affected file and delete diagnostics and add pending emit
        // If there was change in signature (dts output) for the changed file,
        // then only we need to handle pending file emit
        if !self
            .program
            .snapshot
            .borrow()
            .changed_files_set
            .contains(&affected_path)
            || !self.is_changed_signature(&affected_path)
        {
            return;
        }

        // At this point affectedFile is actually one of the changed files
        // that has some change in its .d.ts signature.

        // Since isolated modules dont change js files, files affected by change in signature is itself
        // But we need to cleanup semantic diagnostics and queue dts emit for affected files
        if options.isolated_modules.is_true() {
            self.for_each_file_referenced_by(
                affected_file,
                &mut |handler, _current_file, current_path| {
                    if handler.handle_dts_may_change_of_global_scope(
                        dts_may_change,
                        current_path,
                        false,
                    ) {
                        return (false, true);
                    }
                    handler.handle_dts_may_change_of(dts_may_change, current_path, false);
                    if handler.is_changed_signature(current_path) {
                        return (true, false);
                    }
                    (false, false)
                },
            );
        }

        // If exported const enum, we need to ensure that js files are emitted as well since the const enum value changed
        // PORT: Go reads the binder symbol table and takes the file's checker
        // (exclusive) at the first export that is not a const enum. The whole
        // loop runs in one job on that checker's thread, over the checker's
        // copy of the symbols.
        let mut invalidate_js_files = false;
        let file_symbol = affected_file.symbol();
        if file_symbol.is_some() {
            invalidate_js_files =
                get_type_checker_for_file_exclusive(affected_file, move |type_checker| {
                    let exports: Vec<SymbolId> = file_symbol
                        .exports()
                        .iter()
                        .map(|(_, exported)| exported)
                        .collect();
                    for exported in exports {
                        if exported.flags().intersects(SymbolFlags::CONST_ENUM) {
                            return true;
                        }
                        let aliased = type_checker.skip_alias(exported);
                        if aliased == exported {
                            continue;
                        }
                        if aliased.flags().intersects(SymbolFlags::CONST_ENUM)
                            && aliased
                                .declarations()
                                .iter()
                                .any(|&d| get_source_file_of_node(d) == affected_file)
                        {
                            return true;
                        }
                    }
                    false
                });
        }

        // Go through files that reference affected file and handle dts emit and semantic diagnostics for them and their references
        let referencing = self
            .program
            .snapshot
            .borrow()
            .referenced_map
            .get_referenced_by(&affected_path);
        for file_referencing_changed_file in referencing.iter() {
            if self.handle_dts_may_change_of_global_scope(
                dts_may_change,
                file_referencing_changed_file,
                invalidate_js_files,
            ) {
                return;
            }
            // Since references of changed file = affected files - we would have already handled d.ts emit and semantic diagnostics
            // for those files. Now we need to handle files referencing those affected files to ensure correctness.
            let referencing_affected = self
                .program
                .snapshot
                .borrow()
                .referenced_map
                .get_referenced_by(file_referencing_changed_file);
            for file_referencing_affected_file in referencing_affected.iter() {
                if self.handle_dts_may_change_of_file_and_references(
                    dts_may_change,
                    file_referencing_affected_file,
                    invalidate_js_files,
                ) {
                    return;
                }
            }
        }
    }

    // Go: incremental/affectedfileshandler.go:274 handleDtsMayChangeOfFileAndReferences
    fn handle_dts_may_change_of_file_and_references(
        &mut self,
        dts_may_change: usize,
        file_path: &Path,
        invalidate_js_files: bool,
    ) -> bool {
        match self.seen_file_and_references.get(file_path).copied() {
            Some(existing) => {
                if existing || !invalidate_js_files {
                    return false;
                }
                self.seen_file_and_references
                    .insert(file_path.clone(), true);
            }
            None => {
                self.seen_file_and_references
                    .insert(file_path.clone(), invalidate_js_files);
            }
        }

        if self.handle_dts_may_change_of_global_scope(
            dts_may_change,
            file_path,
            invalidate_js_files,
        ) {
            return true;
        }
        self.handle_dts_may_change_of(dts_may_change, file_path, invalidate_js_files);

        // Remove the diagnostics of files that import this file and
        // any files that are referenced by it (directly or indirectly)
        let referencing = self
            .program
            .snapshot
            .borrow()
            .referenced_map
            .get_referenced_by(file_path);
        for referencing_file_path in referencing.iter() {
            if self.handle_dts_may_change_of_file_and_references(
                dts_may_change,
                referencing_file_path,
                invalidate_js_files,
            ) {
                return true;
            }
        }
        false
    }

    // Go: incremental/affectedfileshandler.go:296 handleDtsMayChangeOfGlobalScope
    fn handle_dts_may_change_of_global_scope(
        &mut self,
        dts_may_change: usize,
        file_path: &Path,
        invalidate_js_files: bool,
    ) -> bool {
        let affects_global_scope = self
            .program
            .snapshot
            .borrow()
            .file_infos
            .get(file_path)
            .is_some_and(|info| info.affects_global_scope);
        if !affects_global_scope {
            return false;
        }
        // Every file needs to be handled
        let files = self
            .program
            .snapshot
            .borrow()
            .get_all_files_excluding_default_library_file(Node::NIL)
            .to_vec();
        for file in files {
            self.handle_dts_may_change_of(dts_may_change, &path_of(file), invalidate_js_files);
        }
        self.remove_diagnostics_of_library_files();
        true
    }

    // Go: incremental/affectedfileshandler.go:310 handleDtsMayChangeOf
    // Handle the dts may change, so they need to be added to pending emit if dts emit is enabled,
    // Also we need to make sure signature is updated for these files
    fn handle_dts_may_change_of(
        &mut self,
        dts_may_change: usize,
        path: &Path,
        invalidate_js_files: bool,
    ) {
        if self
            .program
            .snapshot
            .borrow()
            .changed_files_set
            .contains(path)
        {
            return;
        }
        let file = get_source_file_by_path(path);
        if file.is_nil() {
            return;
        }
        self.remove_semantic_diagnostics_of(path.clone());
        // Even though the js emit doesnt change and we are already handling dts emit and semantic diagnostics
        // we need to update the signature to reflect correctness of the signature(which is output d.ts emit) of this file
        // This ensures that we dont later during incremental builds considering wrong signature.
        // Eg where this also is needed to ensure that .tsbuildinfo generated by incremental build should be same as if it was first fresh build
        // But we avoid expensive full shape computation, as using file version as shape is enough for correctness.
        self.update_shape_signatures(&[file], true);
        let options = self.program.snapshot.borrow().options;
        // If not dts emit, nothing more to do
        if invalidate_js_files {
            self.dts_may_change[dts_may_change].insert(path.clone(), get_file_emit_kind(options));
        } else if options.get_emit_declarations() {
            self.dts_may_change[dts_may_change].insert(
                path.clone(),
                if options.declaration_map.is_true() {
                    FileEmitKind::ALL_DTS
                } else {
                    FileEmitKind::DTS
                },
            );
        }
    }

    // Go: incremental/affectedfileshandler.go:333 updateSnapshot
    fn update_snapshot(self) {
        let mut snapshot = self.program.snapshot.borrow_mut();
        for (file_path, update) in &self.updated_signatures {
            if let Some(info) = snapshot.file_infos.get_mut(file_path) {
                info.signature = update.signature.clone();
                if let Some(testing_data) = &self.program.testing_data {
                    testing_data
                        .borrow_mut()
                        .updated_signature_kinds
                        .insert(file_path.clone(), update.kind);
                }
            }
        }
        // PORT: perf (t3inc1). Go deletes each file from its map. One pass
        // keeps the order of the other files, as a `shift_remove` (O(n)) of
        // each file did.
        if !self.files_to_remove_diagnostics.is_empty() {
            snapshot
                .semantic_diagnostics_per_file
                .retain(|path, _| !self.files_to_remove_diagnostics.contains(path));
        }
        for change in &self.dts_may_change {
            for (file_path, emit_kind) in change {
                snapshot.add_file_to_affected_files_pending_emit(file_path.clone(), *emit_kind);
            }
        }
        snapshot.changed_files_set = FxIndexSet::default();
        snapshot.build_info_emit_pending = true;
    }
}

// Go: incremental/affectedfileshandler.go:359 collectAllAffectedFiles
pub fn collect_all_affected_files(program: &Program) {
    if program.snapshot.borrow().changed_files_set.is_empty() {
        return;
    }

    let mut handler = AffectedFilesHandler::new(program);
    let mut changed_files: Vec<Path> = program
        .snapshot
        .borrow()
        .changed_files_set
        .iter()
        .cloned()
        .collect();
    // PORT: Go runs both loops on work groups. Each `computeDtsSignature` is a
    // d.ts emit of one file (affectedfileshandler.go:69), and where its
    // widenings come first sets the d.ts text, so the order counts. Single
    // threaded, Go runs each queue last queued first (singleThreadedWorkGroup
    // pop, core/workgroup.go:78), so the port runs both loops in reverse
    // (dtsorder1: better-auth/00/incr step 2). Go calls `getDtsMayChange` in
    // the `Range` before it queues, but the port calls it in the reversed
    // loop, so new pending-emit entries come in reverse order. Go's order
    // there comes from random map order, so the reverse is still one of Go's
    // possible orders. The flag is the program's own, as Go's
    // `program.program.SingleThreaded()`, not that of the current program.
    let single_threaded = program.program().single_threaded();
    if single_threaded {
        changed_files.reverse();
    }
    let result = handler.get_files_affected_by(&changed_files);

    // For all the affected files, get all the files that would need to change their dts or js files,
    // update their diagnostics
    let emit_kind = get_file_emit_kind(program.snapshot.borrow().options);
    let mut result: Vec<Node> = result.into_iter().collect();
    if single_threaded {
        result.reverse();
    }
    if handler.has_all_files_excluding_default_library_file {
        // When a change affects the global scope, all files are considered to be affected without updating their signature
        // That means when affected file is handled, its signature can be out of date
        // To avoid this, ensure that we update the signature for any affected file in this scenario.
        handler.update_shape_signatures(&result, false);
    }
    for file in result {
        // remove the cached semantic diagnostics and handle dts emit and js emit if needed
        let dts_may_change = handler.get_dts_may_change(path_of(file), emit_kind);
        handler.handle_dts_may_change_of_affected_file(dts_may_change, file);
    }

    // Update the snapshot with the new state
    handler.update_snapshot();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::enter_program;
    use crate::execute::incremental::incremental::create_host;
    use crate::execute::incremental::program::new_program;
    use crate::program::{go_frontend_program, release_program, try_load_version};

    // followups64 (R215 reviewer item a): `collect_all_affected_files` takes
    // the single-thread order from its own program, as Go's
    // `program.program.SingleThreaded()`, not from the current program.
    // The product makes the program current while it uses it, so here a
    // second load of the same files is current while the handler runs.
    // `b.ts` imports `a.ts`, and the new `a.ts` has a new signature, so the
    // affected files are `a.ts`, then `b.ts`. The single-thread order runs
    // them last queued first, so the pending emit lists `b.ts` first.
    #[test]
    fn affected_file_order_reads_the_program_flag() {
        let dir =
            std::env::temp_dir().join(format!("goport-affected-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write(
            "tsconfig.json",
            r#"{"compilerOptions":{"incremental":true,"types":[]},"files":["a.ts","b.ts"]}"#,
        );
        write("b.ts", "import { x } from './a';\nexport const y = x;\n");
        let config = format!("{}/tsconfig.json", dir.to_string_lossy().replace('\\', "/"));
        let load = |single_threaded: bool| {
            try_load_version(&config, |options| {
                if single_threaded {
                    options.single_threaded = Tristate::True;
                }
            })
            .unwrap_or_else(|e| panic!("cannot load {config}: {e}"))
        };
        // The incremental program of the current program.
        let incremental = |old: Option<&Program>| {
            let host = create_host(go_frontend_program().expect("frontend").host().clone());
            new_program(old, host, None, false)
        };
        for (own, current, expected) in [
            (true, false, ["b.ts", "a.ts"]),
            (false, true, ["a.ts", "b.ts"]),
        ] {
            write("a.ts", "export const x = 1;\n");
            let first = load(false);
            let old = {
                let _scope = enter_program(Some(first));
                let old = incremental(None);
                // As after an emit, so the new snapshot does not take the
                // old pending emit with its order.
                old.snapshot
                    .borrow_mut()
                    .affected_files_pending_emit
                    .clear();
                old
            };
            write("a.ts", "export const x = 'a';\n");
            let second = load(own);
            let new = {
                let _scope = enter_program(Some(second));
                incremental(Some(&old))
            };
            let other = load(current);
            {
                let _scope = enter_program(Some(other));
                collect_all_affected_files(&new);
            }
            let pending: Vec<String> = new
                .snapshot
                .borrow()
                .affected_files_pending_emit
                .keys()
                .map(|path| path.rsplit('/').next().unwrap_or_default().to_string())
                .collect();
            drop((old, new));
            for program in [first, second, other] {
                release_program(program);
            }
            assert_eq!(
                pending, expected,
                "own --singleThreaded {own}, current program --singleThreaded {current}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // `a.ts` and `g.ts` change, `g.ts` imports `a.ts` and declares a global
    // const enum. The walk from `a.ts` must not take `g.ts` away from its own
    // step: `use.ts` then keeps the old value of the enum in its JS.
    #[test]
    fn a_changed_global_const_enum_gives_new_js() {
        let dir =
            std::env::temp_dir().join(format!("goport-changed-global-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write(
            "tsconfig.json",
            r#"{"compilerOptions":{"incremental":true,"declaration":true,"types":[]},"files":["a.ts","g.ts","use.ts"]}"#,
        );
        write("use.ts", "export const u = E.X;\n");
        let config = format!("{}/tsconfig.json", dir.to_string_lossy().replace('\\', "/"));
        let version = |x: u32, old: Option<&Program>| {
            write("a.ts", &format!("export const a = {x};\n"));
            write(
                "g.ts",
                &format!(
                    "import {{ a }} from './a';\nexport const g = a;\ndeclare global {{ const enum E {{ X = {x} }} }}\n"
                ),
            );
            let loaded = try_load_version(&config, |_| {})
                .unwrap_or_else(|e| panic!("cannot load {config}: {e}"));
            let _scope = enter_program(Some(loaded));
            let host = create_host(go_frontend_program().expect("frontend").host().clone());
            let program = new_program(old, host, None, false);
            collect_all_affected_files(&program);
            (loaded, program)
        };
        let (first, old) = version(1, None);
        // As after an emit.
        let pending = |program: &Program| {
            std::mem::take(&mut program.snapshot.borrow_mut().affected_files_pending_emit)
        };
        pending(&old);
        let (second, new) = version(2, Some(&old));
        let kinds = pending(&new);
        drop((old, new));
        release_program(first);
        release_program(second);
        let _ = std::fs::remove_dir_all(&dir);
        let (_, kind) = kinds
            .iter()
            .find(|(path, _)| path.ends_with("/use.ts"))
            .expect("use.ts is pending");
        assert!(kind.intersects(FileEmitKind::ALL_JS), "{kind:?}");
    }
}
