//! Search threads of cross-project requests (`crossproject.rs`).
//!
//! PORT: Go runs the search of each project of a references,
//! implementations or rename request on its own goroutine, over the shared
//! program, snapshot and checker pools. Those Rust values use `Rc` and live
//! on the dispatch thread. Here each program that such a search reaches gets
//! one long-lived search thread, as the compile path gives each checker its
//! own thread (`program::create_checkers`):
//! - The thread starts from a copy of the dispatch thread's thread-local
//!   state (`program::WorkerSeed`), made after the program is bound. It
//!   makes its own checker when a job first needs one, and keeps it between
//!   jobs. It drops the checker after `CHECKER_IDLE_TIMEOUT` with no job,
//!   and ends when the program is released (`release_search_thread`).
//! - A job gets plain data (`SearchJob`) and returns plain data
//!   (`ItemOutcome`). The thread makes its own language service over the
//!   shared program data (`SearchProgramData`, `SearchView`) and a host
//!   (`WorkerHost`) that reads the text of a program file from its
//!   `SourceFile`, which is the snapshot's text of that file.
//! - The reads that this data does not hold (files outside the program,
//!   directories, triple-slash resolutions, the symlink cache) go to the
//!   dispatch thread (`HostQuery`). It answers them from the item's language
//!   service while it waits for the results (`answer_query`).
//! - No `Rc` value and no checker crosses threads.

use crate::ls::prelude::*;

use crate::frontend::json_ext::AnyValue;
use goport_cell::channel as chan;
use std::cell::OnceCell;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// A search thread drops its checker after this long with no job.
// Go: project/checkerpool.go newCheckerPool (the default idle timeout of a
// checker).
const CHECKER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// The index of the next search thread checker. Search checkers get their
/// own id range, so that no id of a dispatch thread checker repeats.
static NEXT_SEARCH_CHECKER_INDEX: AtomicUsize = AtomicUsize::new(1 << 20);

/// The most searches that run on search threads at once (Go: GOMAXPROCS).
pub fn max_in_flight() -> usize {
    crate::gostd::runtime::gomaxprocs()
}

// ---------------------------------------------------------------------------
// Jobs and messages
// ---------------------------------------------------------------------------

/// The item data of phase 2 that `handle_cross_project` has.
pub struct SearchItem {
    pub ctx: Context,
    pub uri: lsproto::DocumentUri,
    pub position: lsproto::Position,
    pub is_rename: bool,
    pub implementations: bool,
    pub options: SymbolEntryTransformOptions,
}

/// What phase 2 of an item needs on a search thread (plain data).
struct SearchJob {
    item: SearchItem,
    to_resp: OnSearchThread,
    project_id: crate::ls::autoimport::ProjectID,
    preferences: lsutil::UserPreferences,
    use_case_sensitive_file_names: bool,
    position_encoding: lsproto::PositionEncodingKind,
}

/// The result of phases 1 and 2 of an item, for its commit.
pub struct ItemOutcome {
    /// The original definition locations, in search order.
    pub locations: Vec<(lsproto::DocumentUri, lsproto::Position)>,
    /// The response or error; None where Go returns with neither (no
    /// language service, a canceled request, or a panic).
    pub result: Option<Result<AnyValue, GoError>>,
    /// Go `panicOccured` of the item.
    pub panic: Option<String>,
}

impl ItemOutcome {
    /// An item that returned before its search.
    pub fn skipped() -> Self {
        ItemOutcome {
            locations: Vec::new(),
            result: None,
            panic: None,
        }
    }

    /// An item that panicked before its search.
    pub fn panicked(panic_occured: String) -> Self {
        ItemOutcome {
            locations: Vec::new(),
            result: None,
            panic: Some(panic_occured),
        }
    }
}

/// The `CrossProjectSearch::to_resp` of a request with its params, for a
/// search thread.
pub type OnSearchThread = Box<
    dyn Fn(
            &LanguageService<SearchView>,
            &Context,
            SymbolAndEntriesData,
            SymbolEntryTransformOptions,
        ) -> Result<AnyValue, GoError>
        + Send,
>;

/// The `OnSearchThread` of request kind `K`: the `search` argument of
/// `handle_cross_project`.
pub fn on_search_thread<K: CrossProjectSearch>(params: &K::Req) -> OnSearchThread {
    let params = params.clone();
    Box::new(move |ls, ctx, data, options| {
        K::to_resp(ls, ctx, &params, data, options).map(AnyValue::new)
    })
}

/// A read that a search thread asks the dispatch thread for.
pub enum HostQuery {
    ReadFile(String),
    FileExists(String),
    DirectoryExists(String),
    GetDirectories(String),
    ReadDirectory {
        current_dir: String,
        path: String,
        extensions: Vec<String>,
        excludes: Vec<String>,
        includes: Vec<String>,
        depth: i32,
    },
    IsSourceFromProjectReference(tspath::Path),
    ReferencesToFile {
        referencing_file: Node,
        target: Node,
    },
    ReferenceAtPosition {
        source_file: Node,
        position: i32,
    },
    /// Go `Program.GetSymlinkCache`, which makes the cache at its first use.
    SymlinkCache,
}

/// The dispatch thread's answer to a `HostQuery`.
pub enum HostAnswer {
    /// The file text is shared, not copied (`FileText`).
    File(FileText, bool),
    Bool(bool),
    Strings(Vec<String>),
    FileReferences(Vec<FileReference>),
    RefInfo(Option<RefInfo>),
    SymlinkCache(Arc<crate::modulespecifiers::symlinks::KnownSymlinks>),
    /// The read panicked on the dispatch thread; the search panics again
    /// with the same payload, so a Go panic (`core::GoPanic`) stays one.
    Panic(Box<dyn std::any::Any + Send>),
    /// The request no longer waits (it panicked); the search result is
    /// dropped.
    Gone,
}

/// A message from a search thread to the dispatch thread.
pub enum ToDispatch {
    Query {
        item: usize,
        query: HostQuery,
        reply: chan::Sender<HostAnswer>,
    },
    Done {
        item: usize,
        outcome: ItemOutcome,
    },
}

/// Sends a `HostQuery` of the running job and waits for the answer.
type QueryFn = Box<dyn Fn(HostQuery) -> HostAnswer + Send>;

/// A job for a search thread.
type Job = Box<dyn FnOnce(&Rc<SearchView>) + Send>;

/// Sends the result of a job once. If the job is dropped before it runs (its
/// thread stopped), it sends a panic, so that the dispatch thread never waits
/// for it forever.
struct JobReply {
    sender: Option<chan::Sender<ToDispatch>>,
    item: usize,
}

impl JobReply {
    fn send(mut self, outcome: ItemOutcome) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(ToDispatch::Done {
                item: self.item,
                outcome,
            });
        }
    }
}

impl Drop for JobReply {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(ToDispatch::Done {
                item: self.item,
                outcome: ItemOutcome::panicked(
                    "panic handling request: the search thread stopped".to_string(),
                ),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Dispatch thread side
// ---------------------------------------------------------------------------

thread_local! {
    /// The job queue of each search thread, by program (`ProgramView::identity`).
    static SEARCH_THREADS: RefCell<FxHashMap<usize, chan::Sender<Job>>> =
        RefCell::new(FxHashMap::default());
}

/// Starts phase 2 of item number `item` on the search thread of the program
/// of `ls`. The result arrives on `sender` as `ToDispatch::Done`, after the
/// host reads (`ToDispatch::Query`) that the search needs.
pub fn start_search(
    ls: &LanguageService,
    item: usize,
    search: SearchItem,
    to_resp: OnSearchThread,
    sender: chan::Sender<ToDispatch>,
) {
    let job = SearchJob {
        item: search,
        to_resp,
        project_id: ls.project_id.clone(),
        preferences: ls.active_config.clone(),
        use_case_sensitive_file_names: ls.use_case_sensitive_file_names(),
        position_encoding: ls.converters.position_encoding(),
    };
    let query_sender = sender.clone();
    let query: QueryFn = Box::new(move |query: HostQuery| -> HostAnswer {
        let (reply, answer) = chan::channel();
        if query_sender
            .send(ToDispatch::Query { item, query, reply })
            .is_err()
        {
            return HostAnswer::Gone;
        }
        answer.recv().unwrap_or(HostAnswer::Gone)
    });
    let reply = JobReply {
        sender: Some(sender),
        item,
    };
    let task: Job = Box::new(move |view: &Rc<SearchView>| {
        view.begin_job(query);
        let outcome = match std::panic::catch_unwind(AssertUnwindSafe(|| run_search(view, job))) {
            Ok(outcome) => outcome,
            Err(payload) => ItemOutcome::panicked(panic_occured_text(payload)),
        };
        view.end_job();
        reply.send(outcome);
    });
    let program = &*ls.program;
    SEARCH_THREADS.with(|threads| {
        let mut threads = threads.borrow_mut();
        let jobs = threads
            .entry(program.identity())
            .or_insert_with(|| spawn_search_thread(program));
        if let Err(chan::SendError(task)) = jobs.send(task) {
            // The thread stopped outside a job; start a new one.
            let new_jobs = spawn_search_thread(program);
            new_jobs.send(task).expect("a new search thread takes jobs");
            *jobs = new_jobs;
        }
    });
}

/// Ends the search thread of `program` once its queued jobs ran. Called when
/// the program is released (Go frees its checkers with it).
pub fn release_search_thread(program: &compiler::NewProgram) {
    SEARCH_THREADS.with(|threads| threads.borrow_mut().remove(&program.identity()));
}

/// Answers a search thread's read from the item's language service.
pub fn answer_query(ls: &LanguageService, query: HostQuery) -> HostAnswer {
    // The item's program is current, as when the item runs on this thread.
    let _program = ls.enter_program();
    let answered = std::panic::catch_unwind(AssertUnwindSafe(|| match query {
        HostQuery::ReadFile(file_name) => {
            let (text, ok) = ls.host.read_file(&file_name);
            HostAnswer::File(text, ok)
        }
        HostQuery::FileExists(path) => HostAnswer::Bool(ls.host.file_exists(&path)),
        HostQuery::DirectoryExists(path) => HostAnswer::Bool(ls.host.directory_exists(&path)),
        HostQuery::GetDirectories(path) => HostAnswer::Strings(ls.host.get_directories(&path)),
        HostQuery::ReadDirectory {
            current_dir,
            path,
            extensions,
            excludes,
            includes,
            depth,
        } => HostAnswer::Strings(ls.host.read_directory(
            &current_dir,
            &path,
            &extensions,
            &excludes,
            &includes,
            depth,
        )),
        HostQuery::IsSourceFromProjectReference(path) => {
            HostAnswer::Bool(ls.program.is_source_from_project_reference(&path))
        }
        HostQuery::ReferencesToFile {
            referencing_file,
            target,
        } => HostAnswer::FileReferences(ProgramView::references_to_file(
            &*ls.program,
            referencing_file,
            target,
        )),
        HostQuery::ReferenceAtPosition {
            source_file,
            position,
        } => HostAnswer::RefInfo(get_reference_at_position(
            source_file,
            position,
            &ls.program,
        )),
        HostQuery::SymlinkCache => HostAnswer::SymlinkCache(crate::program::get_symlink_cache()),
    }));
    answered.unwrap_or_else(HostAnswer::Panic)
}

/// Starts the search thread of `program` and returns its job queue.
fn spawn_search_thread(program: &compiler::NewProgram) -> chan::Sender<Job> {
    // Go binds every file before it makes a checker (`BindSourceFiles`).
    // Bind here, so that the seed holds what binding made on this thread.
    ls_program::bind_source_files(program);
    let data = Arc::new(SearchProgramData::new(program));
    let seed = {
        let _program = ls_program::enter(program);
        crate::program::WorkerSeed::take_unbuilt()
    };
    let (jobs, receiver) = chan::channel::<Job>();
    crate::core::GoThread::new()
        .name("ls-search".to_string())
        .stack_size(crate::gostd::stack::max_stack_size())
        .spawn(move || search_thread_main(seed, data, receiver));
    jobs
}

// ---------------------------------------------------------------------------
// Search thread side
// ---------------------------------------------------------------------------

fn search_thread_main(
    seed: crate::program::WorkerSeed,
    data: Arc<SearchProgramData>,
    jobs: chan::Receiver<Job>,
) {
    seed.install();
    let _program = ls_program::enter_version(data.version);
    let view = Rc::new(SearchView::new(data));
    let asks = Rc::downgrade(&view);
    ls_program::ask_for_symlink_cache(move || {
        let view = asks.upgrade();
        match view.map(|view| view.query(HostQuery::SymlinkCache)) {
            Some(HostAnswer::SymlinkCache(symlinks)) => symlinks,
            // The result of the search is dropped.
            _ => Arc::default(),
        }
    });
    loop {
        let job = if view.has_checker() {
            match jobs.recv_timeout(CHECKER_IDLE_TIMEOUT) {
                Ok(job) => job,
                Err(chan::RecvTimeoutError::Timeout) => {
                    view.drop_checker();
                    continue;
                }
                Err(chan::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match jobs.recv() {
                Ok(job) => job,
                Err(_) => break,
            }
        };
        job(&view);
    }
}

/// Phase 2 of an item on a search thread.
fn run_search(view: &Rc<SearchView>, job: SearchJob) -> ItemOutcome {
    let item = &job.item;
    // Go: the queued function returns at once when the request is canceled.
    if item.ctx.err().is_some() {
        return ItemOutcome::skipped();
    }
    let mut locations: Vec<(lsproto::DocumentUri, lsproto::Position)> = Vec::new();
    // Go: defer func() { if r := recover(); r != nil { ... } }()
    let searched = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let host: Rc<dyn Host> = Rc::new(WorkerHost::new(view, &job));
        let ls = new_language_service_for_view(
            job.project_id.clone(),
            Rc::clone(view),
            host,
            job.preferences.clone(),
            ls_program::enter_version(view.data.version),
        );
        search_item(
            &ls,
            &item.ctx,
            &item.uri,
            item.position,
            item.is_rename,
            item.implementations,
            item.options,
            &*job.to_resp,
            &mut |_| {},
            &mut locations,
        )
    }));
    match searched {
        Ok(result) => ItemOutcome {
            locations,
            result,
            panic: None,
        },
        Err(payload) => {
            // Go keeps using the checker; here a checker that a panic left
            // in the middle of its work is not reused.
            view.drop_checker();
            ItemOutcome {
                locations,
                result: None,
                panic: Some(panic_occured_text(payload)),
            }
        }
    }
}

/// The program data that a search reads (see `ProgramView`): the tables of a
/// `NewProgram` that threads can share.
pub struct SearchProgramData {
    version: &'static GoProgram,
    current_directory: String,
    use_case_sensitive_file_names: bool,
    files: Arc<Vec<Arc<SourceFile>>>,
    files_by_path: Arc<FxHashMap<tspath::Path, Arc<SourceFile>>>,
    lib_files: Arc<FxHashMap<tspath::Path, Arc<compiler::LibFile>>>,
    jsx_runtime_import_specifiers:
        Option<Arc<FxHashMap<tspath::Path, compiler::JsxRuntimeImportSpecifier>>>,
    import_helpers_import_specifiers: Option<Arc<FxHashMap<tspath::Path, Node>>>,
    /// The paths of `files_by_path` that are sources of a project reference.
    project_reference_sources: FxHashSet<tspath::Path>,
}

impl SearchProgramData {
    fn new(p: &compiler::NewProgram) -> Self {
        SearchProgramData {
            version: ls_program::program_version(p),
            current_directory: p.get_current_directory(),
            use_case_sensitive_file_names: p.use_case_sensitive_file_names(),
            files: Arc::clone(&p.files),
            files_by_path: Arc::clone(&p.files_by_path),
            lib_files: Arc::clone(&p.lib_files),
            jsx_runtime_import_specifiers: p.jsx_runtime_import_specifiers.clone(),
            import_helpers_import_specifiers: p.import_helpers_import_specifiers.clone(),
            project_reference_sources: p
                .files_by_path
                .keys()
                .filter(|path| p.is_source_from_project_reference(path))
                .cloned()
                .collect(),
        }
    }
}

/// The program of a search thread, and its checker. `SearchView` is the
/// `ProgramView` of the thread's language services.
pub struct SearchView {
    data: Arc<SearchProgramData>,
    /// The thread's checker (Go: a pool checker of the program).
    checker: RefCell<Option<Rc<RefCell<Checker>>>>,
    /// LSP line maps of program files, by file root.
    line_maps: RefCell<FxHashMap<Node, Rc<lsconv::LSPLineMap>>>,
    /// ECMAScript line infos of program files, by file root.
    line_infos: RefCell<FxHashMap<Node, Rc<sourcemap::lineinfo::ECMALineInfo>>>,
    /// The running job's link to the dispatch thread.
    job: RefCell<Option<JobHost>>,
}

/// The dispatch thread link of the running job.
struct JobHost {
    query: QueryFn,
    /// Files outside the program that the job read through the dispatch
    /// thread (the item's snapshot does not change during the job).
    files: RefCell<FxHashMap<String, Rc<OtherFile>>>,
}

/// A file outside the program.
// Go: project/overlayfs.go fileBase
struct OtherFile {
    text: FileText,
    exists: bool,
    /// A source map asks for them once for each of its mappings.
    line_map: OnceCell<Rc<lsconv::LSPLineMap>>,
    line_info: OnceCell<Rc<sourcemap::lineinfo::ECMALineInfo>>,
}

impl SearchView {
    fn new(data: Arc<SearchProgramData>) -> Self {
        SearchView {
            data,
            checker: RefCell::new(None),
            line_maps: RefCell::new(FxHashMap::default()),
            line_infos: RefCell::new(FxHashMap::default()),
            job: RefCell::new(None),
        }
    }

    fn begin_job(&self, query: QueryFn) {
        *self.job.borrow_mut() = Some(JobHost {
            query,
            files: RefCell::new(FxHashMap::default()),
        });
    }

    fn end_job(&self) {
        *self.job.borrow_mut() = None;
    }

    fn has_checker(&self) -> bool {
        self.checker.borrow().is_some()
    }

    /// Drops the checker and the caches (idle, or after a panic).
    fn drop_checker(&self) {
        *self.checker.borrow_mut() = None;
        self.line_maps.borrow_mut().clear();
        self.line_infos.borrow_mut().clear();
    }

    /// Asks the dispatch thread. A read that panicked there panics here.
    fn query(&self, query: HostQuery) -> HostAnswer {
        let answer = match &*self.job.borrow() {
            Some(job) => (job.query)(query),
            None => HostAnswer::Gone,
        };
        match answer {
            HostAnswer::Panic(payload) => std::panic::resume_unwind(payload),
            answer => answer,
        }
    }

    fn to_path(&self, file_name: &str) -> tspath::Path {
        tspath::to_path(
            file_name,
            &self.data.current_directory,
            self.data.use_case_sensitive_file_names,
        )
    }

    /// The program file named `file_name`, if the program has a file with
    /// that path (not a redirect to another path). The snapshot has the text
    /// of the file itself, not the text that a content mapper made from it.
    fn program_file(&self, file_name: &str) -> Option<&SourceFile> {
        let path = self.to_path(file_name);
        let file = self.data.files_by_path.get(&path)?;
        (*file.path() == path).then_some(file)
    }

    // Go: project/snapshot.go ReadFile
    fn read_file(&self, file_name: &str) -> (FileText, bool) {
        match self.program_file(file_name) {
            Some(file) => (source_file_original_text(file.root), true),
            None => {
                let file = self.read_other_file(file_name);
                (file.text.clone(), file.exists)
            }
        }
    }

    /// A file outside the program, from the item's snapshot.
    fn read_other_file(&self, file_name: &str) -> Rc<OtherFile> {
        if let Some(job) = &*self.job.borrow()
            && let Some(file) = job.files.borrow().get(file_name)
        {
            return file.clone();
        }
        let (text, exists) = match self.query(HostQuery::ReadFile(file_name.to_string())) {
            HostAnswer::File(text, ok) => (text, ok),
            _ => (FileText::default(), false),
        };
        let file = Rc::new(OtherFile {
            text,
            exists,
            line_map: OnceCell::new(),
            line_info: OnceCell::new(),
        });
        if let Some(job) = &*self.job.borrow() {
            job.files
                .borrow_mut()
                .insert(file_name.to_string(), file.clone());
        }
        file
    }

    // Go: project/snapshot.go:221 (*Snapshot).LSPLineMap
    fn lsp_line_map(&self, file_name: &str) -> Option<Rc<lsconv::LSPLineMap>> {
        if let Some(file) = self.program_file(file_name) {
            let line_map = self
                .line_maps
                .borrow_mut()
                .entry(file.root)
                .or_insert_with(|| {
                    lsconv::compute_lsp_line_starts(&source_file_original_text(file.root))
                })
                .clone();
            return Some(line_map);
        }
        let file = self.read_other_file(file_name);
        let line_map = || lsconv::compute_lsp_line_starts(&file.text);
        (file.exists).then(|| file.line_map.get_or_init(line_map).clone())
    }

    // Go: project/snapshot.go GetECMALineInfo
    fn ecma_line_info(&self, file_name: &str) -> Option<Rc<sourcemap::lineinfo::ECMALineInfo>> {
        let line_info = |text: &FileText| {
            Rc::new(sourcemap::lineinfo::create_ecma_line_info(
                text,
                compute_ecma_line_starts(text),
            ))
        };
        if let Some(file) = self.program_file(file_name) {
            let line_info = self
                .line_infos
                .borrow_mut()
                .entry(file.root)
                .or_insert_with(|| line_info(&source_file_original_text(file.root)))
                .clone();
            return Some(line_info);
        }
        let file = self.read_other_file(file_name);
        (file.exists).then(|| (file.line_info.get_or_init(|| line_info(&file.text))).clone())
    }

    fn query_bool(&self, query: HostQuery) -> bool {
        matches!(self.query(query), HostAnswer::Bool(true))
    }

    fn query_strings(&self, query: HostQuery) -> Vec<String> {
        match self.query(query) {
            HostAnswer::Strings(strings) => strings,
            _ => Vec::new(),
        }
    }
}

impl ProgramView for SearchView {
    fn identity(&self) -> usize {
        self.data.version.id as usize
    }

    fn get_current_directory(&self) -> String {
        self.data.current_directory.clone()
    }

    fn get_source_file(&self, file_name: &str) -> Option<Arc<SourceFile>> {
        let path = self.to_path(file_name);
        self.data.files_by_path.get(&path).cloned()
    }

    fn get_source_files(&self) -> &[Arc<SourceFile>] {
        &self.data.files
    }

    fn is_source_from_project_reference(&self, path: &tspath::Path) -> bool {
        if self.data.files_by_path.contains_key(path) {
            return self.data.project_reference_sources.contains(path);
        }
        self.query_bool(HostQuery::IsSourceFromProjectReference(path.clone()))
    }

    fn is_source_file_default_library(&self, path: &tspath::Path) -> bool {
        self.data.lib_files.contains_key(path)
    }

    fn jsx_runtime_import_specifier(&self, path: &tspath::Path) -> Node {
        let specifiers = self.data.jsx_runtime_import_specifiers.as_ref();
        specifiers
            .and_then(|specifiers| specifiers.get(path))
            .map_or(Node::NIL, |specifier| specifier.specifier)
    }

    fn import_helpers_import_specifier(&self, path: &tspath::Path) -> Node {
        let specifiers = self.data.import_helpers_import_specifiers.as_ref();
        specifiers
            .and_then(|specifiers| specifiers.get(path).copied())
            .unwrap_or(Node::NIL)
    }

    fn references_to_file(&self, referencing_file: Node, target: Node) -> Vec<FileReference> {
        let info = source_file_info(referencing_file);
        if info.referenced_files.is_empty() && info.type_reference_directives.is_empty() {
            return Vec::new();
        }
        match self.query(HostQuery::ReferencesToFile {
            referencing_file,
            target,
        }) {
            HostAnswer::FileReferences(references) => references,
            _ => Vec::new(),
        }
    }

    fn reference_at_position(&self, source_file: Node, position: i32) -> Option<RefInfo> {
        match self.query(HostQuery::ReferenceAtPosition {
            source_file,
            position,
        }) {
            HostAnswer::RefInfo(info) => info,
            _ => None,
        }
    }

    fn get_type_checker(&self, _ctx: &Context) -> (Rc<RefCell<Checker>>, ls_program::Release) {
        let mut slot = self.checker.borrow_mut();
        let checker = slot.get_or_insert_with(|| {
            let index = NEXT_SEARCH_CHECKER_INDEX.fetch_add(1, Ordering::Relaxed);
            Rc::new(RefCell::new(Checker::new(index)))
        });
        (Rc::clone(checker), ls_program::Release::noop())
    }
}

/// The `ls::Host` of a search thread language service: program files from
/// the program, other reads from the item's snapshot on the dispatch
/// thread.
struct WorkerHost {
    view: Rc<SearchView>,
    preferences: lsutil::UserPreferences,
    use_case_sensitive_file_names: bool,
    converters: Rc<lsconv::Converters>,
}

impl WorkerHost {
    fn new(view: &Rc<SearchView>, job: &SearchJob) -> Self {
        let line_map_view = Rc::clone(view);
        WorkerHost {
            view: Rc::clone(view),
            preferences: job.preferences.clone(),
            use_case_sensitive_file_names: job.use_case_sensitive_file_names,
            converters: lsconv::new_converters(
                job.position_encoding.clone(),
                move |file_name: &str| line_map_view.lsp_line_map(file_name),
            ),
        }
    }
}

impl Host for WorkerHost {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.use_case_sensitive_file_names
    }

    fn read_file(&self, path: &str) -> (FileText, bool) {
        self.view.read_file(path)
    }

    fn converters(&self) -> Rc<lsconv::Converters> {
        Rc::clone(&self.converters)
    }

    fn get_preferences(&self, _active_file: &str) -> lsutil::UserPreferences {
        self.preferences.clone()
    }

    fn get_ecma_line_info(&self, file_name: &str) -> Option<Rc<sourcemap::lineinfo::ECMALineInfo>> {
        self.view.ecma_line_info(file_name)
    }

    // PORT: the search does not use auto-imports.
    fn auto_import_registry(&self) -> Option<Rc<autoimport::Registry>> {
        None
    }

    fn read_directory(
        &self,
        current_dir: &str,
        path: &str,
        extensions: &[String],
        excludes: &[String],
        includes: &[String],
        depth: i32,
    ) -> Vec<String> {
        self.view.query_strings(HostQuery::ReadDirectory {
            current_dir: current_dir.to_string(),
            path: path.to_string(),
            extensions: extensions.to_vec(),
            excludes: excludes.to_vec(),
            includes: includes.to_vec(),
            depth,
        })
    }

    fn get_directories(&self, path: &str) -> Vec<String> {
        self.view
            .query_strings(HostQuery::GetDirectories(path.to_string()))
    }

    fn directory_exists(&self, path: &str) -> bool {
        self.view
            .query_bool(HostQuery::DirectoryExists(path.to_string()))
    }

    fn file_exists(&self, path: &str) -> bool {
        self.view
            .query_bool(HostQuery::FileExists(path.to_string()))
    }
}
