//! Go: internal/fswatch/kqueue.go (the kqueue backend for darwin, FreeBSD,
//! OpenBSD, NetBSD and DragonFly).
//!
//! PORT: D-W1 (no `libc`, no `unsafe`). The syscalls go through the `unix`
//! shim of these targets (unix_bsd.rs: `nix` for kqueue and kevent, `rustix`
//! and `std` for the rest).
//!
//! PORT: sharing. A Go `*dirEntry` is in the entries map of its watch and in
//! `fdToEntry`, and a `kqueueSubscription` holds its `dirWatch`, its path and
//! that map. The port keeps the entries only in the map of their watch
//! (`entries_by_watch`). One watch has one entry for each path, so a watch and
//! a path name an entry (`fd_to_entry`), and a subscription is its `DirWatch`
//! under the path (`subs_by_path`).
//!
//! PORT: locks. kqueue.go's `b.mu` is the backend's own `mu` (it shadows
//! `watcherBase.mu`), here `self.mu` over `KqueueLocked`.

use crate::fswatch::prelude::*;

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};

use crate::frontend::vfs::osvfs::go_string_from_os;
use crate::fswatch::unix;
use crate::fswatch::walkdir_unix::walk_dir;
use crate::gostd::errors;

// ---------------------------------------------------------------------------
// kqueue.go: kqueue backend (macOS, FreeBSD, OpenBSD, NetBSD, DragonFlyBSD)
//
// Uses the kernel's kqueue/kevent mechanism to watch individual files and
// directories via EVFILT_VNODE. Unlike inotify, kqueue requires an open file
// descriptor per watched path, not just per directory. On macOS, O_EVTONLY
// opens files for event monitoring only; on other BSDs, O_RDONLY is used.
//
//	┌──────────────────────────────────────────────────────────────┐
//	│                       kqueueBackend                          │
//	│                                                              │
//	│  ┌───────────┐       kevent(2)        ┌──────────────────┐   │
//	│  │ pipe[0]   ├───────────────────────►│                  │   │
//	│  │ (wakeup)  │                        │  start()         │   │
//	│  └───────────┘                        │  goroutine       │   │
//	│  ┌───────────┐      EVFILT_VNODE      │  (event loop)    │   │
//	│  │ kqueue    ├───────────────────────►│                  │   │
//	│  │ fd        │                        └────────┬─────────┘   │
//	│  └───────────┘                                 │             │
//	│                                                ▼             │
//	│             ┌──────────────────────────────────────────────┐ │
//	│             │  fdToEntry:  map[fd]   → *dirEntry           │ │
//	│             │  subsByPath: map[path] → []*kqueueSub        │ │
//	│             │                                              │ │
//	│             │  Each dirEntry.state stores the open fd      │ │
//	│             └──────────────────────────────────────────────┘ │
//	└──────────────────────────────────────────────────────────────┘
//
// Goroutines and threading:
//   - One long-lived goroutine (start), launched by watcherBase.run(). It
//     owns the kevent(2) loop and runs for the process lifetime. All event
//     dispatch (compareDir, handleFileEvent) executes on this goroutine.
//     compareDir and handleFileEvent acquire b.mu for watch/fd lookups.
//   - subscribe/closeWatch run on the caller's goroutine under
//     watcherBase.mu. subscribe acquires b.mu to register fd mappings.
//
// Callback delivery:
//   dirWatch.notify() posts to the shared process-wide debouncer. After a
//   coalescing window (50 ms min / 500 ms max), the debouncer invokes all
//   registered WatchCallbacks on its own dedicated goroutine; never on
//   the caller's goroutine or the event-loop goroutine.
//
// WatchDirectory flow:
//  1. Walk the target directory, building a path→dirEntry map (caller goroutine).
//  2. For every entry (file or directory), open an fd and register it with
//     kqueue for EVFILT_VNODE events (NOTE_DELETE, NOTE_WRITE, NOTE_EXTEND,
//     NOTE_ATTRIB, NOTE_RENAME, NOTE_REVOKE). Store the fd↔dirEntry mapping.
//
// Event dispatch (on the start goroutine):
//   - NOTE_WRITE on a directory → compareDir: re-read the directory from
//     disk, diff against the in-memory tree, emit update events for new
//     entries (opening + watching them) and delete events for removed ones
//     (closing their fds).
//   - NOTE_DELETE / NOTE_RENAME / NOTE_REVOKE → close the stale fd. For a
//     pure NOTE_DELETE on a file, tryRewatchLocked checks whether the path
//     was immediately recreated (atomic-save pattern) and emits update
//     instead of delete if so. Otherwise emit delete and remove from the
//     tree. Directories skip tryRewatchLocked to avoid spurious updates
//     during RemoveAll races.
//   - NOTE_WRITE / NOTE_ATTRIB / NOTE_EXTEND on a file → emit update.
//   After processing all returned kevents, call dirWatch.notify() on each
//   touched dirWatch to trigger the debouncer.
//
// Shutdown:
//   Write a byte to pipe[1] → kevent sees the pipe fd → loop exits →
//   close all tracked fds, the kqueue fd, and the pipe.
// ---------------------------------------------------------------------------

// Go: filepath.Separator (kqueue.go builds only on unix targets).
const SEPARATOR: char = '/';

// Go: kqueue.go:116 kqueueVnodeFflags
/// kqueueVnodeFflags lists the file and directory changes each watch reports.
pub const KQUEUE_VNODE_FFLAGS: u32 = unix::NOTE_DELETE
    | unix::NOTE_WRITE
    | unix::NOTE_EXTEND
    | unix::NOTE_ATTRIB
    | unix::NOTE_RENAME
    | unix::NOTE_REVOKE;

// Go: kqueue.go:88 openForEvents
/// openForEvents opens a path for kqueue event monitoring. On darwin, O_EVTONLY
/// opens the file for event notification without granting read access. On other
/// BSDs, falls back to O_RDONLY.
///
/// PORT: Go `runtime.GOOS == "darwin"` is `target_os = "macos"`.
pub fn open_for_events(path: &str) -> Result<i32, GoError> {
    let mut flags = unix::O_RDONLY;
    if cfg!(target_os = "macos") {
        flags = 0x8000; // O_EVTONLY, darwin-only
    }
    unix::open(path, flags, 0)
}

// Go: kqueue.go:97 dirEntry
/// dirEntry tracks a watched path for kqueue's fd↔path mapping.
/// PORT: Go's `path` is the key of the entry in the map of its watch.
pub struct DirEntry {
    pub watch_path: String,
    pub is_dir: bool,
    /// owns the current open fd, or None after it is closed
    pub state: Option<i32>,
    pub identity: KqueueIdentity,
}

impl DirEntry {
    // PORT: Go `&dirEntry{path: .., watchPath: .., isDir: ..}` (state nil).
    fn new(watch_path: String, is_dir: bool) -> DirEntry {
        DirEntry {
            watch_path,
            is_dir,
            state: None,
            identity: KqueueIdentity::default(),
        }
    }
}

// Go: kqueue.go:105 kqueueIdentity
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct KqueueIdentity {
    pub device: u64,
    pub inode: u64,
}

// Go: kqueue.go:111 newKqueueIdentity
fn new_kqueue_identity(st: &unix::Stat_t) -> KqueueIdentity {
    KqueueIdentity {
        device: st.dev,
        inode: st.ino,
    }
}

/// PORT: Go `map[string]*dirEntry` with the watch it belongs to.
pub struct WatchEntries {
    pub dir_watch: Arc<DirWatch>,
    pub entries: FxHashMap<String, DirEntry>,
}

/// PORT: Go `map[*dirWatch]struct{}`, by the address of the watch.
type Touched = FxHashMap<usize, Arc<DirWatch>>;

type SubsByPath = FxHashMap<String, Vec<Arc<DirWatch>>>;
type FdToEntry = FxHashMap<i32, (Arc<DirWatch>, String)>;

// Go: kqueue.go:128 kqueueBackend
/// kqueueBackend. It embeds treeReaderBackend (via Go
/// composition) just like the inheritance hierarchy.
///
/// PORT: Go's `watchersTouched` is a local of `start`.
pub struct KqueueBackend {
    pub base: WatcherBase,

    /// local lock for kqueue-specific maps
    /// PORT: Go `mu` guards the fields in `KqueueLocked`.
    pub mu: Mutex<KqueueLocked>,
    /// PORT: Go `kq int`, written by the start goroutine.
    pub kq: AtomicI32,
    // pipeFDs[0] is read in the Start goroutine only. pipeFDs[1] is written
    // by Shutdown (any goroutine) to wake the loop, so it lives in
    // pipeWriteFD as an atomic with a sentinel of -1 once closed.
    // PORT: Rust needs a lock to share `pipe_fds`; only the start thread
    // takes it.
    pub pipe_fds: Mutex<[i32; 2]>,
    pub pipe_write_fd: AtomicI32,
    pub ended_signal: SignalChan,
}

/// PORT: the `kqueueBackend` fields that Go guards with its local `b.mu`.
#[derive(Default)]
pub struct KqueueLocked {
    /// multimap<path, sub>
    pub subs_by_path: SubsByPath,
    pub fd_to_entry: FdToEntry,
    /// PORT: by the address of the watch.
    pub entries_by_watch: FxHashMap<usize, WatchEntries>,
}

impl KqueueLocked {
    fn entry(&mut self, w: &Arc<DirWatch>, path: &str) -> Option<&mut DirEntry> {
        let watch = self.entries_by_watch.get_mut(&watch_id(w))?;
        watch.entries.get_mut(path)
    }

    /// PORT: Go `entries[path] = &dirEntry{..}`.
    fn add_entry(&mut self, w: &Arc<DirWatch>, path: &str, entry: DirEntry) {
        if let Some(watch) = self.entries_by_watch.get_mut(&watch_id(w)) {
            watch.entries.insert(path.to_string(), entry);
        }
    }
}

// Go: kqueue.go:148 init
// PORT: Go's `init()` sets the factory on the package var `kqueueWatcher`;
// the port's package var calls this when it is built.
pub fn init(kqueue_watcher: &mut WatcherStruct) {
    let factory: WatcherFactory = || -> Arc<dyn WatcherImpl> { new_kqueue_backend() };
    kqueue_watcher.factory = Some(factory);
}

// Go: kqueue.go:152 newKqueueBackend
pub fn new_kqueue_backend() -> Arc<KqueueBackend> {
    Arc::new_cyclic(|self_: &Weak<KqueueBackend>| {
        let b = KqueueBackend {
            base: WatcherBase::default(),
            mu: Mutex::new(KqueueLocked::default()),
            kq: AtomicI32::new(-1),
            pipe_fds: Mutex::new([-1, -1]),
            pipe_write_fd: AtomicI32::new(-1),
            ended_signal: SignalChan::new(),
        };
        let self_impl: Weak<dyn WatcherImpl> = self_.clone();
        b.base.init(self_impl);
        b
    })
}

// PORT: Go `defer func() { b.closeSubscriptions(); b.closeFDs();
// close(b.endedSignal) }()` in start. The guard also runs when start
// unwinds, as a Go defer does in a panic.
struct KqueueStartDefer<'a>(&'a KqueueBackend);

impl Drop for KqueueStartDefer<'_> {
    fn drop(&mut self) {
        self.0.close_subscriptions();
        self.0.close_fds();
        self.0.ended_signal.close();
    }
}

fn watch_id(w: &Arc<DirWatch>) -> usize {
    Arc::as_ptr(w) as usize
}

// PORT: Go `touched[w] = struct{}{}`.
fn touch(touched: &mut Touched, w: &Arc<DirWatch>) {
    touched.insert(watch_id(w), w.clone());
}

impl WatcherImpl for KqueueBackend {
    // Go: kqueue.go:167 kqueueBackend.start
    fn start(&self) -> Result<(), GoError> {
        let kq = match unix::kqueue() {
            Ok(kq) => kq,
            Err(err) => {
                return Err(errors::errorf(
                    format!("unable to open kqueue: {}", err.error()),
                    vec![err],
                ));
            }
        };
        self.kq.store(kq, Ordering::SeqCst);
        let _defer = KqueueStartDefer(self);

        let mut pipe_fds = [-1, -1];
        if let Err(err) = unix::pipe(&mut pipe_fds) {
            return Err(errors::errorf(
                format!("unable to open pipe: {}", err.error()),
                vec![err],
            ));
        }
        *self.pipe_fds.lock().unwrap() = pipe_fds;
        self.pipe_write_fd.store(pipe_fds[1], Ordering::SeqCst);

        // WatchDirectory kqueue to the read side of the pipe so we can break the
        // loop on shutdown. SetKevent handles the per-arch Ident type
        // (uint64 on 64-bit, uint32 on 386/arm).
        let mut pipe_ev = unix::Kevent_t::default();
        unix::set_kevent(
            &mut pipe_ev,
            pipe_fds[0],
            unix::EVFILT_READ,
            unix::EV_ADD | unix::EV_CLEAR,
        );
        if let Err(err) = unix::kevent(kq, &[pipe_ev], &mut [], None) {
            return Err(errors::errorf(
                format!("unable to watch pipe: {}", err.error()),
                vec![err],
            ));
        }

        self.base.notify_started();

        let mut events = vec![unix::Kevent_t::default(); 128];
        let mut watchers_touched = Touched::default();
        loop {
            let n = match unix::kevent(kq, &[], &mut events, None) {
                Ok(n) => n,
                Err(err) => {
                    if errors::is(&err, &errors::from_value(unix::EINTR)) {
                        continue;
                    }
                    return Err(errors::errorf(
                        format!("kevent error: {}", err.error()),
                        vec![err],
                    ));
                }
            };

            let mut stop = false;
            for ev in &events[..n as usize] {
                let mut fflags = ev.fflags;
                let flags = ev.flags;
                let fd = ev.ident as i32;
                if fd == pipe_fds[0] {
                    stop = true;
                    break;
                }

                // EV_ERROR indicates kevent couldn't apply a changelist
                // entry or that the kernel rejected the registration.
                // Data carries the errno. Skip dispatching as a normal
                // event since fflags are not meaningful in this case.
                if flags & unix::EV_ERROR != 0 {
                    continue;
                }

                let entry = {
                    let mut l = self.mu.lock().unwrap();
                    l.fd_to_entry.get(&fd).cloned().and_then(|(w, path)| {
                        let is_dir = l.entry(&w, &path)?.is_dir;
                        Some((w, path, is_dir))
                    })
                };
                let Some((w, path, is_dir)) = entry else {
                    continue;
                };

                if fflags & unix::NOTE_WRITE != 0 && is_dir {
                    self.compare_dir(&path, &mut watchers_touched);
                    // NOTE_WRITE on a dir already ran compareDir above.
                    // On DragonFlyBSD, rename-over coalesces NOTE_DELETE
                    // with NOTE_WRITE on the parent directory (rather than
                    // firing NOTE_DELETE on the replaced file's fd).
                    // Skip handleFileEvent so we don't misinterpret the
                    // coalesced NOTE_DELETE as the directory itself being
                    // removed.
                    fflags &= !unix::NOTE_DELETE;
                }
                if fflags & !unix::NOTE_WRITE != 0 || !is_dir {
                    self.handle_file_event(fflags, &w, &path, &mut watchers_touched);
                }
            }

            for w in watchers_touched.values() {
                w.notify();
            }
            watchers_touched.clear();
            if stop {
                break;
            }
        }

        Ok(())
    }

    // Go: kqueue.go:285 kqueueBackend.shutdown
    fn shutdown(&self) {
        let fd = self.pipe_write_fd.load(Ordering::SeqCst);
        if fd < 0 {
            return;
        }
        let _ = unix::write(fd, b"X");
        self.ended_signal.wait();
    }

    // Go: kqueue.go:443 kqueueBackend.subscribe
    /// subscribe mirrors `kqueueBackend::subscribe`. Called under watcherBase.mu
    /// via watchAdd.
    fn subscribe(&self, w: &Arc<DirWatch>) -> Result<(), GoError> {
        // Build the entries map without registering any watches or
        // subscriptions. This avoids a data race: registering a subscription
        // publishes the entries map to the event loop (via subsByPath),
        // which could read it via compareDir while we're still populating it.
        let mut entries: FxHashMap<String, DirEntry> = FxHashMap::default();
        walk_dir(
            &w.physical_dir,
            w.recursive,
            Some(
                &mut |watch_path: &str, is_dir: bool| -> Result<(), GoError> {
                    let entry = DirEntry::new(watch_path.to_string(), is_dir);
                    entries.insert(w.display_path(watch_path), entry);
                    Ok(())
                },
            ),
        )?;

        // Open fds, register kevents, and publish subscriptions under b.mu.
        // Holding the lock for the entire block ensures that the event loop
        // cannot see a partially-built entries map, and that fds are always
        // tracked in fdToEntry (no leak on early return).
        let mut l = self.mu.lock().unwrap();
        let l = &mut *l;

        // PORT: the root first, so that its error leaves no other entry open.
        // Go opens the entries in the order of the map, and closes them all
        // after that error (`cleanupEntriesLocked`).
        if let Some(root) = entries.get_mut(&w.dir)
            && let Err(err) = self.open_entry_locked(&mut l.fd_to_entry, w, &w.dir, root)
        {
            return Err(DirWatchError {
                err: errors::errorf(
                    format!("error watching {}: {}", w.dir, err.error()),
                    vec![err],
                ),
                dir_watch: w.clone(),
            }
            .to_go_error());
        }
        entries.retain(|path, entry| {
            entry.state.is_some()
                || self
                    .open_entry_locked(&mut l.fd_to_entry, w, path, entry)
                    .is_ok()
        });

        for path in entries.keys() {
            let subs = l.subs_by_path.entry(path.clone()).or_default();
            subs.push(w.clone());
        }
        let dir_watch = w.clone();
        l.entries_by_watch
            .insert(watch_id(w), WatchEntries { dir_watch, entries });
        Ok(())
    }

    // Go: kqueue.go:681 kqueueBackend.closeWatch
    /// closeWatch mirrors `kqueueBackend::closeWatch`.
    fn close_watch(&self, w: &Arc<DirWatch>) -> Result<(), GoError> {
        let mut l = self.mu.lock().unwrap();
        let l = &mut *l;
        if let Some(mut watch) = l.entries_by_watch.remove(&watch_id(w)) {
            for (path, entry) in &mut watch.entries {
                Self::close_entry_locked(&mut l.fd_to_entry, entry);
                Self::remove_subs_for_entry_locked(&mut l.subs_by_path, path, w);
            }
        }
        Ok(())
    }

    fn base(&self) -> &WatcherBase {
        &self.base
    }
}

impl KqueueBackend {
    // Go: kqueue.go:259 kqueueBackend.closeFDs
    pub fn close_fds(&self) {
        let mut pipe_fds = self.pipe_fds.lock().unwrap();
        if pipe_fds[0] >= 0 {
            let _ = unix::close(pipe_fds[0]);
            pipe_fds[0] = -1;
        }
        let fd = self.pipe_write_fd.swap(-1, Ordering::SeqCst);
        if fd >= 0 {
            let _ = unix::close(fd);
        }
        pipe_fds[1] = -1;
        let kq = self.kq.swap(-1, Ordering::SeqCst);
        if kq >= 0 {
            let _ = unix::close(kq);
        }
    }

    // Go: kqueue.go:274 kqueueBackend.closeSubscriptions
    pub fn close_subscriptions(&self) {
        let l = std::mem::take(&mut *self.mu.lock().unwrap());
        // PORT: the fd of each open entry is here (`open_entry_locked`).
        for fd in l.fd_to_entry.into_keys() {
            let _ = unix::close(fd);
        }
    }

    // Go: kqueue.go:294 kqueueBackend.handleFileEvent
    // PORT: the entry is `path` of the watch `w`. It has no open fd any more
    // when an event before this one, or another thread, closed it.
    pub fn handle_file_event(
        &self,
        fflags: u32,
        w: &Arc<DirWatch>,
        path: &str,
        touched: &mut Touched,
    ) {
        let mut l = self.mu.lock().unwrap();
        let l = &mut *l;
        let Some(watch) = l.entries_by_watch.get_mut(&watch_id(w)) else {
            return;
        };
        let Some(entry) = watch.entries.get_mut(path).filter(|e| e.state.is_some()) else {
            return;
        };

        let mut update = fflags & (unix::NOTE_WRITE | unix::NOTE_ATTRIB | unix::NOTE_EXTEND) != 0;
        if fflags & (unix::NOTE_DELETE | unix::NOTE_RENAME | unix::NOTE_REVOKE) != 0 {
            // Close the stale fd; the watched inode is gone.
            Self::close_entry_locked(&mut l.fd_to_entry, entry);

            let recreated = fflags & unix::NOTE_DELETE != 0
                && fflags & (unix::NOTE_RENAME | unix::NOTE_REVOKE) == 0
                && !entry.is_dir
                && self.try_rewatch_locked(&mut l.fd_to_entry, w, path, entry);
            if !recreated {
                let identity = entry.identity;
                Self::remove_path_locked(l, w, path, identity, touched);
                return;
            }
            update = true;
        }

        for sub in l.subs_by_path.get(path).into_iter().flatten() {
            touch(touched, sub);
            if update {
                sub.events.update(path);
            }
        }
    }

    // Go: kqueue.go:332 kqueueBackend.removePathLocked
    /// An ancestor's removal may be the only event the kernel reports. Clean
    /// the affected trees, including entries without descriptors, but preserve
    /// watches already attached to a replacement inode at the same path.
    ///
    /// PORT: Go's `removed` is the entry `root` of the watch `owner`, with
    /// this identity.
    fn remove_path_locked(
        l: &mut KqueueLocked,
        owner: &Arc<DirWatch>,
        root: &str,
        identity: KqueueIdentity,
        touched: &mut Touched,
    ) {
        let prefix = format!("{root}{SEPARATOR}");
        l.entries_by_watch.retain(|_, watch| {
            let w = &watch.dir_watch;
            let affected = if let Some(entry) = watch.entries.get(root) {
                Arc::ptr_eq(w, owner) || entry.state.is_none() || entry.identity == identity
            } else if w.dir.starts_with(&prefix) {
                // A nested watch has no entry for the removed ancestor.
                // Its root fd still identifies whether it follows the
                // current path or belongs to the tree that moved away.
                let entry = &watch.entries[&w.dir];
                let mut st = unix::Stat_t::default();
                unix::stat(&entry.watch_path, &mut st).is_err()
                    || entry.identity != new_kqueue_identity(&st)
            } else {
                false
            };
            if !affected {
                return true;
            }
            let mut terminated = false;
            watch.entries.retain(|path, entry| {
                if path != root && !path.starts_with(&prefix) {
                    return true;
                }
                Self::close_entry_locked(&mut l.fd_to_entry, entry);
                Self::remove_subs_for_entry_locked(&mut l.subs_by_path, path, w);
                w.events.remove(path);
                touch(touched, w);
                if *path == w.dir {
                    w.events.set_error(errors::errorf(
                        format!(
                            "{}: watched directory removed",
                            ERR_WATCH_TERMINATED.error()
                        ),
                        vec![ERR_WATCH_TERMINATED.clone()],
                    ));
                    terminated = true;
                }
                false
            });
            !terminated
        });
    }

    // Go: kqueue.go:371 kqueueBackend.tryRewatchLocked
    /// tryRewatchLocked checks whether a deleted path was immediately recreated
    /// with the same type. If so, it opens a new fd, registers a kqueue watch,
    /// and returns true. The caller should emit update instead of delete.
    fn try_rewatch_locked(
        &self,
        fd_to_entry: &mut FdToEntry,
        w: &Arc<DirWatch>,
        path: &str,
        entry: &mut DirEntry,
    ) -> bool {
        let mut st = unix::Stat_t::default();
        if unix::lstat(&entry.watch_path, &mut st).is_err() {
            return false;
        }

        // Only fast-path when the recreated path has the same type;
        // a file→dir change needs a full tree rebuild via compareDir.
        let new_is_dir = st.mode & unix::S_IFMT == unix::S_IFDIR;
        if new_is_dir != entry.is_dir {
            return false;
        }

        self.open_entry_locked(fd_to_entry, w, path, entry).is_ok()
    }

    // Go: kqueue.go:387 kqueueBackend.openEntryLocked
    // PORT: `entry` is the entry `path` of the watch `w`.
    fn open_entry_locked(
        &self,
        fd_to_entry: &mut FdToEntry,
        w: &Arc<DirWatch>,
        path: &str,
        entry: &mut DirEntry,
    ) -> Result<(), GoError> {
        let fd = open_for_events(&entry.watch_path)?;
        let mut st = unix::Stat_t::default();
        let mut ev = unix::Kevent_t::default();
        unix::set_kevent(
            &mut ev,
            fd,
            unix::EVFILT_VNODE,
            unix::EV_ADD | unix::EV_CLEAR | unix::EV_ENABLE,
        );
        ev.fflags = KQUEUE_VNODE_FFLAGS;
        let kq = self.kq.load(Ordering::SeqCst);
        if let Err(err) =
            unix::fstat(fd, &mut st).and_then(|()| unix::kevent(kq, &[ev], &mut [], None))
        {
            let _ = unix::close(fd);
            return Err(err);
        }
        entry.state = Some(fd);
        entry.identity = new_kqueue_identity(&st);
        fd_to_entry.insert(fd, (w.clone(), path.to_string()));
        Ok(())
    }

    // Go: kqueue.go:410 kqueueBackend.closeEntryLocked
    fn close_entry_locked(fd_to_entry: &mut FdToEntry, entry: &mut DirEntry) {
        if let Some(fd) = entry.state.take() {
            let _ = unix::close(fd);
            fd_to_entry.remove(&fd);
        }
    }

    // Go: kqueue.go:418 kqueueBackend.removeSubsForEntryLocked
    // PORT: the entry is `path` of the watch `w`.
    fn remove_subs_for_entry_locked(subs: &mut SubsByPath, path: &str, w: &Arc<DirWatch>) {
        if let Some(list) = subs.get_mut(path) {
            list.retain(|sub| !Arc::ptr_eq(sub, w));
            if list.is_empty() {
                subs.remove(path);
            }
        }
    }

    // Go: kqueue.go:495 kqueueBackend.watchPathLocked
    /// watchPathLocked registers an entry while b.mu is held.
    fn watch_path_locked(&self, l: &mut KqueueLocked, w: &Arc<DirWatch>, path: &str) -> bool {
        let Some(watch) = l.entries_by_watch.get_mut(&watch_id(w)) else {
            return false;
        };
        let Some(entry) = watch.entries.get_mut(path) else {
            return false;
        };
        if entry.state.is_none()
            && self
                .open_entry_locked(&mut l.fd_to_entry, w, path, entry)
                .is_err()
        {
            return false;
        }
        let subs = l.subs_by_path.entry(path.to_string()).or_default();
        subs.push(w.clone());
        true
    }

    // Go: kqueue.go:513 kqueueBackend.compareDir
    /// compareDir mirrors `kqueueBackend::compareDir`. Triggered when a watched
    /// directory has NOTE_WRITE: list the dir, diff against the tree, emit
    /// create/remove events.
    pub fn compare_dir(&self, path: &str, touched: &mut Touched) {
        let mut l = self.mu.lock().unwrap();
        let l = &mut *l;

        // For non-recursive subscriptions, only compareDir on the root dir.
        // NOTE_WRITE on a child dir means something changed inside it, but
        // non-recursive mode shouldn't report those changes. Emit an update
        // for the child dir itself (its metadata changed) and return.
        let mut subs = l.subs_by_path.get(path).cloned().unwrap_or_default();
        subs.retain(|w| {
            let inside = w.recursive || path == w.dir;
            if !inside {
                w.events.update(path);
                touch(touched, w);
            }
            inside
        });

        let dir_start = format!("{path}{SEPARATOR}");
        struct DiskSnapshot {
            entries: Vec<ReadEntry>,
            current_display_paths: FxHashSet<String>,
        }
        let mut snapshots: FxHashMap<String, DiskSnapshot> = FxHashMap::default();

        // Each subscription has its own entries map (built in subscribe).
        // Multiple subs at the same path arise from multiple dirWatches
        // covering overlapping subtrees; their maps are always distinct, so
        // we iterate subs directly rather than trying to dedup by map identity.
        for w in &subs {
            let Some(base_entry) = l.entry(w, path) else {
                continue;
            };
            let watch_path = base_entry.watch_path.clone();
            let watch_dir_start = format!("{watch_path}{SEPARATOR}");

            if !snapshots.contains_key(&watch_path) {
                let Ok(entries) = read_entries(&watch_path) else {
                    continue;
                };
                let current_display_paths = entries
                    .iter()
                    .map(|ent| format!("{dir_start}{}", ent.name))
                    .collect();
                let snapshot = DiskSnapshot {
                    entries,
                    current_display_paths,
                };
                snapshots.insert(watch_path.clone(), snapshot);
            }
            let snapshot = &snapshots[&watch_path];

            for ent in &snapshot.entries {
                let full_path = format!("{dir_start}{}", ent.name);
                let full_watch_path = format!("{watch_dir_start}{}", ent.name);

                let existing = l.entry(w, &full_path).map(|e| (e.state, e.identity));
                match existing {
                    // Check if the fd still refers to the same inode as
                    // the path on disk. On DragonFlyBSD, rename-over
                    // doesn't fire NOTE_DELETE on the replaced file's fd,
                    // leaving a stale entry whose fd points to the old
                    // (now unlinked) inode.
                    Some((Some(fd), identity)) => {
                        if !is_replaced(fd, &full_watch_path) {
                            continue;
                        }
                        // Inode changed: path was replaced.
                        Self::remove_path_locked(l, w, &full_path, identity, touched);
                        let entry = DirEntry::new(full_watch_path.clone(), ent.is_dir);
                        l.add_entry(w, &full_path, entry);
                    }
                    // Entry exists but fd is stale: the file was replaced.
                    // Re-watch it and emit an update.
                    Some((None, _)) => {}
                    None => {
                        let entry = DirEntry::new(full_watch_path.clone(), ent.is_dir);
                        l.add_entry(w, &full_path, entry);
                    }
                }
                if !self.watch_path_locked(l, w, &full_path) {
                    if existing.is_none()
                        && let Some(watch) = l.entries_by_watch.get_mut(&watch_id(w))
                    {
                        watch.entries.remove(&full_path);
                    }
                    continue;
                }
                w.events.create(&full_path);
                touch(touched, w);

                // For recursive subscriptions, walk into the new directory
                // to catch pre-populated subdirectories (e.g. a directory
                // tree moved into the watched area).
                if ent.is_dir && w.recursive {
                    let _ = walk_dir(
                        &full_watch_path,
                        true,
                        Some(&mut |p: &str, p_is_dir: bool| -> Result<(), GoError> {
                            if p == full_watch_path {
                                return Ok(()); // already handled above
                            }
                            let display_path = w.display_path(p);
                            let entry = DirEntry::new(p.to_string(), p_is_dir);
                            l.add_entry(w, &display_path, entry);
                            w.events.create(&display_path);
                            self.watch_path_locked(l, w, &display_path);
                            Ok(())
                        }),
                    );
                }
            }

            // Detect removals: entries directly under dirStart that no longer
            // exist on disk.
            let to_remove: Vec<(String, KqueueIdentity)> = l
                .entries_by_watch
                .get(&watch_id(w))
                .into_iter()
                .flat_map(|watch| &watch.entries)
                .filter(|(p, _)| {
                    p.strip_prefix(&dir_start)
                        .is_some_and(|rest| !rest.contains(SEPARATOR))
                        && !snapshot.current_display_paths.contains(*p)
                })
                .map(|(p, entry)| (p.clone(), entry.identity))
                .collect();
            for (p, identity) in to_remove {
                Self::remove_path_locked(l, w, &p, identity, touched);
            }
        }
    }
}

// PORT: the check of the inode in compareDir: `path` is not the file of `fd`
// any more.
fn is_replaced(fd: i32, path: &str) -> bool {
    let mut fd_st = unix::Stat_t::default();
    let mut path_st = unix::Stat_t::default();
    // Event descriptors follow symlinks. Use the link's
    // own identity only when its target cannot be resolved.
    let found = unix::stat(path, &mut path_st).or_else(|_| unix::lstat(path, &mut path_st));
    unix::fstat(fd, &mut fd_st).is_ok()
        && found.is_ok()
        && new_kqueue_identity(&fd_st) != new_kqueue_identity(&path_st)
}

/// PORT: the parts of a Go `os.DirEntry` that compareDir reads.
pub struct ReadEntry {
    pub name: String,
    pub is_dir: bool,
}

// Go: kqueue.go:676 readEntries
/// readEntries lists directory entries (excluding "." and "..") at path.
///
/// PORT: Go `os.ReadDir`: `std::fs::read_dir`, sorted by name as
/// `os.ReadDir` sorts. `IsDir` is the dirent type without following links
/// (`DirEntry::file_type`, as walkdir.rs reads it).
pub fn read_entries(path: &str) -> Result<Vec<ReadEntry>, std::io::Error> {
    let mut entries: Vec<std::fs::DirEntry> = Vec::new();
    for e in std::fs::read_dir(path)? {
        entries.push(e?);
    }
    entries.sort_by_key(std::fs::DirEntry::file_name);
    Ok(entries
        .iter()
        .map(|e| ReadEntry {
            name: go_string_from_os(e.file_name()),
            is_dir: e.file_type().is_ok_and(|t| t.is_dir()),
        })
        .collect())
}
