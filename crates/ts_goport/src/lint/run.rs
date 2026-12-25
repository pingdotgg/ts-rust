//! The work of a request: one program after the other, each with the checkers of Go.
//!
//! A file has one job, on its checker (`run_file`):
//!
//! 1. The check of the file. It gives the type errors.
//! 2. The rules, into a list of their own: first the Effect rules, then the walk for
//!    the others. So a finding does not use a `@ts-expect-error` comment, and an
//!    error that a rule causes in its own file is not reported.
//!
//! A rule can ask for a type in a file that is not checked yet. When the checker
//! then finds an error there, the check of that file says nothing new about it, or
//! it says too much. So such a program is in doubt: it is checked again with no
//! rules, and its type errors come from that check (`Answer::doubts`).

use crate::diagnostics::Category;
use crate::effect::rule::Rule;
use crate::effect::rulerunner;
use crate::execute::build::host::TscExtendedConfigCache;
use crate::execute::tsc::{System, stdio};
use crate::frontend::compiler::{NewProgram, ProgramOptions, new_program_with_context};
use crate::frontend::prelude::*;
use crate::gostd::Context;
use crate::lint::discover::{Project, find_projects};
use crate::lint::effect;
use crate::lint::frames::{Finding, write_finding};
use crate::lint::request::Request;
use crate::lint::rules::{self, TypedRule};
use crate::lint::walk::RuleSet;
use std::io::Write;
use std::time::Instant;

/// The rules of a file.
struct FileRules {
    /// In the order of the request.
    effect: Vec<&'static Rule>,
    typed: RuleSet,
    is_empty: bool,
}

/// A file of the request.
struct ListedFile {
    /// The path as the request has it. The answer must have the same text. There
    /// is more than one when the request names the file in two ways.
    paths: Vec<String>,
    rules: Arc<FileRules>,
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
    let error = |error: String| format!("error running linter: {error}");
    let run = Run {
        ctx,
        sys,
        extended: Rc::default(),
        listed: listed_files(&sys.get_current_directory(), request).map_err(error)?,
        syntactic: request.report_syntactic,
        semantic: request.report_semantic,
        traces: crate::switch::var("GOPORT_TRACE").is_some(),
    };
    rulerunner::set_lint_process();
    let start = Instant::now();
    let found = find_projects(sys, &run.extended, run.listed.keys().cloned().collect());
    run.trace(|| format!("{} projects: {:?}", found.projects.len(), start.elapsed()));
    let mut unmatched = found.unmatched;
    let mut send = |project: &Project, unmatched: &mut Vec<String>| {
        let answer = run.project(project, unmatched).map_err(error)?;
        // A cancelled check gives no error, and the answer is not complete.
        if let Some(reason) = ctx.err() {
            return Err(error(reason.to_string()));
        }
        let written = out.write_all(&answer).and_then(|()| out.flush());
        written.map_err(|error| format!("cannot write the answer: {error}"))
    };
    for project in &found.projects {
        send(project, &mut unmatched)?;
    }
    if unmatched.is_empty() {
        return Ok(());
    }
    send(&Project::without_config(sys, unmatched), &mut Vec::new())
}

/// The files of the request. The last config of a file wins.
fn listed_files(current_directory: &str, request: &Request) -> Result<ListedFiles, String> {
    let mut listed = ListedFiles::default();
    for config in &request.configs {
        let rules = Arc::new(file_rules(&config.rules)?);
        for path in &config.file_paths {
            let name = get_normalized_absolute_path(path, current_directory);
            let file = listed.entry(name).or_insert_with(|| ListedFile {
                paths: Vec::new(),
                rules: Arc::clone(&rules),
            });
            let is_new = !file.paths.contains(path);
            if !Arc::ptr_eq(&file.rules, &rules) && (is_new || file.paths.len() > 1) {
                return Err(format!("'{path}' has two paths, with other rules"));
            }
            file.rules = Arc::clone(&rules);
            if is_new {
                file.paths.push(path.clone());
            }
        }
    }
    Ok(listed)
}

fn file_rules(names: &[String]) -> Result<FileRules, String> {
    let mut effect: Vec<&'static Rule> = Vec::new();
    let mut typed: Vec<&'static TypedRule> = Vec::new();
    for name in names {
        if let Some(rule) = rules::by_name(name) {
            typed.push(rule);
        } else if let Some(rule) = effect::by_name(name) {
            effect.push(rule);
        } else {
            return Err(format!("unknown rule: {name}"));
        }
    }
    Ok(FileRules {
        is_empty: names.is_empty(),
        effect,
        typed: RuleSet::new(&typed),
    })
}

struct Run<'a> {
    ctx: &'a Context,
    sys: &'a dyn System,
    extended: Rc<TscExtendedConfigCache>,
    listed: ListedFiles,
    /// What of the type check the request wants.
    syntactic: bool,
    semantic: bool,
    traces: bool,
}

/// What a program says about its listed files.
#[derive(Default)]
struct Answer {
    /// For each file, sorted.
    type_errors: Vec<Vec<Finding>>,
    /// The type errors with no file.
    globals: Vec<Finding>,
    /// For each file: what its rules found.
    found: Vec<Vec<Finding>>,
    /// How often a rule has caused an error that the check needs.
    doubts: usize,
}

/// What the job of a file gives.
#[derive(Default)]
struct FileAnswer {
    errors: Vec<Diagnostic>,
    found: Vec<Finding>,
    doubts: usize,
}

impl Run<'_> {
    fn trace(&self, text: impl FnOnce() -> String) {
        if self.traces {
            let _ = writeln!(stdio::Stderr, "lint: {}", text());
        }
    }

    /// The frames of `project`. A project with an error in its config gives only
    /// that error. The shadowed files that its program does not have go to
    /// `unmatched`.
    fn project(&self, project: &Project, unmatched: &mut Vec<String>) -> Result<Vec<u8>, String> {
        let name = project.config_name.as_deref();
        if !project.config.errors.is_empty() {
            unmatched.extend(project.shadowed.iter().cloned());
            if project.files.is_empty() {
                return Ok(Vec::new());
            }
            return Ok(config_errors(name, &project.config.errors, false));
        }
        if !project.config.content_mappers().is_empty() {
            return Err(format!(
                "'{}' has content mappers, which are not supported",
                name.unwrap_or_default()
            ));
        }
        let start = Instant::now();
        let frontend = self.load(project)?;
        let loaded = start.elapsed();
        let mut names: Vec<&String> = project.files.iter().collect();
        let mut out = Vec::new();
        let answer = self.with_version(&frontend, || {
            for name in &project.shadowed {
                if get_source_file(name).is_some() {
                    names.push(name);
                } else {
                    unmatched.push(name.clone());
                }
            }
            names.sort_unstable();
            if names.is_empty() {
                return Ok(None);
            }
            // As in `tsgolint`, nobody reads the ones of the files without a config.
            if name.is_some() {
                let errors = get_program_diagnostics();
                if !errors.is_empty() {
                    out = config_errors(name, &errors, true);
                    return Ok(None);
                }
            }
            self.check(&names, true).map(Some)
        })?;
        let Some(mut answer) = answer else {
            return Ok(out);
        };
        self.trace(|| {
            let name = name.unwrap_or("no config");
            let (files, doubts, all) = (names.len(), answer.doubts, start.elapsed());
            format!("{name}: {files} files, load {loaded:?}, all {all:?}, {doubts} doubts")
        });
        if answer.doubts > 0 {
            let again = self.with_version(&frontend, || self.check(&names, false))?;
            answer.type_errors = again.type_errors;
            answer.globals = again.globals;
        }
        for ((name, errors), found) in names.iter().zip(&answer.type_errors).zip(&answer.found) {
            for path in &self.listed[*name].paths {
                for finding in errors.iter().chain(found) {
                    write_finding(&mut out, Some(path), finding);
                }
            }
        }
        for finding in &answer.globals {
            write_finding(&mut out, name, finding);
        }
        Ok(out)
    }

    fn load(&self, project: &Project) -> Result<Rc<NewProgram>, String> {
        let directory = match &project.config_name {
            Some(name) => get_directory_path(name),
            None => self.sys.get_current_directory(),
        };
        let host = new_cached_fs_compiler_host(
            &directory,
            self.sys.fs(),
            &self.sys.default_library_path(),
            Some(self.extended.clone() as Rc<dyn ExtendedConfigCache>),
            None,
            None,
        );
        let options = ProgramOptions {
            host,
            config: project.config.clone(),
            // No build has to run before the lint.
            use_source_of_project_reference: project.config_name.is_some(),
            single_threaded: Tristate::Unknown,
            typings_location: String::new(),
            project_name: String::new(),
            create_module_resolver: None,
            skip_module_resolution: false,
        };
        // The frontend parses with no current program.
        let _scope = enter_program(None);
        let program = new_program_with_context(self.ctx, options);
        program.map(Rc::new).map_err(|error| error.to_string())
    }

    /// Runs `f` with a new program of `frontend`, which has no checkers yet.
    fn with_version<R>(&self, frontend: &Rc<NewProgram>, f: impl FnOnce() -> R) -> R {
        let program = new_program_version(frontend, None);
        program.set_run_context(self.ctx);
        let result = {
            let _scope = enter_program(Some(program));
            f()
        };
        release_program(program);
        result
    }

    /// Checks the files `names` of the current program, and runs their rules when
    /// `with_rules` says so.
    fn check(&self, names: &[&String], with_rules: bool) -> Result<Answer, String> {
        let find = |name: &&String| {
            let file = get_source_file(name);
            let file = file.is_some().then_some(file);
            file.ok_or_else(|| format!("Expected file '{name}' to be in program"))
        };
        let files = names.iter().map(find).collect::<Result<Vec<_>, _>>()?;
        let all: Arc<FxHashSet<Node>> = Arc::new(files.iter().copied().collect());
        let send = |(name, &file): (&&String, &Node)| {
            let rules = &self.listed[*name].rules;
            let rules = (with_rules && !rules.is_empty).then(|| Arc::clone(rules));
            if rules.is_none() && !self.semantic {
                return None;
            }
            let (ctx, all, semantic) = (self.ctx.clone(), Arc::clone(&all), self.semantic);
            Some(send_type_checker_job_for_file(file, move |checker| {
                run_file(&ctx, checker, file, semantic, rules.as_deref(), &all)
            }))
        };
        let jobs: Vec<_> = names.iter().zip(&files).map(send).collect();
        let done = jobs.into_iter().map(|job| job.map(CheckerJob::wait));
        let mut done: Vec<FileAnswer> = done.map(Option::unwrap_or_default).collect();
        if self.semantic && options().get_emit_declarations() {
            let more = get_declaration_diagnostics_per_file(&files);
            for (answer, more) in done.iter_mut().zip(more) {
                answer.errors.extend(more);
            }
        }
        let mut answer = Answer::default();
        for (&file, done) in files.iter().zip(done) {
            let mut errors = Vec::new();
            if self.syntactic {
                errors = get_syntactic_diagnostics(file);
            }
            errors.extend(sort_and_deduplicate_diagnostics(done.errors));
            errors.retain(|error| error.file == file);
            answer.type_errors.push(type_errors(&errors));
            answer.found.push(done.found);
            answer.doubts += done.doubts;
        }
        if self.semantic {
            answer.globals = type_errors(&get_global_diagnostics());
        }
        Ok(answer)
    }
}

/// The frames of the errors of a config. `is_loaded`: they come from the program.
fn config_errors(config: Option<&str>, errors: &[Diagnostic], is_loaded: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for error in errors {
        let path = if error.file.is_nil() {
            config
        } else {
            Some(error.file_name)
        };
        let mut finding = Finding::of_config(error);
        if is_loaded
            && finding
                .help
                .contains("Please remove it from your configuration.")
        {
            finding.help.to_mut().push_str(
                "\nSee https://github.com/oxc-project/tsgolint/issues/351 for more information.",
            );
        }
        write_finding(&mut out, path, &finding);
    }
    out
}

fn type_errors(errors: &[Diagnostic]) -> Vec<Finding> {
    let errors = errors.iter();
    // Oxlint shows each one as an error, and tsc does not print a suggestion.
    let errors = errors.filter(|error| error.category != Category::Suggestion);
    errors.map(Finding::of_type_check).collect()
}

/// The job of a file, on its checker. `all`: the files that get a job.
fn run_file(
    ctx: &Context,
    checker: &mut Checker,
    file: Node,
    semantic: bool,
    rules: Option<&FileRules>,
    all: &FxHashSet<Node>,
) -> FileAnswer {
    let mut answer = FileAnswer::default();
    // The checker does no work after that (`Run::project` tells it).
    if ctx.err().is_some() {
        return answer;
    }
    if semantic {
        if rules.is_some() {
            checker.keep_checked_types();
        }
        answer.errors = get_semantic_diagnostics_with_checker(ctx, checker, file);
    }
    let Some(rules) = rules else {
        return answer;
    };
    checker.use_checked_types(file);
    let before = checker.job.diagnostics.all().len();
    let has_dropped = std::mem::take(&mut checker.job.drops_errors);
    let found = RefCell::default();
    // In a store it can run again. So the list is new in each run.
    checker.run_statement(|checker| {
        let effect = rulerunner::run_for_lint(ctx, checker, file, &rules.effect);
        let effect = effect.iter().map(|one| effect::finding(file, one));
        let mut all: Vec<Finding> = effect.collect();
        all.extend(rules.typed.run(checker, file));
        found.replace(all);
    });
    checker.end_checked_types();
    answer.found = found.into_inner();
    if semantic {
        // A dropped error has no place, so it can be one of each file.
        answer.doubts = usize::from(checker.job.drops_errors);
        let errors = &checker.job.diagnostics.all()[before..];
        let is_doubt = |error: &&Diagnostic| {
            let other = error.file;
            if other.is_nil() {
                return true;
            }
            let links = checker.find_source_file_links(other);
            other != file
                && all.contains(&other)
                && !links.is_some_and(|links| links.type_checked)
                && !skip_type_checking(other, false)
        };
        answer.doubts += errors.iter().filter(is_doubt).count();
    }
    checker.job.drops_errors |= has_dropped;
    answer
}
