//! The registry of the parsed files: Go's `*ast.SourceFile` values.
//!
//! `register_source_file` adds each parsed file. From then on every thread
//! finds it with `go_file(node.file_index())`, or with `source_file(node)`
//! when `node` is the SourceFile node. There are two kinds:
//!
//! - A static file lives until the process ends. All files of the CLI are
//!   static.
//! - A freeable file is freed with the last `Arc` of it. A program version
//!   keeps the files that it has. In a language server, API or `tsc --watch`
//!   process a later parse of a path is freeable, and in a language server or
//!   API process also the first parse of a path after the first release of a
//!   program (`freeable_path`).
//!
//! A node of a file is in the memory of the file, and a read of the node does
//! not ask the registry. So a thread reads the nodes of a freeable file only
//! while a holder of the file lives. Each thread holds the freeable files that
//! it reads (`Pin`) while they are in a live program. As a second guard, the
//! memory of a dead file stays until the second pin release (`end_pin_epoch`)
//! after its death.

use super::node::FileIds;
use crate::prelude::*;
use goport_cell::heap::Pages;
use goport_cell::once::OnceLock;
use std::cell::Cell;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};

/// Files of one chunk of `STATIC_FILES`.
const CHUNK: usize = 1024;

type Chunk = Box<[OnceLock<&'static SourceFile>]>;

/// The static files, by file id.
static STATIC_FILES: [OnceLock<Chunk>; 4096] = [const { OnceLock::new() }; 4096];

/// The freeable files that are alive, by file id. A new file adds its entry,
/// and the drop of the file removes it.
static FREEABLE_FILES: RwLock<FxHashMap<usize, Weak<SourceFile>>> =
    RwLock::new(FxHashMap::with_hasher(rustc_hash::FxBuildHasher));

/// The ids of the freeable files that died.
static DEAD_FILES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The number of freeable files that were made.
static MADE: AtomicUsize = AtomicUsize::new(0);

/// The memory of the nodes that the parser made, and their ids.
pub type FileNodes = (Pages, FileIds);

/// The memory of the nodes of a file: from the parse, the bind and the
/// caches.
pub(super) type FileMemory = (
    FileNodes,
    Option<FileBindData>,
    Option<Box<Mutex<super::source_file_ls::FileCaches>>>,
);

/// The memory of the dead files, with the pin epoch of the death.
static DEAD_MEMORY: Mutex<Vec<(usize, FileMemory)>> = Mutex::new(Vec::new());

/// The number of pin releases (`end_pin_epoch`). A thread whose pins are from
/// an older epoch drops the old ones (`Pin::is_old`) at its next pinned read.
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

/// False on wasm: all files are static there. It runs one command, and it
/// cannot be a language server or watch the files.
pub(super) const CAN_FREE_FILES: bool = !cfg!(target_family = "wasm");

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
    if !CAN_FREE_FILES {
        return false;
    }
    let flag = crate::read_once!(
        Option<bool>,
        match crate::switch::var("GOPORT_FREE_FILE_VERSIONS").as_deref() {
            Some("0") => Some(false),
            Some("1") => Some(true),
            _ => None,
        }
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
/// nothing while `free_file_versions` is off, or when each parse of `path` is
/// freeable from now on.
pub fn note_published_path(path: &str) {
    if !free_file_versions() || frees_first_parse(path) {
        return;
    }
    PUBLISHED_PATHS.with(|paths| {
        let mut paths = paths.borrow_mut();
        if !paths.contains(path) {
            Arc::make_mut(&mut paths).insert(path.to_string());
        }
    });
}

/// The paths that a publish on this thread published (`freeable_path`), for
/// the parse workers of a program load, which cannot read this thread's
/// state. Empty while `free_file_versions` is off.
pub fn published_paths() -> Arc<FxHashSet<String>> {
    if !free_file_versions() {
        return Arc::default();
    }
    PUBLISHED_PATHS.with(|paths| paths.borrow().clone())
}

/// The freeable rule: true when a new parse of `path` is a freeable file
/// (`enter_freeable_parse`), because `free_file_versions` is on and a publish
/// on this thread published `path` before, or `frees_first_parse`.
pub fn freeable_path(path: &str) -> bool {
    free_file_versions()
        && (frees_first_parse(path) || PUBLISHED_PATHS.with(|paths| paths.borrow().contains(path)))
}

/// True when also the first parse of `path` is freeable: in a language server
/// or API process after its first release of a program. So a session that
/// opens and closes new files or projects does not grow. A lib stays static:
/// there are few.
// PERF: before the first release nothing can be given back, so those files
// are static. A static file needs no pin (`pinned`), and after each edit the
// checker reads all files of the program.
pub(crate) fn frees_first_parse(path: &str) -> bool {
    EDITOR_PROCESS.load(Ordering::Relaxed)
        && PIN_EPOCH.load(Ordering::Relaxed) != 0
        && free_file_versions()
        && !crate::frontend::bundled::is_bundled(path)
}

/// How long a parsed file lives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileLife {
    /// Until the process ends.
    Static,
    /// Until the drop of its last `Arc`.
    Freeable,
    /// As `Freeable`. A checker reads nearly all nodes of the file next: it is
    /// open in an editor.
    Edited,
}

thread_local! {
    static PARSE_LIFE: Cell<FileLife> = const { Cell::new(FileLife::Static) };
}

/// From `enter_freeable_parse`.
#[must_use = "a parse is freeable only while the scope lives"]
pub struct FreeableParseScope(FileLife);

impl Drop for FreeableParseScope {
    fn drop(&mut self) {
        PARSE_LIFE.set(self.0);
    }
}

/// The files that this thread parses while the scope lives are freeable.
/// The parse caches and the parse workers open it for a `freeable_path`.
pub fn enter_freeable_parse() -> FreeableParseScope {
    FreeableParseScope(PARSE_LIFE.replace(FileLife::Freeable))
}

/// `enter_freeable_parse` for a file that is open in an editor.
pub fn enter_edited_parse() -> FreeableParseScope {
    FreeableParseScope(PARSE_LIFE.replace(FileLife::Edited))
}

/// The life of a file that this thread parses now. The parse of a freeable
/// file leaks nothing.
#[must_use]
pub fn parse_life() -> FileLife {
    if CAN_FREE_FILES {
        PARSE_LIFE.get()
    } else {
        FileLife::Static
    }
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

/// Adds the parsed file whose SourceFile node is `root`. `nodes` is from
/// `NodeFactory::take_file_nodes`, and `life` from `NodeFactory::for_file`.
#[must_use]
pub fn register_source_file(
    root: Node,
    info: SourceFileInfo,
    nodes: FileNodes,
    life: FileLife,
) -> Arc<SourceFile> {
    let freeable = life != FileLife::Static;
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
pub(super) fn note_dead_file(file: usize, memory: FileMemory) {
    FREEABLE_FILES
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&file);
    lock(&DEAD_FILES).push(file);
    lock(&DEAD_MEMORY).push((PIN_EPOCH.load(Ordering::Acquire), memory));
}

/// `read` on the file of `node`, when that is a live freeable file.
pub(super) fn with_freeable_file<R>(node: Node, read: impl FnOnce(&SourceFile) -> R) -> Option<R> {
    let file = node.file_index();
    let freeable =
        any_freeable_published() && file != SYNTHETIC_NODE_FILE && static_go_file(file).is_none();
    freeable.then(|| pinned(file))?.map(|file| read(&file))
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
    pinned(file).map(FileRef::of)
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
#[inline]
pub fn with_go_file<R>(file: usize, read: impl FnOnce(&SourceFile) -> R) -> R {
    try_with_go_file(file, read).unwrap_or_else(|| no_file(file))
}

/// `with_go_file` that gives `None` when `try_go_file` does.
#[inline]
pub fn try_with_go_file<R>(file: usize, read: impl FnOnce(&SourceFile) -> R) -> Option<R> {
    let pin;
    let file = match static_go_file(file) {
        Some(file) => file,
        None => {
            pin = pinned(file)?;
            &pin
        }
    };
    Some(read(file))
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
        std::panic!("file version {file} is released");
    }
    std::panic!("file {file} is not registered");
}

// ── Pins ──────────────────────────────────────────────────────────────

/// A freeable file that this thread reads. The table and the guards of the
/// thread share it, so a read writes no count that other threads use too.
pub struct Pin(Arc<SourceFile>);

impl Pin {
    fn new(file: Arc<SourceFile>) -> Rc<Self> {
        file.pins.fetch_add(1, Ordering::Relaxed);
        Rc::new(Pin(file))
    }

    /// True when the file is in no live program: such a program has it in two
    /// lists, and the parse cache has it too. Two holders can be left when the
    /// last program goes: the parse cache, which lets go of the file next, and
    /// the tables of the program on another thread. The file must not wait for
    /// this pin then.
    fn is_old(&self) -> bool {
        Arc::strong_count(&self.0) <= self.0.pins.load(Ordering::Relaxed) + 2
    }
}

impl Drop for Pin {
    fn drop(&mut self) {
        self.0.pins.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Deref for Pin {
    type Target = SourceFile;

    #[inline]
    fn deref(&self) -> &SourceFile {
        &self.0
    }
}

/// Files of one part of `Pins::files`.
const PART: usize = 256;

/// The freeable files that a thread read. It keeps each one until the file is
/// in no live program (`Pin::is_old`).
// PERF: after each edit a checker reads all files of the program, most of them
// some 20 times. So a pin stays over the edits, and a read is two loads from a
// table and no atomic write.
struct Pins {
    epoch: usize,
    /// By file id.
    files: Vec<Option<Box<[Option<Rc<Pin>>]>>>,
}

thread_local! {
    static PINS: RefCell<Pins> = const { RefCell::new(Pins { epoch: 0, files: Vec::new() }) };
}

impl Pins {
    #[inline]
    fn find(&self, file: usize) -> Option<&Rc<Pin>> {
        self.files.get(file / PART)?.as_ref()?[file % PART].as_ref()
    }

    fn add(&mut self, file: usize, pin: Rc<Pin>) {
        let part = file / PART;
        if part >= self.files.len() {
            self.files.resize_with(part + 1, || None);
        }
        let part = self.files[part].get_or_insert_with(|| (0..PART).map(|_| None).collect());
        part[file % PART] = Some(pin);
    }

    /// Takes the pins of the files that are in no live program.
    fn take_old(&mut self) -> Vec<Rc<Pin>> {
        let mut old = Vec::new();
        for part in &mut self.files {
            let mut is_empty = true;
            for slot in part.iter_mut().flatten() {
                match slot {
                    Some(pin) if pin.is_old() => old.extend(slot.take()),
                    Some(_) => is_empty = false,
                    None => {}
                }
            }
            if is_empty {
                *part = None;
            }
        }
        old
    }
}

/// Freeable file `file`, if it is alive. The first read of a thread pins the
/// file: the next reads take no lock.
#[inline(never)]
fn pinned(file: usize) -> Option<Rc<Pin>> {
    if !CAN_FREE_FILES {
        return None;
    }
    let found = PINS.with(|pins| {
        let pins = pins.borrow();
        if pins.epoch != PIN_EPOCH.load(Ordering::Acquire) {
            return None;
        }
        pins.find(file).cloned()
    });
    found.or_else(|| pin(file))
}

/// `pinned` for a file that has no pin, or after a pin release.
#[cold]
#[inline(never)]
fn pin(file: usize) -> Option<Rc<Pin>> {
    let epoch = PIN_EPOCH.load(Ordering::Acquire);
    let (old, found) = PINS.with(|pins| {
        let pins = &mut *pins.borrow_mut();
        let is_new = std::mem::replace(&mut pins.epoch, epoch) != epoch;
        let old = if is_new { pins.take_old() } else { Vec::new() };
        (old, pins.find(file).cloned())
    });
    // Outside the borrow: the last drop of a file runs code.
    drop(old);
    found.or_else(|| {
        let live = FREEABLE_FILES
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&file)?
            .upgrade()?;
        let pin = Pin::new(live);
        PINS.with(|pins| pins.borrow_mut().add(file, Rc::clone(&pin)));
        Some(pin)
    })
}

/// `end_pin_epoch`, and drops the old pins of this thread now.
pub fn release_file_version_pins() {
    end_pin_epoch();
    if CAN_FREE_FILES {
        drop_old_pins();
    }
}

/// The release of a program calls it (`program::ReleasedProgram`): each thread
/// drops its pins of the files that are in no live program, at its next pinned
/// read. It frees the memory of the files that died before the last call.
pub fn end_pin_epoch() {
    if !CAN_FREE_FILES {
        return;
    }
    let epoch = PIN_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    let old = {
        let mut memory = lock(&DEAD_MEMORY);
        let live = memory.iter().position(|(death, ..)| death + 2 > epoch);
        let live = live.unwrap_or(memory.len());
        memory.drain(..live).collect::<Vec<_>>()
    };
    drop(old);
}

/// Frees the memory of the dead files now, without the second guard of
/// `end_pin_epoch`: for a process whose programs do not follow each other, where the
/// threads of a program have ended before its release.
pub fn free_dead_files() {
    drop(std::mem::take(&mut *lock(&DEAD_MEMORY)));
}

/// Drops the pins of this thread for the files that are in no live program.
fn drop_old_pins() {
    let old = PINS.try_with(|pins| {
        let mut pins = pins.try_borrow_mut().ok()?;
        pins.epoch = PIN_EPOCH.load(Ordering::Acquire);
        Some(pins.take_old())
    });
    // Outside the borrow: the last drop of a file runs code.
    drop(old);
}

/// The last field of a program (`NewProgram`): when the program and its files
/// go, it drops the old pins of this thread. This can be after the release of
/// the program (`program::ReleasedProgram`): a snapshot has it too.
#[derive(Debug, Default)]
pub struct DropOldPins(());

impl Drop for DropOldPins {
    fn drop(&mut self) {
        if any_freeable_published() {
            drop_old_pins();
        }
    }
}

/// `release_file_version_pins` after the answer to the client
/// (`gostd::local::drop_later`), for a release of files that no program
/// release follows: that of a source file lease
/// (`project::SourceFileLease::release`) and of the parses for auto-import
/// (`AutoImportRegistryCloneHost::dispose`). One release waits at a time.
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
    if !any_freeable_published() {
        return Vec::new();
    }
    let weak: Vec<Weak<SourceFile>> = {
        let live = FREEABLE_FILES
            .read()
            .unwrap_or_else(PoisonError::into_inner);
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
        for d in d.message_chain.iter().chain(d.related_information.iter()) {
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
    crate::gostd::slices::stable_sort_by_u32(&mut files, |&file| file as u32);
    files.dedup();
    live_file_versions(files.into_iter())
}

/// True when this process made a freeable file. False in the CLI.
#[inline]
pub(crate) fn any_freeable_published() -> bool {
    CAN_FREE_FILES && file_versions_made() != 0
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
#[must_use]
pub fn dead_file_versions() -> usize {
    lock(&DEAD_FILES).len()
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
        file: Rc<Pin>,
        key: usize,
        get: fn(&SourceFile, usize) -> &T,
    },
}

/// A file that lives as long as this (`FileRef::share`).
pub enum SharedFile {
    Static(&'static SourceFile),
    Freeable(Arc<SourceFile>),
}

impl Deref for SharedFile {
    type Target = SourceFile;

    #[inline]
    fn deref(&self) -> &SourceFile {
        match self {
            SharedFile::Static(file) => file,
            SharedFile::Freeable(file) => file,
        }
    }
}

impl FileRef<SourceFile> {
    fn of(file: Rc<Pin>) -> Self {
        FileRef::Pinned {
            file,
            key: 0,
            get: |file, _| file,
        }
    }

    pub(super) fn pinned(file: Arc<SourceFile>) -> Self {
        Self::of(Pin::new(file))
    }

    /// The file, for another thread too.
    #[must_use]
    pub fn share(&self) -> SharedFile {
        match self {
            FileRef::Static(file) => SharedFile::Static(file),
            FileRef::Pinned { file, .. } => SharedFile::Freeable(Arc::clone(&file.0)),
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

    // SIZE: a call in the module, where about 100 places read a file.
    #[cfg_attr(not(target_family = "wasm"), inline)]
    #[cfg_attr(target_family = "wasm", inline(never))]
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
                file: Rc::clone(file),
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
/// - `Static`: a file that is never freed (every CLI file, a lib).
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

    // All threads see one cache of a file: the lazy JSDoc, the tokens and
    // the data. The caches go with the file, at the second pin release after
    // its death.
    #[test]
    fn the_caches_of_a_file_are_shared_and_go_with_it() {
        let options = SourceFileParseOptions {
            file_name: "/caches.ts".to_string(),
            ..Default::default()
        };
        let file = {
            let _freeable = enter_freeable_parse();
            let text = "/** A comment. */ function f() {}".to_string();
            parse_source_file(&options, FileText::new(text, true), ScriptKind::TS)
        };
        let root = file.root;
        let probe = file_version_probe(root).expect("a live version");
        let key = new_source_file_data_key::<Arc<str>>();
        let read = move || {
            let f = root.statements().get(0);
            let docs = f.js_doc(root).to_vec();
            assert_eq!((docs.len(), docs[0].parent()), (1, f));
            assert_eq!(f.eager_js_doc(root).to_vec(), docs);
            let token = source_file_get_or_create_token(
                root,
                SyntaxKind::FunctionKeyword,
                18,
                26,
                f,
                TokenFlags::NONE,
            );
            let data = source_file_get_or_compute_data(root, &key, |_| Arc::from("data"));
            (docs, token, data)
        };
        assert!(root.statements().get(0).eager_js_doc(root).is_empty());
        let (docs, token, data) = read();
        let other = std::thread::spawn(read).join().expect("the reads end");
        assert_eq!((&other.0, other.1), (&docs, token));
        assert!(Arc::ptr_eq(&other.2, &data));
        let weak = Arc::downgrade(&data);
        drop((file, data, other));
        release_file_version_pins();
        assert!(probe.is_freed() && file_version_probe(root).is_none());
        release_file_version_pins();
        release_file_version_pins();
        // Another test can have taken the memory, and drops it soon.
        let ended = (0..5_000).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(1));
            weak.strong_count() == 0
        });
        assert!(ended);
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
