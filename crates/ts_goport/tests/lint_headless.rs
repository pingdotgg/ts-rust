//! `tsgo --lint headless` (`src/lint`): the order of the walk, the answers and the
//! exit codes. Each test has a directory of its own, and a passing test deletes it.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use ts_goport::lint::frames::Source;
use ts_goport::lint::rules::TypedRule;
use ts_goport::lint::walk::RuleSet;
use ts_goport::prelude::*;

/// Writes `files` to a new directory.
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lint_headless_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for (file, text) in files {
        let file = dir.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    dir
}

/// Reports each node of the kinds, with its text.
static NODES: TypedRule = TypedRule {
    name: "nodes",
    kinds: &[
        SyntaxKind::ArrayLiteralExpression,
        SyntaxKind::ObjectLiteralExpression,
        SyntaxKind::NumericLiteral,
    ],
    start: None,
    check: |ctx, node| {
        let range = ctx.trim(node);
        let at = |pos: i32| usize::try_from(pos).unwrap();
        let text = source_file_text(ctx.file)[at(range.pos())..at(range.end())].to_string();
        ctx.report(range, "node", text);
    },
};

/// Reports the type of each number, and one text at the start of the file.
static TYPES: TypedRule = TypedRule {
    name: "types",
    kinds: &[SyntaxKind::NumericLiteral],
    start: Some(|ctx| {
        ctx.report(TextRange::new(0, 0), "start", "start");
    }),
    check: |ctx, node| {
        let t = ctx.type_at(node);
        let text = ctx.checker.type_to_string_exported(t);
        ctx.report(ctx.token(node.pos()), "type", text)
            .help("help")
            .label(TextRange::new(1, 2), "label");
    },
};

/// `<rule>: <text>` of each finding of `rules` in the file `name` with `text`.
fn walk(name: &str, text: &str, rules: &[&'static TypedRule]) -> Vec<String> {
    let config = format!(
        r#"{{"compilerOptions":{{"noLib":true,"types":[],"allowJs":true}},"files":["{name}"]}}"#
    );
    let dir = project(name, &[("tsconfig.json", &config), (name, text)]);
    let rules = Arc::new(RuleSet::new(rules));
    let program = try_load_version(&dir.join("tsconfig.json").to_string_lossy(), |_| {}).unwrap();
    let found = {
        let _scope = enter_program(Some(program));
        let file = *source_files().last().unwrap();
        with_type_checker_for_file(file, move |checker| rules.run(checker, file))
    };
    release_program(program);
    fs::remove_dir_all(dir).unwrap();
    let line = |finding: &ts_goport::lint::frames::Finding| {
        let Source::Rule(rule) = finding.source else {
            panic!("{finding:?}");
        };
        format!("{rule}: {}", finding.text)
    };
    found.iter().map(line).collect()
}

#[test]
fn a_pattern_gets_no_call() {
    let found = |text| walk("a.ts", text, &[&NODES]);
    // A value, and the values in a pattern.
    assert_eq!(
        found("let a, b;\nb = [1, { a: 2 }];\n[a = [3], { x: b = 4, y: [a] }] = [5];\n"),
        [
            "nodes: [1, { a: 2 }]",
            "nodes: 1",
            "nodes: { a: 2 }",
            "nodes: 2",
            "nodes: [3]",
            "nodes: 3",
            "nodes: 4",
            "nodes: [5]",
            "nodes: 5"
        ]
    );
    // Not in the key of a property, and not in what is no part of the pattern.
    assert_eq!(
        found("let a;\n({ [[1][0]]: [a], ...a[[2][0]] } = {});\n"),
        [
            "nodes: [1]",
            "nodes: 1",
            "nodes: 0",
            "nodes: [2]",
            "nodes: 2",
            "nodes: 0",
            "nodes: {}"
        ]
    );
    // The head of a loop. Other operators and parentheses have no pattern.
    assert_eq!(
        found("let a;\nfor ([a] of [[1]]) {}\nfor ([a] in {}) {}\n([a]) = 2;\n[a] += 3;\n"),
        [
            "nodes: [[1]]",
            "nodes: [1]",
            "nodes: 1",
            "nodes: {}",
            "nodes: [a]",
            "nodes: 2",
            "nodes: [a]",
            "nodes: 3"
        ]
    );
}

/// The parser puts the types of `JSDoc` in the tree. The one of an assignment has no
/// call.
#[test]
fn the_types_of_jsdoc_are_in_the_walk() {
    let text = "let a = {};\n/** @type {1} */ a.b = 2;\n/** @type {3} */ const c = 3;\n";
    assert_eq!(
        walk("b.js", text, &[&NODES]),
        ["nodes: {}", "nodes: 2", "nodes: 3", "nodes: 3"]
    );
}

#[test]
fn the_rules_run_in_the_order_of_the_request() {
    assert_eq!(
        walk("c.ts", "f(1, 2);\n", &[&NODES, &TYPES, &NODES]),
        [
            "types: start",
            "nodes: 1",
            "types: 1",
            "nodes: 2",
            "types: 2"
        ]
    );
}

/// The frames, the text of stderr and the exit code.
struct Answer {
    frames: Vec<(u8, String)>,
    stderr: String,
    code: Option<i32>,
}

fn lint(dir: &Path, args: &[&str], request: &str) -> Answer {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tsgo"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It does not read the request after a bad command line.
    let _ = child.stdin.take().unwrap().write_all(request.as_bytes());
    let output = child.wait_with_output().unwrap();
    let mut frames = Vec::new();
    let mut rest = &output.stdout[..];
    while !rest.is_empty() {
        let (head, tail) = rest.split_at(5);
        let length = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
        let (json, tail) = tail.split_at(length);
        frames.push((head[4], String::from_utf8(json.to_vec()).unwrap()));
        rest = tail;
    }
    Answer {
        frames,
        stderr: String::from_utf8(output.stderr).unwrap(),
        code: output.status.code(),
    }
}

/// A request for `files` of `dir` with `rules`.
fn request(dir: &Path, files: &[&str], rules: &[&str]) -> String {
    let paths: Vec<_> = files.iter().map(|file| dir.join(file)).collect();
    let rules: Vec<_> = rules
        .iter()
        .map(|rule| format!(r#"{{"name":"{rule}"}}"#))
        .collect();
    let rules = rules.join(",");
    // The Debug text of a path of ASCII is a JSON string.
    format!(
        r#"{{"version":2,"configs":[{{"file_paths":{paths:?},"rules":[{rules}]}}],
        "source_overrides":null,"report_syntactic":false,"report_semantic":false}}"#
    )
}

const RULE: &[&str] = &["no-for-in-array"];

/// Each way to end: what comes out, and the exit code.
#[test]
fn the_ends_of_a_run() {
    let dir = project(
        "ends",
        &[
            ("a/tsconfig.json", r#"{"compilerOptions":{"types":[]}}"#),
            ("a/a.ts", "export const a = 1;\n"),
            ("b/tsconfig.json", r#"{"compilerOptions":{"nope":1}}"#),
            ("b/b.ts", "export const b = 1;\n"),
            ("c/c.ts", "export const c = 1;\n"),
        ],
    );
    let headless = |text: &str| lint(&dir, &["--lint", "headless", "-fix"], text);

    let good = headless(&request(&dir, &["a/a.ts"], RULE));
    assert!(
        good.frames.is_empty() && good.stderr.is_empty(),
        "{}",
        good.stderr
    );
    assert_eq!(good.code, Some(0));

    // A config with an error gives only this error.
    let config = headless(&request(&dir, &["b/b.ts", "a/a.ts"], RULE));
    assert_eq!(config.code, Some(0), "{}", config.stderr);
    let [(1, frame)] = &config.frames[..] else {
        panic!("{:?}", config.frames);
    };
    let start = r#"{"kind":1,"message":{"id":"tsconfig-error","description":"Invalid tsconfig","help":"Unknown compiler option 'nope'."},"file_path":""#;
    assert!(frame.starts_with(start), "{frame}");
    assert!(
        frame.ends_with(r#"tsconfig.json","range":{"pos":20,"end":26}}"#),
        "{frame}"
    );

    // What cannot be done is an error frame, and never a good end.
    let semantic = request(&dir, &["a/a.ts"], RULE)
        .replace(r#""report_semantic":false"#, r#""report_semantic":true"#);
    for (request, text) in [
        (String::new(), "unexpected EOF"),
        (request(&dir, &["a/a.ts"], &["nope"]), "unknown rule: nope"),
        (request(&dir, &["c/c.ts"], RULE), "no tsconfig has the file"),
        (semantic, "type check"),
    ] {
        let answer = headless(&request);
        let [(0, frame)] = &answer.frames[..] else {
            panic!("{text}: {:?} {}", answer.frames, answer.stderr);
        };
        assert!(
            frame.starts_with(r#"{"error":""#) && frame.contains(text),
            "{frame}"
        );
        assert_eq!(answer.code, Some(1));
    }

    for args in [&["--lint"][..], &["--lint", "headless", "-nope"]] {
        let answer = lint(&dir, args, "");
        assert!(answer.frames.is_empty() && answer.stderr.contains("usage:"));
        assert_eq!(answer.code, Some(1));
    }
    fs::remove_dir_all(dir).unwrap();
}
