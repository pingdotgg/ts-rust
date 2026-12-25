//! `tsgo --lint headless`: the type-aware lint of Oxlint. Oxlint starts this
//! process, writes one JSON request to stdin and reads frames from stdout.
//! Not in Go: the protocol is the one of `tsgolint`.
//!
//! - `request`: the request.
//! - `discover`: which program has a file.
//! - `run`: the work of a request.
//! - `host`: the loads of the programs.
//! - `schedule`: which checker of which program works when.
//! - `effect`: the Effect rules of a request.
//! - `walk`: the walk over a file that calls the typed rules.
//! - `context`: what a typed rule gets, and how it reports.
//! - `rules`: the table of the typed rules, and one file for each rule.
//! - `frames`: the answer.
//!
//! What T3 Code does not use ends the run with an error: a rule or a check that
//! is left out without a word is a missed error.

use crate::execute::tsc::{new_os_system, stdio};
use crate::gostd::Context;
use crate::prelude::*;
use std::io::{Read as _, Write as _};

pub mod context;
pub mod discover;
pub mod effect;
pub mod enums;
pub mod frames;
pub mod host;
pub mod request;
pub mod rules;
pub mod run;
pub mod schedule;
pub mod walk;

const USAGE: &str = "usage: tsgo --lint headless [-fix] [-fix-suggestions] < request.json";

/// `tsgo --lint` with the arguments after it. It gives the exit code: 0, also
/// when a rule reports, and 1 when the run fails.
#[must_use]
pub fn run_command(ctx: &Context, args: &[String]) -> i32 {
    if let Err(message) = check_arguments(args) {
        let _ = writeln!(stdio::Stderr, "{message}\n{USAGE}");
        return 1;
    }
    let sys = match new_os_system() {
        Ok(sys) => Rc::new(sys),
        Err(status) => return status.code(),
    };
    // Oxlint writes the whole request before it reads an answer.
    let mut input = Vec::new();
    let result = match stdio::Stdin.read_to_end(&mut input) {
        Ok(_) => request::parse(&input),
        Err(error) => Err(format!("error reading the request: {error}")),
    };
    let mut out = stdio::Stdout;
    let result = result.and_then(|request| run::run(ctx, &*sys, &request, &mut out));
    let Err(message) = result else {
        return 0;
    };
    let mut frame = Vec::new();
    frames::write_error(&mut frame, &message);
    if let Err(error) = out.write_all(&frame).and_then(|()| out.flush()) {
        let _ = writeln!(stdio::Stderr, "{message}\ncannot write the answer: {error}");
    }
    1
}

/// The flags for fixes are right, but no answer has a fix: Oxlint then shows
/// the error and changes no file.
fn check_arguments(args: &[String]) -> Result<(), String> {
    let mut is_headless = false;
    for arg in args {
        match arg.as_str() {
            "headless" => is_headless = true,
            "-fix" | "--fix" | "-fix-suggestions" | "--fix-suggestions" => {}
            _ => return Err(format!("unknown option: {arg}")),
        }
    }
    if is_headless {
        return Ok(());
    }
    Err("--lint needs headless".to_string())
}
