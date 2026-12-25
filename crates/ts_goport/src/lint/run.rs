//! The work of a request. The programs load, the largest first (`host`), and each one
//! has its units of work: its checkers (`schedule`). The answer has the programs in the
//! order of their names, so the order of the work does not show in it.
//!
//! A checker takes its files in the order of their names. For each file (`run_file`):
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
use crate::execute::tsc::System;
use crate::frontend::prelude::*;
use crate::gostd::Context;
use crate::lint::discover::{Project, find_projects};
use crate::lint::effect;
use crate::lint::frames::{Finding, write_finding};
use crate::lint::host::{Host, Input, Limits, Program};
use crate::lint::request::Request;
use crate::lint::rules::{self, TypedRule};
use crate::lint::schedule::{self, Arrival, Cpus, Span};
use crate::lint::walk::RuleSet;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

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
    let listed = listed_files(&sys.get_current_directory(), request).map_err(error)?;
    rulerunner::set_lint_process();
    let _span = Span::new(|| "the run".to_string());
    let found = {
        let _span = Span::new(|| "find the projects".to_string());
        let files = listed.keys().cloned().collect();
        find_projects(sys, &TscExtendedConfigCache::default(), files)
    };
    let run = Run {
        host: Host::new(ctx, &sys.default_library_path()),
        directory: sys.get_current_directory(),
        work: Arc::new(Work {
            ctx: ctx.clone(),
            listed,
            syntactic: request.report_syntactic,
            semantic: request.report_semantic,
            cpus: Cpus::of_process(),
        }),
    };
    let mut unmatched = found.unmatched;
    let mut blocks: Vec<Option<Block>> = Vec::new();
    let mut programs = Vec::new();
    for project in found.projects {
        if project.config.errors.is_empty() && project.config.content_mappers().is_empty() {
            programs.push((blocks.len(), project));
            blocks.push(None);
        } else {
            let answer = without_program(project);
            blocks.push(Some(Box::new(|| answer)));
        }
    }
    // Which files have no config is known now, or after the programs with a shadowed file.
    let is_known = programs.iter().all(|(_, one)| one.shadowed.is_empty())
        && blocks.iter().all(Option::is_none);
    if is_known && !unmatched.is_empty() {
        let files = std::mem::take(&mut unmatched);
        programs.push((blocks.len(), Project::without_config(sys, files)));
        blocks.push(None);
    }
    let mut write = |answer: ProgramAnswer| {
        // A cancelled check gives no error, and the answer is not complete.
        if let Some(reason) = ctx.err() {
            return Err(error(reason.to_string()));
        }
        let written = out.write_all(&answer.frames).and_then(|()| out.flush());
        written.map_err(|error| format!("cannot write the answer: {error}"))
    };
    run.start(programs, &mut blocks);
    for block in blocks {
        let answer = block.expect("each project has one")().map_err(error)?;
        unmatched.extend(answer.unmatched.iter().cloned());
        write(answer)?;
    }
    if unmatched.is_empty() {
        return Ok(());
    }
    let mut blocks = vec![None];
    run.start(
        vec![(0, Project::without_config(sys, unmatched))],
        &mut blocks,
    );
    let answer = blocks.swap_remove(0).expect("the project has one")();
    write(answer.map_err(error)?)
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

struct Run {
    host: Host,
    /// The current directory.
    directory: String,
    work: Arc<Work>,
}

/// Waits for the answer of a program.
type Block = Box<dyn FnOnce() -> Result<ProgramAnswer, String>>;

/// What the answer has of a program.
#[derive(Default)]
struct ProgramAnswer {
    frames: Vec<u8>,
    /// The shadowed files that the program does not have.
    unmatched: Vec<String>,
}

impl Run {
    /// Starts the programs `projects`. Each has the index of its block.
    fn start(&self, mut projects: Vec<(usize, Project)>, blocks: &mut [Option<Block>]) {
        // The size of a program is not known before its load.
        projects.sort_by_key(|(_, project)| std::cmp::Reverse(project.files.len()));
        let input = |(_, project): &(usize, Project)| match &project.config_name {
            Some(name) => Input::Config(name.clone()),
            None => Input::Files {
                directory: self.directory.clone(),
                options: Arc::clone(project.config.compiler_options()),
                files: project.files.clone(),
            },
        };
        let inputs = projects.iter().map(input).collect();
        let loads = self.host.start(inputs, limits());
        for (index, project) in projects {
            let arrival = self.work.cpus.wait_for_room(knob(3, 2));
            let load = || loads.take().expect("one for each project");
            blocks[index] = Some(match catch_unwind(AssertUnwindSafe(load)) {
                Ok(Ok(program)) => self.send(&program, project, arrival),
                Ok(Err(error)) => Box::new(|| Err(error)),
                Err(panic) => Box::new(|| resume_unwind(panic)),
            });
        }
    }

    /// Starts the work of `program`, which goes with the end of it.
    fn send(&self, program: &Program, project: Project, arrival: Arrival) -> Block {
        let work = Arc::clone(&self.work);
        let (name, files, shadowed) = (project.config_name, project.files, project.shadowed);
        let answer = program.send(move |_| work.program(name.as_deref(), files, shadowed, arrival));
        Box::new(|| answer.wait())
    }
}

fn knob(index: usize, default: usize) -> usize {
    let knobs = std::env::var("GOPORT_LINT_X").unwrap_or_default();
    let knob = knobs
        .split(',')
        .nth(index)
        .and_then(|knob| knob.parse().ok());
    knob.unwrap_or(default)
}

fn limits() -> Limits {
    Limits {
        at_once: knob(0, 2),
        ahead: knob(1, 2),
        workers: knob(2, 8),
    }
}

/// The answer of a project whose config has an error: only that error.
fn without_program(project: Project) -> Result<ProgramAnswer, String> {
    let name = project.config_name.as_deref();
    let errors = &project.config.errors;
    if errors.is_empty() {
        return Err(format!(
            "'{}' has content mappers, which are not supported",
            name.unwrap_or_default()
        ));
    }
    let mut frames = Vec::new();
    if !project.files.is_empty() {
        frames = config_errors(name, errors, false);
    }
    let unmatched = project.shadowed;
    Ok(ProgramAnswer { frames, unmatched })
}

/// What the threads of all programs read.
struct Work {
    ctx: Context,
    listed: ListedFiles,
    /// What of the type check the request wants.
    syntactic: bool,
    semantic: bool,
    cpus: Arc<Cpus>,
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

/// What the check of a file gives.
#[derive(Default)]
struct FileAnswer {
    errors: Vec<Diagnostic>,
    found: Vec<Finding>,
    doubts: usize,
}

/// The files of a checker.
#[derive(Default)]
struct Unit {
    /// The index in the list of all files, the file, and its rules when they run.
    files: Vec<(usize, Node, Option<Arc<FileRules>>)>,
    nodes: usize,
}

impl Work {
    /// The answer of the current program, on its loading thread.
    fn program(
        &self,
        name: Option<&str>,
        mut names: Vec<String>,
        shadowed: Vec<String>,
        arrival: Arrival,
    ) -> Result<ProgramAnswer, String> {
        let mut out = ProgramAnswer::default();
        for name in shadowed {
            if get_source_file(&name).is_some() {
                names.push(name);
            } else {
                out.unmatched.push(name);
            }
        }
        names.sort_unstable();
        if names.is_empty() {
            return Ok(out);
        }
        // As in `tsgolint`, nobody reads the ones of the files without a config.
        if name.is_some() {
            let errors = get_program_diagnostics();
            if !errors.is_empty() {
                out.frames = config_errors(name, &errors, true);
                return Ok(out);
            }
        }
        let title = name.unwrap_or("no config");
        let mut answer = self.check(title, &names, true, Some(arrival))?;
        if answer.doubts > 0 {
            let _span = Span::new(|| format!("{title}: {} doubts", answer.doubts));
            let frontend = loading_thread_frontend().expect("this thread loaded the program");
            let program = new_program_version(&frontend, None);
            program.set_run_context(&self.ctx);
            let again = {
                let _scope = enter_program(Some(program));
                self.check(title, &names, false, None)?
            };
            release_program(program);
            answer.type_errors = again.type_errors;
            answer.globals = again.globals;
        }
        for ((name, errors), found) in names.iter().zip(&answer.type_errors).zip(&answer.found) {
            for path in &self.listed[name].paths {
                for finding in errors.iter().chain(found) {
                    write_finding(&mut out.frames, Some(path), finding);
                }
            }
        }
        for finding in &answer.globals {
            write_finding(&mut out.frames, name, finding);
        }
        Ok(out)
    }

    /// Checks the files `names` of the current program, and runs their rules when
    /// `with_rules` says so.
    fn check(
        &self,
        title: &str,
        names: &[String],
        with_rules: bool,
        arrival: Option<Arrival>,
    ) -> Result<Answer, String> {
        let find = |name: &String| {
            let file = get_source_file(name);
            let file = file.is_some().then_some(file);
            file.ok_or_else(|| format!("Expected file '{name}' to be in program"))
        };
        let files = names.iter().map(find).collect::<Result<Vec<_>, _>>()?;
        let nodes_of = |&file: &Node| source_file_info(file).node_count;
        let count = set_checker_count(schedule::checker_count(files.iter().map(nodes_of)));
        // The thread of a checker gets its CPU over them.
        let (starts, waits): (Vec<_>, Vec<_>) = (0..count).map(|_| schedule::start()).unzip();
        set_checker_gate(Box::new(move |checker| schedule::wait(&waits[checker])));
        let mut units: Vec<Unit> = Vec::new();
        units.resize_with(count, Unit::default);
        for (index, (name, &file)) in names.iter().zip(&files).enumerate() {
            let rules = &self.listed[name].rules;
            let rules = (with_rules && !rules.is_empty).then(|| Arc::clone(rules));
            if rules.is_some() || self.semantic {
                let unit = &mut units[checker_index_for_file(file)];
                unit.files.push((index, file, rules));
                unit.nodes += nodes_of(&file);
            }
        }
        let all: Arc<FxHashSet<Node>> = Arc::new(files.iter().copied().collect());
        let mut jobs = Vec::new();
        for (checker, (unit, start)) in units.into_iter().zip(starts).enumerate() {
            // With no `start` the thread makes no checker.
            if unit.files.is_empty() {
                continue;
            }
            let name = || {
                format!(
                    "{title} checker {checker} of {count}, {} files, {} nodes",
                    unit.files.len(),
                    unit.nodes
                )
            };
            self.cpus.unit(unit.nodes, name, start);
            let (ctx, all, semantic) = (self.ctx.clone(), Arc::clone(&all), self.semantic);
            jobs.push(send_checker_thread_job(checker, move || {
                run_unit(&ctx, checker, unit, semantic, &all)
            }));
            end_checker(checker);
            drop(send_checker_thread_job(checker, schedule::leave));
        }
        drop(arrival);
        let mut answer = Answer::default();
        answer.type_errors.resize_with(files.len(), Vec::new);
        answer.found.resize_with(files.len(), Vec::new);
        if self.syntactic {
            for (errors, &file) in answer.type_errors.iter_mut().zip(&files) {
                *errors = type_errors(&get_syntactic_diagnostics(file));
            }
        }
        let mut globals = Vec::new();
        for job in jobs {
            let done = job.wait();
            globals.extend(done.globals);
            answer.doubts += done.doubts;
            for (index, errors, found) in done.files {
                answer.type_errors[index].extend(errors);
                answer.found[index] = found;
            }
        }
        answer.globals = type_errors(&sort_and_deduplicate_diagnostics(globals));
        Ok(answer)
    }
}

/// What a unit gives.
struct UnitAnswer {
    /// For each file its index, its type errors, and what its rules found.
    files: Vec<(usize, Vec<Finding>, Vec<Finding>)>,
    /// The type errors with no file.
    globals: Vec<Diagnostic>,
    doubts: usize,
}

/// The work of a checker, on its thread. `all`: the files of all units.
fn run_unit(
    ctx: &Context,
    checker: usize,
    unit: Unit,
    semantic: bool,
    all: &FxHashSet<Node>,
) -> UnitAnswer {
    let check = |checker: &mut Checker| -> Vec<FileAnswer> {
        let files = unit.files.iter();
        let check = |(_, file, rules): &(usize, Node, Option<Arc<FileRules>>)| {
            run_file(ctx, checker, *file, semantic, rules.as_deref(), all)
        };
        files.map(check).collect()
    };
    let mut done = with_checker_at(checker, check);
    if semantic && options().get_emit_declarations() {
        for (answer, &(_, file, _)) in done.iter_mut().zip(&unit.files) {
            (answer.errors).extend(get_declaration_diagnostics_for_file(file));
        }
    }
    let globals = if semantic {
        with_checker_at(checker, |checker| checker.get_global_diagnostics())
    } else {
        Vec::new()
    };
    let doubts = done.iter().map(|answer| answer.doubts).sum();
    let finish = |(answer, (index, file, _)): (FileAnswer, (usize, Node, _))| {
        let mut errors = sort_and_deduplicate_diagnostics(answer.errors);
        errors.retain(|error| error.file == file);
        (index, type_errors(&errors), answer.found)
    };
    UnitAnswer {
        files: done.into_iter().zip(unit.files).map(finish).collect(),
        globals,
        doubts,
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

/// The work for a file, on its checker. `all`: the files of all checkers.
fn run_file(
    ctx: &Context,
    checker: &mut Checker,
    file: Node,
    semantic: bool,
    rules: Option<&FileRules>,
    all: &FxHashSet<Node>,
) -> FileAnswer {
    let mut answer = FileAnswer::default();
    // The checker does no work after that (`run` tells it).
    if ctx.err().is_some() {
        return answer;
    }
    if semantic {
        answer.errors = get_semantic_diagnostics_with_checker(ctx, checker, file);
    }
    let Some(rules) = rules else {
        return answer;
    };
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
