//! Port of the cancellation tests of internal/execute/tsc/emit_test.go
//! (ts#64085): `TestEmitStopsOnCancellation` and
//! `TestExplainFilesStopsOnCancellation`.
//!
//! PORT: Go passes the context to each method of the program. Here the
//! program holds it (`GoProgram::run_context`), and the tests set it there.

use super::childprog::{in_child, new_program_with_config};
use crate::support::child::new_in_process_test_sys;
use crate::support::runner::TscInput;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use ts_goport::core::{enter_program, prog};
use ts_goport::emitter::program_emit::{EmitOptions, EmitResult};
use ts_goport::execute::tsc::compile::{CompileAndEmitResult, CompileTimes, System};
use ts_goport::execute::tsc::emit::{
    CompilerProgram, EmitInput, ProgramLike, emit_and_report_statistics,
};
use ts_goport::execute::tsc::{ExitStatus, Statistics};
use ts_goport::frontend::tsoptions::new_parsed_command_line;
use ts_goport::frontend::tspath::ComparePathsOptions;
use ts_goport::gostd::Context;
use ts_goport::gostd::context::{self, CancelFunc};
use ts_goport::prelude::*;
use ts_goport::program::new_program_version;

/// Go `EmitAndReportStatistics` for a program of `/project/a.ts` and
/// `/project/b.ts`, with reporters that count. Returns the results and
/// whether something was reported.
fn emit_files(
    ctx: &Context,
    options: CompilerOptions,
    file_names: &[&str],
    program_like: &dyn ProgramLike,
    writer: Rc<RefCell<dyn std::io::Write>>,
) -> (CompileAndEmitResult, Option<Statistics>, bool) {
    let sys = new_in_process_test_sys(&TscInput {
        files: crate::support::runner::file_map! {
            "/project/a.ts" => "export const a = 1;",
            "/project/b.ts" => "export const b = 2;",
        },
        cwd: "/project".into(),
        ..Default::default()
    });
    let config = Rc::new(new_parsed_command_line(
        Arc::new(options),
        file_names.iter().map(|name| name.to_string()).collect(),
        None,
        ComparePathsOptions {
            use_case_sensitive_file_names: true,
            current_directory: "/project".to_string(),
        },
    ));
    let program = new_program_with_config(System::fs(&*sys), "/project", config.clone());
    let program = new_program_version(&program, None);
    program.set_run_context(ctx);
    let _scope = enter_program(Some(program));
    let reported = Rc::new(Cell::new(false));
    let (report_diagnostic, report_error_summary) = (reported.clone(), reported.clone());
    let (result, statistics) = emit_and_report_statistics(
        ctx,
        &EmitInput {
            sys: &*sys,
            program_like,
            config: Some(&*config),
            report_diagnostic: Rc::new(move |_: &Diagnostic| report_diagnostic.set(true)),
            report_error_summary: Rc::new(move |_: &[Diagnostic]| report_error_summary.set(true)),
            writer,
            write_file: None,
            compile_times: Rc::new(RefCell::new(CompileTimes::default())),
            testing: None,
            testing_m_times_cache: None,
        },
    );
    (result, statistics, reported.get())
}

// Go: tsc/emit_test.go:25 cancellingProgram
struct CancellingProgram {
    cancel: CancelFunc,
    phase: &'static str,
    checks: Cell<usize>,
    emits: Cell<usize>,
}

impl ProgramLike for CancellingProgram {
    fn options(&self) -> &'static CompilerOptions {
        CompilerProgram.options()
    }
    fn bind_source_files(&self) {
        CompilerProgram.bind_source_files();
    }
    fn get_global_diagnostics(&self) -> Vec<Diagnostic> {
        Vec::new()
    }
    fn get_semantic_diagnostics(&self, _file: Node) -> Vec<Diagnostic> {
        self.checks.set(self.checks.get() + 1);
        if self.phase == "check" {
            (self.cancel)();
            assert!(prog().is_cancelled());
        }
        Vec::new()
    }
    fn get_declaration_diagnostics(&self, file: Node) -> Vec<Diagnostic> {
        CompilerProgram.get_declaration_diagnostics(file)
    }
    fn emit(&self, _options: EmitOptions) -> EmitResult {
        self.emits.set(self.emits.get() + 1);
        if self.phase == "emit" {
            (self.cancel)();
            assert!(prog().is_cancelled());
        }
        EmitResult::default()
    }
}

// Go: tsc/emit_test.go:62 TestEmitStopsOnCancellation
fn emit_stops_on_cancellation(phase: &'static str) {
    let (ctx, cancel) = context::with_cancel(&context::background());
    if phase == "before" {
        cancel();
    }
    let program_like = CancellingProgram {
        cancel,
        phase,
        checks: Cell::new(0),
        emits: Cell::new(0),
    };
    let output: Rc<RefCell<Vec<u8>>> = Rc::default();
    let (result, statistics, reported) = emit_files(
        &ctx,
        CompilerOptions {
            no_lib: Tristate::True,
            extended_diagnostics: Tristate::True,
            ..Default::default()
        },
        &["/project/a.ts"],
        &program_like,
        output.clone(),
    );
    assert_eq!(result.status, ExitStatus::Cancelled);
    assert!(result.emit_result.emit_skipped);
    assert!(statistics.is_none());
    assert!(!reported);
    assert_eq!(output.borrow().len(), 0);
    assert_eq!(program_like.checks.get(), usize::from(phase != "before"));
    assert_eq!(program_like.emits.get(), usize::from(phase == "emit"));
}

#[test]
fn test_emit_stops_on_cancellation_before() {
    in_child(
        module_path!(),
        "test_emit_stops_on_cancellation_before",
        || emit_stops_on_cancellation("before"),
    );
}

#[test]
fn test_emit_stops_on_cancellation_check() {
    in_child(
        module_path!(),
        "test_emit_stops_on_cancellation_check",
        || emit_stops_on_cancellation("check"),
    );
}

#[test]
fn test_emit_stops_on_cancellation_emit() {
    in_child(
        module_path!(),
        "test_emit_stops_on_cancellation_emit",
        || emit_stops_on_cancellation("emit"),
    );
}

// Go: tsc/emit_test.go:110 cancellingListingWriter
struct CancellingListingWriter {
    text: Vec<u8>,
    cancel: CancelFunc,
    cancel_after: usize,
    writes: usize,
}

impl std::io::Write for CancellingListingWriter {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.text.extend_from_slice(text);
        self.writes += 1;
        if self.writes == self.cancel_after {
            (self.cancel)();
        }
        Ok(text.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// Go: tsc/emit_test.go:126 TestExplainFilesStopsOnCancellation
fn explain_files_stops_on_cancellation(cancel_after: usize) {
    let (ctx, cancel) = context::with_cancel(&context::background());
    let output = Rc::new(RefCell::new(CancellingListingWriter {
        text: Vec::new(),
        cancel,
        cancel_after,
        writes: 0,
    }));
    let (result, statistics, reported) = emit_files(
        &ctx,
        CompilerOptions {
            no_lib: Tristate::True,
            list_files_only: Tristate::True,
            explain_files: Tristate::True,
            ..Default::default()
        },
        &["/project/a.ts", "/project/b.ts"],
        &CompilerProgram,
        output.clone(),
    );
    assert_eq!(result.status, ExitStatus::Cancelled);
    assert!(statistics.is_none());
    assert!(!reported);
    let output = output.borrow();
    let text = String::from_utf8_lossy(&output.text);
    assert_eq!(output.writes, cancel_after, "{text}");
    assert!(text.starts_with("a.ts\n"), "{text}");
    assert!(!text.contains("b.ts"), "{text}");
}

#[test]
fn test_explain_files_stops_on_cancellation_writes_1() {
    in_child(
        module_path!(),
        "test_explain_files_stops_on_cancellation_writes_1",
        || explain_files_stops_on_cancellation(1),
    );
}

#[test]
fn test_explain_files_stops_on_cancellation_writes_2() {
    in_child(
        module_path!(),
        "test_explain_files_stops_on_cancellation_writes_2",
        || explain_files_stops_on_cancellation(2),
    );
}
