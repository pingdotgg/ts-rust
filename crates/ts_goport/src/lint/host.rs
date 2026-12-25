//! The programs of one request: loads on several threads, and one copy of each
//! file for all programs (`frontend/compiler/shared_loads.rs`).
//!
//! ```ignore
//! let host = Host::new(&library);
//! let loads = host.start(programs, Limits { at_once: 2, ahead: 8 });
//! while let Some(program) = loads.take() {     // any thread, in the order of `programs`
//!     let answer = program.run(|config| ..);   // the program is current in there
//!     drop(program);                           // or `release`: frees the program
//! }
//! ```
//!
//! - `start` returns at once. The programs load in the order of the list, `at_once`
//!   at the same time, while others are checked. `ahead` is the number of loaded
//!   programs that nobody took yet: at the limit no new load starts. Each `take`
//!   lets the next one start.
//! - **Each program has a thread of its own** (its *home*), because the frontend
//!   program and the checker pool belong to the thread that loaded it (`FRONTENDS`
//!   and `POOLS` in `program.rs`). A home that waits costs no CPU time. `run` sends a
//!   function to it and waits for its result, `send` does not wait. In there every
//!   function of `program.rs` works as in a process with one program:
//!   `get_program_diagnostics`, `make_checkers`, `send_type_checker_job_for_file`.
//!   The jobs of the checkers run on their own threads, so a unit of work is one
//!   checker: start it with `send`, and let its first job wait for a free CPU.
//! - `Program` is a handle that any thread can have. When it drops, its home releases
//!   the program and ends. The host keeps the files for the programs that load later.
//!   After the last load, or when the process has a lot of memory, a file goes with the
//!   last program that has it (`SharedLoads::release_unused`).
//! - A panic of a load comes out of `take`, and one of a function out of `run`.

use crate::execute::build::host::TscExtendedConfigCache;
use crate::frontend::prelude::*;
use crate::gostd::Context;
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
            workers: 8,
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

    fn compiler_host(&self, directory: &str) -> Rc<dyn CompilerHost> {
        let extended: Rc<dyn ExtendedConfigCache> = Rc::new(TscExtendedConfigCache::default());
        new_shared_compiler_host(directory, &self.library, Some(extended), &self.loads)
    }

    /// The host and the config of `input`. None: the tsconfig cannot be read.
    fn config_of(
        &self,
        input: &Input,
    ) -> Result<(Rc<dyn CompilerHost>, Rc<ParsedCommandLine>), String> {
        match input {
            Input::Config(name) => {
                let host = self.compiler_host(&get_directory_path(name));
                let parse_host = ConfigHost(&*host);
                let extended = TscExtendedConfigCache::default();
                let (config, _) = get_parsed_command_line_of_config_file(
                    name,
                    None,
                    None,
                    &parse_host,
                    Some(&extended),
                );
                let config = config.ok_or_else(|| format!("cannot read '{name}'"))?;
                Ok((host, Rc::new(config)))
            }
            Input::Files {
                directory,
                options,
                files,
            } => {
                let host = self.compiler_host(directory);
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
}

impl Host {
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
            host.loads.release_unused();
            crate::ast::free_dead_files();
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
