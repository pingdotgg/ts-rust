//! Go: execute/build/orchestrator.go, and `tscBuildCompilation` of
//! execute/tsc.go:90 (the `tsc -b` entry).
//!
//! The watch part (`Watch`, `updateWatch`, `resetCaches`,
//! `checkTasksForEventChanges`, `computeDesiredWatches`, `DoCycle`) is in
//! orchestrator_watch.rs.
//!
//! PORT: concurrency. Go runs `buildOrCleanProject` for the tasks of the
//! build order (`order`, or the part of it that an API build asks for,
//! ts#64158) on up to `numRoutines` goroutines (`rangeTasks`); each
//! goroutine takes the next task of the schedule order, waits for its
//! upstream tasks, builds, and closes the task's `built` channel. The
//! schedule order is the build order stably sorted by dependency depth
//! (`scheduleOrder` of the graph, or `computeScheduleOrder` of the part
//! that an API build asks for, ts#64615). One more goroutine reports the
//! tasks in build order, each when it is built (ts#64220). Tasks here are
//! `Rc<RefCell<BuildTask>>` on this thread, which makes, emits and releases
//! the program of every task (see build_task.rs). `build_all_tasks` keeps
//! the Go schedule: at most `numRoutines` tasks are taken and not yet
//! built, tasks are taken in schedule order, and they report in build
//! order.
//! A taken task starts when its upstream tasks are done, and a task that
//! compiles makes its program at once (`build_project_start`) and starts
//! its check on the program's checker threads, so the checkers of the
//! started tasks work at the same time, as the Go goroutines do. Each
//! checker emits when its check ends (a task that checks nothing, as with
//! cached semantic diagnostics, `noCheck` or a syntax error, emits at
//! once), and the emit keeps its writes in
//! memory. The started tasks write their outputs one at a time
//! (`build_project_finish`), in the order their check and emit end, as each
//! Go builder writes when its own task ends. PORT (determinism): when tasks
//! can see each other's writes (shared_outputs.rs), all tasks finish in
//! schedule order instead. Tasks start before a started task writes, so a task
//! that runs beside others in Go reads the file system before they write
//! their outputs. Every task uses `o.host` and its caches (parsed `.d.ts` and
//! `.json` files, configs, the cached file system, the mtimes), as in Go.
//! Outside tests each program is released when its task is built, as Go
//! drops it there; in tests when its task reports. Its checker threads
//! free it in the background. Where Go does task work on its goroutines
//! that needs no task state, threads do it ahead of this thread: the file
//! name match of each config, and the build info read, its check parts
//! and the source mtimes of each task (config_prefetch.rs,
//! `BuildInfoPrefetch`).
//!
//! PORT: the task keeps its project statistics (see build_task.rs), and
//! `report_task` adds them to the aggregate `--diagnostics` and
//! `--extendedDiagnostics` statistics.
//!
//! PORT: testing. `opts.testing` is `None` outside tests. A test compiles
//! each started task to the end at once, in schedule order, so the one test
//! file system and clock see one ordered sequence (see `build_all_tasks`).

use crate::contentmapper;
use crate::execute::build::build_task::*;
use crate::execute::build::command_line::ParsedBuildCommandLine;
use crate::execute::build::config_prefetch::{
    BuildInfoRead, BuildInfoResult, BuildInfoSlot, PrefetchPool,
};
use crate::execute::build::host::BuildHost;
use crate::execute::build::shared_outputs::{PathKeys, outputs_overlap};
use crate::execute::incremental::build_info::{BuildInfo, resolve_build_info_file_name};
use crate::execute::incremental::incremental::new_build_info_reader;
use crate::execute::tsc::compile::{
    CommandLineResult, ExitStatus, System, Watcher, Writer, new_content_mapper_host, write_str,
};
use crate::execute::tsc::diagnostics::{
    DiagnosticReporter, DiagnosticsReporter, create_builder_status_reporter,
    create_diagnostic_reporter, create_report_error_summary, create_watch_status_reporter,
};
use crate::execute::tsc::statistics::Statistics;
use crate::execute::watchmanager::{WatchManager, new_watch_manager};
use crate::frontend::prelude::*;
use crate::gostd::Context;
use crate::switch::{OfThreads, THREADS, Threads};
// PORT: testing
use crate::execute::tsc::compile::CommandLineTesting;
use std::sync::{Arc, PoisonError};
use std::time::SystemTime;

// Go: build/orchestrator.go:27 Options
pub struct Options {
    pub sys: Rc<dyn System>,
    pub command: Rc<ParsedBuildCommandLine>,
    // PORT: testing. `None` outside tests.
    pub testing: Option<Rc<dyn CommandLineTesting>>,
}

// Go: build/orchestrator.go:32 OrchestratorResult (ts#64158)
// PORT: Go `FilesToDelete` is nil until a task adds a file, so an empty
// `Vec` is the Go nil.
#[derive(Default)]
pub struct OrchestratorResult {
    pub result: CommandLineResult,
    pub errors: Vec<Diagnostic>,
    pub statistics: Statistics,
    pub files_to_delete: Vec<String>,
}

impl OrchestratorResult {
    /// Go `&OrchestratorResult{Result: tsc.CommandLineResult{Status: status}}`.
    fn with_status(status: ExitStatus) -> Self {
        OrchestratorResult {
            result: CommandLineResult {
                status,
                watcher: None,
            },
            ..OrchestratorResult::default()
        }
    }

    // Go: build/orchestrator.go:39 (*OrchestratorResult).report
    fn report(&mut self, o: &Orchestrator) {
        self.report_with_files_to_delete(o, true);
    }

    // Go: build/orchestrator.go:43 (*OrchestratorResult).reportWithFilesToDelete (ts#64158)
    fn report_with_files_to_delete(&mut self, o: &Orchestrator, report_files_to_delete: bool) {
        if o.watches() {
            let message = if self.errors.len() == 1 {
                diag::Found_1_error_Watching_for_file_changes
            } else {
                diag::Found_0_errors_Watching_for_file_changes
            };
            (o.watch_status_reporter
                .as_ref()
                .expect("watch status reporter"))(&new_compiler_diagnostic(
                message,
                args![self.errors.len()],
            ));
        } else {
            (o.error_summary_reporter
                .as_ref()
                .expect("error summary reporter"))(&self.errors);
        }
        if report_files_to_delete && !self.files_to_delete.is_empty() {
            (o.create_builder_status_reporter(o.opts.sys.writer()))(&new_compiler_diagnostic(
                diag::A_non_dry_build_would_delete_the_following_files_Colon_0,
                args![
                    self.files_to_delete
                        .iter()
                        .map(|f| format!("\r\n * {f}"))
                        .collect::<String>()
                ],
            ));
        }
        if !o.opts.command.compiler_options.diagnostics.is_true()
            && !o
                .opts
                .command
                .compiler_options
                .extended_diagnostics
                .is_true()
        {
            return;
        }
        self.statistics.set_total_time(o.opts.sys.since_start());
        self.statistics
            .report_to(&o.opts.sys.writer(), o.opts.testing.clone());
    }
}

// Go: build/orchestrator.go:66 Orchestrator
// PORT: Go `*SyncMap` of tasks is a plain map; tasks are
// `Rc<RefCell<BuildTask>>`. Go `wm *watchmanager.WatchManager` is
// `Rc<RefCell<WatchManager>>`, so the watch loop can run while `DoCycle`
// borrows the orchestrator (see orchestrator_watch.rs).
pub struct Orchestrator {
    pub(crate) opts: Options,
    pub(crate) compare_paths_options: ComparePathsOptions,
    pub(crate) host: Rc<BuildHost>,

    // contentMapperHost transforms content-mapped files; it is created once per build session (when
    // enabled) and shared across all projects so mapper processes are consolidated. It closes itself when
    // the session context is cancelled (see contentmapper.New).
    // PORT: Go nil is `None`.
    pub(crate) content_mapper_host: Option<Rc<dyn contentmapper::Host>>,

    // order generation result
    tasks: FxHashMap<Path, Rc<RefCell<BuildTask>>>,
    pub(crate) order: Vec<String>,
    errors: Vec<Diagnostic>,
    graph_generated: bool,

    error_summary_reporter: Option<DiagnosticsReporter>,
    pub(crate) watch_status_reporter: Option<DiagnosticReporter>,

    // fswatch event-based watching
    // PORT: only in watch mode (`wm()`).
    wm: Option<Rc<RefCell<WatchManager>>>,
    // order sorted by dependency depth, to reduce how often builders block on upstream projects
    pub(crate) schedule_order: Vec<String>,

    // PORT: not in Go. In watch mode, a time before the current cycle read
    // any file (`BuildTask::inputs_read_from`).
    pub(crate) cycle_start: Option<SystemTime>,

    // PORT: not in Go (perf). The build info files that threads read ahead
    // of the up-to-date checks of this build cycle (`BuildInfoPrefetch`).
    build_info_prefetch: RefCell<Option<BuildInfoPrefetch>>,
    // PORT: not in Go (perf). The threads that parsed the configs of the
    // graph (`start_config_prefetch`) and read build info files, from when
    // the graph is made until the build takes their reads
    // (`start_build_info_prefetch`).
    prefetch_pool: RefCell<Option<PrefetchPool>>,
    // PORT: not in Go (perf). The released programs of built tasks whose
    // frontend programs are not freed yet (`release_task_program`), oldest
    // first. Go's GC frees them in the background. Their `Rc` data frees on
    // this thread: when it would wait for a task (`build_all_tasks`), or
    // when more than `MAX_KEPT_RELEASED` wait.
    released: RefCell<Vec<crate::program::ReleasedProgram>>,
    // PORT: not in Go (perf). True when the process ends after this `tsc -b`
    // build (`start_exported`, not in watch mode or a test), so what the
    // build keeps is not freed.
    ends_process: std::cell::Cell<bool>,
}

impl Orchestrator {
    /// Go `o.opts.Command.CompilerOptions.Watch.IsTrue()`.
    // PORT: the wasm test is not in Go. A wasm build ends a watch build
    // before it makes an orchestrator (execute_tsc.rs `wasm_unsupported`),
    // so the wasm module leaves the watch code out.
    pub(crate) fn watches(&self) -> bool {
        !cfg!(target_family = "wasm") && self.opts.command.compiler_options.watch.is_true()
    }

    /// The watch manager of watch mode.
    pub(crate) fn wm(&self) -> &Rc<RefCell<WatchManager>> {
        self.wm.as_ref().expect("watch mode has a watch manager")
    }

    // Go: build/orchestrator.go:94 (*Orchestrator).relativeFileName
    pub fn relative_file_name(&self, file_name: &str) -> String {
        relative_name_from_directory(
            &self.compare_paths_options.current_directory,
            file_name,
            self.compare_paths_options.use_case_sensitive_file_names,
        )
    }

    // Go: build/orchestrator.go:97 (*Orchestrator).toPath (at 673a5f17d713; removed by
    // ts#64159: Go N' calls caseSensitivity.PathKey)
    pub fn to_path(&self, file_name: &str) -> Path {
        to_path(
            file_name,
            &self.compare_paths_options.current_directory,
            self.compare_paths_options.use_case_sensitive_file_names,
        )
    }

    // Go: build/orchestrator.go:101 (*Orchestrator).resolveBuildInfoFileName (at
    // 673a5f17d713; ts#64159 makes it incremental.ResolveBuildInfoFileName,
    // incremental/buildInfo.go:529)
    pub fn resolve_build_info_file_name(&self, file_name: &str, build_info_dir: &str) -> String {
        resolve_build_info_file_name(
            file_name,
            build_info_dir,
            &CompilerHost::default_library_path(&*self.host),
        )
    }

    // Go: build/orchestrator.go:105 (*Orchestrator).Order
    pub fn order(&self) -> &[String] {
        &self.order
    }

    // Go: build/orchestrator.go:112 (*Orchestrator).ScheduleOrder (ts#64220)
    // ScheduleOrder is the order in which builders pick up projects: Order() stably sorted by dependency depth.
    pub fn schedule_order(&self) -> &[String] {
        &self.schedule_order
    }

    // Go: build/orchestrator.go:127 (*Orchestrator).computeScheduleOrder (ts#64220, ts#64615)
    // computeScheduleOrder sorts the build order by dependency depth (projects with no
    // upstream first, then their dependents, and so on). Builders take projects from this
    // order and block until upstream projects are done, so with the plain depth-first order
    // a builder that picks the root of a long chain sits idle while another builder works
    // through the chain, even when unrelated projects are ready to build. Depth order reduces
    // that avoidable blocking but does not eliminate it: a shallower project that has been
    // picked up may not be done yet, so a builder can take a dependent of a slow project and
    // wait on that project while a later project's upstream has already finished. The stable
    // sort preserves the original order within a depth, and reporting still follows Order().
    // PORT: Go tests the context in the loops. Here the callers test it after
    // the call: the loops only compute.
    // PORT: Go keys `depths` by `*BuildTask`; the key is the path of the
    // task's config. A missing key (an upstream task outside `order`) is
    // Go's zero depth. Go `order` is a `[]*BuildTask`; here it holds the
    // config names.
    fn compute_schedule_order(&self, order: &[String]) -> Vec<String> {
        let mut entries: Vec<(i32, &String)> = Vec::with_capacity(order.len());
        let mut depths: FxHashMap<Path, i32> = FxHashMap::default();
        for config in order {
            let path = self.to_path(config);
            let task = self.get_task(&path);
            let mut depth = 0;
            for upstream in &task.borrow().up_stream {
                let upstream_path = self.to_path(&upstream.task.borrow().config);
                let upstream_depth = depths.get(&upstream_path).copied().unwrap_or(0);
                depth = depth.max(upstream_depth + 1);
            }
            depths.insert(path, depth);
            entries.push((depth, config));
        }
        // Go `slices.SortStableFunc`; `stable_sort_by` is stable.
        crate::gostd::slices::stable_sort_by(&mut entries, |a, b| a.0.cmp(&b.0));
        self.note_busy_depths(&entries);
        entries
            .into_iter()
            .map(|(_, config)| config.clone())
            .collect()
    }

    /// PORT: not in Go. In fast mode a project that is not large is checked as in
    /// default mode when it runs beside three others. Then their 16 checkers use
    /// the cores, and a store needs more CPU time than four checkers. The
    /// projects of one depth run at the same time. The references decide this,
    /// not the time, so each build has the same output. `entries` is in the order
    /// of the depth.
    fn note_busy_depths(&self, entries: &[(i32, &String)]) {
        let keeps_store = !crate::fast_mode::enabled() || crate::fast_mode::tests_store();
        for projects in entries.chunk_by(|a, b| a.0 == b.0) {
            let at_a_time = (projects.len() as i64).min(self.num_routines());
            for (_, config) in projects {
                let task = self.get_task(&self.to_path(config));
                task.borrow_mut().other_projects_run = at_a_time >= 4 && !keeps_store;
            }
        }
    }

    // Go: build/orchestrator.go:161 (*Orchestrator).Upstream
    pub fn upstream(&self, config_name: &str) -> Vec<String> {
        let path = self.to_path(config_name);
        let task = self.get_task(&path);
        let task = task.borrow();
        task.up_stream
            .iter()
            .map(|t| t.task.borrow().config.clone())
            .collect()
    }

    // Go: build/orchestrator.go:169 (*Orchestrator).Downstream
    pub fn downstream(&self, config_name: &str) -> Vec<String> {
        let path = self.to_path(config_name);
        let task = self.get_task(&path);
        let task = task.borrow();
        task.down_stream
            .iter()
            .map(|t| t.borrow().config.clone())
            .collect()
    }

    // Go: build/orchestrator.go:177 (*Orchestrator).getTask
    pub fn get_task(&self, path: &Path) -> Rc<RefCell<BuildTask>> {
        match self.tasks.get(path) {
            Some(task) => task.clone(),
            None => panic!("No build task found for {}", path.as_str()),
        }
    }

    // Go: build/orchestrator.go:185 (*Orchestrator).createBuildTasks
    // PORT: Go queues the parse of each config on a work group (:176), and
    // each parse queues the parses of its references. The "already a task"
    // check (`LoadOrStore`, :198) runs when a parse runs. With
    // `--singleThreaded` the work group is a stack (core/workgroup.go:78
    // `pop` takes the last queued), so the configs parse depth first, each
    // list last first. `stack` here is that work group, in both modes, on
    // one thread. Go's default work group is parallel: it has no fixed
    // order, and it can deadlock on an extends cycle. The order changes a
    // task's `resolved` only when two projects enter an extends cycle at
    // different files, because the extended config cache keeps the cut
    // options of the first parse (tsconfigparsing.go:925). So each task's
    // `resolved` is that of Go `--singleThreaded`, and that of Go's default
    // mode when no such cycle is there. Threads match the file names of
    // the configs ahead of this thread (`start_config_prefetch`).
    fn create_build_tasks(
        &mut self,
        ctx: &Context,
        old_tasks: Option<&FxHashMap<Path, Rc<RefCell<BuildTask>>>>,
        configs: &[String],
    ) {
        let mut stack = configs.to_vec();
        while let Some(config) = stack.pop() {
            if ctx.err().is_some() {
                return;
            }
            let config = &config;
            let path = self.to_path(config);
            let mut task: Option<Rc<RefCell<BuildTask>>> = None;
            let mut build_info: Option<BuildInfoEntry> = None;
            let mut inputs_read_from = None;
            if let Some(old_tasks) = old_tasks {
                if let Some(existing) = old_tasks.get(&path) {
                    if !existing.borrow().dirty {
                        // Reuse existing task if config is same
                        task = Some(existing.clone());
                    } else {
                        existing.borrow().close_content_mapper_project();
                        build_info = existing.borrow().build_info_entry.clone();
                        inputs_read_from = existing.borrow().inputs_read_from;
                    }
                }
            }
            let task = task.unwrap_or_else(|| {
                let mut task = BuildTask::new(config.clone(), old_tasks.is_none());
                task.build_info_entry = build_info;
                task.inputs_read_from = inputs_read_from;
                Rc::new(RefCell::new(task))
            });
            if self.tasks.contains_key(&path) {
                continue;
            }
            self.tasks.insert(path.clone(), task.clone());
            // Go runs this on a work group (orchestrator.go:178) that is
            // parallel unless `--singleThreaded` (:263), so a Go panic in the
            // parse prints ` [recovered, repanicked]` there.
            let resolved = if self.opts.command.compiler_options.single_threaded.is_true() {
                self.host.get_resolved_project_reference(config, &path)
            } else {
                crate::core::go_work_group_task(|| {
                    self.host.get_resolved_project_reference(config, &path)
                })
            };
            {
                let mut task = task.borrow_mut();
                task.resolved = resolved.clone();
                task.up_stream = Vec::new();
            }
            if let Some(resolved) = resolved {
                let references = resolved.resolved_project_reference_paths();
                if old_tasks.is_none() {
                    self.start_config_prefetch(references);
                    if let Some(prefetch) = &*self.host.config_prefetch.borrow() {
                        prefetch.queue_read(&path, &resolved);
                    }
                }
                stack.extend_from_slice(references);
            }
        }
    }

    /// PORT: not in Go (perf). Queues the parses of `references` on the
    /// prefetch threads (config_prefetch.rs), and starts the threads when
    /// there are two references or more. Go parses the configs on a work
    /// group that is parallel unless `--singleThreaded`. Only for the first
    /// graph of a build that is not a watch (a watch parses changed configs
    /// again), and only on the OS file system (not in tests). The threads
    /// also read the build info file of each config when the build can use
    /// the reads (`start_build_info_prefetch`).
    fn start_config_prefetch(&self, references: &[String]) {
        if let Some(prefetch) = &*self.host.config_prefetch.borrow() {
            prefetch.queue(references);
            return;
        }
        let options = &self.opts.command.compiler_options;
        if references.len() < 2
            || options.watch.is_true()
            || options.single_threaded.is_true()
            || self.opts.testing.is_some()
            || !is_wrapped_os_fs(&self.opts.sys.fs())
        {
            return;
        }
        let reads_build_info = !self.opts.command.build_options.clean.is_true()
            && !self.opts.command.build_options.force.is_true()
            && self.num_routines() >= 2;
        *self.host.config_prefetch.borrow_mut() = PrefetchPool::start(
            (**options).clone(),
            self.host.command_line_raw(),
            &self.compare_paths_options,
            reads_build_info,
            references,
        );
    }

    // Go: build/orchestrator.go:227 (*Orchestrator).setupBuildTask
    // PORT: the Go `built` and `done` channels are dropped (see top).
    fn setup_build_task(
        &mut self,
        ctx: &Context,
        config_name: &str,
        down_stream: Option<&Rc<RefCell<BuildTask>>>,
        in_circular_context: bool,
        completed: &mut FxHashSet<Path>,
        analyzing: &mut FxHashSet<Path>,
        circularity_stack: &mut Vec<String>,
    ) -> Option<Rc<RefCell<BuildTask>>> {
        if ctx.err().is_some() {
            return None;
        }
        let path = self.to_path(config_name);
        let task = self.get_task(&path);
        if !completed.contains(&path) {
            if analyzing.contains(&path) {
                if !in_circular_context {
                    self.errors.push(new_compiler_diagnostic(
                        diag::Project_references_may_not_form_a_circular_graph_Cycle_detected_Colon_0,
                        args![circularity_stack.join("\n")],
                    ));
                }
                return None;
            }
            analyzing.insert(path.clone());
            circularity_stack.push(config_name.to_string());
            let resolved = task.borrow().resolved.clone();
            if let Some(resolved) = resolved {
                let references = resolved.resolved_project_reference_paths().to_vec();
                for (index, sub_reference) in references.iter().enumerate() {
                    let upstream = self.setup_build_task(
                        ctx,
                        sub_reference,
                        Some(&task),
                        in_circular_context || resolved.project_references()[index].circular,
                        completed,
                        analyzing,
                        circularity_stack,
                    );
                    if let Some(upstream) = upstream {
                        task.borrow_mut().up_stream.push(UpstreamTask {
                            task: upstream,
                            ref_index: index,
                        });
                    }
                }
            }
            circularity_stack.pop();
            completed.insert(path);
            self.order.push(config_name.to_string());
        }
        if self.watches() {
            if let Some(down_stream) = down_stream {
                task.borrow_mut().down_stream.push(down_stream.clone());
            }
        }
        Some(task)
    }

    // Go: build/orchestrator.go:276 (*Orchestrator).GenerateGraphReusingOldTasks
    pub fn generate_graph_reusing_old_tasks(&mut self, ctx: &Context) {
        let tasks = std::mem::take(&mut self.tasks);
        // PORT: Go appends to the `downStream` of a reused task in each new
        // graph (`setupBuildTask`), so the list keeps the downstream tasks
        // of every older graph, and those keep their upstream tasks. Here
        // that is an `Rc` cycle: each config change of a downstream project
        // kept its old task (about 0.5 MiB for query-persist-client-core in
        // `tsc -b -w`) for the rest of the session. So the lists are cleared,
        // and `setup_build_task` fills them again from the new graph. The
        // output does not change: a task of an older graph is not built
        // again, and `update_downstream` gives a task that a list has twice
        // the same status as one update.
        for task in tasks.values() {
            task.borrow_mut().down_stream.clear();
        }
        self.order = Vec::new();
        self.errors = Vec::new();
        self.generate_graph(ctx, Some(&tasks));
    }

    // Go: build/orchestrator.go:284 (*Orchestrator).GenerateGraph (ts#64220, ts#64158, ts#64615)
    // PORT: `make_graph` is the body of the Go function, and the rest here
    // is its deferred function.
    pub fn generate_graph(
        &mut self,
        ctx: &Context,
        old_tasks: Option<&FxHashMap<Path, Rc<RefCell<BuildTask>>>>,
    ) {
        self.make_graph(ctx, old_tasks);
        for (path, old_task) in old_tasks.into_iter().flatten() {
            let task = self.tasks.get(path);
            if !task.is_some_and(|task| Rc::ptr_eq(task, old_task)) {
                old_task.borrow().close_content_mapper_project();
            }
        }
        self.graph_generated = ctx.err().is_none();
        if !self.graph_generated {
            // A partial graph must not be reused or built on a subsequent request.
            for task in std::mem::take(&mut self.tasks).values() {
                task.borrow().close_content_mapper_project();
            }
            self.order = Vec::new();
            self.schedule_order = Vec::new();
            self.errors = Vec::new();
        }
    }

    fn make_graph(
        &mut self,
        ctx: &Context,
        old_tasks: Option<&FxHashMap<Path, Rc<RefCell<BuildTask>>>>,
    ) {
        let projects = self.opts.command.resolved_project_paths().to_vec();
        // Parse all config files in parallel
        self.create_build_tasks(ctx, old_tasks, &projects);
        // The prefetch threads parse no more configs. Their build info reads
        // go on until the build takes them.
        let prefetch = self.host.config_prefetch.borrow_mut().take();
        if let Some(prefetch) = &prefetch {
            prefetch.close_configs();
        }
        *self.prefetch_pool.borrow_mut() = prefetch;
        if ctx.err().is_some() {
            return;
        }

        // Generate the graph
        let mut completed = FxHashSet::default();
        let mut analyzing = FxHashSet::default();
        let mut circularity_stack = Vec::new();
        for project in &projects {
            self.setup_build_task(
                ctx,
                project,
                None,
                false,
                &mut completed,
                &mut analyzing,
                &mut circularity_stack,
            );
        }
        self.schedule_order = self.compute_schedule_order(&self.order);
    }

    // Go: build/orchestrator.go:340 (*Orchestrator).Start
    // tsc -b entrypoint
    // PORT: Go `start` sets `result.Result.Watcher = o` in watch mode. The
    // watcher is the boxed orchestrator, so `Start` sets it after `start`.
    // `Watch` blocks in the watch loop until `ctx` ends
    // (orchestrator_watch.rs).
    pub fn start_exported(mut self: Box<Self>, ctx: &Context) -> CommandLineResult {
        // PORT: not in Go (perf). The process ends after `tsc -b`, and Go
        // does not free at exit: the orchestrator, its caches and the kept
        // released programs (`released`) are not freed. With a content
        // mapper host the orchestrator drops, as its projects close then.
        let ends_process = !self.watches() && self.opts.testing.is_none();
        self.ends_process.set(ends_process);
        let mut result = self.start(ctx, "", false /*onlyReferences*/).result;
        if self.watches() {
            result.watcher = Some(self as Box<dyn Watcher>);
        } else if ends_process && self.content_mapper_host.is_none() {
            std::mem::forget(self);
        }
        result
    }

    // Go: build/orchestrator.go:345 (*Orchestrator).Build (ts#64158)
    // orchestrator.Build() entrypoint for api
    // PORT: in watch mode the result has no watcher (see `start_exported`).
    pub fn build(&mut self, ctx: &Context, project: &str) -> OrchestratorResult {
        self.recheck_all_projects(ctx, project);
        self.start(ctx, project, false /*onlyReferences*/)
    }

    // Go: build/orchestrator.go:351 (*Orchestrator).BuildReferences (ts#64158)
    // orchestrator.BuildReferences() entrypoint for api
    pub fn build_references(&mut self, ctx: &Context, project: &str) -> OrchestratorResult {
        self.recheck_all_projects(ctx, project);
        self.start(ctx, project, true /*onlyReferences*/)
    }

    // Go: build/orchestrator.go:356 (*Orchestrator).start (ts#64158)
    // PORT: Go `defer o.contentMapperHost.Close()` runs at each return; the
    // returns break out of the `'start` block, and the close follows it.
    // Go also sets `result.Result.Watcher = o` (see `start_exported`).
    fn start(&mut self, ctx: &Context, project: &str, only_references: bool) -> OrchestratorResult {
        if ctx.err().is_some() {
            return OrchestratorResult::with_status(ExitStatus::Cancelled);
        }
        self.content_mapper_host =
            new_content_mapper_host(ctx, &self.opts.sys, &self.opts.command.compiler_options);
        let close_content_mapper_host = self
            .content_mapper_host
            .clone()
            .filter(|_| !self.watches() || self.opts.testing.is_none());
        let result = 'start: {
            if self.watches() {
                // PORT: not in Go. From the second build of a file on, its
                // new parse is a freeable file version (watchfree1, see
                // `Watcher::start`), and a source file keeps its parse while
                // it does not change (`BuildHost::watch_source_file`).
                self.cycle_start = Some(self.opts.sys.now());
                crate::ast::set_watch_process();
                self.host.watch_sources.replace(Some(FxHashMap::default()));
                (self
                    .watch_status_reporter
                    .as_ref()
                    .expect("watch status reporter"))(&new_compiler_diagnostic(
                    diag::Starting_compilation_in_watch_mode,
                    args![],
                ));
            }
            if self.graph_generated {
                self.generate_graph_reusing_old_tasks(ctx);
            } else {
                self.generate_graph(ctx, None);
            }
            if ctx.err().is_some() {
                break 'start OrchestratorResult::with_status(ExitStatus::Cancelled);
            }
            let (mut order, ok) = self.get_build_order_for(project);
            if !ok {
                break 'start OrchestratorResult::with_status(
                    ExitStatus::InvalidProjectOutputsSkipped,
                );
            }
            if only_references && self.errors.is_empty() {
                if project.is_empty() {
                    break 'start OrchestratorResult::with_status(
                        ExitStatus::InvalidProjectOutputsSkipped,
                    );
                }
                // Go `order[:len(order)-1]`: the project itself is last.
                order.pop();
            }
            let mut result = self.build_or_clean_order(ctx, &order);
            if self.watches() && ctx.err().is_none() {
                self.watch(ctx);
            }
            if ctx.err().is_some() {
                result.result.status = ExitStatus::Cancelled;
            }
            result
        };
        // A build that did not take the prefetch reads drops them.
        self.prefetch_pool.borrow_mut().take();
        if let Some(host) = close_content_mapper_host {
            let _ = host.close();
        }
        result
    }

    // Go: build/orchestrator.go:396 (*Orchestrator).recheckAllProjects (ts#64158)
    fn recheck_all_projects(&self, ctx: &Context, project: &str) {
        if !self.graph_generated || ctx.err().is_some() {
            return;
        }
        let (order, ok) = self.get_build_order_for(project);
        if !ok {
            return;
        }
        self.range_tasks(
            &order,
            &mut |_path: &Path, task: &Rc<RefCell<BuildTask>>| {
                if ctx.err().is_some() {
                    return;
                }
                let mut task = task.borrow_mut();
                task.reset_status();
                let path = self.to_path(&task.config);
                task.reset_config(self, &path);
            },
        );
        *self
            .host
            .m_times
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = FxHashMap::default();
        self.reset_caches();
    }

    // Go: build/orchestrator.go:416 (*Orchestrator).Clean (ts#64158)
    // orchestrator.Clean() entrypoint for api
    pub fn clean_exported(&mut self, ctx: &Context, project: &str) -> OrchestratorResult {
        self.clean(ctx, project, false)
    }

    // Go: build/orchestrator.go:421 (*Orchestrator).CleanReferences (ts#64158)
    // orchestrator.CleanReferences() entrypoint for api
    pub fn clean_references(&mut self, ctx: &Context, project: &str) -> OrchestratorResult {
        self.clean(ctx, project, true)
    }

    // Go: build/orchestrator.go:425 (*Orchestrator).clean (ts#64158)
    // PORT: Go `task.buildInfoEntryMu` guards the entry; the task is on
    // this thread (build_task.rs).
    fn clean(&mut self, ctx: &Context, project: &str, only_references: bool) -> OrchestratorResult {
        if ctx.err().is_none() && !self.graph_generated {
            self.generate_graph(ctx, None);
        }
        // PORT: not in Go (perf). A clean reads no build info file.
        self.prefetch_pool.borrow_mut().take();
        if ctx.err().is_some() {
            return OrchestratorResult::with_status(ExitStatus::Cancelled);
        }
        if !self.errors.is_empty() {
            let mut result = OrchestratorResult {
                result: CommandLineResult {
                    status: ExitStatus::ProjectReferenceCycleOutputsSkipped,
                    watcher: None,
                },
                errors: self.errors.clone(),
                ..OrchestratorResult::default()
            };
            result.report_with_files_to_delete(self, true);
            return result;
        }

        let (mut order, ok) = self.get_build_order_for(project);
        if !ok {
            return OrchestratorResult::with_status(ExitStatus::InvalidProjectOutputsSkipped);
        }
        if only_references {
            // Go `order[:len(order)-1]` panics on an empty order.
            assert!(!order.is_empty(), "slice bounds out of range [:-1]");
            order.pop();
        }

        let mut result = OrchestratorResult::default();
        result.statistics.projects = order.len() as i32;
        let dry = self.opts.command.build_options.dry.is_true();
        let report_diagnostic = self.create_diagnostic_reporter(self.opts.sys.writer());
        for config in &order {
            if ctx.err().is_some() {
                break;
            }
            let task = self.get_task(&self.to_path(config));
            let mut task = task.borrow_mut();
            let Some(resolved) = task.resolved.clone() else {
                let diagnostic =
                    new_compiler_diagnostic(diag::File_0_not_found, args![task.config.clone()]);
                report_diagnostic(&diagnostic);
                result.errors.push(diagnostic);
                continue;
            };

            let inputs: FxHashSet<Path> = resolved
                .file_names()
                .iter()
                .map(|file_name| self.to_path(file_name))
                .collect();
            let project_outputs = resolved.get_output_file_names();
            let mut deleted = false;
            for output_file in project_outputs {
                if ctx.err().is_some() {
                    break;
                }
                deleted = self.clean_project_output(
                    ctx,
                    &output_file,
                    &inputs,
                    dry,
                    &mut result.files_to_delete,
                    &report_diagnostic,
                ) || deleted;
            }
            deleted = self.clean_project_output(
                ctx,
                &resolved.get_build_info_file_name(),
                &inputs,
                dry,
                &mut result.files_to_delete,
                &report_diagnostic,
            ) || deleted;
            if deleted {
                task.reset_status();
                task.build_info_entry = None;
            }
        }

        if ctx.err().is_some() {
            result.result.status = ExitStatus::Cancelled;
        } else {
            result.report_with_files_to_delete(self, dry);
        }
        result
    }

    // Go: build/orchestrator.go:495 (*Orchestrator).getBuildOrderFor (ts#64158)
    // PORT: Go returns `o.order` itself for an empty project; this clones it.
    fn get_build_order_for(&self, project: &str) -> (Vec<String>, bool) {
        if project.is_empty() {
            return (self.order.clone(), true);
        }

        let config = resolve_config_file_name_of_project_reference(&resolve_path(
            &self.opts.sys.get_current_directory(),
            &[project],
        ));
        let Some(target) = self.tasks.get(&self.to_path(&config)).cloned() else {
            return (Vec::new(), false);
        };

        let mut projects: FxHashSet<Path> = FxHashSet::default();
        fn add_project_and_references(
            o: &Orchestrator,
            projects: &mut FxHashSet<Path>,
            task: &Rc<RefCell<BuildTask>>,
        ) {
            let task = task.borrow();
            let path = o.to_path(&task.config);
            if projects.contains(&path) {
                return;
            }
            projects.insert(path);
            for upstream in &task.up_stream {
                add_project_and_references(o, projects, &upstream.task);
            }
        }
        add_project_and_references(self, &mut projects, &target);

        let mut order: Vec<String> = Vec::with_capacity(projects.len());
        for config in &self.order {
            if projects.contains(&self.to_path(config)) {
                order.push(config.clone());
            }
        }
        (order, true)
    }

    // Go: build/orchestrator.go:530 (*Orchestrator).cleanProjectOutput (ts#64158)
    fn clean_project_output(
        &self,
        ctx: &Context,
        output_file: &str,
        inputs: &FxHashSet<Path>,
        dry: bool,
        files_to_delete: &mut Vec<String>,
        report_diagnostic: &DiagnosticReporter,
    ) -> bool {
        let fs = CompilerHost::fs(&*self.host);
        if ctx.err().is_some()
            || output_file.is_empty()
            || inputs.contains(&self.to_path(output_file))
            || !fs.file_exists(output_file)
            || ctx.err().is_some()
        {
            return false;
        }
        files_to_delete.push(output_file.to_string());
        if dry {
            return false;
        }
        if fs.remove(output_file).is_err() {
            report_diagnostic(&new_compiler_diagnostic(
                diag::Failed_to_delete_file_0,
                args![output_file],
            ));
            return false;
        }
        true
    }

    // Go: build/orchestrator.go:956 (*Orchestrator).buildOrClean
    pub(crate) fn build_or_clean(&mut self, ctx: &Context) -> CommandLineResult {
        let order = self.order.clone();
        self.build_or_clean_order(ctx, &order).result
    }

    // Go: build/orchestrator.go:960 (*Orchestrator).buildOrCleanOrder (ts#64158, ts#64615)
    fn build_or_clean_order(&mut self, ctx: &Context, order: &[String]) -> OrchestratorResult {
        if ctx.err().is_some() {
            return OrchestratorResult::with_status(ExitStatus::Cancelled);
        }
        if !self.opts.command.build_options.clean.is_true()
            && self.opts.command.build_options.verbose.is_true()
        {
            (self.create_builder_status_reporter(self.opts.sys.writer()))(
                &new_compiler_diagnostic(
                    diag::Projects_in_this_build_Colon_0,
                    args![
                        order
                            .iter()
                            .map(|p| format!("\r\n    * {}", self.relative_file_name(p)))
                            .collect::<String>()
                    ],
                ),
            );
        }
        let mut build_result = OrchestratorResult::default();
        if self.errors.is_empty() {
            build_result.statistics.projects = order.len() as i32;
            let computed;
            let schedule_order: &[String] = if order.len() != self.order.len() {
                computed = self.compute_schedule_order(order);
                &computed
            } else {
                &self.schedule_order
            };
            if ctx.err().is_some() {
                build_result.result.status = ExitStatus::Cancelled;
                return build_result;
            }
            // Builders pick up selected projects in dependency-depth order; reporting preserves the selected build order.
            self.build_all_tasks(ctx, order, schedule_order, &mut build_result);
        } else {
            // Circularity errors prevent any project from being built
            build_result.result.status = ExitStatus::ProjectReferenceCycleOutputsSkipped;
            let report_diagnostic = self.create_diagnostic_reporter(self.opts.sys.writer());
            for err in &self.errors {
                report_diagnostic(err);
            }
            build_result.errors = self.errors.clone();
        }
        if ctx.err().is_some() {
            build_result.result.status = ExitStatus::Cancelled;
        } else {
            build_result.report(self);
        }
        build_result
    }

    // Go: build/orchestrator.go:922 the numRoutines part of (*Orchestrator).rangeTasks
    pub(crate) fn num_routines(&self) -> i64 {
        let mut num_routines = 4;
        if self.opts.command.compiler_options.single_threaded.is_true() {
            num_routines = 1;
        } else if let Some(builders) = self.opts.command.build_options.builders {
            num_routines = builders;
        }
        num_routines
    }

    // Go: build/orchestrator.go:1027 (*Orchestrator).rangeTasks over
    // `scheduleOrder` with build/orchestrator.go:955
    // (*Orchestrator).buildOrCleanProject, and the reporting goroutine of
    // build/orchestrator.go:960 buildOrCleanOrder over `order` (ts#64220,
    // ts#64158, ts#64615).
    // PORT: see the top comment for the schedule. `schedule_order` holds the
    // configs of `order`, sorted by dependency depth. Go `numRoutines <= 0`
    // starts no builder, so no task runs; that is kept. When `ctx` is
    // cancelled each task that is left ends at once, without a report.
    fn build_all_tasks(
        &self,
        ctx: &Context,
        order: &[String],
        schedule_order: &[String],
        build_result: &mut OrchestratorResult,
    ) {
        let num_routines = self.num_routines();
        if num_routines <= 0 {
            return;
        }
        let num_routines = num_routines as usize;
        let clean = self.opts.command.build_options.clean.is_true();
        // PORT: testing (see the top comment)
        let testing = self.opts.testing.is_some();
        let get_tasks = |configs: &[String]| -> Vec<Rc<RefCell<BuildTask>>> {
            configs
                .iter()
                .map(|config| self.get_task(&self.to_path(config)))
                .collect()
        };
        // The tasks in the order in which they report, and in the order in
        // which the builders take them. An index below is a place in `tasks`.
        let reports = get_tasks(order);
        let tasks = get_tasks(schedule_order);
        for task in &tasks {
            task.borrow_mut().state = TaskState::NotTaken;
        }
        let pool = self.prefetch_pool.borrow_mut().take();
        self.host.written.clear();
        if !clean {
            // The tasks check their build info in the order they are taken.
            *self.build_info_prefetch.borrow_mut() = self.start_build_info_prefetch(&tasks, pool);
        }
        // PORT: perf. Each checker thread of a compiling task's program
        // drops a `ReadySignal` of the task when the check and emit that it
        // started are done (`BuildTask::notify_when_compiled`); `signals`
        // counts the signals that each task still waits for. `compiled`
        // holds the compiling tasks whose signals have all arrived, in the
        // order their last signal arrived: the order in which their checks
        // and emits ended.
        let (ready, ready_calls) = goport_cell::channel::channel::<usize>();
        let mut signals = vec![0usize; tasks.len()];
        let mut compiled = Vec::new();
        let wait_for = |task: &BuildTask, index, signals: &mut [usize], compiled: &mut Vec<_>| {
            signals[index] = task.notify_when_compiled(|| ReadySignal {
                index,
                ready: ready.clone(),
            });
            if signals[index] == 0 {
                compiled.push(index);
            }
        };
        fn signal_arrived(signals: &mut [usize], compiled: &mut Vec<usize>, index: usize) {
            signals[index] -= 1;
            if signals[index] == 0 {
                compiled.push(index);
            }
        }
        // PORT: not in Go (determinism). True when the tasks can see each
        // other's writes (`outputs_overlap`), so they finish in schedule
        // order. It is found when the first task compiles: until then every
        // task was done when it started. With one builder the order is the
        // same.
        let mut in_take_order = false;
        let mut overlap_checked = false;
        // Tasks taken (Go `currentTaskIndex`), taken and not built, and
        // reported (a position in `reports`). The tasks at
        // `tasks[..take_built]` are built, and so are the tasks before
        // `next_report`.
        let mut next_take = 0;
        let mut take_built = 0;
        let mut in_flight = 0;
        let mut next_report = 0;
        while next_report < reports.len() {
            // Each free builder takes the next task in schedule order.
            while in_flight < num_routines && next_take < tasks.len() {
                tasks[next_take].borrow_mut().state = TaskState::Waiting;
                next_take += 1;
                in_flight += 1;
            }
            // A taken task starts once its upstream tasks are done
            // (Go `waitOnUpstream`; `cleanProject` does not wait). A task
            // that compiles makes its program now. A built task frees its
            // builder (Go `close(task.built)`). The taken tasks start in
            // the order they were taken.
            let can_start = |task: &BuildTask| {
                let is_done =
                    |upstream: &UpstreamTask| upstream.task.borrow().state == TaskState::Done;
                task.state == TaskState::Waiting && (clean || task.up_stream.iter().all(is_done))
            };
            // PORT: not in Go. The programs that compile together share the
            // threads of the emit.
            if THREADS {
                let compiles =
                    |task: &BuildTask| task.state == TaskState::Compiling || can_start(task);
                let taken = &tasks[take_built..next_take];
                let together = taken.iter().filter(|task| compiles(&task.borrow()));
                crate::program::share_emit_threads(together.count());
            }
            let mut progressed = false;
            for index in take_built..next_take {
                let mut task = tasks[index].borrow_mut();
                if !can_start(&task) {
                    continue;
                }
                task.result = Some(self.new_task_result());
                if clean {
                    task.clean_project(ctx, self);
                } else if task.build_project_start(ctx, self) {
                    if !testing {
                        task.state = TaskState::Compiling;
                        if THREADS {
                            wait_for(&task, index, &mut signals, &mut compiled);
                            drop(task);
                            if !overlap_checked && num_routines > 1 {
                                overlap_checked = true;
                                in_take_order = self.outputs_overlap(&reports);
                            }
                        }
                        continue;
                    }
                    task.build_project_finish(ctx, self);
                }
                self.task_built(&mut task);
                in_flight -= 1;
                progressed = true;
            }
            while take_built < next_take && tasks[take_built].borrow().state == TaskState::Done {
                take_built += 1;
            }
            // Tasks report in build order, each when it is built.
            while next_report < reports.len()
                && reports[next_report].borrow().state == TaskState::Done
            {
                self.report_task(ctx, &mut reports[next_report].borrow_mut(), build_result);
                next_report += 1;
                progressed = true;
            }
            if progressed {
                continue;
            }
            // No task can start or report, so a taken task compiles (the
            // first task in schedule order that is not built,
            // `tasks[take_built]`, has its upstream tasks done: they
            // have a smaller depth, so they come before it). A Go builder
            // writes the outputs of its task when the task's check ends,
            // and then takes the next task. So the task whose started check
            // and emit ended first finishes now: it writes its outputs, and
            // its builder takes the next task. When the outputs overlap,
            // only the first task in schedule order that is not built
            // finishes, as in Go when the tasks end in the order they were
            // taken. When no task can finish yet, this waits for a signal,
            // and frees a kept released program first. With one thread
            // (wasm) each check ended when it started, so the first task in
            // schedule order finishes.
            let index = loop {
                if !THREADS {
                    break take_built;
                }
                while let Ok(index) = ready_calls.try_recv() {
                    signal_arrived(&mut signals, &mut compiled, index);
                }
                let can_finish = |&index: &usize| !in_take_order || index == take_built;
                if let Some(at) = compiled.iter().position(can_finish) {
                    break compiled.remove(at);
                }
                if !self.free_released() {
                    let index = ready_calls.recv().expect("this thread keeps a sender");
                    signal_arrived(&mut signals, &mut compiled, index);
                }
            };
            let mut task = tasks[index].borrow_mut();
            if !task.build_project_finish(ctx, self) {
                // Its check runs again, and the other tasks go on.
                wait_for(&task, index, &mut signals, &mut compiled);
                continue;
            }
            self.task_built(&mut task);
            in_flight -= 1;
        }
        // The kept released programs free now, unless the process ends
        // after this build (`start_exported`).
        if !self.ends_process.get() {
            while self.free_released() {}
        }
        // A task that did not read its build info leaves its read unused.
        self.build_info_prefetch.borrow_mut().take();
        // No prefetched mtime outlives this build (see `drop_status_prefetch`).
        for task in &tasks {
            task.borrow_mut().drop_status_prefetch();
        }
        // No kept watch parse of a written file outlives this build (see
        // `BuildHost::drop_written_watch_sources`).
        self.host.drop_written_watch_sources();
        self.host.written.clear();
    }

    /// Go `&taskResult{}` with the two reporters that
    /// `buildOrCleanProject` (build/orchestrator.go:1061) sets.
    fn new_task_result(&self) -> TaskResult {
        let builder: Rc<RefCell<Vec<u8>>> = Rc::default();
        TaskResult {
            report_status: self.create_builder_status_reporter(builder.clone()),
            diagnostic_reporter: self.create_diagnostic_reporter(builder.clone()),
            builder,
            exit_status: ExitStatus::Success,
            statistics: None,
            program: None,
            has_changed_dts_file: false,
            build_kind: BuildKind::None,
            files_to_delete: Vec::new(),
        }
    }

    // Go: build/orchestrator.go:1061 (*Orchestrator).buildOrCleanProject,
    // after the build (ts#64220).
    fn task_built(&self, task: &mut BuildTask) {
        task.state = TaskState::Done;
        if self.opts.testing.is_none() {
            // The program is only needed by Testing.OnProgram at report time; drop it now so a task
            // that has finished but is not yet reported does not keep its program alive.
            if let Some(program) = task
                .result
                .as_mut()
                .and_then(|result| result.program.take())
            {
                self.keep_released(release_task_program(program));
            }
        }
    }

    /// PORT: not in Go (determinism). `outputs_overlap` for `tasks`, in
    /// build order.
    fn outputs_overlap(&self, tasks: &[Rc<RefCell<BuildTask>>]) -> bool {
        let configs: Vec<_> = tasks
            .iter()
            .map(|task| task.borrow().resolved.clone())
            .collect();
        // The file system without the build host's cache: that cache keeps
        // each lookup for the whole build, and this one looks up output
        // directories that do not exist yet.
        outputs_overlap(&configs, &self.opts.sys.fs(), &self.compare_paths_options)
    }

    /// PORT: not in Go (perf). Keeps `released` to free later (see
    /// `released`).
    fn keep_released(&self, released: crate::program::ReleasedProgram) {
        self.released.borrow_mut().push(released);
        if self.released.borrow().len() > MAX_KEPT_RELEASED {
            self.free_released();
        }
    }

    /// PORT: not in Go (perf). Frees the oldest kept released program.
    /// False when none is kept.
    fn free_released(&self) -> bool {
        let mut released = self.released.borrow_mut();
        let oldest = (!released.is_empty()).then(|| released.remove(0));
        drop(released);
        oldest.is_some()
    }

    /// PORT: not in Go (perf). Reads the build info files that the
    /// up-to-date checks of `tasks` will read (see
    /// `BuildInfoPrefetch`), on the threads of `pool` (which read some of
    /// them while the graph was made), or else on new ones. None
    /// when there is nothing to gain or the read could differ from the task's
    /// own read: one routine (`--singleThreaded` or `--builders 1`: Go
    /// checks one task at a time), `--force` (no check reads the build
    /// info), a file system other than the OS one (tests), or no `pool` and
    /// fewer than two files. A solution (Go `upToDateStatusTypeSolution`) and a task
    /// that keeps the build info of an earlier cycle (watch) read nothing.
    /// A build info file that two tasks name is left out, so no other task
    /// writes it as its build info. Another task can write it as an
    /// ordinary output: then the check reads it again
    /// (`read_build_info_file`). Names are
    /// compared by key (`PathKeys::build_info_key`, as `outputs_overlap`
    /// does), so two names of one file through a symbolic link, even one
    /// that does not resolve before the build writes the file, are one file.
    /// When a build info key cannot be trusted (a file with more than one
    /// hard link, or a link target with `..` after a name), that file can
    /// be any build info file of the build, so nothing is read.
    /// The threads also make the check parts of each build info, with the
    /// mtimes of its task's TypeScript sources (`StatusPrefetch`).
    fn start_build_info_prefetch(
        &self,
        tasks: &[Rc<RefCell<BuildTask>>],
        pool: Option<PrefetchPool>,
    ) -> Option<BuildInfoPrefetch> {
        let num_routines = usize::try_from(self.num_routines()).unwrap_or(0);
        if !THREADS
            || num_routines < 2
            || self.opts.command.build_options.force.is_true()
            || !is_wrapped_os_fs(&self.opts.sys.fs())
        {
            return None;
        }
        // The file system without the build host's cache (see
        // `outputs_overlap`).
        let fs = self.opts.sys.fs();
        let keys = PathKeys::new(&fs, &self.compare_paths_options);
        let mut named: FxHashMap<String, usize> = FxHashMap::default();
        let mut reads: Vec<(String, Path, BuildInfoRead)> = Vec::new();
        for task in tasks {
            let task = task.borrow();
            let path = self.to_path(&task.config);
            let Some(resolved) = &task.resolved else {
                continue;
            };
            let name = resolved.get_build_info_file_name();
            if name.is_empty() {
                continue;
            }
            // PORT: perf. A prefetch thread found most keys before the graph
            // was made, as this does.
            let build_info_key = match pool
                .as_ref()
                .and_then(|pool| pool.build_info_key(&path, &name))
            {
                Some(key) => key,
                None => keys.build_info_key(&name),
            }?;
            *named.entry(build_info_key.clone()).or_default() += 1;
            let build_info_path = self.to_path(&name);
            let keeps = task
                .build_info_entry
                .as_ref()
                .is_some_and(|entry| entry.path == build_info_path);
            if !keeps && let Some(read) = BuildInfoRead::of(resolved) {
                reads.push((build_info_key, path, read));
            }
        }
        let reads: Vec<(Path, BuildInfoRead)> = reads
            .into_iter()
            .filter_map(|(key, path, read)| (named[&key] == 1).then_some((path, read)))
            .collect();
        if reads.is_empty() || (pool.is_none() && reads.len() < 2) {
            return None;
        }
        // The checks store about this many mtimes; the map grows once.
        let inputs: usize = reads.iter().map(|(_, read)| read.input_files.len()).sum();
        self.host
            .m_times
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reserve(inputs);
        let pool = pool.unwrap_or_else(|| PrefetchPool::start_reads(&self.compare_paths_options));
        let slots = pool.finish_reads(reads)?;
        Some(BuildInfoPrefetch {
            slots,
            threads: Threads::default(),
        })
    }

    // Go: build/buildtask.go:126 (*BuildTask).report, the orchestrator part
    // (see `BuildTask::report`). After a cancel Go only drops `task.result`
    // (build/orchestrator.go:998).
    fn report_task(
        &self,
        ctx: &Context,
        task: &mut BuildTask,
        build_result: &mut OrchestratorResult,
    ) {
        let (mut result, errors) = task.report();
        if ctx.err().is_none() {
            self.report_task_result(&mut result, errors, build_result);
        }
        // Go drops `t.result` here (`t.result = nil`).
        if let Some(program) = result.program {
            self.keep_released(release_task_program(program));
        }
    }

    fn report_task_result(
        &self,
        result: &mut TaskResult,
        errors: Vec<Diagnostic>,
        build_result: &mut OrchestratorResult,
    ) {
        if !errors.is_empty() {
            build_result.errors.extend(errors);
        }
        let _ = self
            .opts
            .sys
            .writer()
            .borrow_mut()
            .write_all(&result.builder.borrow());
        if result.exit_status.code() > build_result.result.status.code() {
            build_result.result.status = result.exit_status;
        }
        if let Some(statistics) = &result.statistics {
            build_result.statistics.aggregate(statistics);
        }
        // If we built the program, or updated timestamps, or had errors, we need to
        // delete files that are no longer needed
        match result.build_kind {
            BuildKind::Program => {
                // PORT: testing. The program is current for the call, as
                // the test reads its files.
                if let (Some(testing), Some(program)) = (&self.opts.testing, &result.program) {
                    let _scope = crate::core::enter_program(Some(program.get_program()));
                    testing.on_program(program);
                }
                build_result.statistics.projects_built += 1
            }
            BuildKind::Pseudo => build_result.statistics.timestamp_updates += 1,
            BuildKind::None => {}
        }
        build_result
            .files_to_delete
            .append(&mut result.files_to_delete);
    }

    // Go: build/orchestrator.go:1085 (*Orchestrator).createBuilderStatusReporter
    // PORT: `writer` is Go `o.getWriter(task)` (build/orchestrator.go:972):
    // the builder of the task's result, or the system's writer.
    fn create_builder_status_reporter(&self, writer: Writer) -> DiagnosticReporter {
        create_builder_status_reporter(
            self.opts.sys.clone(),
            writer,
            &self.opts.command.locale(),
            &self.opts.command.compiler_options,
            self.opts.testing.clone(),
        )
    }

    // Go: build/orchestrator.go:1089 (*Orchestrator).createDiagnosticReporter
    fn create_diagnostic_reporter(&self, writer: Writer) -> DiagnosticReporter {
        create_diagnostic_reporter(
            &*self.opts.sys,
            writer,
            &self.opts.command.locale(),
            &self.opts.command.compiler_options,
        )
    }

    // Go: `incremental.NewBuildInfoReader(o.host).ReadBuildInfo(config)`
    // (uncached read from disk).
    // PORT: with what a prefetch thread made from the build info for the
    // check (`StatusPrefetch`). When a task of this build wrote the build
    // info file after the prefetch (another project's output with this
    // name), the check reads it again, as Go reads it in the check
    // (`BuildHost::written`).
    pub(crate) fn read_build_info_file(
        &self,
        config: &ParsedCommandLine,
    ) -> (Option<Arc<BuildInfo>>, Option<OfThreads<StatusPrefetch>>) {
        if let Some(prefetch) = &mut *self.build_info_prefetch.borrow_mut() {
            let name = config.get_build_info_file_name();
            if let Some((build_info, status_prefetch)) = prefetch.take(&name)
                && !self.host.was_written(&self.to_path(&name))
            {
                return (
                    build_info.map(Arc::new),
                    status_prefetch.map(OfThreads::new),
                );
            }
        }
        let build_info = new_build_info_reader(self.host.clone() as Rc<dyn CompilerHost>)
            .read_build_info(config);
        (build_info.map(Arc::new), None)
    }
}

/// PORT: not in Go (perf). Go checks whether up to `numRoutines` projects
/// are up to date at the same time, each on its goroutine, and each reads
/// and unmarshals its build info file there (`loadOrStoreBuildInfo`). The
/// orchestrator here checks one task at a time, so threads read and parse
/// the build info files first (config_prefetch.rs `BuildInfoRead`), and a
/// task takes the parse of its file (`take`), waiting for it when a thread
/// has not finished it.
///
/// After the parse, the thread does the other parts of the check that need
/// no task state (`StatusPrefetch`): the root info reader, the paths of the
/// file names, and the mtimes of the task's TypeScript sources that are not
/// declaration files, the root files and the files of the build info. A
/// task of a build most often writes no such file, so the mtime is the one
/// that the check would read later; `StatusPrefetch::read_m_times` names
/// the exceptions and how the check reads those files again. A build info
/// file is read for one task only (`start_build_info_prefetch`), so no
/// other task writes it as its build info. When another task writes it as
/// an ordinary output, the check reads it again (`read_build_info_file`).
struct BuildInfoPrefetch {
    slots: FxHashMap<String, Arc<BuildInfoSlot>>,
    threads: Threads,
}

/// The most released programs that `Orchestrator::released` keeps.
const MAX_KEPT_RELEASED: usize = 4;

/// PORT: not in Go (perf). Sends the build order index of its task when it
/// drops (see `build_all_tasks`).
struct ReadySignal {
    index: usize,
    ready: goport_cell::channel::Sender<usize>,
}

impl Drop for ReadySignal {
    fn drop(&mut self) {
        let _ = self.ready.send(self.index);
    }
}

impl BuildInfoPrefetch {
    /// The build info of `name` that a thread read, and its check parts,
    /// once: `None` when it is not prefetched, was taken, or its read
    /// panicked; then the caller reads it. Waits for the thread that reads
    /// it.
    fn take(&mut self, name: &str) -> Option<BuildInfoResult> {
        self.slots.remove(name)?.take()
    }
}

// Go: build/orchestrator.go:1093 NewOrchestrator
pub fn new_orchestrator(opts: Options) -> Orchestrator {
    // Go: the `comparePathsOptions` field of the `Orchestrator` literal.
    let compare_paths_options = ComparePathsOptions {
        current_directory: opts.sys.get_current_directory(),
        use_case_sensitive_file_names: opts.sys.fs().use_case_sensitive_file_names(),
    };
    let host = Rc::new(BuildHost::new(
        opts.sys.clone(),
        opts.command.clone(),
        compare_paths_options.clone(),
    ));
    let mut orchestrator = Orchestrator {
        opts,
        compare_paths_options,
        host,
        content_mapper_host: None,
        tasks: FxHashMap::default(),
        order: Vec::new(),
        errors: Vec::new(),
        error_summary_reporter: None,
        watch_status_reporter: None,
        wm: None,
        schedule_order: Vec::new(),
        cycle_start: None,
        graph_generated: false,
        build_info_prefetch: RefCell::new(None),
        prefetch_pool: RefCell::new(None),
        released: RefCell::default(),
        ends_process: std::cell::Cell::new(false),
    };
    if orchestrator.watches() {
        orchestrator.watch_status_reporter = Some(create_watch_status_reporter(
            orchestrator.opts.sys.clone(),
            &orchestrator.opts.command.locale(),
            orchestrator.opts.command.compiler_options.clone(),
            orchestrator.opts.testing.clone(),
        ));
        // PORT: Go passes the method value `opts.Sys.FS().DirectoryExists`.
        let fs = orchestrator.opts.sys.fs();
        let mut wm = new_watch_manager(
            orchestrator.opts.sys.writer(),
            Box::new(move |path: &str| fs.directory_exists(path)),
            orchestrator
                .compare_paths_options
                .use_case_sensitive_file_names,
        );
        // Go: if t, ok := opts.Testing.(CommandLineTestingWithWatchBackend); ok { wm.SetBackend(t.WatchBackend()) }
        // PORT: the test backend comes from `watcher::set_test_watch_backend`.
        if let Some(backend) = crate::execute::watcher::test_watch_backend() {
            wm.set_backend(backend);
        }
        orchestrator.wm = Some(Rc::new(RefCell::new(wm)));
    } else {
        orchestrator.error_summary_reporter = Some(create_report_error_summary(
            &*orchestrator.opts.sys,
            &orchestrator.opts.command.locale(),
            Some(&orchestrator.opts.command.compiler_options),
        ));
    }
    orchestrator
}
