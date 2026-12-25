//! Which program has a file: the one of the nearest tsconfig that has it as a root
//! file. A file that is only imported does not count. The files that no tsconfig
//! has are together in a program with fixed options (`Project::without_config`).

use crate::execute::build::host::TscExtendedConfigCache;
use crate::execute::tsc::{System, SystemParseConfigHost};
use crate::frontend::prelude::*;
use goport_cell::sorted_map::SortedMap;
use std::collections::VecDeque;

/// A tsconfig and the files of the request that its program has.
pub struct Project {
    /// None: `without_config`.
    pub config_name: Option<String>,
    pub config: Rc<ParsedCommandLine>,
    /// Absolute names, in the order of their bytes.
    pub files: Vec<String>,
    /// The files that are no root of the config, because it has a file with the
    /// same name and a better extension: `a.ts` beside `a.tsx`. The program can
    /// have them all the same, by an import. If not, no config has them.
    pub shadowed: Vec<String>,
}

pub struct Projects {
    /// In the order of the bytes of `config_name`.
    pub projects: Vec<Project>,
    /// The files that no tsconfig has.
    pub unmatched: Vec<String>,
}

impl Project {
    /// The program for files that no tsconfig has.
    #[must_use]
    pub fn without_config(sys: &dyn System, mut files: Vec<String>) -> Self {
        files.sort_unstable();
        let options = CompilerOptions {
            allow_js: Tristate::True,
            allow_importing_ts_extensions: Tristate::True,
            allow_non_ts_extensions: Tristate::True,
            es_module_interop: Tristate::True,
            jsx: JsxEmit::REACT_JSX,
            module: ModuleKind::ES_NEXT,
            module_resolution: ModuleResolutionKind::BUNDLER,
            resolve_json_module: Tristate::True,
            source_map: Tristate::True,
            strict_function_types: Tristate::True,
            strict_null_checks: Tristate::True,
            target: ScriptTarget::ES2022,
            ..Default::default()
        };
        let paths = ComparePathsOptions {
            current_directory: sys.get_current_directory(),
            use_case_sensitive_file_names: sys.fs().use_case_sensitive_file_names(),
        };
        let config = new_parsed_command_line(Arc::new(options), files.clone(), None, paths);
        Project {
            config_name: None,
            config: Rc::new(config),
            files,
            shadowed: Vec::new(),
        }
    }
}

/// The projects of `files`, which are absolute names. `extended` keeps the
/// configs of `extends`.
pub fn find_projects(
    sys: &dyn System,
    extended: &TscExtendedConfigCache,
    mut files: Vec<String>,
) -> Projects {
    files.sort_unstable();
    let mut configs = Configs {
        sys,
        extended,
        parsed: FxHashMap::default(),
    };
    let mut projects: SortedMap<String, Project> = SortedMap::new();
    let mut unmatched = Vec::new();
    for file in files {
        let Some(found) = configs.config_of(&file) else {
            unmatched.push(file);
            continue;
        };
        if projects.get(&found.name).is_none() {
            let project = Project {
                config_name: Some(found.name.clone()),
                config: found.config,
                files: Vec::new(),
                shadowed: Vec::new(),
            };
            projects.insert(found.name.clone(), project);
        }
        let project = projects.get_mut(&found.name).expect("it was added");
        if found.is_shadowed {
            project.shadowed.push(file);
        } else {
            project.files.push(file);
        }
    }
    Projects {
        projects: projects.into_iter().map(|(_, project)| project).collect(),
        unmatched,
    }
}

struct Configs<'a> {
    sys: &'a dyn System,
    extended: &'a TscExtendedConfigCache,
    /// By name. None: there is no config, or it is skipped.
    parsed: FxHashMap<String, Option<Rc<ParsedCommandLine>>>,
}

struct Found {
    name: String,
    config: Rc<ParsedCommandLine>,
    /// `Project::shadowed`.
    is_shadowed: bool,
}

impl Configs<'_> {
    /// Looks in each directory from the one of `file` up, first at its config and
    /// then at the ones that the config references, at each depth.
    fn config_of(&mut self, file: &str) -> Option<Found> {
        let path = self.path(file);
        let mut seen: Vec<String> = Vec::new();
        let mut shadowed = None;
        let mut directory = get_directory_path(file);
        loop {
            for name in ["tsconfig.json", "jsconfig.json"] {
                let start = combine_paths(&directory, &[name]);
                let Some(config) = self.config(&start) else {
                    continue;
                };
                let is_end = config.compiler_options().disable_solution_searching;
                let mut waiting = VecDeque::from([start]);
                while let Some(name) = waiting.pop_front() {
                    if seen.contains(&name) {
                        continue;
                    }
                    seen.push(name.clone());
                    let Some(config) = self.config(&name) else {
                        continue;
                    };
                    waiting.extend(config.resolved_project_reference_paths().iter().cloned());
                    let is_shadowed = !config.file_names_by_path().contains_key(&path);
                    if is_shadowed && (shadowed.is_some() || !self.is_shadowed(&config, file)) {
                        continue;
                    }
                    let found = Found {
                        name,
                        config,
                        is_shadowed,
                    };
                    if !is_shadowed {
                        return Some(found);
                    }
                    shadowed = Some(found);
                }
                if is_end.is_true() {
                    return shadowed;
                }
            }
            let parent = get_directory_path(&directory);
            if parent == directory || directory.ends_with("/node_modules") {
                return shadowed;
            }
            directory = parent;
        }
    }

    fn path(&self, file: &str) -> Path {
        to_path(
            file,
            &self.sys.get_current_directory(),
            self.sys.fs().use_case_sensitive_file_names(),
        )
    }

    /// Does `config`, which does not have `file`, have it left out only for a file
    /// with a better extension (`Project::shadowed`)?
    fn is_shadowed(&self, config: &ParsedCommandLine, file: &str) -> bool {
        let extensions = get_supported_extensions(config.compiler_options(), &[]);
        let has = |extension: &String| {
            let other = self.path(&change_extension(file, extension));
            config.file_names_by_path().contains_key(&other)
        };
        let is_of = |group: &&Vec<String>| {
            let mut group = group.iter();
            group.any(|extension| file_extension_is(file, extension))
        };
        if !extensions.iter().filter(is_of).flatten().any(has) {
            return false;
        }
        let config_file = config.config_file.as_ref();
        let Some(specs) = config_file.and_then(|file| file.config_file_specs.as_ref()) else {
            return false;
        };
        let paths = &config.compare_paths_options;
        let included = new_spec_matcher(
            &specs.validated_include_specs,
            &paths.current_directory,
            Usage::Files,
            paths.use_case_sensitive_file_names,
        );
        included.is_some_and(|included| included.match_string(file))
            && !specs.matches_exclude(file, paths)
    }

    /// The config `name`. A config that cannot be read, or that is not JSON, is
    /// skipped, as in `tsgolint`.
    fn config(&mut self, name: &str) -> Option<Rc<ParsedCommandLine>> {
        if let Some(known) = self.parsed.get(name) {
            return known.clone();
        }
        let host = SystemParseConfigHost(self.sys);
        let (config, _) =
            get_parsed_command_line_of_config_file(name, None, None, &host, Some(self.extended));
        let config = config.filter(|config| {
            let file = config.config_file.as_ref().map(|file| file.source_file);
            file.is_some_and(|file| source_file_diagnostics(file).is_empty())
        });
        let config = config.map(Rc::new);
        self.parsed.insert(name.to_string(), config.clone());
        config
    }
}
