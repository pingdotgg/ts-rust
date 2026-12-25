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
    let work = Work {
        ctx: ctx.clone(),
        listed: listed_files(&sys.get_current_directory(), request).map_err(run_error)?,
        syntactic: request.report_syntactic,
        semantic: request.report_semantic,
        cpus: Cpus::new(available_cores()),
    };
    rulerunner::set_lint_process();
    answer(sys, work, out)
}

fn run_error(error: String) -> String {
    format!("error running linter: {error}")
}

/// `run` for the files of `work`.
fn answer(sys: &dyn System, work: Work, out: &mut dyn Write) -> Result<(), String> {
    let _span = Span::new(|| "the run".to_string());
    let found = {
        let _span = Span::new(|| "find the projects".to_string());
        let files = work.listed.keys().cloned().collect();
        find_projects(sys, &TscExtendedConfigCache::default(), files)
    };
    let run = Run {
        host: Host::new(&work.ctx, &sys.default_library_path()),
        directory: sys.get_current_directory(),
        work: Arc::new(work),
    };
    let mut unmatched = found.unmatched;
    let mut programs = Vec::new();
    let mut blocks: Vec<Option<Block>> = Vec::new();
    for project in found.projects {
        if project.config.errors.is_empty() && project.config.content_mappers().is_empty() {
            programs.push((blocks.len(), project));
            blocks.push(None);
        } else {
            let answer = without_program(project);
            blocks.push(Some(Box::new(|| answer)));
        }
    }
    // A program with a shadowed file tells late that no config has it. Else the
    // program without a config starts with the others.
    let all_found = programs.len() == blocks.len()
        && programs
            .iter()
            .all(|(_, project)| project.shadowed.is_empty());
    if all_found && !unmatched.is_empty() {
        let files = std::mem::take(&mut unmatched);
        programs.push((blocks.len(), Project::without_config(sys, files)));
        blocks.push(None);
    }
    loop {
        run.start(std::mem::take(&mut programs), &mut blocks);
        for block in std::mem::take(&mut blocks) {
            let answer = block.expect("each project has one")().map_err(run_error)?;
            // A cancelled check gives no error, and the answer is not complete.
            if let Some(reason) = run.work.ctx.err() {
                return Err(run_error(reason.to_string()));
            }
            let written = out.write_all(&answer.frames).and_then(|()| out.flush());
            written.map_err(|error| format!("cannot write the answer: {error}"))?;
            unmatched.extend(answer.unmatched);
        }
        if unmatched.is_empty() {
            return Ok(());
        }
        let files = std::mem::take(&mut unmatched);
        programs.push((0, Project::without_config(sys, files)));
        blocks.push(None);
    }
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
        // The run is not over before the largest program is.
        if projects.len() > 1 {
            let _span = Span::new(|| "the sizes".to_string());
            projects.sort_by_cached_key(|(_, one)| std::cmp::Reverse(size_of(&one.files)));
        }
        let input = |(_, project): &(usize, Project)| match &project.config_name {
            Some(name) => Input::Config(name.clone()),
            None => Input::Files {
                directory: self.directory.clone(),
                options: Arc::clone(project.config.compiler_options()),
                files: project.files.clone(),
            },
        };
        let limits = Limits {
            at_once: 1,
            ahead: 1,
            ..Limits::default()
        };
        let inputs = projects.iter().map(input).collect();
        let loads = self.host.start(inputs, limits);
        for (index, project) in projects {
            let arrival = self.work.cpus.wait_for_room();
            let load = || loads.take().expect("one for each project");
            blocks[index] = Some(match catch_unwind(AssertUnwindSafe(load)) {
                Ok(Ok(program)) => self.send(&program, project, arrival),
                Ok(Err(error)) => Box::new(|| Err(error)),
                Err(panic) => Box::new(|| resume_unwind(panic)),
            });
        }
    }

    /// Starts the work of `program`. The program goes with the end of it.
    fn send(&self, program: &Program, project: Project, arrival: Arrival) -> Block {
        let work = Arc::clone(&self.work);
        let (name, files, shadowed) = (project.config_name, project.files, project.shadowed);
        let answer = program.send(move |_| work.program(name.as_deref(), files, shadowed, arrival));
        Box::new(|| answer.wait())
    }
}

/// The bytes of `files`.
// PERF: this takes 10 ms for the 9,485 files of T3 Code. The number of files says that
// apps/web is larger than apps/server, whose check takes two times as long.
fn size_of(files: &[String]) -> u64 {
    let size = |file: &String| std::fs::metadata(file).map_or(0, |file| file.len());
    files.iter().map(size).sum()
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

/// The work of a checker.
#[derive(Default)]
struct Unit {
    files: Vec<UnitFile>,
    nodes: usize,
}

struct UnitFile {
    /// The index in the list of the files of all checkers.
    index: usize,
    file: Node,
    /// The rules that run.
    rules: Option<Arc<FileRules>>,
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
        let nodes_of = |file: Node| source_file_info(file).node_count;
        let nodes = files.iter().map(|&file| nodes_of(file)).sum();
        let count = set_checker_count(schedule::checker_count(nodes));
        let (starts, waits): (Vec<_>, Vec<_>) = (0..count).map(|_| schedule::unit()).unzip();
        set_checker_gate(Box::new(move |checker| schedule::wait(&waits[checker])));
        let mut units: Vec<Unit> = Vec::new();
        units.resize_with(count, Unit::default);
        for (index, (name, &file)) in names.iter().zip(&files).enumerate() {
            let rules = &self.listed[name].rules;
            let rules = (with_rules && !rules.is_empty).then(|| Arc::clone(rules));
            if rules.is_some() || self.semantic {
                let unit = &mut units[checker_index_for_file(file)];
                unit.nodes += nodes_of(file);
                unit.files.push(UnitFile { index, file, rules });
            }
        }
        let all: Arc<FxHashSet<Node>> = Arc::new(files.iter().copied().collect());
        let mut jobs = Vec::new();
        for (checker, (unit, start)) in units.into_iter().zip(starts).enumerate() {
            // The drop of `start` lets the thread end without a checker.
            if unit.files.is_empty() {
                continue;
            }
            self.cpus.add_unit(unit.nodes, start);
            let title = format!("{title}, checker {checker} of {count}");
            let (ctx, all, semantic) = (self.ctx.clone(), Arc::clone(&all), self.semantic);
            jobs.push(send_checker_thread_job(checker, move || {
                run_unit(&title, &ctx, checker, unit, semantic, &all)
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

/// Does the work of a checker, on its thread. `all`: the files of all checkers.
fn run_unit(
    title: &str,
    ctx: &Context,
    checker: usize,
    unit: Unit,
    semantic: bool,
    all: &FxHashSet<Node>,
) -> UnitAnswer {
    let mut done: Vec<FileAnswer> = with_checker_at(checker, |checker| {
        let run = |one: &UnitFile| {
            let rules = one.rules.as_deref();
            run_file(ctx, checker, one.file, semantic, rules, all)
        };
        unit.files.iter().map(run).collect()
    });
    let mut globals = Vec::new();
    if semantic && ctx.err().is_none() {
        if options().get_emit_declarations() {
            for (answer, one) in done.iter_mut().zip(&unit.files) {
                (answer.errors).extend(get_declaration_diagnostics_for_file(one.file));
            }
        }
        globals = with_checker_at(checker, |checker| checker.get_global_diagnostics());
    }
    schedule::trace_unit(|| {
        let (files, nodes) = (unit.files.len(), unit.nodes);
        format!("{title}, {files} files, {nodes} nodes")
    });
    let doubts = done.iter().map(|answer| answer.doubts).sum();
    let finish = |(answer, UnitFile { index, file, .. }): (FileAnswer, UnitFile)| {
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
        if rules.is_some() {
            checker.keep_checked_types();
        }
        answer.errors = get_semantic_diagnostics_with_checker(ctx, checker, file);
    }
    let Some(rules) = rules else {
        return answer;
    };
    // A cancelled checker answers no question.
    if ctx.err().is_some() {
        return answer;
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execute::tsc::new_os_system;
    use crate::gostd::context::{CancelFunc, background, with_cancel};
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// Projects with a file `<project>/a.ts` each, and one with no project. Each file
    /// has a type error.
    fn write_files(name: &str, projects: &[&str]) -> (PathBuf, Vec<String>) {
        let dir = std::env::temp_dir().join(format!("lint_run_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut files = Vec::new();
        for project in projects {
            let folder = dir.join(project);
            std::fs::create_dir_all(&folder).unwrap();
            let config = r#"{"compilerOptions":{"types":[],"strict":true}}"#;
            std::fs::write(folder.join("tsconfig.json"), config).unwrap();
            files.push(folder.join("a.ts"));
        }
        files.push(dir.join("alone.ts"));
        for (i, file) in files.iter().enumerate() {
            // The largest one is in the middle of the answer.
            let more = "// more\n".repeat(if i == 1 { 1000 } else { i });
            std::fs::write(file, format!("export const a: string = 1;\n{more}")).unwrap();
        }
        let names = files
            .iter()
            .map(|file| normalize_slashes(&file.to_string_lossy()));
        (dir, names.collect())
    }

    fn work(ctx: &Context, cpus: usize, files: &[String], rule: &'static TypedRule) -> Work {
        let rules = Arc::new(FileRules {
            effect: Vec::new(),
            typed: RuleSet::new(&[rule]),
            is_empty: false,
        });
        let file = |name: &String| {
            let (paths, rules) = (vec![name.clone()], Arc::clone(&rules));
            (name.clone(), ListedFile { paths, rules })
        };
        Work {
            ctx: ctx.clone(),
            listed: files.iter().map(file).collect(),
            syntactic: true,
            semantic: true,
            cpus: Cpus::new(cpus),
        }
    }

    /// The files of the frames, in their order.
    fn files_of(frames: &[u8], files: &[String]) -> Vec<usize> {
        let text = String::from_utf8_lossy(frames);
        let paths = text.split("\"file_path\":\"").skip(1);
        let index = |path: &str| {
            let is_file = |file: &String| path.starts_with(&format!("{file}\""));
            files.iter().position(is_file).expect("a file")
        };
        paths.map(index).collect()
    }

    static NUMBERS: TypedRule = TypedRule {
        name: "numbers",
        kinds: &[SyntaxKind::NumericLiteral],
        start: None,
        check: |ctx, node| {
            let t = ctx.type_at(node);
            let text = ctx.checker.type_to_string_exported(t);
            ctx.report(ctx.trim(node), "number", text);
        },
    };

    #[test]
    fn the_answer_is_the_same_with_each_number_of_cpus() {
        let (dir, files) = write_files("cpus", &["b", "c", "d", "e", "f", "g"]);
        let sys = new_os_system().unwrap();
        let answer = |cpus: usize| {
            let mut out = Vec::new();
            answer(&sys, work(&background(), cpus, &files, &NUMBERS), &mut out).unwrap();
            out
        };
        let first = answer(1);
        // For each file its type error and its finding. The one with no project is last.
        let expected: Vec<usize> = (0..files.len()).flat_map(|i| [i, i]).collect();
        assert_eq!(files_of(&first, &files), expected);
        for cpus in [1, 2, 3, 8, 8, 8] {
            assert!(answer(cpus) == first, "{cpus} CPUs");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The panic comes out where the answer of the program would be, after the answers
    /// of the programs before it.
    #[test]
    fn a_panic_of_one_program_ends_the_run() {
        static PANICS: TypedRule = TypedRule {
            name: "panics",
            kinds: &[SyntaxKind::NumericLiteral],
            start: None,
            check: |ctx, _| {
                let is_c = source_file(ctx.file).file_name().ends_with("/c/a.ts");
                assert!(!is_c, "a rule has failed");
            },
        };
        let (dir, files) = write_files("panic", &["a", "b", "c", "d"]);
        let sys = new_os_system().unwrap();
        for cpus in [1, 4] {
            let mut out = Vec::new();
            let run = || answer(&sys, work(&background(), cpus, &files, &PANICS), &mut out);
            let panic = catch_unwind(AssertUnwindSafe(run)).expect_err("a panic");
            assert_eq!(panic.downcast_ref(), Some(&"a rule has failed"));
            assert_eq!(files_of(&out, &files), [0, 1]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The checks after the cancel say nothing, so there is no good end.
    #[test]
    fn a_cancelled_run_is_an_error() {
        static CANCEL: Mutex<Option<CancelFunc>> = Mutex::new(None);
        static CANCELS: TypedRule = TypedRule {
            name: "cancels",
            kinds: &[SyntaxKind::NumericLiteral],
            start: None,
            check: |_, _| CANCEL.lock().unwrap().as_ref().expect("it is set")(),
        };
        let (dir, files) = write_files("cancel", &["a", "b", "c"]);
        let sys = new_os_system().unwrap();
        for cpus in [1, 4] {
            let (ctx, cancel) = with_cancel(&background());
            *CANCEL.lock().unwrap() = Some(cancel);
            let answer = answer(&sys, work(&ctx, cpus, &files, &CANCELS), &mut Vec::new());
            let error = answer.unwrap_err();
            assert!(error.contains("context canceled"), "{error}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A program that does not load is an error in its place, and the others go on.
    #[test]
    fn a_program_that_does_not_load() {
        let (dir, files) = write_files("load", &["a"]);
        let sys = new_os_system().unwrap();
        let run = Run {
            host: Host::new(&background(), &sys.default_library_path()),
            directory: normalize_slashes(&dir.to_string_lossy()),
            work: Arc::new(work(&background(), 2, &files, &NUMBERS)),
        };
        let project = |config: Option<&str>| {
            let mut project = Project::without_config(&sys, files[1..].to_vec());
            project.config_name = config.map(|name| format!("{}/{name}", run.directory));
            project
        };
        let mut blocks = vec![None, None];
        let projects = vec![(0, project(Some("gone.json"))), (1, project(None))];
        run.start(projects, &mut blocks);
        let mut ends = blocks.into_iter().map(|block| block.unwrap()());
        let error = ends.next().unwrap().err().unwrap();
        assert!(error.contains("gone.json"), "{error}");
        let frames = ends.next().unwrap().unwrap().frames;
        assert_eq!(files_of(&frames, &files), [1, 1]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
