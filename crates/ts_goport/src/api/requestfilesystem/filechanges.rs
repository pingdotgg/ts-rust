//! Port of Go `internal/api/requestfilesystem/filechanges.go` (ts#64115,
//! ts#64291).

use crate::prelude::*;

use super::pathtree::{
    RequestDirectory, RequestEntry, RequestFallback, RequestPathNodeRef, lookup,
};
use super::requestfilesystem::{
    Kind, RequestFileSystem, RequestFileSystemImpl, get_request_file_system,
};
use crate::frontend::tspath;
use crate::frontend::vfs::{self, Fs as _};
use crate::ls::lsconv;
use crate::lsp::lsproto;
use crate::project::{self, FileHandle as _};

// Go: api/requestfilesystem/filechanges.go:14 requestFileSystem.ExpandFileChanges
// (project.FileChangeExpander)
impl project::FileChangeExpander for RequestFileSystemImpl {
    fn expand_file_changes(
        &self,
        mut summary: project::FileChangeSummary,
    ) -> project::FileChangeSummary {
        let expand = |uris: &mut FxHashSet<lsproto::DocumentUri>| {
            let mut additional: FxHashSet<lsproto::DocumentUri> = FxHashSet::default();
            for uri in uris.iter() {
                for alias in self.aliases_for_path(&uri.file_name()) {
                    additional.insert(lsconv::file_name_to_document_uri(&alias));
                }
            }
            for uri in additional {
                uris.insert(uri);
            }
        };
        expand(&mut summary.changed);
        expand(&mut summary.created);
        expand(&mut summary.deleted);
        expand(&mut summary.disk_changed);
        summary
    }
}

/// Go's closures of `addRebaseFileChanges`, and what they capture.
struct RebaseFileChanges<'a> {
    summary: &'a mut project::FileChangeSummary,
    source: &'a RequestFileSystemImpl,
    base_fs: &'a dyn vfs::Fs,
    base_request_fs: Option<RequestFileSystemImpl>,
    base_contents: &'a dyn vfs::Fs,
    rebased: &'a RequestFileSystemImpl,
}

impl RebaseFileChanges<'_> {
    fn add_change(&mut self, path: &str, kind: lsproto::FileChangeType) {
        let uri = lsconv::file_name_to_document_uri(path);
        if kind == lsproto::FileChangeType::DELETED {
            if self.base_contents.file_exists(path) || self.base_contents.directory_exists(path) {
                self.summary.deleted.insert(uri);
            }
        } else if kind == lsproto::FileChangeType::CHANGED && self.base_contents.file_exists(path) {
            self.summary.changed.insert(uri);
        } else {
            self.summary.created.insert(uri);
        }
    }

    fn add_change_and_aliases(&mut self, path: &str, kind: lsproto::FileChangeType) {
        self.add_change(path, kind);
        let aliases = match &self.base_request_fs {
            Some(base) => base.aliases_for_path(path),
            None => return,
        };
        for alias in &aliases {
            self.add_change(alias, kind);
        }
    }

    fn previous(&self, path: &tspath::Path) -> (Option<RequestPathNodeRef>, RequestFallback) {
        match &self.base_request_fs {
            Some(base) => lookup(Some(&base.paths), path),
            None => (None, RequestFallback::Allowed),
        }
    }

    fn add_removed_entries(&mut self, node: &RequestPathNodeRef) {
        let node = node.borrow();
        let removed = match &node.entry {
            Some(RequestEntry::File(entry)) if !self.rebased.file_exists(&entry.file_name) => {
                Some(&entry.file_name)
            }
            Some(RequestEntry::Directory(entry))
                if !self.rebased.directory_exists(&entry.directory_name) =>
            {
                Some(&entry.directory_name)
            }
            Some(RequestEntry::Symlink(entry))
                if !self.rebased.file_exists(&entry.link_name)
                    && !self.rebased.directory_exists(&entry.link_name) =>
            {
                Some(&entry.link_name)
            }
            _ => None,
        };
        if let Some(removed) = removed {
            self.add_change_and_aliases(removed, lsproto::FileChangeType::DELETED);
            return;
        }
        for child in node.children.iter().flat_map(FxHashMap::values) {
            self.add_removed_entries(child);
        }
    }

    fn visit(&mut self, node: &RequestPathNodeRef) {
        for (path, child_ref) in node.borrow().children.iter().flatten() {
            let child = child_ref.borrow();
            let is_file = matches!(child.entry, Some(RequestEntry::File(_)));
            if child.fallback == RequestFallback::Missing
                && !child.fallback_path.is_empty()
                && !is_file
            {
                let (previous, previous_fallback) = self.previous(path);
                if previous_fallback != RequestFallback::Missing {
                    self.add_change_and_aliases(
                        &child.fallback_path,
                        lsproto::FileChangeType::DELETED,
                    );
                } else if let Some(previous) = previous {
                    // A tombstone can still have explicit descendants. Reapplying
                    // it drops target descendants not supplied by the source.
                    self.add_removed_entries(&previous);
                }
            }
            match &child.entry {
                Some(RequestEntry::File(entry)) => {
                    let (previous, ok) = self.base_contents.read_file(&entry.file_name);
                    if !ok || previous != entry.content {
                        self.add_change_and_aliases(
                            &entry.file_name,
                            lsproto::FileChangeType::CHANGED,
                        );
                    }
                }
                Some(RequestEntry::Directory(entry)) => self.visit_directory(entry),
                Some(RequestEntry::Symlink(entry)) => {
                    let same = self.previous(path).0.is_some_and(|previous| {
                        matches!(&previous.borrow().entry, Some(RequestEntry::Symlink(previous)) if previous == entry)
                    });
                    if !same {
                        self.add_replacement(&entry.link_name);
                    }
                }
                None => {}
            }
            self.visit(child_ref);
        }
    }

    fn add_replacement(&mut self, path: &str) {
        self.add_change_and_aliases(path, lsproto::FileChangeType::DELETED);
        self.add_change_and_aliases(path, lsproto::FileChangeType::CREATED);
    }

    fn visit_directory(&mut self, entry: &RequestDirectory) {
        let name = &entry.directory_name;
        if entry.listing.is_some() {
            // The snapshot view merges cached files into listings, even
            // when omitted explicitly. Compare the supplied listings.
            let previous = self.base_fs.get_accessible_entries(name);
            let current = self.rebased.get_accessible_entries(name);
            if previous.files != current.files
                || previous.directories != current.directories
                || previous.symlinks.unwrap_or_default() != current.symlinks.unwrap_or_default()
            {
                self.add_replacement(name);
            }
        }
        if self.source.kind == Kind::FULL {
            let previous = self.base_contents.get_accessible_entries(name);
            for file in &previous.files {
                let file_name = crate::api::resolve_directory(name, file);
                if !self.rebased.file_exists(&file_name) {
                    self.add_change_and_aliases(&file_name, lsproto::FileChangeType::DELETED);
                }
            }
            for directory in &previous.directories {
                let directory_name = crate::api::resolve_directory(name, directory);
                if !self.rebased.directory_exists(&directory_name) {
                    self.add_change_and_aliases(&directory_name, lsproto::FileChangeType::DELETED);
                }
            }
        }
    }
}

// Go: api/requestfilesystem/filechanges.go:34 addRebaseFileChanges
pub fn add_rebase_file_changes(
    summary: &mut project::FileChangeSummary,
    source: &RequestFileSystemImpl,
    base_fs: &dyn vfs::Fs,
    base_contents: &dyn vfs::Fs,
    rebased: &RequestFileSystemImpl,
) {
    RebaseFileChanges {
        summary,
        source,
        base_fs,
        base_request_fs: get_request_file_system(base_fs),
        base_contents,
        rebased,
    }
    .visit(&source.paths);
    if summary.changed.len() + summary.created.len() + summary.deleted.len() > 0 {
        summary.includes_watch_change_outside_node_modules = true;
    }
}

// Go: api/requestfilesystem/filechanges.go addFileChanges
// PORT: Go map order is random; the names are walked in sorted order.
pub fn add_file_changes(
    summary: &mut project::FileChangeSummary,
    request: &RequestFileSystem,
    base_fs: &dyn vfs::Fs,
    file_system: &RequestFileSystemImpl,
    current_directory: &str,
) {
    let to_path = |file_name: &str| {
        tspath::to_path(
            file_name,
            current_directory,
            base_fs.use_case_sensitive_file_names(),
        )
    };
    let base_request_fs = get_request_file_system(base_fs);
    let add_change = |summary: &mut project::FileChangeSummary, file_name: &str, deleted: bool| {
        let uri = lsconv::file_name_to_document_uri(file_name);
        if deleted {
            if base_fs.file_exists(file_name) || base_fs.directory_exists(file_name) {
                summary.deleted.insert(uri);
            }
            return;
        }
        if base_fs.file_exists(file_name) {
            summary.changed.insert(uri);
        } else {
            summary.created.insert(uri);
        }
    };
    let add_change_and_aliases =
        |summary: &mut project::FileChangeSummary, file_name: &str, deleted: bool| {
            add_change(summary, file_name, deleted);
            if let Some(base_request_fs) = &base_request_fs {
                for alias in base_request_fs.aliases_for_path(file_name) {
                    add_change(summary, &alias, deleted);
                }
            }
        };
    let mut file_names: Vec<&String> = request.files.keys().collect();
    crate::gostd::slices::stable_sort_by(&mut file_names, Ord::cmp);
    let mut overlay_files: FxHashSet<tspath::Path> =
        FxHashSet::with_capacity_and_hasher(request.files.len(), Default::default());
    for file_name in file_names {
        // ts#64159 (Go N' filechanges.go:57): `tspath.ToRootedFilePath`.
        let absolute_file_name = crate::api::to_rooted_path(file_name, current_directory);
        overlay_files.insert(to_path(&absolute_file_name));
        add_change_and_aliases(summary, &absolute_file_name, false);
    }
    for removed_path in &request.removed_paths {
        // ts#64159 (Go N' filechanges.go:62): `tspath.ToRootedPath`.
        let absolute_file_name = crate::api::to_rooted_path(removed_path, current_directory);
        if overlay_files.contains(&to_path(&absolute_file_name)) {
            continue;
        }
        add_change_and_aliases(summary, &absolute_file_name, true);
    }
    // Replacing a listing or a symlink can change every cached descendant.
    // Delete events expand through the snapshot's cached directory tree and create
    // events that refresh wildcard roots and previously missing module resolutions.
    let add_replacement = |summary: &mut project::FileChangeSummary, path: &str| {
        // ts#64159 (Go N' filechanges.go:72): `tspath.ToRootedPath`.
        let absolute_path = crate::api::to_rooted_path(path, current_directory);
        add_change_and_aliases(summary, &absolute_path, true);
        summary
            .created
            .insert(lsconv::file_name_to_document_uri(&absolute_path));
        if let Some(base_request_fs) = &base_request_fs {
            for alias in base_request_fs.aliases_for_path(&absolute_path) {
                summary
                    .created
                    .insert(lsconv::file_name_to_document_uri(&alias));
            }
        }
    };
    let mut directory_names: Vec<&String> = request.directories.keys().collect();
    crate::gostd::slices::stable_sort_by(&mut directory_names, Ord::cmp);
    for directory_name in directory_names {
        add_replacement(summary, directory_name);
    }
    let mut link_names: Vec<&String> = request.symlinks.keys().collect();
    crate::gostd::slices::stable_sort_by(&mut link_names, Ord::cmp);
    for link_name in link_names {
        add_replacement(summary, link_name);
    }
    if let Some(layered_base) = project::as_layered_file_system(base_fs) {
        let overlays = project::LayeredFileSystem::overlays(file_system);
        for (path, overlay) in layered_base.overlays().iter() {
            if overlays.contains_key(path) {
                continue;
            }
            let uri = lsconv::file_name_to_document_uri(&overlay.file_name());
            if summary.closed.contains(&uri) {
                continue;
            }
            summary.created.remove(&uri);
            if vfs::Fs::file_exists(file_system, &overlay.file_name()) {
                summary.deleted.remove(&uri);
                summary.changed.insert(uri);
            } else {
                summary.changed.remove(&uri);
                summary.deleted.insert(uri);
            }
        }
    }
    if summary.changed.len() + summary.created.len() + summary.deleted.len() > 0 {
        summary.includes_watch_change_outside_node_modules = true;
    }
}
