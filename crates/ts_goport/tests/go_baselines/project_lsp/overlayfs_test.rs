//! Port of Go `internal/project/overlayfs_test.go` (`TestProcessChanges`).
//! No program is built, so the tests run in the test process.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use goport_cell::index_map::IndexMap;
use ts_goport::flags::ScriptKind;
use ts_goport::frontend::tspath;
use ts_goport::frontend::vfs::Fs;
use ts_goport::lsp::lsproto;
use ts_goport::project::{
    FileChange, FileChangeKind, FileHandle, Overlay, OverlayFS, new_overlay, new_overlay_fs,
};

use super::util::uri;
use crate::support::vfstest;

// Go: overlayfs_test.go:16 createOverlayFS
fn create_overlay_fs() -> Rc<OverlayFS> {
    let test_fs = vfstest::from_map(
        [
            ("/test1.ts", "// existing content"),
            ("/test2.ts", "// existing content"),
            ("/script", "// extensionless content"),
        ],
        false, /* useCaseSensitiveFileNames */
    );
    new_overlay_fs(
        test_fs,
        IndexMap::default(),
        lsproto::PositionEncodingKind::UTF16,
        Rc::new(|file_name: &str| tspath::Path::from(file_name.to_string())),
    )
}

// Test URI constants
const TEST_URI1: &str = "file:///test1.ts";
const TEST_URI2: &str = "file:///test2.ts";

fn open_change(u: &str, version: i32, content: &str, kind: lsproto::LanguageKind) -> FileChange {
    FileChange {
        kind: FileChangeKind::OPEN,
        uri: uri(u),
        version,
        content: content.to_string(),
        language_kind: kind,
        ..Default::default()
    }
}

fn change(kind: FileChangeKind, u: &str) -> FileChange {
    FileChange {
        kind,
        uri: uri(u),
        ..Default::default()
    }
}

/// Go `fs.host.WriteFile(testURI1.FileName(), content)` with `assert.NilError`.
fn write_disk(fs: &OverlayFS, content: &str) {
    fs.host
        .write_file(&uri(TEST_URI1).file_name(), content)
        .expect("write the file");
}

fn file(fs: &OverlayFS, u: &str) -> Rc<dyn FileHandle> {
    fs.get_file(&uri(u).file_name()).expect("file handle")
}

// Go: overlayfs_test.go:37 TestProcessChanges/multiple opens should panic
#[test]
fn multiple_opens_should_panic() {
    let fs = create_overlay_fs();

    let changes = vec![
        open_change(
            TEST_URI1,
            1,
            "const x = 1;",
            lsproto::LanguageKind::TYPE_SCRIPT,
        ),
        open_change(
            TEST_URI2,
            1,
            "const y = 2;",
            lsproto::LanguageKind::TYPE_SCRIPT,
        ),
    ];

    let panicked = catch_unwind(AssertUnwindSafe(|| {
        fs.process_changes(&changes);
    }))
    .is_err();
    assert!(panicked);
}

// Go: overlayfs_test.go:69 TestProcessChanges/watch create then delete becomes nothing
#[test]
fn watch_create_then_delete_becomes_nothing() {
    let fs = create_overlay_fs();

    let changes = vec![
        change(FileChangeKind::WATCH_CREATE, TEST_URI1),
        change(FileChangeKind::WATCH_DELETE, TEST_URI1),
    ];

    let (result, _) = fs.process_changes(&changes);
    assert!(result.is_empty());
}

// Go: overlayfs_test.go:88 TestProcessChanges/watch delete then create becomes change
#[test]
fn watch_delete_then_create_becomes_change() {
    let fs = create_overlay_fs();

    let changes = vec![
        change(FileChangeKind::WATCH_DELETE, TEST_URI1),
        change(FileChangeKind::WATCH_CREATE, TEST_URI1),
    ];

    let (result, _) = fs.process_changes(&changes);

    assert_eq!(result.created.len(), 0);
    assert_eq!(result.deleted.len(), 0);
    assert!(result.changed.contains(&uri(TEST_URI1)));
}

// Go: overlayfs_test.go:110 TestProcessChanges/multiple watch changes deduplicated
#[test]
fn multiple_watch_changes_deduplicated() {
    let fs = create_overlay_fs();

    let changes = vec![
        change(FileChangeKind::WATCH_CHANGE, TEST_URI1),
        change(FileChangeKind::WATCH_CHANGE, TEST_URI1),
        change(FileChangeKind::WATCH_CHANGE, TEST_URI1),
    ];

    let (result, _) = fs.process_changes(&changes);

    assert!(result.changed.contains(&uri(TEST_URI1)));
    assert_eq!(result.changed.len(), 1);
    assert!(result.disk_changed.contains(&uri(TEST_URI1)));
}

// Go: overlayfs_test.go:135 TestProcessChanges/save marks overlay as matching disk
#[test]
fn save_marks_overlay_as_matching_disk() {
    let fs = create_overlay_fs();

    // First create an overlay
    fs.process_changes(&[open_change(
        TEST_URI1,
        1,
        "const x = 1;",
        lsproto::LanguageKind::TYPE_SCRIPT,
    )]);
    // Then save
    write_disk(&fs, "const x = 1;");
    let (result, _) = fs.process_changes(&[change(FileChangeKind::SAVE, TEST_URI1)]);
    assert_eq!(result.changed.len(), 0);
    assert!(result.disk_changed.contains(&uri(TEST_URI1)));
    assert!(!result.is_empty());

    // Check that the overlay is marked as matching disk text
    let fh = file(&fs, TEST_URI1);
    assert!(fh.matches_disk_text());
}

// Go: overlayfs_test.go:167 TestProcessChanges/save followed by edit records disk change
#[test]
fn save_followed_by_edit_records_disk_change() {
    let fs = create_overlay_fs();
    const SAVED_CONTENT: &str = "const x = 1;";
    fs.process_changes(&[open_change(
        TEST_URI1,
        1,
        SAVED_CONTENT,
        lsproto::LanguageKind::TYPE_SCRIPT,
    )]);
    write_disk(&fs, SAVED_CONTENT);

    let (result, _) = fs.process_changes(&[
        change(FileChangeKind::SAVE, TEST_URI1),
        FileChange {
            version: 2,
            changes: vec![lsproto::TextDocumentContentChangePartialOrWholeDocument {
                partial: None,
                whole_document: Some(lsproto::TextDocumentContentChangeWholeDocument {
                    text: "const x = 2;".to_string(),
                }),
            }],
            ..change(FileChangeKind::CHANGE, TEST_URI1)
        },
    ]);

    assert!(result.disk_changed.contains(&uri(TEST_URI1)));
    assert!(!file(&fs, TEST_URI1).matches_disk_text());
}

// Go: overlayfs_test.go:203 TestProcessChanges (the body of the table)
fn disk_change_then_transition(disk_change: FileChangeKind, transition: FileChangeKind) {
    let fs = create_overlay_fs();
    const SAVED_CONTENT: &str = "const x = 1;";
    if disk_change == FileChangeKind::SAVE {
        fs.process_changes(&[open_change(
            TEST_URI1,
            1,
            SAVED_CONTENT,
            lsproto::LanguageKind::TYPE_SCRIPT,
        )]);
    }
    write_disk(&fs, SAVED_CONTENT);

    let (result, _) = fs.process_changes(&[
        change(disk_change, TEST_URI1),
        FileChange {
            kind: transition,
            ..open_change(
                TEST_URI1,
                2,
                SAVED_CONTENT,
                lsproto::LanguageKind::TYPE_SCRIPT,
            )
        },
    ]);

    assert!(result.disk_changed.contains(&uri(TEST_URI1)));
    assert_eq!(result.changed.len(), 0);
}

// Go: overlayfs_test.go:203 TestProcessChanges/watch then open
#[test]
fn watch_then_open() {
    disk_change_then_transition(FileChangeKind::WATCH_CHANGE, FileChangeKind::OPEN);
}

// Go: overlayfs_test.go:204 TestProcessChanges/save then reopen
#[test]
fn save_then_reopen() {
    disk_change_then_transition(FileChangeKind::SAVE, FileChangeKind::OPEN);
}

// Go: overlayfs_test.go:205 TestProcessChanges/save then close
#[test]
fn save_then_close() {
    disk_change_then_transition(FileChangeKind::SAVE, FileChangeKind::CLOSE);
}

// Go: overlayfs_test.go:166 TestProcessChanges/open falls back to file extension for unknown language kind
#[test]
fn open_falls_back_to_file_extension_for_unknown_language_kind() {
    let fs = create_overlay_fs();
    let u = "file:///test1.mts";

    fs.process_changes(&[open_change(
        u,
        1,
        "export const x = 1;",
        lsproto::LanguageKind("mts".into()),
    )]);

    let fh = file(&fs, u);
    assert_eq!(fh.kind(), ScriptKind::TS);
}

// Go: overlayfs_test.go:187 TestProcessChanges/open extensionless file preserves unknown script kind
// PORT: tsgo #4712 renamed this #4628 test (was "open extensionless file with
// unknown language kind falls back to TS") and flipped it to `ScriptKindUnknown`.
#[test]
fn open_extensionless_file_preserves_unknown_script_kind() {
    let fs = create_overlay_fs();
    let u = "file:///script";

    fs.process_changes(&[open_change(
        u,
        1,
        "const x = 1;",
        lsproto::LanguageKind("plaintext".into()),
    )]);

    let fh = file(&fs, u);
    assert_eq!(fh.kind(), ScriptKind::UNKNOWN);
}

// Go: overlayfs_test.go:207 TestProcessChanges/extensionless disk file preserves unknown script kind
// PORT: tsgo #4712 renamed this #4628 test (was "extensionless disk file falls
// back to TS") and flipped it to `ScriptKindUnknown`.
#[test]
fn extensionless_disk_file_preserves_unknown_script_kind() {
    let fs = create_overlay_fs();

    let fh = fs.get_file("/script").expect("file handle");
    assert_eq!(fh.kind(), ScriptKind::UNKNOWN);
}

// Go: overlayfs_test.go:186 TestProcessChanges/watch change on overlay marks as not matching disk
#[test]
fn watch_change_on_overlay_marks_as_not_matching_disk() {
    let fs = create_overlay_fs();

    // First create an overlay
    fs.process_changes(&[open_change(
        TEST_URI1,
        1,
        "const x = 1;",
        lsproto::LanguageKind::TYPE_SCRIPT,
    )]);
    assert!(!file(&fs, TEST_URI1).matches_disk_text());

    // Then save
    write_disk(&fs, "const x = 1;");
    fs.process_changes(&[change(FileChangeKind::SAVE, TEST_URI1)]);
    assert!(file(&fs, TEST_URI1).matches_disk_text());

    // Now process a watch change
    write_disk(&fs, "const x = 2;");
    let (result, _) = fs.process_changes(&[change(FileChangeKind::WATCH_CHANGE, TEST_URI1)]);
    assert_eq!(result.changed.len(), 0);
    assert!(result.disk_changed.contains(&uri(TEST_URI1)));
    assert!(!file(&fs, TEST_URI1).matches_disk_text());
}

// Go: overlayfs_test.go:326 TestProcessChanges/save and watch create compare overlay with disk in either order (the body of the table)
fn compares_overlay_with_disk(changes: [FileChangeKind; 2]) {
    let fs = create_overlay_fs();
    const OVERLAY_CONTENT: &str = "const value = 'overlay';";
    fs.process_changes(&[open_change(
        TEST_URI1,
        1,
        OVERLAY_CONTENT,
        lsproto::LanguageKind::TYPE_SCRIPT,
    )]);
    write_disk(&fs, "const value = 'disk';");

    fs.process_changes(&changes.map(|kind| change(kind, TEST_URI1)));

    let file = file(&fs, TEST_URI1);
    assert_eq!(&*file.content(), OVERLAY_CONTENT);
    assert!(!file.matches_disk_text());
}

// Go: overlayfs_test.go:333 TestProcessChanges/save and watch create compare overlay with disk in either order/save then create
#[test]
fn save_then_create() {
    compares_overlay_with_disk([FileChangeKind::SAVE, FileChangeKind::WATCH_CREATE]);
}

// Go: overlayfs_test.go:340 TestProcessChanges/save and watch create compare overlay with disk in either order/create then save
#[test]
fn create_then_save() {
    compares_overlay_with_disk([FileChangeKind::WATCH_CREATE, FileChangeKind::SAVE]);
}

// Go: overlayfs_test.go:221 TestProcessChanges/save without overlay should not panic
#[test]
fn save_without_overlay_should_not_panic() {
    let fs = create_overlay_fs();

    // Save a file that was never opened (no overlay exists).
    let (result, _) = fs.process_changes(&[change(FileChangeKind::SAVE, TEST_URI1)]);
    // Should be treated as a disk change
    assert!(result.changed.contains(&uri(TEST_URI1)));
}

// Go: overlayfs_test.go:268 TestProcessChanges/close and change without overlay should not panic (ts#64036)
#[test]
fn close_and_change_without_overlay_should_not_panic() {
    let fs = create_overlay_fs();

    fs.process_changes(&[open_change(
        TEST_URI1,
        1,
        "const x = 1;",
        lsproto::LanguageKind::TYPE_SCRIPT,
    )]);
    fs.process_changes(&[change(FileChangeKind::CLOSE, TEST_URI1)]);

    let (result, _) = fs.process_changes(&[change(FileChangeKind::CLOSE, TEST_URI1)]);

    assert!(result.is_empty());

    let (result, _) = fs.process_changes(&[FileChange {
        kind: FileChangeKind::CHANGE,
        uri: uri(TEST_URI1),
        version: 2,
        changes: vec![lsproto::TextDocumentContentChangePartialOrWholeDocument {
            partial: None,
            whole_document: Some(lsproto::TextDocumentContentChangeWholeDocument {
                text: "const x = 1;".to_string(),
            }),
        }],
        ..Default::default()
    }]);

    assert!(result.is_empty());
}

// Go: overlayfs_test.go:238 TestProcessChanges/close then open in same batch marks as changed
#[test]
fn close_then_open_in_same_batch_marks_as_changed() {
    let fs = create_overlay_fs();

    // First create an overlay
    fs.process_changes(&[open_change(
        TEST_URI1,
        1,
        "const x = 1;",
        lsproto::LanguageKind::TYPE_SCRIPT,
    )]);

    // Now close and reopen in the same batch (like Neovim does for file reload)
    let (result, _) = fs.process_changes(&[
        change(FileChangeKind::CLOSE, TEST_URI1),
        open_change(
            TEST_URI1,
            0,
            "const x = 2;",
            lsproto::LanguageKind::TYPE_SCRIPT,
        ),
    ]);

    // Should not be marked as opened since it was already open
    assert!(
        result.opened.0.is_empty(),
        "close then open should not mark as opened"
    );
    // Should also be marked as changed since it was closed and reopened
    assert!(
        result.changed.contains(&uri(TEST_URI1)),
        "close then open should mark as changed"
    );
    // Should have the new content
    let fh = file(&fs, TEST_URI1);
    assert_eq!(fh.content(), "const x = 2;");
}

// Go: overlayfs_test.go:356 TestOverlayFSFileSystem (ts#64291)
#[test]
fn overlay_fs_file_system() {
    let host = vfstest::from_map(
        [("/virtual", "host file")],
        false, /* useCaseSensitiveFileNames */
    );
    let mut overlays: IndexMap<tspath::Path, Rc<Overlay>> = IndexMap::default();
    overlays.insert(
        tspath::Path::from("/virtual/nested/file.ts"),
        Rc::new(new_overlay(
            "/virtual/nested/file.ts",
            "overlay".to_string(),
            1,
            ScriptKind::TS,
        )),
    );
    let file_system = new_overlay_fs(
        host,
        overlays,
        lsproto::PositionEncodingKind::UTF16,
        Rc::new(|file_name: &str| tspath::Path::from(file_name.to_string())),
    );

    assert!(Fs::directory_exists(&*file_system, "/virtual"));
    assert!(!Fs::file_exists(&*file_system, "/virtual"));
    assert!(Fs::stat(&*file_system, "/virtual").expect("stat").is_dir());
    let (content, ok) = Fs::read_file(&*file_system, "/virtual/nested/file.ts");
    assert!(ok);
    assert_eq!(content, "overlay");

    let root_entries = Fs::get_accessible_entries(&*file_system, "/");
    assert!(root_entries.directories.contains(&"virtual".to_string()));
    assert!(!root_entries.files.contains(&"virtual".to_string()));
}
