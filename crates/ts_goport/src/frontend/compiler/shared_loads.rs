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
//!   options for the resolver (`resolution_options`).
//!
//! A file is freeable (`ast/file_version.rs`): each program that has it holds it,
//! and this table holds it until `release_files`.

use super::files_parser::{HostStatCache, HostStatFs, SharedStatCache, has_parse_workers};
use crate::ast::FileText;
use crate::frontend::module::cache::{
    SharedMap, SharedModules, SharedResolutionCache, SharedScopes, key_hash,
};
use crate::frontend::packagejson::SharedInfoCache;
use crate::frontend::prelude::*;
use crate::switch::OfThreads;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// The parses of one file name, one for each different set of module indicator
/// options that a parse read. The lock is held while a thread parses.
#[derive(Default)]
struct Parses(Mutex<Vec<Arc<SourceFile>>>);

/// See the head of this file.
#[derive(Default)]
pub struct SharedLoads {
    /// By file name. `None` after `release_files`.
    files: RwLock<Option<SharedMap<String, Arc<Parses>>>>,
    pub(super) stats: OfThreads<SharedStatCache>,
    package_jsons: OfThreads<SharedInfoCache>,
    scopes: OfThreads<SharedScopes>,
    /// The options of `resolution_options` and the answers with them. A request
    /// has few different ones.
    modules: Mutex<Vec<(CompilerOptions, OfThreads<SharedModules>)>>,
}

impl SharedLoads {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(SharedLoads {
            files: RwLock::new(Some(SharedMap::default())),
            ..SharedLoads::default()
        })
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
            let files = self.files.read().unwrap_or_else(PoisonError::into_inner);
            let Some(files) = &*files else {
                return self.parse(opts, script_kind, fs);
            };
            let mut shard = files.shard(key_hash(opts.file_name.as_str()));
            match shard.get(&opts.file_name) {
                Some(parses) => Arc::clone(parses),
                None => Arc::clone(shard.entry(opts.file_name.clone()).or_default()),
            }
        };
        let mut parses = parses.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = parses.iter().find(|file| file.is_parse_with(opts)) {
            return Some(Arc::clone(file));
        }
        let file = self.parse(opts, script_kind, fs)?;
        parses.push(Arc::clone(&file));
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

    /// The table for the resolutions of a program with `options`.
    pub(super) fn resolutions(&self, options: &CompilerOptions) -> SharedResolutionCache {
        let options = resolution_options(options);
        let mut modules = self.modules.lock().unwrap_or_else(PoisonError::into_inner);
        let known = modules.iter().find(|(known, _)| known.deep_equal(&options));
        let answers = match known {
            Some((_, answers)) => answers.clone(),
            None => {
                let answers = OfThreads::default();
                modules.push((options, OfThreads::clone(&answers)));
                answers
            }
        };
        drop(modules);
        SharedResolutionCache::of_request(answers, self.scopes.clone(), self.package_jsons.clone())
    }

    /// Lets go of the files: all programs are loaded. From now on a file dies with
    /// the last program that has it.
    pub fn release_files(&self) {
        let files = self
            .files
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(files);
    }
}

/// `options` without those that the resolution of a module name does not read, so
/// two programs with equal ones find the same files for the same names. An option
/// that is missing here only makes one table more.
fn resolution_options(options: &CompilerOptions) -> CompilerOptions {
    let mut own = options.clone();
    // They name the directory of the config (`get_paths_base_path`,
    // `try_load_input_file_for_path`).
    if own.paths.is_none() {
        own.paths_base_path = String::new();
        if own.out_dir.is_empty() && own.declaration_dir.is_empty() {
            own.config_file_path = String::new();
        }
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
    own
}
