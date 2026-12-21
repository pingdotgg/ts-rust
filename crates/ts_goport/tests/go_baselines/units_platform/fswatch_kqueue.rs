//! Go: `internal/fswatch/kqueue_test.go` (darwin and the BSDs), for the
//! kqueue backend (`fswatch::kqueue`). Go's file shares the package of
//! `watcher_test.go`, so this is a child module of `fswatch_watcher.rs` and
//! uses its helpers.
//!
//! PORT: Go runs these tests with `*testing.T`; the port runs each body with
//! `run_with_retry`, as the other fswatch tests. The descriptors are read
//! through the `unix` shim, which knows only those that the backend opened.

use super::*;

use std::fs::File;
use std::io::Write as _;
use std::os::fd::AsRawFd as _;

use ts_goport::fswatch::kqueue::{KQUEUE_VNODE_FFLAGS, KqueueBackend, new_kqueue_backend};
use ts_goport::fswatch::{new_watcher, unix};

fn run(name: &str, body: &(dyn Fn(&T) + Sync)) {
    if let Err(err) = run_with_retry(name, body) {
        panic!("{name}: {err}");
    }
}

const ALONE_ENV: &str = "GOPORT_KQUEUE_TEST_ALONE";

/// `run` for a test that Go does not run in parallel with others
/// (`nolint:paralleltest`), because it controls which descriptor is free.
/// `test` runs again in a process of its own.
fn run_alone(name: &str, test: &str, body: &(dyn Fn(&T) + Sync)) {
    if std::env::var_os(ALONE_ENV).is_some() {
        return run(name, body);
    }
    let (_crate, module) = module_path!().split_once("::").unwrap();
    let output = std::process::Command::new(crate::units_platform::self_exe())
        .args(["--exact", &format!("{module}::{test}"), "--nocapture"])
        .env(ALONE_ENV, "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the test alone");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("1 passed"),
        "{name} failed ({}):\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

// Go: kqueue_test.go:15 newTestKqueueWatcher
/// PORT: a port factory captures nothing, so the watcher gets the backend
/// running, and does not call the factory.
fn new_test_kqueue_watcher(t: &T) -> (Arc<dyn Watcher>, Arc<KqueueBackend>) {
    let backend = new_kqueue_backend();
    let impl_: Arc<dyn WatcherImpl> = backend.clone();
    let closing = backend.clone();
    t.cleanup(move || closing.shutdown());
    impl_.run().unwrap_or_else(|e| fatal(e.error()));
    let w = new_watcher("kqueue", |w| {
        w.factory = Some(|| -> Arc<dyn WatcherImpl> { new_kqueue_backend() });
        w.mu.get_mut().unwrap().impl_ = Some(impl_);
    });
    (w, backend)
}

// Go: kqueue_test.go:22 openKqueueTestFile
fn open_kqueue_test_file(path: &str) -> File {
    let mut options = File::options();
    options.create(true).truncate(false).read(true).write(true);
    options
        .open(path)
        .unwrap_or_else(|e| fatal(format!("open {path}: {e}")))
}

/// The device and the inode of a stat call that worked.
fn file_id(st: unix::Stat_t) -> (u64, u64) {
    (st.dev, st.ino)
}

// Go: kqueue_test.go:34 kqueueTestDescriptor
/// Find the descriptor opened by a subscription using its inode, not backend
/// bookkeeping. The caller keeps a file open below the subscription's fds.
fn kqueue_test_descriptor(path: &str, lower: i32) -> i32 {
    let upper = File::open("/dev/null").unwrap();
    let mut want = unix::Stat_t::default();
    unix::stat(path, &mut want).unwrap_or_else(|e| fatal(e.error()));
    let mut found = Vec::new();
    for fd in lower + 1..upper.as_raw_fd() {
        let mut st = unix::Stat_t::default();
        if unix::fstat(fd, &mut st).is_ok() && file_id(st) == file_id(want) {
            found.push(fd);
        }
    }
    match found[..] {
        [fd] => fd,
        _ => fatal(format!("one descriptor for {path} expected, got {found:?}")),
    }
}

// Go: kqueue_test.go:61 requireKqueueDescriptorClosed
fn require_kqueue_descriptor_closed(fd: i32) {
    let err = unix::fstat(fd, &mut unix::Stat_t::default()).err();
    if !err.is_some_and(|e| errors::is(&e, &errors::from_value(unix::EBADF))) {
        fatal(format!("descriptor {fd} was not released"));
    }
}

/// Waits for the error that ends a watch.
fn expect_terminated(r: &Recorder) {
    let s = r.state.lock().unwrap();
    let waits = r
        .cond
        .wait_timeout_while(s, r.deadline(), |s| s.errs.is_empty());
    match waits.unwrap().0.errs.first() {
        None => fatal("watch did not terminate"),
        Some(err) if !errors::is(err, &ERR_WATCH_TERMINATED) => {
            fatal(format!("unexpected error: {}", err.error()))
        }
        Some(_) => {}
    }
}

fn expect_no_errors(r: &Recorder) {
    let s = r.state.lock().unwrap();
    if let Some(err) = s.errs.first() {
        fatal(format!("unchanged watch received errors: {}", err.error()));
    }
}

fn close(sub: &Arc<dyn Watch>) {
    sub.close().unwrap_or_else(|e| fatal(e.error()));
}

// Go: kqueue_test.go:69 TestKqueueReplacedFileDescriptorLifetime
#[test]
fn test_kqueue_replaced_file_descriptor_lifetime() {
    let name = "TestKqueueReplacedFileDescriptorLifetime";
    let test = "test_kqueue_replaced_file_descriptor_lifetime";
    run_alone(name, test, &|t| {
        for shutdown in [false, true] {
            let (w, backend) = new_test_kqueue_watcher(t);
            let root = new_t_tmp_dir(t);
            // Start the backend before reserving a lower descriptor slot.
            let (_, anchor) = subscribe_for(t, &new_t_tmp_dir(t), &w);
            let dir = join(&root, "watched");
            mkdir(&dir);
            let path = join(&dir, "file");
            let replacement = join(&root, "replacement");
            write_file(&path, "before");
            write_file(&replacement, "before");
            let spare = open_kqueue_test_file(&join(&root, "spare"));
            let spare_fd = spare.as_raw_fd();
            let (rec, sub) = subscribe_for(t, &dir, &w);
            let old_fd = kqueue_test_descriptor(&path, spare_fd);

            // Atomic replacement must rewatch the new inode. Freeing a lower
            // slot ensures the rewatch cannot retain the old fd number.
            drop(spare);
            rename(&replacement, &path);
            expect_contains(&rec, UPDATE, &path);
            let current_fd = kqueue_test_descriptor(&path, spare_fd - 1);
            if current_fd == old_fd {
                fatal("replacement did not reuse the lower descriptor slot");
            }
            write_file(&path, "after");
            expect_contains(&rec, UPDATE, &path);

            // Put an unrelated live file in the old descriptor slot.
            let mut unrelated = Vec::new();
            while unrelated
                .last()
                .is_none_or(|f: &File| f.as_raw_fd() < old_fd)
            {
                unrelated.push(open_kqueue_test_file(&join(&root, "unrelated")));
            }
            let mut reused = unrelated.pop().unwrap();
            if reused.as_raw_fd() > old_fd {
                fatal("old descriptor is still in use");
            }
            if shutdown {
                backend.shutdown();
            } else {
                close(&sub);
            }
            if let Err(err) = reused.write_all(b"still open") {
                fatal(format!("closing the watch closed an unrelated file: {err}"));
            }
            require_kqueue_descriptor_closed(current_fd);
            close(&sub);
            close(&anchor);
        }
    });
}

// Go: kqueue_test.go:145 TestKqueueRootReplacementDescriptorLifetime
#[test]
fn test_kqueue_root_replacement_descriptor_lifetime() {
    let name = "TestKqueueRootReplacementDescriptorLifetime";
    let test = "test_kqueue_root_replacement_descriptor_lifetime";
    run_alone(name, test, &|t| {
        for by_rename in [false, true] {
            let (w, _) = new_test_kqueue_watcher(t);
            let root = new_t_tmp_dir(t);
            let dir = join(&root, "watched");
            mkdir(&dir);
            let (parent_rec, parent) = subscribe_for(t, &root, &w);
            let unrelated = new_t_tmp_dir(t);
            let lower = open_kqueue_test_file(&join(&unrelated, "lower"));
            let (root_rec, sub) = subscribe_for_opts(t, &dir, &w, Vec::new());
            let old_fd = kqueue_test_descriptor(&dir, lower.as_raw_fd());
            if by_rename {
                rename(&dir, &join(&unrelated, "moved"));
            } else {
                std::fs::remove_dir(&dir).unwrap_or_else(|e| fatal(e.to_string()));
            }
            expect_terminated(&root_rec);
            expect_contains(&parent_rec, DELETE, &dir);
            require_kqueue_descriptor_closed(old_fd);
            close(&sub);
            mkdir(&dir);
            expect_contains(&parent_rec, UPDATE, &dir);
            let parent_fd = kqueue_test_descriptor(&dir, -1);

            let lower_new = open_kqueue_test_file(&join(&unrelated, "lower-new"));
            let (rec, replacement) = subscribe_for(t, &dir, &w);
            let current_fd = kqueue_test_descriptor(&dir, lower_new.as_raw_fd());
            close(&parent);
            require_kqueue_descriptor_closed(parent_fd);
            let file = join(&dir, "new-file");
            write_file(&file, "after");
            expect_contains(&rec, UPDATE, &file);
            close(&replacement);
            require_kqueue_descriptor_closed(current_fd);
        }
    });
}

// Go: kqueue_test.go:224 TestKqueueSymlinkWatchSurvivesParentChange
#[test]
fn test_kqueue_symlink_watch_survives_parent_change() {
    run("TestKqueueSymlinkWatchSurvivesParentChange", &|t| {
        let (w, _) = new_test_kqueue_watcher(t);
        let root = new_t_tmp_dir(t);
        let target = new_t_tmp_dir(t);
        let link = join(&root, "link");
        symlink(&target, &link);
        let (parent_rec, parent) = subscribe_for(t, &root, &w);
        let (link_rec, _) = subscribe_for(t, &link, &w);

        let sibling = join(&root, "sibling");
        write_file(&sibling, "");
        expect_contains(&parent_rec, UPDATE, &sibling);
        let file = join(&target, "file");
        write_file(&file, "before parent close");
        expect_contains(&link_rec, UPDATE, &join(&link, "file"));
        close(&parent);
        write_file(&file, "after parent close");
        expect_contains(&link_rec, UPDATE, &join(&link, "file"));
        expect_no_errors(&link_rec);
    });
}

// Go: kqueue_test.go:260 TestKqueueUnopenedRecursiveEntryRemoval
#[test]
fn test_kqueue_unopened_recursive_entry_removal() {
    run("TestKqueueUnopenedRecursiveEntryRemoval", &|t| {
        let (w, _) = new_test_kqueue_watcher(t);
        let root = new_t_tmp_dir(t);
        let (rec, _) = subscribe_for(t, &root, &w);
        let staging = join(&new_t_tmp_dir(t), "staging");
        mkdir(&staging);
        symlink(&join(&staging, "missing"), &join(&staging, "dangling"));
        let destination = join(&root, "subtree");
        rename(&staging, &destination);
        let link = join(&destination, "dangling");
        expect_contains(&rec, UPDATE, &link);
        std::fs::remove_file(&link).unwrap_or_else(|e| fatal(e.to_string()));
        expect_contains(&rec, DELETE, &link);
        write_file(&link, "replacement");
        expect_contains(&rec, UPDATE, &link);
    });
}

// Go: kqueue_test.go:288 TestKqueueReplacementWatchBeforeParentDispatch
#[test]
fn test_kqueue_replacement_watch_before_parent_dispatch() {
    let name = "TestKqueueReplacementWatchBeforeParentDispatch";
    let test = "test_kqueue_replacement_watch_before_parent_dispatch";
    run_alone(name, test, &|t| {
        let (w, backend) = new_test_kqueue_watcher(t);
        let _anchor = subscribe_for(t, &new_t_tmp_dir(t), &w);
        let root = new_t_tmp_dir(t);
        let child = join(&root, "child");
        mkdir(&child);
        let lower = open_kqueue_test_file(&join(&new_t_tmp_dir(t), "lower"));
        let (parent_rec, _) = subscribe_for(t, &root, &w);
        let root_fd = kqueue_test_descriptor(&root, lower.as_raw_fd());
        let child_fd = kqueue_test_descriptor(&child, lower.as_raw_fd());

        // Pause kernel event delivery while the public API subscribes to the
        // replacement. On macOS, EV_DISABLE and EV_ENABLE also set the watch's
        // event mask, so both pass the backend's full mask.
        let change = |fds: &[i32], flags: u16| {
            let changes: Vec<unix::Kevent_t> = fds
                .iter()
                .map(|&fd| {
                    let mut ev = unix::Kevent_t::default();
                    unix::set_kevent(&mut ev, fd, unix::EVFILT_VNODE, flags);
                    ev.fflags = KQUEUE_VNODE_FFLAGS;
                    ev
                })
                .collect();
            let kq = backend.kq.load(Ordering::SeqCst);
            if let Err(err) = unix::kevent(kq, &changes, &mut [], None) {
                fatal(err.error());
            }
        };
        change(&[root_fd, child_fd], unix::EV_DISABLE);
        rename(&child, &join(&new_t_tmp_dir(t), "old-child"));
        mkdir(&child);
        let (child_rec, _) = subscribe_for(t, &child, &w);
        change(&[root_fd], unix::EV_ENABLE);
        let barrier = join(&root, "barrier");
        write_file(&barrier, "");
        expect_contains(&parent_rec, UPDATE, &barrier);

        let file = join(&child, "file");
        write_file(&file, "replacement");
        expect_contains(&child_rec, UPDATE, &file);
        expect_no_errors(&child_rec);
    });
}

// Go: kqueue_test.go:342 TestKqueueAncestorRenameTerminatesNestedWatch
#[test]
fn test_kqueue_ancestor_rename_terminates_nested_watch() {
    run("TestKqueueAncestorRenameTerminatesNestedWatch", &|t| {
        for recursive in [false, true] {
            let (w, _) = new_test_kqueue_watcher(t);
            let root = new_t_tmp_dir(t);
            let ancestor = join(&root, "moved");
            let nested = join(&ancestor, "nested");
            let sibling = join(&root, "moved-other");
            for dir in [&nested, &sibling] {
                mkdir_all(dir);
                write_file(&join(dir, "file"), "before");
            }
            let opts = Vec::from_iter(recursive.then(with_recursive));
            let (parent_rec, parent) = subscribe_for_opts(t, &root, &w, opts);
            let (nested_rec, nested_sub) = subscribe_for(t, &nested, &w);
            let (sibling_rec, sibling_sub) = subscribe_for(t, &sibling, &w);
            let destination = join(&new_t_tmp_dir(t), "renamed");
            rename(&ancestor, &destination);
            expect_contains(&parent_rec, DELETE, &ancestor);
            expect_contains(&nested_rec, DELETE, &nested);
            expect_terminated(&nested_rec);

            write_file(&join(&destination, "nested/file"), "after");
            let events = nested_rec.next(nested_rec.deadline());
            if !events.is_empty() {
                let events = to_want_events(&events);
                fatal(format!(
                    "terminated watch delivered stale events: {events:?}"
                ));
            }
            close(&nested_sub);
            close(&nested_sub);

            let file = join(&root, "parent-file");
            write_file(&file, "parent");
            expect_contains(&parent_rec, UPDATE, &file);
            close(&parent);
            let sibling_file = join(&sibling, "file");
            write_file(&sibling_file, "sibling");
            expect_contains(&sibling_rec, UPDATE, &sibling_file);
            close(&sibling_sub);
        }
    });
}
