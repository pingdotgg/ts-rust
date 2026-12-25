//! The programs of one request: their loads on several threads, and one copy of each
//! file for all of them (`frontend/compiler/shared_loads.rs`).
//!
//! ```ignore
//! let host = Host::new(ctx, &sys.default_library_path());
//! let loads = host.start(inputs, Limits::default());
//! // On any thread, in the order of `inputs`:
//! while let Some(program) = loads.take() {
//!     let program = program?;
//!     let answer = program.run(|config| check(config)); // the program is current in there
//!     drop(program);                                    // releases the program
//! }
//! ```
//!
//! - `Host::start` returns at once. The programs load in the order of the list while
//!   others are checked, as far as the `Limits` allow. Each `take` lets the next one
//!   start.
//! - **Each program has a thread of its own**, its *home*: the frontend program and the
//!   checker pool belong to the thread that loaded it (`FRONTENDS` and `POOLS` in
//!   `program.rs`). `Program::run` sends a function to it and waits, `send` does not
//!   wait. In there, all of `program.rs` works as in a process with one program. A home
//!   with no function costs no CPU time.
//! - A unit of work is one checker of one program. `set_checker_count` chooses how many
//!   the program has, before the first use of them. The jobs of
//!   `send_type_checker_job_for_file` run on the threads of the checkers, so a schedule
//!   can hold a checker back with a first job that waits. `end_checker` frees a
//!   checker behind its last job, while the others go on. Ask for the global errors
//!   (`get_global_diagnostics`) before it.
//! - A `Program` is a handle that each thread can have. When it drops, its home releases
//!   the program. At the end of the process `std::mem::forget` saves that work.
//! - **Nothing of a program may leave `run`**: a `Node`, a `TypeId` or a `Diagnostic` is a
//!   place in memory that goes with the program. Give texts and numbers.
//! - The host holds each file until the last program is loaded. Then a file goes with the
//!   last program that has it. A second `start` still finds the files of the living
//!   programs, and parses the others again.
//! - A panic in a load comes out of `take`, and one in a function out of `run`.

use crate::execute::build::host::TscExtendedConfigCache;
use crate::frontend::prelude::*;
use crate::gostd::Context;
use crate::lint::schedule::Span;
use crate::switch::OfThreads;
use goport_cell::channel;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// The root files and the options of a program.
#[derive(Clone)]
pub enum Input {
    /// Of a tsconfig.
    Config(String),
    /// Of files that have no tsconfig. `directory` is its current directory.
    Files {
        directory: String,
        options: Arc<CompilerOptions>,
        files: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The loads that run at the same time.
    pub at_once: usize,
    /// The programs that load or that nobody took.
    pub ahead: usize,
    /// The threads of a load that parse, beside its home. With 0 the home parses.
    pub workers: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            at_once: 2,
            ahead: 4,
            workers: prefetch_worker_count(),
        }
    }
}

/// What the programs of a request share.
#[derive(Clone)]
pub struct Host {
    ctx: Context,
    library: Arc<str>,
    loads: OfThreads<SharedLoads>,
}

impl Host {
    /// `library`: the directory of the lib files (`System::default_library_path`).
    #[must_use]
    pub fn new(ctx: &Context, library: &str) -> Self {
        Host {
            ctx: ctx.clone(),
            library: Arc::from(library),
            loads: SharedLoads::new(),
        }
    }

    /// Starts to load `programs`, in their order.
    #[must_use]
    pub fn start(&self, programs: Vec<Input>, limits: Limits) -> Loads {
        let shared = Arc::new(Shared {
            host: self.clone(),
            limits,
            state: Mutex::new(State {
                loaded: (0..programs.len()).map(|_| None).collect(),
                waiting: programs.into_iter().enumerate().collect(),
                next: 0,
                loading: 0,
                ahead: 0,
            }),
            changed: Condvar::new(),
        });
        shared.start_next();
        Loads(shared)
    }

    /// The host and the config of `input`. The error: the tsconfig cannot be read.
    fn config_of(
        &self,
        input: &Input,
    ) -> Result<(Rc<dyn CompilerHost>, Rc<ParsedCommandLine>), String> {
        // PERF: a config takes less than 1 ms, so each program reads those that its
        // config extends.
        let extended = Rc::new(TscExtendedConfigCache::default());
        let new_host = |directory: &str| {
            let extended = Rc::clone(&extended) as Rc<dyn ExtendedConfigCache>;
            new_shared_compiler_host(directory, &self.library, Some(extended), &self.loads)
        };
        match input {
            Input::Config(name) => {
                let host = new_host(&get_directory_path(name));
                let parse_host = ConfigHost(&*host);
                let (config, _) = get_parsed_command_line_of_config_file(
                    name,
                    None,
                    None,
                    &parse_host,
                    Some(&*extended),
                );
                let config = config.ok_or_else(|| format!("cannot read '{name}'"))?;
                Ok((host, Rc::new(config)))
            }
            Input::Files {
                directory,
                options,
                files,
            } => {
                let host = new_host(directory);
                let paths = ComparePathsOptions {
                    use_case_sensitive_file_names: host.fs().use_case_sensitive_file_names(),
                    current_directory: directory.clone(),
                };
                let config =
                    new_parsed_command_line(Arc::clone(options), files.clone(), None, paths);
                Ok((host, Rc::new(config)))
            }
        }
    }

    fn frontend(
        &self,
        host: Rc<dyn CompilerHost>,
        config: &Rc<ParsedCommandLine>,
        input: &Input,
    ) -> Result<Rc<NewProgram>, String> {
        let options = ProgramOptions {
            host,
            config: Rc::clone(config),
            // No build has to run before the lint.
            use_source_of_project_reference: matches!(input, Input::Config(_)),
            single_threaded: Tristate::Unknown,
            typings_location: String::new(),
            project_name: String::new(),
            create_module_resolver: None,
            skip_module_resolution: false,
        };
        // The frontend parses with no current program.
        let _scope = enter_program(None);
        let program = new_program_with_context(&self.ctx, options);
        program.map(Rc::new).map_err(|error| error.to_string())
    }
}

struct ConfigHost<'a>(&'a dyn CompilerHost);

impl ParseConfigHost for ConfigHost<'_> {
    fn fs(&self) -> Rc<dyn Fs> {
        self.0.fs()
    }

    fn get_current_directory(&self) -> String {
        self.0.get_current_directory()
    }
}

/// The loads of `Host::start`. When it drops, no new load starts.
pub struct Loads(Arc<Shared>);

struct Shared {
    host: Host,
    limits: Limits,
    state: Mutex<State>,
    changed: Condvar,
}

type Loaded = std::thread::Result<Result<Program, String>>;

struct State {
    /// The programs whose load has not started.
    waiting: VecDeque<(usize, Input)>,
    /// The ended loads that nobody took, by the index of the program.
    loaded: Vec<Option<Loaded>>,
    /// The index of the next `take`.
    next: usize,
    loading: usize,
    /// The number of `loaded` programs.
    ahead: usize,
}

impl Loads {
    /// The next program, in the order of the list. Waits until it is loaded. `None`:
    /// there are no more. The error: the program cannot be loaded.
    pub fn take(&self) -> Option<Result<Program, String>> {
        let mut state = self.0.lock();
        let index = state.next;
        if index == state.loaded.len() {
            return None;
        }
        state.next += 1;
        let loaded = loop {
            if let Some(loaded) = state.loaded[index].take() {
                break loaded;
            }
            state = (self.0.changed.wait(state)).unwrap_or_else(PoisonError::into_inner);
        };
        state.ahead -= 1;
        drop(state);
        self.0.start_next();
        Some(loaded.unwrap_or_else(|payload| std::panic::resume_unwind(payload)))
    }
}

impl Drop for Loads {
    fn drop(&mut self) {
        let waiting = std::mem::take(&mut self.0.lock().waiting);
        if !waiting.is_empty() {
            self.0.host.loads.end();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the loads that the limits allow.
    fn start_next(self: &Arc<Self>) {
        let mut state = self.lock();
        while state.loading < self.limits.at_once.max(1)
            && state.loading + state.ahead < self.limits.ahead.max(1)
            && let Some((index, input)) = state.waiting.pop_front()
        {
            state.loading += 1;
            let shared = Arc::clone(self);
            crate::core::GoThread::new()
                .name("lint-program".to_string())
                .stack_size(crate::gostd::stack::max_stack_size())
                .spawn(move || shared.be_home(index, &input));
        }
    }

    /// The thread of one program.
    fn be_home(self: Arc<Self>, index: usize, input: &Input) {
        let (sender, jobs) = channel::channel::<Job>();
        let load = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _span = Span::new(|| match input {
                Input::Config(name) => format!("{name} load"),
                Input::Files { .. } => "no config load".to_string(),
            });
            let (host, config) = self.host.config_of(input)?;
            let load = || self.host.frontend(host, &config, input);
            let frontend = with_parse_workers(self.limits.workers, load)?;
            let program = new_program_version(&frontend, None);
            program.set_run_context(&self.host.ctx);
            {
                let _scope = enter_program(Some(program));
                bind_all();
            }
            Ok((program, config))
        }));
        let (loaded, program) = match load {
            Ok(Ok(program)) => (
                Ok(Ok(Program {
                    index,
                    jobs: sender,
                })),
                Some(program),
            ),
            Ok(Err(error)) => (Ok(Err(error)), None),
            Err(payload) => (Err(payload), None),
        };
        {
            let mut state = self.lock();
            state.loading -= 1;
            state.ahead += 1;
            state.loaded[index] = Some(loaded);
            let is_last = state.loading == 0 && state.waiting.is_empty();
            drop(state);
            self.changed.notify_all();
            if is_last {
                self.host.loads.end();
            }
            self.start_next();
        }
        let host = self.host.clone();
        drop(self);
        if let Some((program, config)) = program {
            {
                let _scope = enter_program(Some(program));
                while let Ok(job) = jobs.recv() {
                    job(&config);
                }
            }
            drop(config);
            release_program(program);
            host.loads.after_release();
        }
    }
}

type Job = Box<dyn FnOnce(&Rc<ParsedCommandLine>) + Send>;

/// A loaded program. Its files are bound.
pub struct Program {
    /// Its index in the list of `Host::start`.
    pub index: usize,
    jobs: channel::Sender<Job>,
}

/// The result of a function that runs on the thread of a program.
pub struct Answer<R>(channel::Receiver<std::thread::Result<R>>);

impl<R> Answer<R> {
    /// Waits for the end of the function.
    ///
    /// # Panics
    ///
    /// When the function did.
    pub fn wait(self) -> R {
        let answer = self.0.recv().expect("the thread of the program runs");
        answer.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
    }
}

impl Program {
    /// Runs `f` on the thread of the program, after those that were sent before. The
    /// program is current there.
    pub fn send<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<ParsedCommandLine>) -> R + Send + 'static,
    ) -> Answer<R> {
        let (sender, receiver) = channel::channel();
        let job: Job = Box::new(move |config| {
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(config)));
            let _ = sender.send(answer);
        });
        let sent = self.jobs.send(job);
        assert!(sent.is_ok(), "the thread of the program runs");
        Answer(receiver)
    }

    /// `send`, and waits for the end of `f`.
    pub fn run<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<ParsedCommandLine>) -> R + Send + 'static,
    ) -> R {
        self.send(f).wait()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{FileVersionProbe, file_version_probe};
    use std::path::PathBuf;

    /// Writes `files` to a new directory and gives a host.
    fn project(name: &str, files: &[(&str, &str)]) -> (PathBuf, Host) {
        let dir = std::env::temp_dir().join(format!("lint_host_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, text) in files {
            let file = dir.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let host = Host::new(&crate::gostd::context::background(), &lib_path());
        (dir, host)
    }

    fn configs(dir: &std::path::Path, names: &[&str]) -> Vec<Input> {
        let name = |name: &&str| normalize_slashes(&dir.join(name).to_string_lossy());
        names.iter().map(|n| Input::Config(name(n))).collect()
    }

    fn take_all(loads: &Loads) -> Vec<Program> {
        std::iter::from_fn(|| loads.take())
            .map(Result::unwrap)
            .collect()
    }

    /// The id of each file of the program with one of `names` at its end.
    fn file_ids(program: &Program, names: &'static [&'static str]) -> Vec<usize> {
        program.run(|_| {
            let file = |name: &&str| {
                let files = source_files();
                let mut files = files
                    .iter()
                    .filter(|&&f| source_file(f).path().ends_with(name));
                files.next().expect(name).file_index()
            };
            names.iter().map(file).collect()
        })
    }

    fn errors(program: &Program) -> Vec<String> {
        program.run(|_| {
            let files = source_files();
            let errors = files
                .iter()
                .flat_map(|&file| get_semantic_diagnostics(file));
            errors.map(|error| format_diagnostic(&error)).collect()
        })
    }

    const LIB: &str =
        r#""noLib":true,"types":[],"noEmit":true,"moduleResolution":"bundler","module":"esnext""#;
    const GLOBALS: &str = "interface Array<T> {}\ninterface Boolean {}\ninterface CallableFunction {}\n\
        interface Function {}\ninterface IArguments {}\ninterface NewableFunction {}\n\
        interface Number {}\ninterface Object {}\ninterface RegExp {}\ninterface String {}\n";

    /// `kinds.ts` reads the module indicator options, the two others do not.
    #[test]
    fn programs_have_the_same_files_when_their_options_give_the_same_parse() {
        let config = |more: &str| {
            format!(
                r#"{{"compilerOptions":{{{LIB}{more}}},"files":["globals.d.ts","shared.ts","script.ts","broken.ts"]}}"#
            )
        };
        let files = [
            ("globals.d.ts", GLOBALS),
            ("shared.ts", "export const shared: string = 1;\n"),
            ("script.ts", "const script = 1;\n"),
            ("broken.ts", "export const broken = (1;\n"),
            ("a.json", &config("")),
            ("b.json", &config(r#","strict":true"#)),
            ("c.json", &config(r#","moduleDetection":"force""#)),
        ];
        let (dir, host) = project("same", &files);
        let loads = host.start(
            configs(&dir, &["a.json", "b.json", "c.json"]),
            Limits::default(),
        );
        let programs = take_all(&loads);
        let ids = |i: usize| file_ids(&programs[i], &["/globals.d.ts", "/shared.ts", "/script.ts"]);
        let (a, b, c) = (ids(0), ids(1), ids(2));
        assert_eq!(a, b);
        assert_eq!(a[..2], c[..2]);
        assert_ne!(a[2], c[2], "a script and a module");
        for program in &programs {
            let errors = errors(program);
            assert!(
                errors.len() == 1 && errors[0].contains("TS2322"),
                "{errors:?}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A program that is checked does not stop the next load, also when its thread
    /// has work.
    #[test]
    fn a_program_loads_while_another_one_works() {
        let config = format!(r#"{{"compilerOptions":{{{LIB}}},"files":["globals.d.ts"]}}"#);
        let (dir, host) = project("while", &[("globals.d.ts", GLOBALS), ("a.json", &config)]);
        let limits = Limits {
            at_once: 1,
            ahead: 1,
            workers: 0,
        };
        let loads = host.start(configs(&dir, &["a.json", "a.json", "a.json"]), limits);
        let first = loads.take().unwrap().unwrap();
        let (go, wait) = channel::channel::<()>();
        let works = first.send(move |_| wait.recv().is_ok());
        let others = take_all(&loads);
        assert_eq!((first.index, others[0].index, others[1].index), (0, 1, 2));
        assert!(errors(&others[1]).is_empty());
        go.send(()).unwrap();
        assert!(works.wait());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The two programs find `lib` in another place. The third one has the options of
    /// the first one.
    #[test]
    fn a_resolution_is_only_for_programs_with_the_same_options() {
        let config = |more: &str, file: &str| {
            format!(r#"{{"compilerOptions":{{{LIB}{more}}},"files":["globals.d.ts","{file}"]}}"#)
        };
        let paths = r#","paths":{"lib":["./other.ts"]}"#;
        let files = [
            ("globals.d.ts", GLOBALS),
            (
                "a.ts",
                "import { lib } from \"lib\";\nexport const a: 0 = lib;\n",
            ),
            (
                "b.ts",
                "import { lib } from \"lib\";\nexport const b: 0 = lib;\n",
            ),
            ("other.ts", "export const lib = 2;\n"),
            ("node_modules/lib/index.ts", "export const lib = 1;\n"),
            ("node_modules/lib/import.ts", "export const lib = 3;\n"),
            (
                "node_modules/lib/package.json",
                r#"{"name":"lib","exports":{"mine":"./import.ts","default":"./index.ts"}}"#,
            ),
            ("a.json", &config("", "a.ts")),
            ("b.json", &config(paths, "a.ts")),
            ("c.json", &config(r#","strict":true"#, "b.ts")),
            ("d.json", &config(r#","customConditions":["mine"]"#, "a.ts")),
        ];
        for workers in [0, 4] {
            let (dir, host) = project(&format!("resolution{workers}"), &files);
            let limits = Limits {
                workers,
                ..Limits::default()
            };
            let names = ["a.json", "b.json", "c.json", "d.json"];
            let loads = host.start(configs(&dir, &names), limits);
            let found: Vec<_> = take_all(&loads).iter().map(errors).collect();
            for (errors, number) in found.iter().zip(["1", "2", "1", "3"]) {
                let text = format!("Type '{number}' is not assignable to type '0'");
                assert!(errors.len() == 1 && errors[0].contains(&text), "{found:?}");
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// The number in the text of a private name is Go's id of the class. It must not
    /// depend on the other programs.
    #[test]
    fn the_text_of_an_error_is_the_same_in_each_program() {
        let config = |files: &str| {
            format!(r#"{{"compilerOptions":{{{LIB}}},"files":["globals.d.ts",{files}]}}"#)
        };
        let class = |name: &str| {
            format!(
                "export class {name} {{ static readonly #d: unique symbol; \
                 static t() {{ const n: number = {name}.#d; }} }}\n"
            )
        };
        let files = [
            ("globals.d.ts", GLOBALS),
            ("a.ts", &class("A")),
            ("b.ts", &class("B")),
            ("a.json", &config(r#""a.ts","b.ts""#)),
            ("b.json", &config(r#""b.ts","a.ts""#)),
        ];
        let (dir, host) = project("private", &files);
        let loads = host.start(configs(&dir, &["b.json", "a.json"]), Limits::default());
        let found: Vec<_> = take_all(&loads).iter().map(errors).collect();
        for (errors, names) in found.iter().zip([["B", "A"], ["A", "B"]]) {
            for (i, name) in names.iter().enumerate() {
                let text = format!(".{name}[\"\\uFFFD#{}@#d\"]", i + 1);
                assert!(errors.iter().any(|e| e.contains(&text)), "{found:?}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_goes_with_the_last_program_that_has_it() {
        let config = |files: &str| format!(r#"{{"compilerOptions":{{{LIB}}},"files":[{files}]}}"#);
        let files = [
            ("globals.d.ts", GLOBALS),
            ("a.ts", "export const a = 1;\n"),
            ("a.json", &config(r#""globals.d.ts","a.ts""#)),
            ("b.json", &config(r#""globals.d.ts""#)),
        ];
        let (dir, host) = project("last", &files);
        let loads = host.start(configs(&dir, &["a.json", "b.json"]), Limits::default());
        let mut programs = take_all(&loads);
        let probes: Vec<FileVersionProbe> = programs[0].run(|_| {
            let probes = source_files()
                .into_iter()
                .map(|file| file_version_probe(file).expect("it is freeable"));
            probes.collect()
        });
        let is_freed = || probes.iter().map(FileVersionProbe::is_freed).collect();
        let ends_with = |expected: Vec<bool>| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let now: Vec<bool> = is_freed();
                if now == expected {
                    return;
                }
                assert!(std::time::Instant::now() < end, "{now:?}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let second = programs.pop();
        ends_with(vec![false, false]);
        drop(programs);
        // The files of the program are globals.d.ts and a.ts.
        ends_with(vec![false, true]);
        drop(second);
        ends_with(vec![true, true]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_checker_goes_before_its_program() {
        let config = format!(
            r#"{{"compilerOptions":{{{LIB}}},"files":["globals.d.ts","a.ts","b.ts","c.ts"]}}"#
        );
        let text = "export const n: string = 1;\n";
        let files = [
            ("globals.d.ts", GLOBALS),
            ("a.ts", text),
            ("b.ts", text),
            ("c.ts", text),
            ("a.json", &config),
        ];
        let (dir, host) = project("checker", &files);
        let loads = host.start(configs(&dir, &["a.json"]), Limits::default());
        let program = loads.take().unwrap().unwrap();
        let (checkers, found) = program.run(|_| {
            set_checker_count(3);
            let checkers = for_each_checker_parallel(|index, _| index).len();
            let count = |file: Node| {
                send_type_checker_job_for_file(file, move |checker| {
                    let ctx = crate::gostd::context::background();
                    get_semantic_diagnostics_with_checker(&ctx, checker, file).len()
                })
            };
            let jobs: Vec<_> = source_files().into_iter().map(count).collect();
            (0..checkers).for_each(end_checker);
            let found: usize = jobs.into_iter().map(CheckerJob::wait).sum();
            (checkers, found)
        });
        assert_eq!((checkers, found), (3, 3));
        drop(program);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An error and a panic of one program are not those of the next one.
    #[test]
    fn an_error_and_a_panic_go_to_the_caller() {
        let config = format!(r#"{{"compilerOptions":{{{LIB}}},"files":["globals.d.ts"]}}"#);
        let (dir, host) = project("error", &[("globals.d.ts", GLOBALS), ("a.json", &config)]);
        let loads = host.start(configs(&dir, &["none.json", "a.json"]), Limits::default());
        let error = loads.take().unwrap().err().expect("there is no such file");
        assert!(error.contains("none.json"), "{error}");
        let program = loads.take().unwrap().unwrap();
        let answer = program.send::<()>(|_| panic!("a test"));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answer.wait()));
        assert!(caught.is_err());
        assert!(errors(&program).is_empty());
        assert!(loads.take().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_without_a_config_are_a_program() {
        let (dir, host) = project(
            "files",
            &[
                (
                    "a.ts",
                    "import { b } from './b';\nexport const a: string = b;\n",
                ),
                ("b.ts", "export const b = 1;\n"),
            ],
        );
        let directory = normalize_slashes(&dir.to_string_lossy());
        let input = Input::Files {
            options: Arc::new(CompilerOptions {
                no_lib: Tristate::True,
                ..CompilerOptions::default()
            }),
            files: vec![format!("{directory}/a.ts")],
            directory,
        };
        let program = host.start(vec![input], Limits::default()).take();
        let errors = errors(&program.unwrap().unwrap());
        assert!(
            errors.len() == 1 && errors[0].contains("TS2322"),
            "{errors:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
