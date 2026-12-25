//! Which program has a file: the one of the nearest tsconfig that has it as a root
//! file. A file that is only imported does not count.
//!
//! Not built yet, and an error here: project references, and the program for the
//! files that no tsconfig has.

use crate::execute::build::host::TscExtendedConfigCache;
use crate::execute::tsc::{System, SystemParseConfigHost};
use crate::frontend::prelude::*;

/// A tsconfig and the files of the request that its program has.
pub struct Project {
    pub config_name: String,
    pub config: Rc<ParsedCommandLine>,
    /// Absolute names, in the order of their bytes.
    pub files: Vec<String>,
}

pub struct Projects {
    /// In the order of the bytes of `config_name`.
    pub projects: Vec<Project>,
    /// The files that no tsconfig has.
    pub unmatched: Vec<String>,
}

/// The projects of `files`, which are absolute names. `extended` keeps the
/// configs of `extends`.
pub fn find_projects(
    sys: &dyn System,
    extended: &TscExtendedConfigCache,
    mut files: Vec<String>,
) -> Result<Projects, String> {
    files.sort_unstable();
    let mut configs = Configs {
        sys,
        extended,
        parsed: FxHashMap::default(),
    };
    let mut projects: Vec<Project> = Vec::new();
    let mut unmatched = Vec::new();
    for file in files {
        let Some((config_name, config)) = configs.config_of(&file)? else {
            unmatched.push(file);
            continue;
        };
        let known = projects
            .iter_mut()
            .find(|project| Rc::ptr_eq(&project.config, &config));
        match known {
            Some(project) => project.files.push(file),
            None => projects.push(Project {
                config_name,
                config,
                files: vec![file],
            }),
        }
    }
    projects.sort_unstable_by(|a, b| a.config_name.cmp(&b.config_name));
    Ok(Projects {
        projects,
        unmatched,
    })
}

struct Configs<'a> {
    sys: &'a dyn System,
    extended: &'a TscExtendedConfigCache,
    /// By name. None: there is no config, or it is skipped.
    parsed: FxHashMap<String, Option<Rc<ParsedCommandLine>>>,
}

impl Configs<'_> {
    fn config_of(&mut self, file: &str) -> Result<Option<(String, Rc<ParsedCommandLine>)>, String> {
        let path = to_path(
            file,
            &self.sys.get_current_directory(),
            self.sys.fs().use_case_sensitive_file_names(),
        );
        let mut directory = get_directory_path(file);
        loop {
            for name in ["tsconfig.json", "jsconfig.json"] {
                let config_name = combine_paths(&directory, &[name]);
                let Some(config) = self.config(&config_name) else {
                    continue;
                };
                if config.file_names_by_path().contains_key(&path) {
                    return Ok(Some((config_name, config)));
                }
                if config.has_project_references() {
                    return Err(format!(
                        "error running linter: '{config_name}' has references, which are not supported"
                    ));
                }
                if config
                    .compiler_options()
                    .disable_solution_searching
                    .is_true()
                {
                    return Ok(None);
                }
            }
            let parent = get_directory_path(&directory);
            if parent == directory || directory.ends_with("/node_modules") {
                return Ok(None);
            }
            directory = parent;
        }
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
