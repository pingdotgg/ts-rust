//! Go `internal/project/configfileregistry.go`.
//!
//! PORT: one thread (project/dirty/interfaces.rs). Go `*ConfigFileRegistry`
//! is `Rc<ConfigFileRegistry>` (never changed after it is shared). Go
//! `*configFileEntry` and `*configFileNames` are `Rc<RefCell<..>>`: the
//! registry builder changes them through `dirty` entries. Go
//! `map[tspath.Path]struct{}` is `FxHashSet<tspath::Path>` and a nil map is
//! the empty set (Go only reads nil maps and makes one before a write).

use crate::project::prelude::*;

// Go: project/configfileregistry.go:17 ConfigFileRegistry
#[derive(Clone, Default)]
pub struct ConfigFileRegistry {
    // configs is a map of config file paths to their entries.
    pub configs: FxHashMap<tspath::Path, Rc<RefCell<ConfigFileEntry>>>,
    // configFileNames is a map of open file paths to information
    // about their ancestor config file names. It is only used as
    // a cache during
    pub config_file_names: FxHashMap<tspath::Path, Rc<RefCell<ConfigFileNames>>>,
    // customConfigFileName is the custom config file name preference that was
    // used when building this registry's configFileNames cache.
    pub custom_config_file_name: String,
    // tsgo#4712. PORT: Go nil pointer is `None`.
    pub all_configured_content_mappers: Option<Rc<ConfiguredContentMappers>>,
}

// Go: project/configfileregistry.go:30 configuredContentMappers (tsgo#4712, ts#65047)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfiguredContentMappers {
    pub extensions: Vec<String>,
    pub selectors: Vec<ContentMapperSelector>,
}

// Go: project/configfileregistry.go:35 contentMapperSelectorPattern (ts#65047)
// PORT: Go `(string, bool)` is an `Option`.
pub fn content_mapper_selector_pattern(include: &str, extension: &str) -> Option<String> {
    let mut pattern = tspath::normalize_slashes(include);
    if vfs::vfsmatch::is_implicit_glob(&tspath::get_base_file_name(&pattern)) {
        pattern = tspath::combine_paths(&pattern, &["**/*"]);
    }
    pattern = pattern.replace(['[', ']', '{', '}'], "?");
    if gostd::strings::to_lower(&pattern).ends_with(&*gostd::strings::to_lower(extension)) {
        return Some(pattern);
    }
    if !pattern.contains(['*', '?']) {
        return None;
    }
    if pattern.ends_with('*') {
        // Append only after a literal prefix and one terminal wildcard.
        // Broader selectors are safe because the server rechecks claims.
        let last = tspath::get_base_file_name(&pattern);
        if !last[..last.len() - 1].contains(['.', '*', '?']) {
            pattern += extension;
        }
    }
    Some(pattern)
}

// Go: project/configfileregistry.go:60 contentMapperSelector (ts#65047)
pub fn content_mapper_selector(
    base: &str,
    pattern: &str,
    extension: &str,
) -> ContentMapperSelector {
    let prefix = pattern.find(['*', '?']).map_or(pattern, |i| &pattern[..i]);
    let base_length = tspath::get_root_length(pattern).max(prefix.rfind('/').unwrap_or(0));
    let mut selector = ContentMapperSelector {
        base: base.to_string(),
        pattern: pattern.to_string(),
        extension: extension.to_string(),
    };
    if base_length > 0 {
        let (directory, rest) = pattern.split_at(base_length);
        selector.base = tspath::resolve_directory(base, directory);
        selector.pattern = rest.strip_prefix('/').unwrap_or(rest).to_string();
    }
    selector
}

// Go: project/configfileregistry.go:73 collectConfiguredContentMappers (tsgo#4712, ts#65047)
pub fn collect_configured_content_mappers<'a>(
    command_lines: impl IntoIterator<Item = &'a tsoptions::ParsedCommandLine>,
) -> Rc<ConfiguredContentMappers> {
    let mut seen_extensions: FxHashSet<String> = FxHashSet::default();
    let mut extensions: Vec<String> = Vec::new();
    let mut selectors: Vec<ContentMapperSelector> = Vec::new();
    for command_line in command_lines {
        let base = command_line.get_current_directory();
        for mapper in command_line.content_mappers() {
            for extension in &mapper.definition.extensions {
                if seen_extensions.insert(extension.clone()) {
                    extensions.push(extension.clone());
                }
            }
            let Some(include) = &mapper.definition.include else {
                for extension in &mapper.definition.extensions {
                    selectors.push(extension_selector(extension));
                }
                continue;
            };
            for include in include {
                let include = tspath::get_normalized_absolute_path(include, base);
                for extension in &mapper.definition.extensions {
                    if let Some(pattern) = content_mapper_selector_pattern(&include, extension) {
                        selectors.push(content_mapper_selector(base, &pattern, extension));
                    }
                }
            }
        }
    }
    gostd::slices::stable_sort_by(&mut extensions, Ord::cmp);
    gostd::slices::stable_sort_by(&mut selectors, Ord::cmp);
    Rc::new(ConfiguredContentMappers {
        extensions,
        selectors,
    })
}

/// The selector of all files with `extension`.
pub fn extension_selector(extension: &str) -> ContentMapperSelector {
    ContentMapperSelector {
        base: String::new(),
        pattern: content_mapper_extension_pattern(extension),
        extension: extension.to_string(),
    }
}

// Go: project/configfileregistry.go:118 configFileEntry
pub struct ConfigFileEntry {
    pub file_name: String,
    pub pending_reload: PendingReload,
    pub command_line: Option<Rc<tsoptions::ParsedCommandLine>>,
    // retainingProjects is the set of projects that have called acquireConfig
    // without releasing it. A config file entry may be acquired by a project
    // either because it is the config for that project or because it is the
    // config for a referenced project.
    // ts#64319: keyed by project ID.
    pub retaining_projects: FxHashSet<ID>,
    // retainingOpenFiles is the set of open files that caused this config to
    // load during project collection building. This config file may or may not
    // end up being the config for the default project for these files, but
    // determining the default project loaded this config as a candidate, so
    // subsequent calls to `projectCollectionBuilder.findDefaultConfiguredProject`
    // will use this config as part of the search, so it must be retained.
    pub retaining_open_files: FxHashSet<tspath::Path>,
    // retainingConfigs is the set of config files that extend this one. This
    // provides a cheap reverse mapping for a project config's
    // `commandLine.ExtendedSourceFiles()` that can be used to notify the
    // extending projects when this config changes. An extended config file may
    // or may not also be used directly by a project, so it's possible that
    // when this is set, no other fields will be used.
    pub retaining_configs: FxHashSet<tspath::Path>,
    // rootFilesWatch is a watch for the root files of this config file.
    pub root_files_watch: Option<Rc<WatchedFiles<PatternsAndIgnored>>>,
}

// Go: project/configfileregistry.go:145 newConfigFileEntry
pub fn new_config_file_entry(
    has_relative_pattern_capability: bool,
    file_name: &str,
) -> Rc<RefCell<ConfigFileEntry>> {
    // Go: core.Identity
    let identity: Rc<dyn Fn(&PatternsAndIgnored) -> PatternsAndIgnored> =
        Rc::new(|p: &PatternsAndIgnored| p.clone());
    Rc::new(RefCell::new(ConfigFileEntry {
        file_name: file_name.to_string(),
        pending_reload: PendingReload::FULL,
        command_line: None,
        retaining_projects: FxHashSet::default(),
        retaining_open_files: FxHashSet::default(),
        retaining_configs: FxHashSet::default(),
        root_files_watch: Some(new_watched_files(
            &format!("root files for {file_name}"),
            lsproto::WatchKind(
                lsproto::WatchKind::CREATE.0
                    | lsproto::WatchKind::CHANGE.0
                    | lsproto::WatchKind::DELETE.0,
            ),
            has_relative_pattern_capability,
            identity,
        )),
    }))
}

// Go: project/configfileregistry.go:158 newExtendedConfigFileEntry
pub fn new_extended_config_file_entry(
    file_name: &str,
    extending_config_path: tspath::Path,
) -> Rc<RefCell<ConfigFileEntry>> {
    let mut retaining_configs = FxHashSet::default();
    retaining_configs.insert(extending_config_path);
    Rc::new(RefCell::new(ConfigFileEntry {
        file_name: file_name.to_string(),
        pending_reload: PendingReload::FULL,
        command_line: None,
        retaining_projects: FxHashSet::default(),
        retaining_open_files: FxHashSet::default(),
        retaining_configs,
        root_files_watch: None,
    }))
}

impl ConfigFileEntry {
    // Go: project/configfileregistry.go:166 configFileEntry.Clone
    // PORT: Go `Clone()` is `clone_` (dirty decision 3).
    pub fn clone_(&self) -> Rc<RefCell<ConfigFileEntry>> {
        Rc::new(RefCell::new(ConfigFileEntry {
            file_name: self.file_name.clone(),
            pending_reload: self.pending_reload,
            command_line: self.command_line.clone(),
            // !!! eagerly cloning these maps makes everything more convenient,
            // but it could be avoided if needed.
            retaining_projects: self.retaining_projects.clone(),
            retaining_open_files: self.retaining_open_files.clone(),
            retaining_configs: self.retaining_configs.clone(),
            root_files_watch: self.root_files_watch.clone(),
        }))
    }
}

// Go: project/configfileregistry.go:166 configFileEntry.Clone (dirty.Cloneable)
impl dirty::Cloneable for Rc<RefCell<ConfigFileEntry>> {
    fn clone_(&self) -> Self {
        self.borrow().clone_()
    }
}

impl ConfigFileRegistry {
    // Go: project/configfileregistry.go:180 ConfigFileRegistry.GetConfig
    pub fn get_config(&self, path: &tspath::Path) -> Option<Rc<tsoptions::ParsedCommandLine>> {
        if let Some(entry) = self.configs.get(path) {
            return entry.borrow().command_line.clone();
        }
        None
    }

    // Go: project/configfileregistry.go:187 ConfigFileRegistry.isTracked
    pub fn is_tracked(&self, path: &tspath::Path) -> bool {
        self.configs.contains_key(path)
    }

    // Go: project/configfileregistry.go:192 ConfigFileRegistry.GetConfigFileName
    pub fn get_config_file_name(&self, path: &tspath::Path) -> String {
        if let Some(entry) = self.config_file_names.get(path) {
            return entry.borrow().nearest_config_file_name.clone();
        }
        String::new()
    }

    // Go: project/configfileregistry.go:199 ConfigFileRegistry.GetAncestorConfigFileName
    pub fn get_ancestor_config_file_name(
        &self,
        path: &tspath::Path,
        higher_than_config: &str,
    ) -> String {
        if let Some(entry) = self.config_file_names.get(path) {
            return entry
                .borrow()
                .ancestors
                .get(higher_than_config)
                .cloned()
                .unwrap_or_default();
        }
        String::new()
    }

    // Go: project/configfileregistry.go:207 ConfigFileRegistry.clone
    // clone creates a shallow copy of the configFileRegistry.
    // PORT: named `clone_` like the Go `Clone` methods, so it is not taken
    // for `std::clone::Clone::clone`.
    pub fn clone_(&self) -> ConfigFileRegistry {
        ConfigFileRegistry {
            configs: self.configs.clone(),
            config_file_names: self.config_file_names.clone(),
            custom_config_file_name: self.custom_config_file_name.clone(),
            all_configured_content_mappers: self.all_configured_content_mappers.clone(),
        }
    }

    // Go: project/configfileregistry.go:105 ConfigFileRegistry.contentMappers (tsgo#4712)
    // PORT: Go map order is random; the result is sorted and has no
    // duplicates, so the order of the configs does not change it.
    pub fn content_mappers(&self) -> Rc<ConfiguredContentMappers> {
        if let Some(all_configured_content_mappers) = &self.all_configured_content_mappers {
            return all_configured_content_mappers.clone();
        }
        let command_lines: Vec<Rc<tsoptions::ParsedCommandLine>> = self
            .configs
            .values()
            .filter_map(|entry| entry.borrow().command_line.clone())
            .collect();
        collect_configured_content_mappers(command_lines.iter().map(|c| &**c))
    }

    // Go: project/configfileregistry.go:225 ConfigFileRegistry.ForEachTestConfigEntry
    // For testing
    // PORT: Go checks for a nil receiver, so `c` is an `Option`.
    pub fn for_each_test_config_entry(
        c: Option<&ConfigFileRegistry>,
        cb: &mut dyn FnMut(&tspath::Path, &TestConfigEntry),
    ) {
        if let Some(c) = c {
            for (path, entry) in &c.configs {
                let entry = entry.borrow();
                cb(
                    path,
                    &TestConfigEntry {
                        file_name: entry.file_name.clone(),
                        retaining_projects: entry.retaining_projects.iter().cloned().collect(),
                        retaining_open_files: entry.retaining_open_files.iter().cloned().collect(),
                        retaining_configs: entry.retaining_configs.iter().cloned().collect(),
                    },
                );
            }
        }
    }

    // Go: project/configfileregistry.go:239 ConfigFileRegistry.GetTestConfigEntry
    // For testing
    // PORT: Go checks for a nil receiver, so `c` is an `Option`.
    pub fn get_test_config_entry(
        c: Option<&ConfigFileRegistry>,
        path: &tspath::Path,
    ) -> Option<TestConfigEntry> {
        if let Some(c) = c {
            if let Some(entry) = c.configs.get(path) {
                let entry = entry.borrow();
                return Some(TestConfigEntry {
                    file_name: entry.file_name.clone(),
                    retaining_projects: entry.retaining_projects.iter().cloned().collect(),
                    retaining_open_files: entry.retaining_open_files.iter().cloned().collect(),
                    retaining_configs: entry.retaining_configs.iter().cloned().collect(),
                });
            }
        }
        None
    }

    // Go: project/configfileregistry.go:259 ConfigFileRegistry.ForEachTestConfigFileNamesEntry
    // For testing
    // PORT: Go checks for a nil receiver, so `c` is an `Option`.
    pub fn for_each_test_config_file_names_entry(
        c: Option<&ConfigFileRegistry>,
        cb: &mut dyn FnMut(&tspath::Path, &TestConfigFileNamesEntry),
    ) {
        if let Some(c) = c {
            for (path, entry) in &c.config_file_names {
                let entry = entry.borrow();
                cb(
                    path,
                    &TestConfigFileNamesEntry {
                        nearest_config_file_name: entry.nearest_config_file_name.clone(),
                        ancestors: entry.ancestors.clone(),
                    },
                );
            }
        }
    }

    // Go: project/configfileregistry.go:271 ConfigFileRegistry.GetTestConfigFileNamesEntry
    // For testing
    // PORT: Go checks for a nil receiver, so `c` is an `Option`.
    pub fn get_test_config_file_names_entry(
        c: Option<&ConfigFileRegistry>,
        path: &tspath::Path,
    ) -> Option<TestConfigFileNamesEntry> {
        if let Some(c) = c {
            if let Some(entry) = c.config_file_names.get(path) {
                let entry = entry.borrow();
                return Some(TestConfigFileNamesEntry {
                    nearest_config_file_name: entry.nearest_config_file_name.clone(),
                    ancestors: entry.ancestors.clone(),
                });
            }
        }
        None
    }
}

// Go: project/configfileregistry.go:217 TestConfigEntry
// For testing
// PORT: Go `iter.Seq[tspath.Path]` over a live map is the collected keys.
#[derive(Clone, Debug, Default)]
pub struct TestConfigEntry {
    pub file_name: String,
    pub retaining_projects: Vec<ID>,
    pub retaining_open_files: Vec<tspath::Path>,
    pub retaining_configs: Vec<tspath::Path>,
}

// Go: project/configfileregistry.go:253 TestConfigFileNamesEntry
// PORT: Go shares the entry's `ancestors` map; the port copies it.
#[derive(Clone, Debug, Default)]
pub struct TestConfigFileNamesEntry {
    pub nearest_config_file_name: String,
    pub ancestors: FxHashMap<String, String>,
}

// Go: project/configfileregistry.go:283 configFileNames
#[derive(Clone, Debug, Default)]
pub struct ConfigFileNames {
    // nearestConfigFileName is the file name of the nearest ancestor config file.
    pub nearest_config_file_name: String,
    // ancestors is a map from one ancestor config file path to the next.
    // For example, if `/a`, `/a/b`, and `/a/b/c` all contain config files,
    // the fully loaded map will look like:
    //		{
    //			"/a/b/c/tsconfig.json": "/a/b/tsconfig.json",
    //			"/a/b/tsconfig.json": "/a/tsconfig.json"
    //		}
    // PORT: a nil map is the empty map.
    pub ancestors: FxHashMap<String, String>,
}

impl ConfigFileNames {
    // Go: project/configfileregistry.go:296 configFileNames.Clone
    // PORT: Go `Clone()` is `clone_` (dirty decision 3).
    pub fn clone_(&self) -> Rc<RefCell<ConfigFileNames>> {
        Rc::new(RefCell::new(ConfigFileNames {
            nearest_config_file_name: self.nearest_config_file_name.clone(),
            ancestors: self.ancestors.clone(),
        }))
    }
}

// Go: project/configfileregistry.go:296 configFileNames.Clone (dirty.Cloneable)
impl dirty::Cloneable for Rc<RefCell<ConfigFileNames>> {
    fn clone_(&self) -> Self {
        self.borrow().clone_()
    }
}
