//! What the program loads of one process share when no file changes while it runs
//! (`tsgo --lint`). Not in Go. The loads can run on several threads at once.
//!
//! - A file is read, parsed and bound once for all programs. Its name and the
//!   module indicator options (`ExternalModuleIndicatorOptions`) decide the parse.
//!   When the parse read these options, a program with other ones gets a file of
//!   its own. The options of a program do not change the bind.
//! - The answers of the file system, the package.json files and the package scopes
//!   are one table for all programs.
//! - The answers of the module resolution are shared by the programs with equal
//!   options for the resolver (`ResolverInput`).
//!
//! A file is freeable (`ast/file_version.rs`): it lives as long as a program or this
//! table holds it. The table holds each file for the loads that come, until `end`. When
//! the process has a lot of memory, it lets go of the sources that no program has
//! (`after_release`), and a later program parses such a file again.

use super::files_parser::{HostStatCache, HostStatFs, SharedStatCache, has_parse_workers};
use crate::ast::FileText;
use crate::frontend::module::cache::{
    SharedMap, SharedModules, SharedResolutionCache, SharedScopes, key_hash,
};
use crate::frontend::packagejson::SharedInfoCache;
use crate::frontend::prelude::*;
use crate::switch::OfThreads;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// The parses of one file name, one for each different set of module indicator
/// options that a parse read. The lock is held while a thread parses.
#[derive(Default)]
struct Parses(Mutex<Vec<Parse>>);

struct Parse {
    file: Weak<SourceFile>,
    /// The file, while the table holds it.
    kept: Option<Arc<SourceFile>>,
}

/// With more memory than this in use, `after_release` lets go of sources.
// PERF: T3 Code has 1.8 GB of files. The peak comes when the largest programs are
// checked, which are the first ones. Their own sources are 350 MB. A package is
// mostly for more programs: three small ones have 550 MB of the same ones.
const LARGE: u64 = 2 << 30;

/// See the head of this file.
#[derive(Default)]
pub struct SharedLoads {
    /// By file name.
    files: SharedMap<String, Arc<Parses>>,
    pub(super) stats: OfThreads<SharedStatCache>,
    package_jsons: OfThreads<SharedInfoCache>,
    scopes: OfThreads<SharedScopes>,
    /// The answers for each `ResolverInput`. A request has few different ones.
    modules: Mutex<Vec<(ResolverInput, OfThreads<SharedModules>)>>,
    /// `end` was called.
    ended: AtomicBool,
}

impl SharedLoads {
    #[must_use]
    pub fn new() -> OfThreads<Self> {
        OfThreads::default()
    }

    /// The OS file system of this thread, with the answers of all threads.
    pub(super) fn fs(&self) -> Rc<dyn Fs> {
        Rc::new(HostStatFs::new(HostStatCache::Load(self.stats.clone())))
    }

    /// Go `CompilerHost.GetSourceFile`. `None`: the file cannot be read.
    pub fn source_file(
        &self,
        opts: &SourceFileParseOptions,
        script_kind: ScriptKind,
        fs: &dyn Fs,
    ) -> Option<Arc<SourceFile>> {
        let parses = {
            let mut shard = self.files.shard(key_hash(opts.file_name.as_str()));
            match shard.get(&opts.file_name) {
                Some(parses) => Arc::clone(parses),
                None => Arc::clone(shard.entry(opts.file_name.clone()).or_default()),
            }
        };
        let mut parses = parses.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut living = parses.iter().filter_map(|parse| parse.file.upgrade());
        if let Some(file) = living.find(|file| file.is_parse_with(opts)) {
            return Some(file);
        }
        let file = self.parse(opts, script_kind, fs)?;
        parses.retain(|parse| parse.file.strong_count() > 0);
        parses.push(Parse {
            file: Arc::downgrade(&file),
            kept: (!self.ended.load(Ordering::Relaxed)).then(|| Arc::clone(&file)),
        });
        Some(file)
    }

    fn parse(
        &self,
        opts: &SourceFileParseOptions,
        script_kind: ScriptKind,
        fs: &dyn Fs,
    ) -> Option<Arc<SourceFile>> {
        if let Some(text) = crate::frontend::bundled::bundled_text(&opts.file_name) {
            return Some(parse_source_file(opts, text, script_kind));
        }
        let (text, ok) = fs.read_file(&opts.file_name);
        if !ok {
            return None;
        }
        let _freeable = crate::ast::enter_freeable_parse();
        Some(parse_source_file(
            opts,
            FileText::new(text, true),
            script_kind,
        ))
    }

    /// Binds `file` now, when Go binds it in each program: a program with a syntax
    /// error in one of its files may not bind it.
    // PERF: the nodes are still in the cache of this core.
    pub(super) fn bind(file: &SourceFile) {
        if file.diagnostics.is_empty() && file.js_diagnostics.is_empty() {
            crate::program::bind_shared_file(file.root);
        }
    }

    /// As `bind`, for a file that the loading thread got: with parse workers they
    /// did it, and `program::bind_all` binds what is left.
    pub(super) fn bind_without_workers(file: &SourceFile) {
        if !has_parse_workers() {
            Self::bind(file);
        }
    }

    /// The table for the resolutions of a program with `config`.
    pub(super) fn resolutions(
        &self,
        config: &ParsedCommandLine,
        current_directory: &str,
    ) -> SharedResolutionCache {
        let answers = if config.content_mappers().is_empty() {
            self.answers_for(ResolverInput::of(
                config.compiler_options(),
                current_directory,
            ))
        } else {
            // They have extensions of their own.
            OfThreads::default()
        };
        SharedResolutionCache::of_request(answers, self.scopes.clone(), self.package_jsons.clone())
    }

    fn answers_for(&self, input: ResolverInput) -> OfThreads<SharedModules> {
        let mut modules = self.modules.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, answers)) = modules.iter().find(|(known, _)| known.same(&input)) {
            return answers.clone();
        }
        let answers = OfThreads::default();
        modules.push((input, OfThreads::clone(&answers)));
        answers
    }

    /// Call it after the release of a program: frees the memory of the files that no
    /// program has and this table does not hold. When the process has a lot of memory,
    /// the table lets go of the sources that no program has.
    pub fn after_release(&self) {
        if crate::alloc::stats().bytes > LARGE {
            self.release(|file| {
                Arc::strong_count(file) == 1 && !file.path().contains("/node_modules/")
            });
        }
        crate::ast::free_dead_files();
    }

    fn release(&self, goes: impl Fn(&Arc<SourceFile>) -> bool) {
        let mut files = Vec::new();
        self.files.for_each_value(|parses| {
            // A parse that runs now is not for this call.
            let Ok(mut parses) = parses.0.try_lock() else {
                return;
            };
            for parse in parses.iter_mut() {
                files.extend(parse.kept.take_if(|file| goes(file)));
            }
        });
        drop(files);
    }

    /// The last load ended: lets go of all files, and frees the answers of the module
    /// resolution. The programs have what they use.
    pub fn end(&self) {
        self.ended.store(true, Ordering::Relaxed);
        self.release(|_| true);
        let modules =
            std::mem::take(&mut *self.modules.lock().unwrap_or_else(PoisonError::into_inner));
        drop(modules);
    }
}

/// What decides the answer for a module name, other than the name, its place and the
/// files: two programs with the same input share their answers.
struct ResolverInput {
    options: CompilerOptions,
    /// Empty when the options have no path that needs it.
    current_directory: String,
}

impl ResolverInput {
    /// `options` without those that the resolution of a module name does not read. One
    /// that is missing here only makes one table more.
    fn of(options: &CompilerOptions, current_directory: &str) -> Self {
        let mut own = options.clone();
        // `get_paths_base_path` and `try_load_input_file_for_path`.
        let has_paths = own.paths.is_some();
        let has_outputs = !own.out_dir.is_empty() || !own.declaration_dir.is_empty();
        if !has_paths {
            own.paths_base_path = String::new();
        }
        if !has_outputs {
            own.config_file_path = String::new();
        }
        // Only for type reference directives, which each program resolves alone.
        own.types = None;
        own.type_roots = None;
        own.lib = None;
        own.plugins = None;
        own.effect = None;
        // It decides the module kind when there is none.
        own.module = options.get_emit_module_kind();
        own.target = ScriptTarget::default();
        own.jsx = JsxEmit::default();
        own.jsx_import_source = String::new();
        own.ts_build_info_file = String::new();
        for option in [
            &mut own.allow_importing_ts_extensions,
            &mut own.composite,
            &mut own.declaration,
            &mut own.declaration_map,
            &mut own.emit_declaration_only,
            &mut own.erasable_syntax_only,
            &mut own.exact_optional_property_types,
            &mut own.experimental_decorators,
            &mut own.incremental,
            &mut own.isolated_modules,
            &mut own.no_emit,
            &mut own.no_fallthrough_cases_in_switch,
            &mut own.no_implicit_any,
            &mut own.no_implicit_override,
            &mut own.no_implicit_returns,
            &mut own.no_property_access_from_index_signature,
            &mut own.no_unchecked_indexed_access,
            &mut own.no_unchecked_side_effect_imports,
            &mut own.no_unused_locals,
            &mut own.no_unused_parameters,
            &mut own.rewrite_relative_import_extensions,
            &mut own.skip_lib_check,
            &mut own.source_map,
            &mut own.strict,
            &mut own.strict_null_checks,
            &mut own.use_define_for_class_fields,
            &mut own.verbatim_module_syntax,
        ] {
            *option = Tristate::Unknown;
        }
        ResolverInput {
            options: own,
            current_directory: if has_paths || has_outputs {
                current_directory.to_string()
            } else {
                String::new()
            },
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.current_directory == other.current_directory && self.options.deep_equal(&other.options)
    }
}
