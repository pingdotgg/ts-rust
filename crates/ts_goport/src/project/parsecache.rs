//! Go `internal/project/parsecache.go`.

use crate::project::prelude::*;

use crate::contentmapper;
use crate::frontend::core_ext::ensure_script_kind_from_file_name;
use crate::frontend::parser;
use xxhash_rust::xxh3::xxh3_128;

// Go: project/parsecache.go:16 ParseCacheKey
// PORT: `options` is Go's embedded `ast.SourceFileParseOptions`. Go
// `xxh3.Uint128` is `u128`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParseCacheKey {
    pub options: parser::SourceFileParseOptions,
    pub script_kind: ScriptKind,
    pub hash: u128,
}

// Go: project/parsecache.go:22 NewParseCacheKey
// PORT: Go passes the options by value; here by reference.
pub fn new_parse_cache_key(
    options: &parser::SourceFileParseOptions,
    hash: u128,
    mut script_kind: ScriptKind,
) -> ParseCacheKey {
    if script_kind == ScriptKind::UNKNOWN {
        script_kind = ensure_script_kind_from_file_name(&options.file_name);
    }
    ParseCacheKey {
        options: options.clone(),
        hash,
        script_kind,
    }
}

// Go: project/parsecache.go:39 ContentMappedParseCacheKey (tsgo#4712)
// ContentMappedParseCacheKey identifies the complete output bundle for one mapped input. Hash folds the
// original content, mapper transform identity, and diagnostic locale together.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ContentMappedParseCacheKey {
    pub options: parser::SourceFileParseOptions,
    pub hash: u128,
}

// Go: project/parsecache.go:44 contentMappedParseCacheKey (tsgo#4712)
// PORT: Go `xxh3.Uint128` `Hi` is the high 64 bits of the `u128`, `Lo` the
// low 64 bits.
pub fn content_mapped_parse_cache_key(
    options: &parser::SourceFileParseOptions,
    raw_hash: u128,
    transform_identity: u128,
    diagnostic_locale: &locale::Locale,
) -> ContentMappedParseCacheKey {
    let diagnostic_locale = diagnostic_locale.string();
    let mut buf = Vec::with_capacity(32 + diagnostic_locale.len());
    buf.extend_from_slice(&((raw_hash >> 64) as u64).to_le_bytes());
    buf.extend_from_slice(&(raw_hash as u64).to_le_bytes());
    buf.extend_from_slice(&((transform_identity >> 64) as u64).to_le_bytes());
    buf.extend_from_slice(&(transform_identity as u64).to_le_bytes());
    buf.extend_from_slice(diagnostic_locale.as_bytes());
    ContentMappedParseCacheKey {
        options: options.clone(),
        hash: xxh3_128(&buf),
    }
}

// Go: project/parsecache.go:55 parseCacheKeyForFile (tsgo#4712)
// parseCacheKeyForFile reconstructs the ordinary parse-cache key for a source file held by a program.
pub fn parse_cache_key_for_file(file: &SourceFile) -> ParseCacheKey {
    new_parse_cache_key(file.parse_options(), file.source_hash(), file.script_kind)
}

// Go: project/parsecache.go:59 contentMappedParseCacheKeyForFile (tsgo#4712)
pub fn content_mapped_parse_cache_key_for_file(file: &SourceFile) -> ContentMappedParseCacheKey {
    ContentMappedParseCacheKey {
        options: file.content_mapper_parse_options().clone(),
        hash: file.source_hash(),
    }
}

// Go: project/parsecache.go:64 parseCacheKeyForDuplicate (tsgo#4712)
// parseCacheKeyForDuplicate reconstructs an ordinary parse-cache key for a deduplicated source file.
pub fn parse_cache_key_for_duplicate(file: &compiler::DuplicateSourceFile) -> ParseCacheKey {
    new_parse_cache_key(&file.parse_options, file.source_hash(), file.script_kind)
}

// Go: project/parsecache.go:68 contentMappedParseCacheKeyForDuplicate (tsgo#4712)
pub fn content_mapped_parse_cache_key_for_duplicate(
    file: &compiler::DuplicateSourceFile,
) -> ContentMappedParseCacheKey {
    ContentMappedParseCacheKey {
        options: file.content_mapper_parse_options.clone(),
        hash: file.source_hash(),
    }
}

/// The value the parse cache holds: Go `*ast.SourceFile`.
#[derive(Clone, Debug)]
pub struct CachedSourceFile {
    pub file: Arc<SourceFile>,
    /// The references of `file` for the parse workers, made on first use
    /// (`refs`). The clones of one cache entry share it.
    // PORT: not in Go (see `compiler::CompilerHost::cached_source_file_refs`).
    file_refs: Rc<std::cell::OnceCell<Arc<compiler::FileRefs>>>,
}

impl CachedSourceFile {
    /// The references of the file for the parse workers
    /// (`compiler::FileRefs::of_file`), made once per cache entry.
    pub fn refs(&self) -> Arc<compiler::FileRefs> {
        self.file_refs
            .get_or_init(|| Arc::new(compiler::FileRefs::of_file(&self.file)))
            .clone()
    }
}

// Go: project/parsecache.go:72 ParseCache
pub type ParseCache = RefCountCache<ParseCacheKey, CachedSourceFile, Rc<dyn FileHandle>>;

// Go: project/parsecache.go:74 NewParseCache
pub fn new_parse_cache(options: RefCountCacheOptions) -> Rc<ParseCache> {
    new_ref_count_cache(
        options,
        |key: &ParseCacheKey, fh: Rc<dyn FileHandle>| -> CachedSourceFile {
            // The nodes that a factory makes here belong to the thread:
            // program versions share the parse.
            let _base = crate::ast::enter_base_synthetic_owner();
            // Not in Go: a new version of a file is freed with its last
            // holder (`ast/file_version.rs`).
            let path = &key.options.path.0;
            let freeable = crate::ast::freeable_path(path);
            let _freeable = freeable.then(crate::ast::enter_freeable_parse);
            crate::ast::note_published_path(path);
            let content = fh.content();
            // PORT: during a program load a parse worker (`FilesParser`
            // prefetch) may have read and parsed this text already, as in
            // compiler/host.rs. A worker result is used only for the same
            // text, and its parse only when it equals the parse below.
            let prefetched =
                compiler::take_prefetched(&key.options, key.script_kind, Some(content.as_str()));
            let parse = |text| parser::parse_source_file(&key.options, text, key.script_kind);
            let file = match prefetched {
                compiler::Prefetched::Parse(file) => file,
                compiler::Prefetched::Text(text) => parse(text),
                compiler::Prefetched::Nothing => parse(FileText::new(content, freeable)),
            };
            // Go: file.Hash = fh.Hash()
            set_source_file_hash(&file, fh.hash());
            // Go: binder.BindSourceFile(file) (ts#63952). PORT: not here, see
            // `acquire_bound`. A file is bound when a program binds its files
            // together (`program::bind_all`), or when the auto-import alias
            // resolver reads it. A bind here would give the symbol ids of
            // classes with private names in parse order, not in the order of
            // the program files. There is one dispatch thread, so the Go race
            // (two programs binding one shared file at once) does not exist
            // here.
            CachedSourceFile {
                file,
                file_refs: Rc::default(),
            }
        },
    )
}

/// Go `ParseCache.Acquire` with the bind of Go `NewParseCache`
/// (parsecache.go:80, ts#63952): the file is bound before it is returned, on
/// a new entry and on a reused one. Use it for a file that a caller reads
/// outside a program load (Go `SnapshotHost.AcquireSourceFile`).
// PORT: a program load and the auto-import registry use `acquire`, and
// their files bind later (see `new_parse_cache`). A file that is bound
// already is not bound again (Go `BindOnce`), so a later program that
// includes the file gives the same result.
pub fn acquire_bound(
    cache: &ParseCache,
    key: ParseCacheKey,
    fh: Rc<dyn FileHandle>,
) -> Arc<SourceFile> {
    let file = cache.acquire(key, fh).file;
    crate::program::bind_file_outside_program(file.root);
    file
}

// Go: project/parsecache.go:86 ContentMappedParseCache (tsgo#4712)
// PORT: Go embeds `*RefCountCache`; the type alias gives the same methods.
// One reference owns the canonical file and all supplemental files as a
// bundle (`contentmapper::SourceFiles`). Callers ref and deref the
// canonical file only.
pub type ContentMappedParseCache =
    RefCountCache<ContentMappedParseCacheKey, contentmapper::SourceFiles, ()>;

// Go: project/parsecache.go:92 NewContentMappedParseCache (tsgo#4712)
pub fn new_content_mapped_parse_cache(
    options: RefCountCacheOptions,
) -> Rc<ContentMappedParseCache> {
    new_ref_count_cache(
        options,
        |_: &ContentMappedParseCacheKey, (): ()| -> contentmapper::SourceFiles {
            crate::core::go_panic(
                "content-mapped source files must be produced with AcquireOrError".to_string(),
            )
        },
    )
}

/// Go `file.Hash = hash` for a new file of a parse cache. The hash of a
/// content-mapped file is that of its cache key, not of its text.
pub fn set_source_file_hash(file: &SourceFile, hash: u128) {
    file.hash.set(hash).expect("the hash of a file is set once");
}

/// One slot of `ProgramFileRefs`, for one file of `program.source_files()`.
enum FileRef {
    /// Go takes no reference (a content-mapper failure stub or a
    /// supplemental file).
    None,
    /// The parse cache entry of a plain file. The program holds one count
    /// on it, so it stays the entry that the cache has for the file's key.
    Entry(Rc<RefCountCacheEntry<CachedSourceFile>>),
    /// A content-mapped file, or a plain file whose entry was not in the
    /// cache: refs and derefs go through the key, as in Go.
    Key,
}

/// Not in Go: the parse cache entries that one project program holds a
/// count on, one slot per file of `program.source_files()`. Go (and the
/// port before) builds a key, hashes it and looks it up for every program
/// file twice per edit: once to ref the file in the cloned program
/// (project.go CreateProgram) and once to deref it when the old snapshot is
/// disposed (snapshot.go dispose). With the entry kept here, a file that the
/// cloned program shares with the old program is counted through the old
/// program's slot: only the changed files need a key. The counts stay as in
/// Go. Duplicate source files still go through the key.
pub struct ProgramFileRefs {
    slots: Vec<FileRef>,
}

impl ProgramFileRefs {
    /// Collects the entries of `files`. With `take_refs`, also refs each
    /// file except `acquired` (Go CreateProgram for a cloned program:
    /// `UpdateProgram` acquired only the changed file). Without it, the
    /// program's own loads hold the counts already. `old` is the program
    /// that this one was cloned from, with its refs: a file at the same
    /// index that is the same parse uses the old entry.
    pub fn new(
        parse_cache: &ParseCache,
        content_mapped_parse_cache: &ContentMappedParseCache,
        files: &[Arc<SourceFile>],
        take_refs: bool,
        acquired: Option<&Arc<SourceFile>>,
        old: Option<(&[Arc<SourceFile>], &ProgramFileRefs)>,
    ) -> ProgramFileRefs {
        let slots = files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                if file.is_content_mapper_failure_stub() || file.is_content_mapper_supplemental() {
                    return FileRef::None;
                }
                // Use pointer identity: `acquired` is the exact instance UpdateProgram acquired,
                // and it is the only file whose refcount is already accounted for.
                let take_ref = take_refs && !acquired.is_some_and(|f| Arc::ptr_eq(f, file));
                if !file.content_mapper().is_empty() {
                    if take_ref {
                        content_mapped_parse_cache
                            .ref_(&content_mapped_parse_cache_key_for_file(file));
                    }
                    return FileRef::Key;
                }
                let shared = old.and_then(|(old_files, old_refs)| {
                    match (old_files.get(index), old_refs.slots.get(index)) {
                        (Some(old_file), Some(FileRef::Entry(entry)))
                            if Arc::ptr_eq(old_file, file) =>
                        {
                            Some(entry.clone())
                        }
                        _ => None,
                    }
                });
                match shared {
                    Some(entry) if take_ref && entry.ref_count.get() > 0 => {
                        // Go: parseCache.Ref(key), with the entry found.
                        entry.ref_count.set(entry.ref_count.get() + 1);
                        FileRef::Entry(entry)
                    }
                    _ => {
                        let key = parse_cache_key_for_file(file);
                        if take_ref {
                            parse_cache.ref_(&key);
                        }
                        match parse_cache.entries.borrow().get(&key) {
                            Some(entry) => FileRef::Entry(entry.clone()),
                            None => FileRef::Key,
                        }
                    }
                }
            })
            .collect();
        ProgramFileRefs { slots }
    }

    /// Go snapshot.go dispose: deref each file of the program. `files` is
    /// `program.source_files()` of the program these refs were made for.
    pub fn release(
        &self,
        parse_cache: &ParseCache,
        content_mapped_parse_cache: &ContentMappedParseCache,
        files: &[Arc<SourceFile>],
    ) {
        // `zip` stops at the shorter list: a length mismatch would skip
        // derefs, so it must be the same program's files.
        debug_assert_eq!(
            files.len(),
            self.slots.len(),
            "ProgramFileRefs::release: files are not the files these refs were made for"
        );
        for (file, slot) in files.iter().zip(&self.slots) {
            match slot {
                FileRef::None => {}
                // Go: parseCache.Deref(key), with the entry found.
                FileRef::Entry(entry) => {
                    entry.ref_count.set(entry.ref_count.get() - 1);
                    if entry.ref_count.get() <= 0 && !parse_cache.options.disable_deletion {
                        parse_cache
                            .entries
                            .borrow_mut()
                            .remove(&parse_cache_key_for_file(file));
                    }
                }
                FileRef::Key if !file.content_mapper().is_empty() => {
                    content_mapped_parse_cache
                        .deref(&content_mapped_parse_cache_key_for_file(file));
                }
                FileRef::Key => parse_cache.deref(&parse_cache_key_for_file(file)),
            }
        }
    }
}
