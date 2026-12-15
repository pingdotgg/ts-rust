//! The registry of the parsed files: Go's `*ast.SourceFile` values.
//!
//! `register_source_file` adds each parsed file. From then on every thread
//! finds it with `go_file(node.file_index())`, or with `source_file(node)`
//! when `node` is the SourceFile node. There are two kinds:
//!
//! - A static file lives until the process ends. All files of the CLI are
//!   static.
//! - A freeable file is the parse of a path that this process parsed before
//!   (`freeable_path`: an edited file in a language server, API or
//!   `tsc --watch` process). It is freed with the last `Arc` of it. A program
//!   version keeps the files that it has.
//!
//! A node of a file is in the memory of the file, and a read of the node does
//! not ask the registry. So a thread reads the nodes of a freeable file only
//! while a holder of the file lives. As a second guard, the memory of a dead
//! file stays until the second `release_file_version_pins` after its death.

use crate::prelude::*;
use goport_cell::heap::Pages;
use std::cell::Cell;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak};

/// Files of one chunk of `STATIC_FILES`.
const CHUNK: usize = 1024;

type Chunk = Box<[OnceLock<&'static SourceFile>]>;

/// The static files, by file id.
static STATIC_FILES: [OnceLock<Chunk>; 4096] = [const { OnceLock::new() }; 4096];

/// The freeable files that are alive, by file id. A new file adds its entry,
/// and the drop of the file removes it.
static FREEABLE_FILES: RwLock<FxHashMap<usize, Weak<SourceFile>>> =
    RwLock::new(FxHashMap::with_hasher(rustc_hash::FxBuildHasher));

/// The ids of the freeable files that died, in order.
static DEAD_FILES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// `DEAD_FILES.len()`, so a reader sees a new death without the lock.
static DEAD_COUNT: AtomicUsize = AtomicUsize::new(0);

/// The number of freeable files that were made.
static MADE: AtomicUsize = AtomicUsize::new(0);

/// The memory of the dead files, with the pin epoch of the death.
static DEAD_MEMORY: Mutex<Vec<(usize, Pages, Option<FileBindData>)>> = Mutex::new(Vec::new());

/// The number of pin releases (`release_file_version_pins`). A thread whose
/// pins are from an older epoch drops them at its next pinned read.
static PIN_EPOCH: AtomicUsize = AtomicUsize::new(0);

/// Set by `project::new_session`: this process runs the language server or
/// the API.
static EDITOR_PROCESS: AtomicBool = AtomicBool::new(false);

/// Set by `Watcher::start` and `Orchestrator::start`: this process runs
/// `tsc --watch`, with or without `--build`.
static WATCH_PROCESS: AtomicBool = AtomicBool::new(false);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ── Which files are freeable ──────────────────────────────────────────

/// Marks this process as a language server or API process, where
/// `free_file_versions` is on by default. `project::new_session` and `api::new_standalone_session` call it.
pub fn set_editor_process() {
    EDITOR_PROCESS.store(true, Ordering::Relaxed);
}

/// Marks this process as a `tsc --watch` process (with or without
/// `--build`), where `free_file_versions` is on by default, as in a language server. `Watcher::start` and
/// `Orchestrator::start` call it before the first build.
// PORT: not in Go. Go frees an old `*ast.SourceFile` of a watch rebuild
// with its GC (execute/watcher.go:482, :567). Every tsc command of the
// go_baselines tests runs in a child process of its own, so the flag never
// reaches another test.
pub fn set_watch_process() {
    WATCH_PROCESS.store(true, Ordering::Relaxed);
}

/// True in a process where `free_file_versions` is on by default: a language server or API process (`set_editor_process`) or a
/// `tsc --watch` process (`set_watch_process`).
pub(crate) fn frees_file_versions_by_default() -> bool {
    EDITOR_PROCESS.load(Ordering::Relaxed) || WATCH_PROCESS.load(Ordering::Relaxed)
}

/// True when this process frees the file versions that it publishes again.
/// `GOPORT_FREE_FILE_VERSIONS` is read once: `0` is off, `1` is on; else it
/// is on in a language server, API or `tsc --watch` process only
/// (`frees_file_versions_by_default`).
pub fn free_file_versions() -> bool {
    static FLAG: OnceLock<Option<bool>> = OnceLock::new();
    let flag = *FLAG.get_or_init(
        || match std::env::var("GOPORT_FREE_FILE_VERSIONS").as_deref() {
            Ok("0") => Some(false),
            Ok("1") => Some(true),
            _ => None,
        },
    );
    flag.unwrap_or_else(frees_file_versions_by_default)
}

thread_local! {
    /// The paths that a publish on this thread published, while
    /// `free_file_versions` is on (`note_published_path`). Shared with the
    /// parse workers of a load (`published_paths`); a new path copies the
    /// set while a load holds it.
    static PUBLISHED_PATHS: RefCell<Arc<FxHashSet<String>>> = RefCell::default();
}

/// Records that a publish on this thread published a file at `path`. Does
/// nothing while `free_file_versions` is off.
pub fn note_published_path(path: &str) {
    if !free_file_versions() {
        return;
    }
    PUBLISHED_PATHS.with(|paths| {
        let mut paths = paths.borrow_mut();
        if !paths.contains(path) {
            Arc::make_mut(&mut paths).insert(path.to_string());
        }
    });
}

/// The paths whose new parse on this thread is a freeable file version
/// (`freeable_path`), for the parse workers of a program load, which
/// cannot read this thread's state. Empty while `free_file_versions` is off.
pub fn published_paths() -> Arc<FxHashSet<String>> {
    if !free_file_versions() {
        return Arc::default();
    }
    PUBLISHED_PATHS.with(|paths| paths.borrow().clone())
}

/// The freeable rule: true when a new parse of `path` is a freeable file
/// (`enter_freeable_parse`), because `free_file_versions` is on and a publish
/// on this thread published `path` before.
pub fn freeable_path(path: &str) -> bool {
    free_file_versions() && PUBLISHED_PATHS.with(|paths| paths.borrow().contains(path))
}

thread_local! {
    static FREEABLE_PARSE: Cell<bool> = const { Cell::new(false) };
}

/// From `enter_freeable_parse`.
#[must_use = "a parse is freeable only while the scope lives"]
pub struct FreeableParseScope(bool);

impl Drop for FreeableParseScope {
    fn drop(&mut self) {
        FREEABLE_PARSE.set(self.0);
    }
}

/// The files that this thread parses while the scope lives are freeable.
/// The parse caches and the parse workers open it for a `freeable_path`.
pub fn enter_freeable_parse() -> FreeableParseScope {
    FreeableParseScope(FREEABLE_PARSE.replace(true))
}

/// True while `enter_freeable_parse` is open on this thread. The parse of
/// such a file leaks nothing.
#[must_use]
pub fn is_freeable_parse() -> bool {
    FREEABLE_PARSE.get()
}

// ── The registry ──────────────────────────────────────────────────────

/// The id of a new file, for `NodeFactory::for_file`. Ids are never used
/// again. Their order depends on the threads, so it must not reach the
/// output.
#[must_use]
pub fn new_file_id() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Adds the parsed file whose SourceFile node is `root`. `nodes` is the
/// memory of its nodes (`NodeFactory::take_file_heap`). `freeable`: the last
/// holder frees the file, else it lives until the process ends.
#[must_use]
pub fn register_source_file(
    root: Node,
    info: SourceFileInfo,
    nodes: Pages,
    freeable: bool,
) -> Arc<SourceFile> {
    let id = root.file_index();
    let file = Arc::new(SourceFile::new(root, Arc::new(info), nodes, freeable));
    if freeable {
        MADE.fetch_add(1, Ordering::Relaxed);
        FREEABLE_FILES
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, Arc::downgrade(&file));
    } else {
        let chunk =
            STATIC_FILES[id / CHUNK].get_or_init(|| (0..CHUNK).map(|_| OnceLock::new()).collect());
        let set = chunk[id % CHUNK].set(Box::leak(Box::new(Arc::clone(&file))));
        assert!(set.is_ok(), "file {id} is registered twice");
    }
    file
}

/// The death of a freeable file. `SourceFile::drop` calls it.
pub(super) fn note_dead_file(file: usize, nodes: Pages, bind: Option<FileBindData>) {
    FREEABLE_FILES
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&file);
    {
        let mut dead = lock(&DEAD_FILES);
        dead.push(file);
        DEAD_COUNT.store(dead.len(), Ordering::Release);
    }
    lock(&DEAD_MEMORY).push((PIN_EPOCH.load(Ordering::Acquire), nodes, bind));
}

/// The static file `file` (a file id), or `None`.
#[inline]
#[must_use]
pub fn static_go_file(file: usize) -> Option<&'static SourceFile> {
    STATIC_FILES
        .get(file / CHUNK)?
        .get()?
        .get(file % CHUNK)?
        .get()
        .copied()
}

/// The parsed file `file` (`Node::file_index`), or `None` for a synthetic
/// node, a file that is not registered yet and a dead file.
#[inline]
#[must_use]
pub fn try_go_file(file: usize) -> Option<FileRef<SourceFile>> {
    if let Some(file) = static_go_file(file) {
        return Some(FileRef::Static(file));
    }
    with_pinned(file, |file| FileRef::pinned(Arc::clone(file)))
}

/// The parsed file `file` (`Node::file_index`).
///
/// # Panics
///
/// When `try_go_file` gives `None`.
#[inline]
#[must_use]
pub fn go_file(file: usize) -> FileRef<SourceFile> {
    try_go_file(file).unwrap_or_else(|| no_file(file))
}

/// Runs `read` on `go_file(file)`.
// PERF: no write to the count of an `Arc`, for a small read of a freeable
// file that many threads read.
#[inline]
pub fn with_go_file<R>(file: usize, read: impl FnOnce(&SourceFile) -> R) -> R {
    try_with_go_file(file, read).unwrap_or_else(|| no_file(file))
}

/// `with_go_file` that gives `None` when `try_go_file` does.
#[inline]
pub fn try_with_go_file<R>(file: usize, read: impl FnOnce(&SourceFile) -> R) -> Option<R> {
    match static_go_file(file) {
        Some(file) => Some(read(file)),
        None => with_pinned(file, |file| read(file)),
    }
}

/// True when file `file` is registered and alive.
#[must_use]
pub fn is_published(file: usize) -> bool {
    try_with_go_file(file, |_| ()).is_some()
}

#[cold]
#[inline(never)]
fn no_file(file: usize) -> ! {
    if lock(&DEAD_FILES).contains(&file) {
        panic!("file version {file} is released");
    }
    panic!("file {file} is not registered");
}

// ── Pins ──────────────────────────────────────────────────────────────

struct Pins {
    epoch: usize,
    files: Vec<Arc<SourceFile>>,
}

thread_local! {
    /// The freeable files that this thread read since the last pin release.
    static PINS: RefCell<Pins> = const {
        RefCell::new(Pins { epoch: 0, files: Vec::new() })
    };
}

/// Runs `read` on freeable file `file`. The first read of a thread pins the
/// file: the next reads take no lock, and the file lives until the thread
/// drops the pin.
#[inline(never)]
fn with_pinned<R>(file: usize, read: impl FnOnce(&Arc<SourceFile>) -> R) -> Option<R> {
    let find = |pins: &Pins| pins.files.iter().rev().find(|f| f.id() == file).cloned();
    let epoch = PIN_EPOCH.load(Ordering::Acquire);
    let (found, old) = PINS.with(|pins| {
        let pins = &mut *pins.borrow_mut();
        if pins.epoch == epoch {
            return (find(pins), Vec::new());
        }
        pins.epoch = epoch;
        (None, std::mem::take(&mut pins.files))
    });
    let found = found.or_else(|| {
        let file = FREEABLE_FILES
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&file)?
            .upgrade()?;
        PINS.with(|pins| pins.borrow_mut().files.push(Arc::clone(&file)));
        Some(file)
    });
    // Outside the borrow: the last drop of a file runs code.
    drop(old);
    found.map(|file| read(&file))
}

/// Drops the pins of this thread, makes every other thread drop its pins at
/// its next pinned read, and frees the memory of the files that died before
/// the last call. A program release calls it (`program::ReleasedProgram`).
/// The files that the live programs read are pinned again on their next read.
pub fn release_file_version_pins() {
    let epoch = PIN_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    let pins = PINS.try_with(|pins| Some(std::mem::take(&mut pins.try_borrow_mut().ok()?.files)));
    drop(pins);
    let old = {
        let mut memory = lock(&DEAD_MEMORY);
        let live = memory.iter().position(|(death, ..)| death + 2 > epoch);
        let live = live.unwrap_or(memory.len());
        memory.drain(..live).collect::<Vec<_>>()
    };
    drop(old);
}

/// `release_file_version_pins` after the answer to the client
/// (`gostd::local::drop_later`). The release of a source file lease calls it
/// when the parse has no other holder (`project::drop_released_lease`). One
/// release waits at a time.
pub fn release_file_version_pins_later() {
    struct Release;
    thread_local! {
        static QUEUED: Cell<bool> = const { Cell::new(false) };
    }
    impl Drop for Release {
        fn drop(&mut self) {
            // False when the thread ends: its pins go with it.
            let queued = QUEUED.try_with(|queued| queued.replace(false));
            if queued == Ok(true) && !crate::gostd::local::is_ending() {
                release_file_version_pins();
            }
        }
    }
    if !QUEUED.replace(true) {
        crate::gostd::local::drop_later(Box::new(Release));
    }
}

// ── Live and dead files ───────────────────────────────────────────────

/// The live freeable files of `files` (file ids).
pub(crate) fn live_file_versions(files: impl Iterator<Item = usize>) -> Vec<Arc<SourceFile>> {
    let weak: Vec<Weak<SourceFile>> = {
        let live = FREEABLE_FILES
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if live.is_empty() {
            return Vec::new();
        }
        files.filter_map(|file| live.get(&file).cloned()).collect()
    };
    // After the lock ends: the last drop of a file locks the map.
    weak.iter().filter_map(Weak::upgrade).collect()
}

/// The live freeable files that `diagnostics` point at: the file of each
/// diagnostic, of its related information and of its message chain.
/// `tsc --watch` keeps them with a diagnostic that it reads after the
/// release of the program that made it, as Go's garbage collector keeps an
/// `*ast.SourceFile` that an `*ast.Diagnostic` points at.
pub(crate) fn diagnostic_file_versions<'a>(
    diagnostics: impl IntoIterator<Item = &'a Diagnostic>,
) -> Vec<Arc<SourceFile>> {
    fn note(d: &Diagnostic, files: &mut Vec<usize>) {
        if !d.file.is_nil() {
            files.push(d.file.file_index());
        }
        for d in d.message_chain.iter().chain(&d.related_information) {
            note(d, files);
        }
    }
    if !any_freeable_published() {
        return Vec::new();
    }
    let mut files = Vec::new();
    for d in diagnostics {
        note(d, &mut files);
    }
    files.sort_unstable();
    files.dedup();
    live_file_versions(files.into_iter())
}

/// True when this process made a freeable file. False in the CLI.
#[inline]
pub(crate) fn any_freeable_published() -> bool {
    file_versions_made() != 0
}

/// A weak reference to a freeable file. The tests check with it that a file
/// is freed.
#[derive(Clone, Debug)]
pub struct FileVersionProbe(Weak<SourceFile>);

impl FileVersionProbe {
    #[must_use]
    pub fn is_freed(&self) -> bool {
        self.0.strong_count() == 0
    }
}

/// The probe of the live freeable file of `node`, or `None`.
#[must_use]
pub fn file_version_probe(node: Node) -> Option<FileVersionProbe> {
    if !any_freeable_published() {
        return None;
    }
    FREEABLE_FILES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&node.file_index())
        .filter(|file| file.strong_count() > 0)
        .cloned()
        .map(FileVersionProbe)
}

/// The number of freeable files that this process made.
#[inline]
#[must_use]
pub fn file_versions_made() -> usize {
    MADE.load(Ordering::Relaxed)
}

/// The number of freeable files that died.
#[inline]
#[must_use]
pub fn dead_file_versions() -> usize {
    DEAD_COUNT.load(Ordering::Acquire)
}

/// The files that died after the first `seen` deaths, and the number of
/// deaths.
pub(crate) fn dead_files_since(seen: usize) -> (Vec<usize>, usize) {
    let dead = lock(&DEAD_FILES);
    (dead[seen.min(dead.len())..].to_vec(), dead.len())
}

/// A thread-local map with per-file entries: each key is a node, and the
/// entry belongs to the file of that node. It forgets the entries of dead
/// file versions when it is next written (`write`). A read (`Deref`) can
/// still find such an entry before that; its value is owned by the map, so
/// it is still valid, but a key of a dead version is never read again.
#[derive(Clone, Debug)]
pub(crate) struct PerFileMap<V> {
    /// `DEAD_COUNT` when the map last forgot dead entries.
    seen: usize,
    map: FxHashMap<Node, V>,
    /// The ids of the dead file versions that the map knows of (the first
    /// `seen` of `DEAD_FILES`), so a miss can tell a node of a dead version
    /// (`is_dead`).
    // PERF: one id per edit.
    dead: FxHashSet<usize>,
}

impl<V> PerFileMap<V> {
    pub(crate) const fn new() -> Self {
        Self {
            seen: 0,
            map: FxHashMap::with_hasher(rustc_hash::FxBuildHasher),
            dead: FxHashSet::with_hasher(rustc_hash::FxBuildHasher),
        }
    }

    /// True when `node` is a node of a dead file version. Call it after
    /// `write`, which brings the dead ids up to date.
    // PERF: no hash in a process that frees no file version.
    #[inline]
    pub(crate) fn is_dead(&self, node: Node) -> bool {
        !self.dead.is_empty() && self.dead.contains(&node.file_index())
    }

    /// The map for a write, after it forgets the entries of the file
    /// versions that died since its last write.
    // PERF: one atomic load. A process that frees no file version never
    // takes the cold path.
    #[inline]
    pub(crate) fn write(&mut self) -> &mut FxHashMap<Node, V> {
        if self.seen != DEAD_COUNT.load(Ordering::Acquire) {
            self.forget_dead();
        }
        &mut self.map
    }

    #[cold]
    #[inline(never)]
    fn forget_dead(&mut self) {
        let (new, seen) = dead_files_since(self.seen);
        self.seen = seen;
        self.dead.extend(new);
        // After the lock ends: a dropped entry can hold a file version.
        if !self.map.is_empty() {
            let dead = &self.dead;
            self.map
                .retain(|node, _| !dead.contains(&node.file_index()));
        }
    }
}

impl<V> Default for PerFileMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> Deref for PerFileMap<V> {
    type Target = FxHashMap<Node, V>;

    fn deref(&self) -> &FxHashMap<Node, V> {
        &self.map
    }
}

// ── Borrows of file data ──────────────────────────────────────────────

/// A borrow of data of a file. It derefs to the data.
/// - `Static`: the file is never freed. `as_static` gives the `'static`
///   borrow.
/// - `Pinned`: a freeable or factory-made file. The guard keeps the file
///   alive, so keep it only as long as the data is needed. `get(file, key)`
///   finds the data; `key` is an index, or 0.
pub enum FileRef<T: ?Sized + 'static> {
    Static(&'static T),
    Pinned {
        file: Arc<SourceFile>,
        key: usize,
        get: fn(&SourceFile, usize) -> &T,
    },
}

impl FileRef<SourceFile> {
    pub(super) fn pinned(file: Arc<SourceFile>) -> Self {
        FileRef::Pinned {
            file,
            key: 0,
            get: |file, _| file,
        }
    }

    /// The part of the file that `get(file, key)` finds.
    pub fn part<T: ?Sized>(self, key: usize, get: fn(&SourceFile, usize) -> &T) -> FileRef<T> {
        match self {
            FileRef::Static(file) => FileRef::Static(get(file, key)),
            FileRef::Pinned { file, .. } => FileRef::Pinned { file, key, get },
        }
    }
}

impl<T: ?Sized + 'static> FileRef<T> {
    /// The `'static` borrow of data that is never freed.
    #[must_use]
    pub fn as_static(&self) -> Option<&'static T> {
        match self {
            FileRef::Static(data) => Some(data),
            FileRef::Pinned { .. } => None,
        }
    }
}

impl<T: ?Sized + 'static> Deref for FileRef<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        match self {
            FileRef::Static(data) => data,
            FileRef::Pinned { file, key, get } => get(file, *key),
        }
    }
}

impl<T: ?Sized + 'static> Clone for FileRef<T> {
    fn clone(&self) -> Self {
        match self {
            FileRef::Static(data) => FileRef::Static(data),
            FileRef::Pinned { file, key, get } => FileRef::Pinned {
                file: Arc::clone(file),
                key: *key,
                get: *get,
            },
        }
    }
}

impl<T: 'static> Default for FileRef<[T]> {
    fn default() -> Self {
        FileRef::Static(&[])
    }
}

impl<T: ?Sized + std::fmt::Debug + 'static> std::fmt::Debug for FileRef<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

/// The text of one file (Go `SourceFile.text`). It derefs to `str`.
/// - `Static`: a file that is never freed (every CLI file, a lib, the first
///   version of an edited file).
/// - `Shared`: a freeable file. It goes with its last holder.
// PORT: Go strings are GC values. No node data points into the text: the
// node texts are owned copies or interned names.
#[derive(Clone)]
pub enum FileText {
    Static(&'static str),
    Shared(Arc<str>),
}

impl FileText {
    /// The text of a new parse: `Shared` for a parse of a freeable file
    /// version (`freeable`, see `freeable_path`), else leaked (`Static`),
    /// as every CLI text is.
    #[must_use]
    pub fn new(text: String, freeable: bool) -> Self {
        if freeable {
            FileText::Shared(Arc::from(text))
        } else {
            FileText::Static(Box::leak(text.into_boxed_str()))
        }
    }

    /// The `'static` text of a static file, or `None` for a shared text.
    #[inline]
    #[must_use]
    pub fn as_static(&self) -> Option<&'static str> {
        match self {
            FileText::Static(text) => Some(text),
            FileText::Shared(_) => None,
        }
    }

    /// A weak handle to a shared text, or `None` for a static text. Tests
    /// use it to see that a text goes with its file version.
    #[must_use]
    pub fn weak(&self) -> Option<Weak<str>> {
        match self {
            FileText::Static(_) => None,
            FileText::Shared(text) => Some(Arc::downgrade(text)),
        }
    }
}

impl Default for FileText {
    /// The empty static text.
    fn default() -> Self {
        FileText::Static("")
    }
}

impl Deref for FileText {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        match self {
            FileText::Static(text) => text,
            FileText::Shared(text) => text,
        }
    }
}

impl From<&'static str> for FileText {
    #[inline]
    fn from(text: &'static str) -> Self {
        FileText::Static(text)
    }
}

impl std::fmt::Debug for FileText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl std::fmt::Display for FileText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl PartialEq for FileText {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for FileText {}

impl PartialEq<str> for FileText {
    fn eq(&self, other: &str) -> bool {
        &**self == other
    }
}

impl PartialEq<&str> for FileText {
    fn eq(&self, other: &&str) -> bool {
        &**self == *other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};

    /// A freeable file, with one identifier.
    fn parse_freeable(name: &str) -> Arc<SourceFile> {
        let options = SourceFileParseOptions {
            file_name: name.to_string(),
            ..Default::default()
        };
        let _freeable = enter_freeable_parse();
        parse_source_file(
            &options,
            FileText::new("name;".to_string(), true),
            ScriptKind::TS,
        )
    }

    // A map keeps the entries of a dead version until its next write, then
    // forgets them and keeps the entries of other files.
    #[test]
    fn per_file_map_forgets_dead_file_versions() {
        let (dying, other) = (parse_freeable("/map/a.ts"), parse_freeable("/map/b.ts"));
        let mut map = PerFileMap::new();
        map.write().insert(dying.root, 1);
        map.write().insert(other.root, 2);
        let root = dying.root;
        let probe = file_version_probe(root).expect("the registry has the version");
        let text = dying.text.weak().expect("a shared text");
        drop(dying);
        assert!(probe.is_freed() && text.upgrade().is_none());
        assert!(file_version_probe(root).is_none());
        assert_eq!(map.get(&root), Some(&1));
        assert!(!map.is_dead(root));
        map.write();
        assert_eq!(map.get(&root), None);
        assert!(map.is_dead(root) && !map.is_dead(other.root));
        assert_eq!(map.get(&other.root), Some(&2));
    }

    #[test]
    #[should_panic(expected = "is released")]
    fn a_dying_file_version_is_released() {
        let file = parse_freeable("/dying.ts");
        let id = file.id();
        drop(file);
        let _ = go_file(id);
    }

    // A read of a freeable file pins it for the thread until the thread
    // releases its pins. A guard keeps it longer.
    #[test]
    fn a_pin_release_keeps_a_version_that_a_guard_shares() {
        let file = parse_freeable("/guard.ts");
        let (id, root) = (file.id(), file.root);
        let probe = file_version_probe(root).expect("a live version");
        drop(file);
        assert!(probe.is_freed(), "nothing read the file");

        let file = parse_freeable("/guard.ts");
        let (next, root) = (file.id(), file.root);
        assert_ne!(next, id);
        let probe = file_version_probe(root).expect("a live version");
        let guard = go_file(next);
        drop(file);
        release_file_version_pins();
        assert!(!probe.is_freed(), "the guard keeps the version");
        assert_eq!((guard.id(), &*guard.text), (next, "name;"));
        drop(guard);
        assert!(probe.is_freed(), "the version dies with the guard");
    }

    // A file that another thread parses reads as one that this thread
    // parses: its nodes, its data and its place in the registry.
    #[test]
    fn a_file_moves_between_threads() {
        let parsed = std::thread::spawn(|| {
            crate::frontend::parser::parse_file(
                &SourceFileParseOptions::default(),
                "import a from 'b'; /** @type {string} */ let c;",
                ScriptKind::JS,
            )
        })
        .join()
        .expect("the parse ends");
        let root = parsed.root;
        assert!(!is_published(root.file_index()));
        assert_eq!(parsed.info.imports.len(), 1);
        let file = parsed.register();
        assert!(is_published(root.file_index()));
        assert_eq!(file.imports.get(0).text(), "b");
        assert_eq!(get_source_file_of_node(file.imports.get(0)), root);
        assert_eq!(root.go_file().id(), file.id());
    }
}
