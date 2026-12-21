//! Port of Go `internal/api/requestfilesystem/filechanges_test.go`
//! (ts#64115, ts#64291, ts#64679).

use std::rc::Rc;

use ts_goport::api::requestfilesystem::{Kind, RequestFileSystem, new_for_update, rebase};
use ts_goport::frontend::vfs::Fs;
use ts_goport::project;

use super::requestfilesystem_test::{
    directories, files, from_map, listing, new_request_file_system, nil_error, removed, symlinks,
};
use super::util::uri;

/// Go `assert.DeepEqual(t, actual, expected)` of two summaries.
fn same_changes(actual: &project::FileChangeSummary, expected: &project::FileChangeSummary) {
    assert_eq!(actual.opened, expected.opened);
    assert_eq!(actual.reopened, expected.reopened);
    assert_eq!(actual.closed, expected.closed);
    assert_eq!(actual.changed, expected.changed);
    assert_eq!(actual.created, expected.created);
    assert_eq!(actual.deleted, expected.deleted);
    assert_eq!(actual.disk_changed, expected.disk_changed);
    assert_eq!(
        actual.includes_watch_change_outside_node_modules,
        expected.includes_watch_change_outside_node_modules
    );
    assert_eq!(actual.invalidate_all, expected.invalidate_all);
}

/// The base of `TestRebaseFileChangesMatchLayerUpdate`, and the check of one
/// of its cases.
fn rebase_matches_layer_update(params: &RequestFileSystem) {
    let base = nil_error(new_request_file_system(
        &RequestFileSystem {
            kind: Kind::FULL,
            files: files(&[
                ("/removed/nested/file.ts", "removed"),
                ("/replaced.ts", "old"),
                ("/dir/old.ts", "old listing"),
                ("/target/old.ts", "old target"),
            ]),
            symlinks: symlinks(&[
                ("/alias", "/removed", false),
                ("/link", "/target/old.ts", false),
            ]),
            ..Default::default()
        },
        &from_map(&[], true),
        "/",
    ));
    let source = nil_error(new_request_file_system(params, &from_map(&[], true), "/"));
    let mut expected = project::FileChangeSummary::default();
    let mut actual = project::FileChangeSummary::default();
    nil_error(new_for_update(
        Some(params),
        Rc::clone(&base),
        "/",
        &mut expected,
    ));
    rebase(&*source, Rc::clone(&base), &*base, &mut actual);
    same_changes(&actual, &expected);
    assert!(!expected.is_empty());
}

// Go: filechanges_test.go:13 TestRebaseFileChangesMatchLayerUpdate/files and tombstones
#[test]
fn rebase_file_changes_match_layer_update_files_and_tombstones() {
    rebase_matches_layer_update(&RequestFileSystem {
        kind: Kind::LAYER,
        files: files(&[("/replaced.ts", "new"), ("/created.ts", "created")]),
        removed_paths: removed(&["/removed", "/missing", "/replaced.ts"]),
        ..Default::default()
    });
}

// Go: filechanges_test.go:13 TestRebaseFileChangesMatchLayerUpdate/listings and symlinks
#[test]
fn rebase_file_changes_match_layer_update_listings_and_symlinks() {
    rebase_matches_layer_update(&RequestFileSystem {
        kind: Kind::LAYER,
        directories: directories(vec![("/dir", listing(&[], &[]))]),
        symlinks: symlinks(&[("/link", "/elsewhere", false), ("/new", "/host", true)]),
        ..Default::default()
    });
}

// Go: filechanges_test.go:54 TestRebaseFileChangesPreserveTombstoneCasing
#[test]
fn rebase_file_changes_preserve_tombstone_casing() {
    let host = from_map(&[("C:/Repo/Removed/index.ts", "old")], false);
    let source = nil_error(new_request_file_system(
        &RequestFileSystem {
            kind: Kind::LAYER,
            removed_paths: removed(&["C:/Repo/Removed"]),
            ..Default::default()
        },
        &host,
        "C:/Repo",
    ));
    let mut summary = project::FileChangeSummary::default();
    rebase(&*source, Rc::clone(&host), &*host, &mut summary);
    assert!(summary.deleted.contains(&uri("file:///c%3A/Repo/Removed")));
    assert_eq!(summary.deleted.len(), 1);
}

// Go: filechanges_test.go:68 TestRebaseFileChangesUnderMatchingTombstones
#[test]
fn rebase_file_changes_under_matching_tombstones() {
    const KEPT: [(&str, &str); 2] = [
        ("/removed/keep.ts", "keep"),
        ("/removed/extra/file.ts", "extra"),
    ];
    for preserved in 0..=2 {
        let host = from_map(&[], true);
        let base = nil_error(new_request_file_system(
            &RequestFileSystem {
                kind: Kind::LAYER,
                files: files(&KEPT),
                removed_paths: removed(&["/removed"]),
                symlinks: symlinks(&[("/alias", "/removed", false)]),
                ..Default::default()
            },
            &host,
            "/",
        ));
        let source = nil_error(new_request_file_system(
            &RequestFileSystem {
                kind: Kind::LAYER,
                files: files(&KEPT[..preserved]),
                removed_paths: removed(&["/removed"]),
                ..Default::default()
            },
            &host,
            "/",
        ));
        let mut summary = project::FileChangeSummary::default();
        rebase(&*source, Rc::clone(&base), &*base, &mut summary);
        let deleted: &[&str] = match preserved {
            0 => &["file:///removed", "file:///alias"],
            1 => &["file:///removed/extra", "file:///alias/extra"],
            _ => &[],
        };
        let expected = project::FileChangeSummary {
            deleted: deleted.iter().map(|name| uri(name)).collect(),
            includes_watch_change_outside_node_modules: preserved != 2,
            ..Default::default()
        };
        same_changes(&summary, &expected);
    }
}

// Go: filechanges_test.go:112 TestFileChangesIncludeDirectoryTombstones
#[test]
fn file_changes_include_directory_tombstones() {
    let base = nil_error(new_request_file_system(
        &RequestFileSystem {
            kind: Kind::FULL,
            files: files(&[
                ("/removed/nested/file.ts", "removed"),
                ("/replaced.ts", "old"),
            ]),
            symlinks: symlinks(&[("/alias", "/removed", false)]),
            ..Default::default()
        },
        &from_map(&[], true),
        "/",
    ));

    let mut summary = project::FileChangeSummary::default();
    nil_error(new_for_update(
        Some(&RequestFileSystem {
            kind: Kind::LAYER,
            files: files(&[("/replaced.ts", "new")]),
            removed_paths: removed(&["removed", "/missing", "/replaced.ts"]),
            ..Default::default()
        }),
        base,
        "/",
        &mut summary,
    ));
    assert!(!summary.invalidate_all);
    assert!(summary.includes_watch_change_outside_node_modules);
    assert_eq!(summary.deleted.len(), 2);
    assert!(summary.deleted.contains(&uri("file:///removed")));
    assert!(summary.deleted.contains(&uri("file:///alias")));
    assert_eq!(summary.changed.len(), 1);
    assert!(summary.changed.contains(&uri("file:///replaced.ts")));
}

// Go: filechanges_test.go:143 TestFileChangesIncludeListingsAndSymlinks
#[test]
fn file_changes_include_listings_and_symlinks() {
    let base: Rc<dyn Fs> = from_map(
        &[
            ("/dir/old.ts", "old listing"),
            ("/link/old.ts", "old target"),
        ],
        true,
    );
    let mut summary = project::FileChangeSummary::default();
    nil_error(new_for_update(
        Some(&RequestFileSystem {
            kind: Kind::LAYER,
            directories: directories(vec![("/dir", listing(&[], &[]))]),
            symlinks: symlinks(&[("/link", "/target", false), ("/new", "/host", true)]),
            ..Default::default()
        }),
        base,
        "/",
        &mut summary,
    ));
    assert!(!summary.invalidate_all);
    assert_eq!(summary.deleted.len(), 2);
    assert!(summary.deleted.contains(&uri("file:///dir")));
    assert!(summary.deleted.contains(&uri("file:///link")));
    assert_eq!(summary.created.len(), 3);
    assert!(summary.created.contains(&uri("file:///dir")));
    assert!(summary.created.contains(&uri("file:///link")));
    assert!(summary.created.contains(&uri("file:///new")));
}

// Go: filechanges_test.go:173 TestFileChangesIncludeRecursiveSymlinkAliases
#[test]
fn file_changes_include_recursive_symlink_aliases() {
    let base = nil_error(new_request_file_system(
        &RequestFileSystem {
            kind: Kind::FULL,
            files: files(&[("/dir/file.ts", "old")]),
            symlinks: symlinks(&[("/dir/link", "/dir", false)]),
            ..Default::default()
        },
        &from_map(&[], true),
        "/",
    ));

    let mut summary = project::FileChangeSummary::default();
    nil_error(new_for_update(
        Some(&RequestFileSystem {
            kind: Kind::LAYER,
            files: files(&[("/dir/file.ts", "new")]),
            ..Default::default()
        }),
        base,
        "/",
        &mut summary,
    ));
    assert_eq!(summary.changed.len(), 2);
    assert!(summary.changed.contains(&uri("file:///dir/file.ts")));
    assert!(summary.changed.contains(&uri("file:///dir/link/file.ts")));
    assert_eq!(summary.created.len(), 0);
}

// Go: filechanges_test.go:197 TestFileChangesIncludeRootSymlinkAliases
#[test]
fn file_changes_include_root_symlink_aliases() {
    let base = nil_error(new_request_file_system(
        &RequestFileSystem {
            kind: Kind::FULL,
            files: files(&[("/file.ts", "old")]),
            symlinks: symlinks(&[("/link", "/", false)]),
            ..Default::default()
        },
        &from_map(&[], true),
        "/",
    ));
    let (content, ok) = base.read_file("/link/file.ts");
    assert!(ok);
    assert_eq!(content, "old");

    let mut summary = project::FileChangeSummary::default();
    nil_error(new_for_update(
        Some(&RequestFileSystem {
            kind: Kind::LAYER,
            files: files(&[("/file.ts", "new")]),
            ..Default::default()
        }),
        base,
        "/",
        &mut summary,
    ));
    assert_eq!(summary.changed.len(), 2);
    assert!(summary.changed.contains(&uri("file:///file.ts")));
    assert!(summary.changed.contains(&uri("file:///link/file.ts")));
    assert_eq!(summary.created.len(), 0);
}
