//! The work of a request: one program after the other, each with the checkers of Go.
//!
//! Not built yet, and an error here: the type check of the files, the Effect rules,
//! and what `discover` names.

use crate::execute::build::host::TscExtendedConfigCache;
use crate::execute::tsc::System;
use crate::frontend::prelude::*;
use crate::gostd::Context;
use crate::lint::discover::{Project, find_projects};
use crate::lint::frames::{Finding, write_finding};
use crate::lint::host::{Host, Input, Limits, Program};
use crate::lint::request::Request;
use crate::lint::rules;
use crate::lint::walk::RuleSet;
use std::io::Write;

/// A file of the request.
struct ListedFile {
    /// The path as the request has it. The answer must have the same text.
    path: String,
    rules: Arc<RuleSet>,
}

/// The files of the request, by their absolute names.
type ListedFiles = FxHashMap<String, ListedFile>;

/// Writes the findings of `request` to `out`. The error is the text for Oxlint.
pub fn run(
    ctx: &Context,
    sys: &dyn System,
    request: &Request,
    out: &mut dyn Write,
) -> Result<(), String> {
    let listed = listed_files(&sys.get_current_directory(), request)?;
    if request.report_syntactic || request.report_semantic {
        return Err("error running linter: the type check is not supported yet".to_string());
    }
    let extended: Rc<TscExtendedConfigCache> = Rc::default();
    let found = find_projects(sys, &extended, listed.keys().cloned().collect())?;
    let listed = Arc::new(listed);
    let inputs = found.projects.iter();
    let inputs = inputs.map(|project| Input::Config(project.config_name.clone()));
    let host = Host::new(ctx, &sys.default_library_path());
    let loads = host.start(inputs.collect(), Limits::default());
    for project in &found.projects {
        let program = loads.take().expect("one for each project")?;
        let answer = run_project(&program, project, &listed)?;
        let written = out.write_all(&answer).and_then(|()| out.flush());
        written.map_err(|error| format!("cannot write the answer: {error}"))?;
    }
    match found.unmatched.first() {
        Some(file) => Err(format!(
            "error running linter: no tsconfig has the file '{file}', which is not supported yet"
        )),
        None => Ok(()),
    }
}

/// The files of the request. The last config of a file wins.
fn listed_files(current_directory: &str, request: &Request) -> Result<ListedFiles, String> {
    let mut listed = ListedFiles::default();
    for config in &request.configs {
        let find = |name: &String| {
            let rule = rules::by_name(name);
            rule.ok_or_else(|| format!("error running linter: unknown rule: {name}"))
        };
        let rules = config
            .rules
            .iter()
            .map(find)
            .collect::<Result<Vec<_>, _>>()?;
        let rules = Arc::new(RuleSet::new(&rules));
        for path in &config.file_paths {
            let file = ListedFile {
                path: path.clone(),
                rules: Arc::clone(&rules),
            };
            listed.insert(get_normalized_absolute_path(path, current_directory), file);
        }
    }
    Ok(listed)
}

/// The frames of the files of `project`. A config with an error gives only that
/// error.
fn run_project(
    program: &Program,
    project: &Project,
    listed: &Arc<ListedFiles>,
) -> Result<Vec<u8>, String> {
    let name = project.config_name.clone();
    if !project.config.errors.is_empty() {
        return Ok(config_errors(&name, &project.config.errors));
    }
    if !project.config.content_mappers().is_empty() {
        return Err(format!(
            "error running linter: '{name}' has content mappers, which are not supported"
        ));
    }
    let (files, listed) = (project.files.clone(), Arc::clone(listed));
    program.run(move |_| {
        let errors = get_program_diagnostics();
        if errors.is_empty() {
            run_files(&files, &listed)
        } else {
            Ok(config_errors(&name, &errors))
        }
    })
}

fn config_errors(config: &str, errors: &[Diagnostic]) -> Vec<u8> {
    let mut out = Vec::new();
    for error in errors {
        let path = if error.file.is_nil() {
            config
        } else {
            error.file_name
        };
        write_finding(&mut out, Some(path), &Finding::of_config(error));
    }
    out
}

/// The frames of `files` of the current program.
fn run_files(files: &[String], listed: &ListedFiles) -> Result<Vec<u8>, String> {
    let find = |name: &String| {
        let file = get_source_file(name);
        let is_there = file.is_some().then_some((&listed[name], file));
        is_there
            .ok_or_else(|| format!("error running linter: Expected file '{name}' to be in program"))
    };
    let files = files.iter().map(find).collect::<Result<Vec<_>, _>>()?;
    let send = |&(listed, file): &(&ListedFile, Node)| {
        let rules = Arc::clone(&listed.rules);
        send_type_checker_job_for_file(file, move |checker| run_file(checker, file, &rules))
    };
    let jobs: Vec<_> = files.iter().map(send).collect();
    let mut out = Vec::new();
    for ((listed, _), job) in files.iter().zip(jobs) {
        for finding in job.wait() {
            write_finding(&mut out, Some(&listed.path), &finding);
        }
    }
    Ok(out)
}

/// The findings of one file, on the checker of the file.
fn run_file(checker: &mut Checker, file: Node, rules: &RuleSet) -> Vec<Finding> {
    let found = RefCell::default();
    // In a store it can run again. So the list is new in each run.
    checker.run_statement(|checker| {
        found.replace(rules.run(checker, file));
    });
    found.into_inner()
}
