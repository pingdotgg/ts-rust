//! Print scopes (n1free): the checker frees the nodes of each to-string call
//! when the call ends (`ast::enter_print_scope`, `PrintScope` in
//! `checker/printer_impl.rs`), as Go `getNodeBuilder`'s `release` lets the GC
//! take them. The next call uses the same memory, so a read of a freed node
//! gives a wrong text.
//!
//! The fixture `fixtures/print_scope` (the n1note scratch project) has 27
//! errors that print object, mapped, conditional, tuple, generic signature,
//! type predicate, class, enum, late-bound key and long-union types. Its
//! to-string calls pin (a serialized type stored under an enclosing
//! declaration), hit that cache, and make fake scopes (n1note probe: 159
//! calls, 7 pinned, 10 cache hits, 4 fake scopes). The expected text and
//! d.ts files are the output of `tsgo-oracle-fed0bf24149f` (Go N') on the
//! same files: `-p tsconfig.json --pretty false`, and
//! `-p tsconfig.decl.json --pretty false --outDir <dir>`, run in the
//! fixture dir. `types.txt` has the `display` text of each type of the
//! `types_0.json` that the npm build of `typescript@7.2.0-dev.20261208.1`
//! writes with `-p tsconfig.json --singleThreaded --generateTrace <dir>`:
//! one line per type, empty for a type with no such text. Only anonymous
//! object types and literal types have one (ts#65685).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/print_scope");

/// A new directory under the system temp dir.
fn scratch_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("goport-print-scope-{}-{nanos}", std::process::id()));
    fs::create_dir(&dir).unwrap_or_else(|error| panic!("create {}: {error}", dir.display()));
    dir
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn expected(name: &str) -> String {
    read(&Path::new(FIXTURE).join("expected").join(name))
}

/// Runs `tsgo` in the fixture dir with `args`. It must print Go's
/// diagnostics, exit with 2 and not panic.
fn assert_go_diagnostics(args: &[&str]) {
    let run = Command::new(env!("CARGO_BIN_EXE_tsgo"))
        .current_dir(FIXTURE)
        .args(args)
        .output()
        .expect("run tsgo");
    assert_eq!(String::from_utf8_lossy(&run.stderr), "", "{args:?}: stderr");
    assert_eq!(run.status.code(), Some(2), "{args:?}: exit code");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        expected("diagnostics.txt"),
        "{args:?}: diagnostics"
    );
}

#[test]
fn print_scope_diagnostics_are_go_text() {
    for checkers in [&["--singleThreaded"][..], &["--checkers", "4"]] {
        let mut args = vec!["-p", "tsconfig.json", "--pretty", "false"];
        args.extend_from_slice(checkers);
        assert_go_diagnostics(&args);
        // The same text without truncation (the long union fits).
        args.push("--noErrorTruncation");
        assert_go_diagnostics(&args);
    }
}

#[test]
fn print_scope_declaration_emit_is_go_text() {
    for checkers in [&["--singleThreaded"][..], &["--checkers", "4"]] {
        let out = scratch_dir();
        let out_dir = out.to_str().expect("utf-8 temp dir");
        let mut args = vec![
            "-p",
            "tsconfig.decl.json",
            "--pretty",
            "false",
            "--outDir",
            out_dir,
        ];
        args.extend_from_slice(checkers);
        assert_go_diagnostics(&args);
        for name in ["a.d.ts", "b.d.ts"] {
            assert_eq!(
                read(&out.join(name)),
                expected(name),
                "{checkers:?}: {name}"
            );
        }
        fs::remove_dir_all(&out)
            .unwrap_or_else(|error| panic!("remove {}: {error}", out.display()));
    }
}

#[test]
fn print_scope_trace_types_do_not_change() {
    let out = scratch_dir();
    let out_dir = out.to_str().expect("utf-8 temp dir");
    assert_go_diagnostics(&[
        "-p",
        "tsconfig.json",
        "--pretty",
        "false",
        "--singleThreaded",
        "--generateTrace",
        out_dir,
    ]);
    // One type per line, with `display` as the last field.
    let types: Vec<String> = read(&out.join("types_0.json"))
        .lines()
        .map(|line| {
            let display = line
                .split_once(r#""display":"#)
                .map_or("", |(_, text)| text);
            display.trim_end_matches(['}', ',', ']']).to_string()
        })
        .collect();
    assert_eq!(types, expected("types.txt").lines().collect::<Vec<_>>());
    fs::remove_dir_all(&out).unwrap_or_else(|error| panic!("remove {}: {error}", out.display()));
}
