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

/// A rule that panics, on the thread of a checker.
static PANICS: TypedRule = TypedRule {
    name: "panics",
    kinds: &[SyntaxKind::NumericLiteral],
    start: None,
    check: |_, _| panic!("a rule has failed"),
};

/// The panic of a checker goes on in the thread that waits for it, which ends the
/// process (`the_ends_of_a_run`).
#[test]
fn a_panic_in_a_rule_ends_the_run() {
    let end = std::panic::catch_unwind(|| walk("d.ts", "1;\n", &[&PANICS]));
    let panic = end.expect_err("the walk ended well");
    assert_eq!(panic.downcast_ref(), Some(&"a rule has failed"));
}

/// The frames, the text of stderr and the exit code.
struct Answer {
    frames: Vec<(u8, String)>,
    stderr: String,
    code: Option<i32>,
}

impl Answer {
    /// The findings of a good run, each as `<file> <start>-<end> <rule or code>`.
    fn findings(&self) -> Vec<String> {
        assert_eq!(self.code, Some(0), "{:?} {}", self.frames, self.stderr);
        assert_eq!(self.stderr, "");
        let short = |(kind, frame): &(u8, String)| {
            assert_eq!(*kind, 1, "{frame}");
            let field = |name: &str| {
                let (_, rest) = frame.split_once(&format!("\"{name}\":"))?;
                Some(&rest[..rest.find([',', '}'])?])
            };
            let text = |name: &str| Some(field(name)?.trim_matches('"'));
            let path = text("file_path").unwrap();
            let rule = text("rule").or(text("id")).unwrap();
            match (field("pos"), field("end")) {
                (Some(start), Some(end)) => format!("{path} {start}-{end} {rule}"),
                _ => format!("{path} {rule}"),
            }
        };
        self.frames.iter().map(short).collect()
    }
}

fn lint(dir: &Path, args: &[&str], request: &str) -> Answer {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tsgo"));
    command.env_remove("GOPORT_TRACE");
    lint_with(&mut command, dir, args, request)
}

fn lint_with(command: &mut Command, dir: &Path, args: &[&str], request: &str) -> Answer {
    let mut child = command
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
    // The paths of the request, and the ones that the compiler has made of them.
    let native = format!("{:?}", dir.join("").to_string_lossy());
    let native = native.trim_matches('"').to_string();
    let slashes = native.replace("\\\\", "/");
    while !rest.is_empty() {
        let (head, tail) = rest.split_at(5);
        let length = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
        let (json, tail) = tail.split_at(length);
        let json = String::from_utf8(json.to_vec()).unwrap();
        frames.push((head[4], json.replace(&native, "").replace(&slashes, "")));
        rest = tail;
    }
    Answer {
        frames,
        stderr: String::from_utf8(output.stderr).unwrap(),
        code: output.status.code(),
    }
}

/// A request for the type check of `files` of `dir`, and for `rules`.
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
        "source_overrides":null,"report_syntactic":true,"report_semantic":true}}"#
    )
}

/// The findings of `rules` in `listed`, in a new project `name` with `files`.
fn findings(name: &str, files: &[(&str, &str)], listed: &[&str], rules: &[&str]) -> Vec<String> {
    let dir = project(name, files);
    let found = lint(&dir, HEADLESS, &request(&dir, listed, rules)).findings();
    fs::remove_dir_all(dir).unwrap();
    found
}

const HEADLESS: &[&str] = &["--lint", "headless"];
const RULE: &[&str] = &["no-for-in-array"];
/// Its code: TS2322 at 20.
const WRONG: &str = "export let a: string = 1;\n";

/// Each way to end: what comes out, and the exit code.
#[test]
fn the_ends_of_a_run() {
    let dir = project(
        "ends",
        &[
            ("a/tsconfig.json", r#"{"compilerOptions":{"types":[]}}"#),
            ("a/a.ts", "export const a = 1;\n"),
            // Go panics here (`tests/go_nil_signal.rs`).
            ("b/tsconfig.json", r#"[{"files":[]}]"#),
            ("b/b.ts", "export const b = 1;\n"),
        ],
    );
    let headless = |text: &str| lint(&dir, &["--lint", "headless", "-fix"], text);
    assert!(
        headless(&request(&dir, &["a/a.ts"], RULE))
            .findings()
            .is_empty()
    );

    // What cannot be done is an error frame, and never a good end. What is before
    // it is right: the answer of each program goes out when it is there.
    let good = request(&dir, &["a/a.ts"], RULE);
    for (request, text) in [
        (String::new(), "unexpected EOF"),
        (request(&dir, &["a/a.ts"], &["nope"]), "unknown rule: nope"),
        (
            good.replace(r#"array"}"#, r#"array","options":[1]}"#),
            "options",
        ),
        (
            good.replace("overrides\":null", "overrides\":{\"/a.ts\":\"\"}"),
            "source_overrides",
        ),
        (request(&dir, &["gone.ts"], RULE), "gone.ts' to be in"),
        (request(&dir, &["a/gone.ts"], &[]), "a/gone.ts' to be in"),
    ] {
        let answer = headless(&request);
        let [(0, frame)] = &answer.frames[..] else {
            panic!("{text}: {:?} {}", answer.frames, answer.stderr);
        };
        assert!(
            frame.starts_with(r#"{"error":""#) && frame.contains(text),
            "{frame}"
        );
        assert_eq!((answer.code, &*answer.stderr), (Some(1), ""));
    }

    let panic = headless(&request(&dir, &["b/b.ts"], RULE));
    assert!(panic.frames.is_empty() && panic.stderr.starts_with("panic: "));
    assert_eq!(panic.code, Some(ts_goport::core::EXIT_GO_PANIC));

    for args in [
        &["--lint"][..],
        &["--lint", "headless", "-nope"],
        &["--lint", "headless", "-debug", "timings"],
    ] {
        let answer = lint(&dir, args, "");
        assert!(answer.frames.is_empty() && answer.stderr.contains("usage:"));
        assert_eq!(answer.code, Some(1));
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A run that something else ends has no good exit code: the process that does the
/// work is killed (`bin/tsgo.rs`, `launch`), or nobody reads the answer.
#[cfg(target_os = "linux")]
#[test]
fn a_killed_run() {
    use rustix::process::{Pid, Signal, kill_process};
    use std::os::unix::process::ExitStatusExt as _;
    let dir = project("killed", &[("a.ts", WRONG)]);
    let start = |launch: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tsgo"));
        command.env("GOPORT_LAUNCH", launch).args(HEADLESS);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        command.current_dir(&dir).spawn().unwrap()
    };

    let mut launcher = start("1");
    let children = format!("/proc/{0}/task/{0}/children", launcher.id());
    let limit = std::time::Instant::now() + std::time::Duration::from_mins(1);
    let child = loop {
        assert!(std::time::Instant::now() < limit, "no worker");
        let text = fs::read_to_string(&children).unwrap();
        if let Some(child) = text.split_whitespace().next() {
            break child.parse().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    // It waits for the request.
    kill_process(Pid::from_raw(child).unwrap(), Signal::KILL).unwrap();
    assert!(!launcher.wait().unwrap().success());

    let mut unread = start("0");
    drop(unread.stdout.take());
    let mut stdin = unread.stdin.take().unwrap();
    stdin
        .write_all(request(&dir, &["a.ts"], &[]).as_bytes())
        .unwrap();
    drop(stdin);
    let end = unread.wait().unwrap();
    assert_eq!(end.signal(), Some(Signal::PIPE.as_raw()), "{end}");
    fs::remove_dir_all(dir).unwrap();
}

/// The text of the frames, and their order: the projects by name, the files of a
/// project by name, the type errors of a file by place, and last the errors with
/// no file. The files without a config are the last project.
#[test]
fn the_frames_of_the_type_check() {
    let dir = project(
        "types",
        &[
            (
                "z/tsconfig.json",
                r#"{"compilerOptions":{"strict":true},"exclude":["c.ts"]}"#,
            ),
            // The places count bytes.
            (
                "z/b.ts",
                "const s = `é😀`;\nexport const a: { b: { c: string } } = { b: { c: s.length } };\nlet x = ;\n",
            ),
            ("z/a.ts", "// @ts-expect-error\nexport { b } from './c';\n"),
            // It is in the program and not in the request.
            ("z/c.ts", "export const b: string = 1;\n"),
            ("y/tsconfig.json", r#"{"compilerOptions":{"nope":1}}"#),
            ("y/a.ts", WRONG),
            (
                "x/tsconfig.json",
                r#"{"compilerOptions":{"noLib":true,"types":[]},"files":["a.ts"]}"#,
            ),
            ("x/a.ts", WRONG),
            ("n.ts", "let a: string = null;\nexport {};\n"),
        ],
    );
    let files = ["n.ts", "z/b.ts", "z/a.ts", "y/a.ts", "x/a.ts"];
    let answer = lint(&dir, HEADLESS, &request(&dir, &files, &[]));
    assert_eq!((answer.code, &*answer.stderr), (Some(0), ""));
    let global = |name: &str| {
        format!(
            r#"{{"kind":1,"message":{{"id":"TS2318","description":"Cannot find global type '{name}'."}},"file_path":"x/tsconfig.json","category":"error"}}"#
        )
    };
    let error = |file: &str, code: &str, text: &str, pos: i32, end: i32| {
        format!(
            r#"{{"kind":1,"message":{{"id":"{code}","description":"{text}"}},"file_path":"{file}","category":"error","range":{{"pos":{pos},"end":{end}}}}}"#
        )
    };
    let number = "Type 'number' is not assignable to type 'string'.";
    let mut expected = vec![error("x/a.ts", "TS2322", number, 11, 12)];
    expected.extend(
        [
            "Array",
            "Boolean",
            "CallableFunction",
            "Function",
            "IArguments",
            "NewableFunction",
            "Number",
            "Object",
            "RegExp",
            "String",
        ]
        .map(global),
    );
    expected.push(
        r#"{"kind":1,"message":{"id":"tsconfig-error","description":"Invalid tsconfig","help":"Unknown compiler option 'nope'."},"file_path":"y/tsconfig.json","range":{"pos":20,"end":26}}"#
            .to_string(),
    );
    expected.push(error(
        "z/a.ts",
        "TS2578",
        "Unused '@ts-expect-error' directive.",
        0,
        19,
    ));
    // The errors of the parser come first.
    expected.push(error("z/b.ts", "TS1109", "Expression expected.", 91, 92));
    expected.push(error("z/b.ts", "TS2322", number, 66, 67));
    expected.push(error(
        "n.ts",
        "TS2322",
        "Type 'null' is not assignable to type 'string'.",
        4,
        5,
    ));
    let frames: Vec<_> = answer.frames.iter().map(|(_, frame)| frame).collect();
    assert_eq!(frames, expected.iter().collect::<Vec<_>>());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_project_of_a_file() {
    // A nearer config does not have it, one is not JSON, and one ends the search.
    // Without a config the options are strict.
    let loose = r#"{"compilerOptions":{"strict":false}}"#;
    let other = r#"{"include":["src"]}"#;
    let any = "export function f(x) {}\n";
    assert_eq!(
        findings(
            "nearest",
            &[
                ("tsconfig.json", loose),
                ("a/tsconfig.json", other),
                ("a/a.ts", any),
                ("b/tsconfig.json", "{ no"),
                ("b/jsconfig.json", r#"{"compilerOptions":{"strict":true}}"#),
                ("b/b.ts", any),
                (
                    "c/tsconfig.json",
                    r#"{"compilerOptions":{"disableSolutionSearching":true},"include":["src"]}"#
                ),
                ("c/c.ts", any),
            ],
            &["a/a.ts", "b/b.ts", "c/c.ts"],
            &[],
        ),
        ["b/b.ts 18-19 TS7006", "c/c.ts 18-19 TS7006"]
    );
    // The references of a config, at each depth. `b.ts` reads the source of `a.ts`.
    assert_eq!(
        findings(
            "references",
            &[
                (
                    "tsconfig.json",
                    r#"{"files":[],"references":[{"path":"b"}]}"#
                ),
                (
                    "a/tsconfig.json",
                    r#"{"compilerOptions":{"composite":true,"outDir":"out"}}"#
                ),
                ("a/a.ts", WRONG),
                (
                    "b/tsconfig.json",
                    r#"{"compilerOptions":{"composite":true},"include":["src"],"references":[{"path":"../a"}]}"#
                ),
                (
                    "b/src/b.ts",
                    "import { a } from '../../a/a';\nexport const b: number = a;\n"
                ),
                ("b/none.ts", WRONG),
            ],
            &["a/a.ts", "b/src/b.ts", "b/none.ts"],
            &[],
        ),
        [
            "a/a.ts 11-12 TS2322",
            "b/src/b.ts 44-45 TS2322",
            "b/none.ts 11-12 TS2322"
        ]
    );
}

/// A file is no root when the same name has a better extension. The program can have
/// it all the same. If not, it has the options of a file without a config, which are
/// strict.
#[test]
fn a_file_beside_one_with_a_better_extension() {
    let any = "export function f(x) {}\n";
    let files = [
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"strict":false,"jsx":"preserve"}}"#,
        ),
        ("a.ts", "export {};\n"),
        ("a.tsx", any),
        ("b.ts", "export {};\n"),
        ("b.tsx", any),
        ("use.ts", "import './b.jsx';\n"),
    ];
    assert_eq!(
        findings("shadowed", &files, &["a.tsx", "b.tsx"], &[]),
        ["a.tsx 18-19 TS7006"]
    );
    // The error of the config is for the files that it has.
    let bad = [("tsconfig.json", r#"{"compilerOptions":{"nope":1}}"#)];
    let bad = [&bad[..], &files[1..]].concat();
    assert_eq!(
        findings("shadowed_bad", &bad, &["a.tsx"], &[]),
        ["a.tsx 18-19 TS7006"]
    );
}

/// The declaration errors come after the check, and are in the place of the others.
#[test]
fn the_errors_of_declarations() {
    assert_eq!(
        findings(
            "declarations",
            &[
                (
                    "tsconfig.json",
                    r#"{"compilerOptions":{"composite":true,"strict":true}}"#
                ),
                (
                    "a.ts",
                    "export const a = class { private b = 1 };\nexport const c: string = 1;\n"
                ),
            ],
            &["a.ts"],
            &[],
        ),
        ["a.ts 13-14 TS4094", "a.ts 55-56 TS2322"]
    );
}

/// The errors of the config that only the program finds.
#[test]
fn the_errors_of_a_program() {
    let dir = project(
        "program",
        &[
            ("tsconfig.json", r#"{"compilerOptions":{"target":"es5"}}"#),
            ("a.ts", WRONG),
        ],
    );
    let answer = lint(&dir, HEADLESS, &request(&dir, &["a.ts"], RULE));
    assert_eq!(answer.findings(), ["tsconfig.json 29-34 tsconfig-error"]);
    let (_, frame) = &answer.frames[0];
    let help = "Please remove it from your configuration.\\nSee https://github.com/oxc-project/tsgolint/issues/351 for more information.\"";
    assert!(frame.contains(help), "{frame}");
    fs::remove_dir_all(dir).unwrap();
}

/// The findings go out under the text of the request.
#[test]
fn a_file_with_two_paths() {
    let dir = project("paths", &[("a.ts", WRONG), ("b.ts", WRONG)]);
    let text = r#"{"version":2,"configs":[{"file_paths":["./b.ts","x/../a.ts","a.ts"]}],"report_semantic":true}"#;
    assert_eq!(
        lint(&dir, HEADLESS, text).findings(),
        [
            "x/../a.ts 11-12 TS2322",
            "a.ts 11-12 TS2322",
            "./b.ts 11-12 TS2322"
        ]
    );
    fs::remove_dir_all(dir).unwrap();
}

/// An `Effect` for the rules: they look only at its name and at this property.
const EFFECT: [(&str, &str); 2] = [
    (
        "node_modules/effect/package.json",
        r#"{"name":"effect","version":"4.0.0","exports":{"./*":"./*.d.ts"}}"#,
    ),
    (
        "node_modules/effect/Effect.d.ts",
        r#"export interface Effect<out A, out E = never, out R = never> {
  readonly "~effect/Effect": {
    readonly _A: (_: never) => A;
    readonly _E: (_: never) => E;
    readonly _R: (_: never) => R;
  };
}
export declare const succeed: <A>(value: A) => Effect<A>;
export declare const fail: <E>(error: E) => Effect<never, E>;
export declare const gen: <E extends Effect<any, any, any>, A>(
  body: () => Generator<E, A, never>,
) => Effect<A>;
"#,
    ),
];

fn effect_project<'a>(files: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    [&EFFECT[..], files].concat()
}

const EFFECT_RULES: &[&str] = &[
    "effecttsgo/floating-effect",
    "effecttsgo/global-date",
    "effecttsgo/missing-effect-error",
    "effecttsgo/missing-star-in-yield-effect-gen",
    "no-for-in-array",
];

const EFFECT_CONFIG: &str = r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","target":"es2022"}}"#;

/// The text without the name of the rule at its end, and a label for the place in
/// the same file. The rules come in the order of the request.
#[test]
fn the_frames_of_the_effect_rules() {
    let text = "import * as Effect from 'effect/Effect';
export const e = Effect.gen(function* () { yield Effect.succeed(1); });
Effect.succeed(Date.now());
";
    let dir = project(
        "effect",
        &effect_project(&[("tsconfig.json", EFFECT_CONFIG), ("a.ts", text)]),
    );
    let rules = [EFFECT_RULES[3], EFFECT_RULES[1], EFFECT_RULES[0]];
    let answer = lint(&dir, HEADLESS, &request(&dir, &["a.ts"], &rules));
    let frame = |id: &str, text: &str, pos: i32, end: i32, rule: &str, more: &str| {
        format!(
            r#"{{"kind":0,"message":{{"id":"{id}","description":"{text}"}},"file_path":"a.ts","range":{{"pos":{pos},"end":{end}}},"rule":"effecttsgo/{rule}"{more}}}"#
        )
    };
    let expected = [
        frame(
            "TS377008",
            "This uses `yield` for an `Effect` value. `yield*` is the Effect-aware form in this context.",
            84,
            89,
            "missing-star-in-yield-effect-gen",
            r#","labeled_ranges":[{"label":"Inside this Effect generator.","range":{"pos":69,"end":77}}]"#,
        ),
        frame(
            "TS377066",
            "This code uses `Date.now()`, time access is represented through `Clock` from Effect.",
            128,
            138,
            "global-date",
            "",
        ),
        frame(
            "TS377001",
            "This Effect value is neither yielded nor used in an assignment.",
            113,
            139,
            "floating-effect",
            "",
        ),
    ];
    let frames: Vec<_> = answer.frames.iter().map(|(_, frame)| frame).collect();
    assert_eq!(frames, expected.iter().collect::<Vec<_>>());
    fs::remove_dir_all(dir).unwrap();
}

/// The request decides which rules run and that they are errors. The severities and
/// `diagnostics` of the plugin say nothing, and the comments in the file count.
#[test]
fn the_options_of_the_effect_rules() {
    let text = "import * as Effect from 'effect/Effect';
export const e: Effect.Effect<1> = Effect.fail('');
// @ts-expect-error
Effect.succeed(1);
// @effect-diagnostics-next-line floatingEffect:off
Effect.succeed(2);
// @effect-diagnostics-next-line floatingEffect:suggestion
Effect.succeed(3);
// @effect-diagnostics globalDate:off
Date.now();
";
    let plugin = r#""plugins":[{"name":"@effect/language-service","diagnostics":false,"diagnosticSeverity":{"floatingEffect":"off"},"overrides":[{"include":["*"],"options":{"diagnosticSeverity":{"missingEffectError":"off"}}}]}],"strict""#;
    let plugin = EFFECT_CONFIG.replace(r#""strict""#, plugin);
    let skipped = format!("// @effect-diagnostics floatingEffect:skip-file\n{text}");
    let all_skipped = format!("// @effect-diagnostics *:skip-file\n{text}");
    let expected = [
        "a.ts 54-55 TS2322",
        // The finding below it does not use it.
        "a.ts 93-112 TS2578",
        "a.ts 113-130 effecttsgo/floating-effect",
        "a.ts 262-279 effecttsgo/floating-effect",
        "a.ts 54-55 effecttsgo/missing-effect-error",
        "b.ts 102-103 TS2322",
        "b.ts 141-160 TS2578",
        "b.ts 102-103 effecttsgo/missing-effect-error",
        "c.ts 89-90 TS2322",
        "c.ts 128-147 TS2578",
    ];
    // Also with no plugin, and with no config.
    for (name, config) in [
        ("plugin", Some(&*plugin)),
        ("no_plugin", Some(EFFECT_CONFIG)),
        ("no_config", None),
    ] {
        let mut files = effect_project(&[
            ("a.ts", text),
            ("b.ts", &skipped),
            ("c.ts", &all_skipped),
            ("d.d.ts", "export type D = 1;\n"),
        ]);
        files.extend(config.map(|config| ("tsconfig.json", config)));
        assert_eq!(
            findings(
                name,
                &files,
                &["a.ts", "b.ts", "c.ts", "d.d.ts"],
                EFFECT_RULES
            ),
            expected,
            "{name}"
        );
    }
}

/// A rule runs on a file without a check. It asks for the type of `c`, and the
/// checker finds the errors of `b.ts` before the check of that file. So the program
/// is checked again without rules.
#[test]
fn a_rule_that_finds_an_error_in_another_file() {
    let config = EFFECT_CONFIG.replace(
        "{\"strict\"",
        "{\"allowJs\":true,\"checkJs\":false,\"noEmit\":true,\"singleThreaded\":true,\"strict\"",
    );
    let dir = project(
        "doubt",
        &effect_project(&[
            ("tsconfig.json", &config),
            ("a.js", "import { b } from './b';\nb;\nDate.now();\n"),
            ("b.ts", "export let b = c;\nexport let c = b;\n"),
        ]),
    );
    let text = |rules| request(&dir, &["a.js", "b.ts"], rules);
    let errors = [
        "b.ts 11-12 TS7022",
        "b.ts 15-16 TS2448",
        "b.ts 29-30 TS7022",
    ];
    assert_eq!(lint(&dir, HEADLESS, &text(&[])).findings(), errors);
    let found = lint(&dir, HEADLESS, &text(EFFECT_RULES)).findings();
    let (rule, rest) = found.split_first().unwrap();
    assert_eq!(rule, "a.js 28-38 effecttsgo/global-date");
    assert_eq!(rest, errors);

    let mut traced = Command::new(env!("CARGO_BIN_EXE_tsgo"));
    traced.env("GOPORT_TRACE", "1");
    let traced = lint_with(&mut traced, &dir, HEADLESS, &text(EFFECT_RULES));
    assert!(traced.stderr.contains(" 3 doubts\n"), "{}", traced.stderr);
    fs::remove_dir_all(dir).unwrap();
}

/// A program with `typeRoots` finds modules there that another program does not. The
/// larger program loads first, and the other one must not take its answers.
#[test]
fn programs_with_other_type_roots_share_no_module() {
    let options = r#""strict":true,"types":[],"noEmit":true,"module":"esnext","moduleResolution":"bundler","lib":["es5"]"#;
    let with_roots =
        format!(r#"{{"compilerOptions":{{{options},"typeRoots":["./types"]}},"files":["a.ts"]}}"#);
    let without = format!(r#"{{"compilerOptions":{{{options}}},"files":["b.ts"]}}"#);
    let small = "import { foo } from \"../shared/y\"; export const m: string = foo;\n";
    let large = format!("{small}{}", "// long\n".repeat(2000));
    let find = |a: &str, b: &str| {
        let files = [
            ("shared/y.ts", "export { foo } from \"foo\";\n"),
            (
                "a/types/foo/index.d.ts",
                "export declare const foo: number;\n",
            ),
            ("a/tsconfig.json", with_roots.as_str()),
            ("b/tsconfig.json", without.as_str()),
            ("a/a.ts", a),
            ("b/b.ts", b),
        ];
        findings("type_roots", &files, &["a/a.ts", "b/b.ts"], &[])
    };
    // In `b` nobody has `foo`, and the error of that is in the shared file.
    assert_eq!(find(small, &large), ["a/a.ts 48-49 TS2322"]);
    assert_eq!(find(&large, small), ["a/a.ts 48-49 TS2322"]);
}
