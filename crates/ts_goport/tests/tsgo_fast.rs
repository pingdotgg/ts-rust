//! Fast mode (`fast_mode.rs`, not in Go) from the command line. Without
//! `--fast` and `GOPORT_FAST=1`, tsgo keeps Go's 4 checkers. With one of them
//! the checkers share their types. The errors are the same on every run, the
//! counts of `--extendedDiagnostics` are not. Each test runs `tsgo` in a new
//! scratch dir with no fast-mode variable set, except the ones that the test
//! sets. A passing test deletes its dir.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// The variables that change the work of the checkers.
const FAST_VARS: &[&str] = &[
    "GOPORT_FAST",
    "GOPORT_FAST_NEVER_ORDER",
    "GOPORT_STORE_ORDER",
    "GOPORT_STORE_THREADS",
];

/// Writes `files` to a new scratch dir and returns it.
fn scratch(name: &str, files: &[(String, String)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tsgo_fast_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        fs::write(dir.join(file), text).unwrap();
    }
    dir
}

/// Runs tsgo with `args` in `dir`, with only the fast-mode variables in
/// `vars`.
fn tsgo(dir: &Path, args: &[&str], vars: &[(&str, &str)]) -> Output {
    run_bin(env!("CARGO_BIN_EXE_tsgo"), dir, args, vars)
}

/// Runs the bin `exe` as `tsgo` does. The programs are small, so `--fast` uses a
/// store only when a test asks for it (`fast_mode::tests_store`).
fn run_bin(exe: &str, dir: &Path, args: &[&str], vars: &[(&str, &str)]) -> Output {
    let mut command = Command::new(exe);
    command.args(args).current_dir(dir);
    for var in FAST_VARS {
        command.env_remove(var);
    }
    if args.contains(&"--fast") {
        command.env("GOPORT_STORE_THREADS", "4");
    }
    command.envs(vars.iter().copied()).output().unwrap()
}

/// stdout with `\n` line ends.
fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

/// A class with 8 members, of which the program reads 1 from an instance.
/// `Symbols` counts all 8, as in Go: the 7 others are not made
/// (`checker/member_layout.rs`), but they count.
const BOX_TS: &str = "export class Box<T> {
  a!: T; b!: T; c!: T; d!: T; e!: T; f!: T; g!: T; h!: T;
}
export const first: string = new Box<string>().a;
";

/// The first `Symbols` count of a run with `--extendedDiagnostics` that
/// exits 0.
fn symbols(output: &Output) -> u64 {
    assert_eq!(output.status.code(), Some(0), "{}", stdout(output));
    let text = stdout(output);
    text.lines()
        .find_map(|line| line.strip_prefix("Symbols:"))
        .unwrap_or_else(|| panic!("no Symbols line in {text}"))
        .trim()
        .parse()
        .unwrap()
}

/// The checker count of a run that wrote `trace` (`--generateTrace`): the
/// trace has one `types_<n>.json` per checker.
fn checkers(trace: &Path) -> usize {
    fs::read_dir(trace)
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("types_")
        })
        .count()
}

/// 200 one-line files and `BOX_TS`: 201 source files, so fast mode starts
/// up to 7 checkers (one per 32 files).
fn project_201() -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = (0..200)
        .map(|i| {
            (
                format!("f{i}.ts"),
                format!("export const v{i}: number = {i};\n"),
            )
        })
        .collect();
    files.push(("box.ts".into(), BOX_TS.into()));
    files.push((
        "tsconfig.json".into(),
        r#"{ "compilerOptions": { "noEmit": true, "types": [], "lib": ["es2015"] }, "include": ["*.ts"] }"#.into(),
    ));
    files
}

/// The default path: Go's 4 checkers on 201 source files. Also `--fast` has
/// them with `--generateTrace`: a trace tells what each checker of Go does.
#[test]
fn fast_mode_is_off_by_default() {
    let dir = scratch("off", &project_201());
    let run = |trace: &str, flag: &[&str], vars: &[(&str, &str)]| {
        let mut args = vec!["--generateTrace", trace];
        args.extend_from_slice(flag);
        let output = tsgo(&dir, &args, vars);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
        checkers(&dir.join(trace))
    };
    assert_eq!(run("default", &[], &[]), 4);

    assert_eq!(run("flag", &["--fast"], &[]), 4);
    assert_eq!(run("env", &[], &[("GOPORT_FAST", "1")]), 4);
    assert_eq!(run("flag-4", &["--fast", "--checkers", "4"], &[]), 4);
    fs::remove_dir_all(&dir).unwrap();
}

/// `tsc -b` has Go's 4 checkers, in the tsc bin and in `goport_build`. A build
/// writes no trace, so the test reads `Symbols`: each checker makes its own
/// symbols, so the count shows in it. With `--fast` the checkers share them:
/// there are fewer.
#[test]
fn build_keeps_four_checkers() {
    let dir = scratch("build", &project_201());
    let build = |exe: &str, flag: &[&str]| {
        let mut args = vec!["-b", "--force", "--extendedDiagnostics"];
        args.extend_from_slice(flag);
        symbols(&run_bin(exe, &dir, &args, &[]))
    };
    let tsc = env!("CARGO_BIN_EXE_tsgo");
    let goport_build = env!("CARGO_BIN_EXE_goport_build");
    let four = build(tsc, &["--checkers", "4"]);
    assert_ne!(build(tsc, &["--checkers", "7"]), four);
    for exe in [tsc, goport_build] {
        assert_eq!(build(exe, &[]), four, "{exe}");
        assert!(build(exe, &["--fast"]) < four, "{exe} --fast");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// `Rec<300>` instantiates too deep. A checker reports TS5114 at the first
/// reference to it that it checks and keeps the result, so a later file on
/// the same checker gets no error. Which of `f1.ts` to `f6.ts` report it
/// depends on which files share a checker.
const REC_TS: &str = r#"export type Rec<N extends number, A extends unknown[] = []> = A["length"] extends N ? A : [0, ...Rec<N, [...A, 0]>];"#;

/// The files that report TS5114 in Go's output for the
/// `same_output_on_every_run` project with `--checkers N`, for N from 1 to
/// 7 (tsgo-oracle-fed0bf24149f; exit code 2 at each count). No `--checkers`
/// is 4. Go's output is different at each count.
const SPLIT_GO: [&[u8]; 7] = [
    &[1],
    &[1, 5],
    &[1, 4],
    &[1, 2, 3],
    &[1, 2, 3, 4],
    &[1, 2, 3, 4, 5],
    &[1, 2, 3, 4, 5, 6],
];

/// Go's output for that project with `--checkers checkers`.
fn split_go(checkers: usize) -> String {
    let mut out = String::new();
    for i in SPLIT_GO[checkers - 1] {
        writeln!(
            out,
            "f{i}.ts(2,18): error TS5114: Instantiations of type 'Rec' appear infinitely circular."
        )
        .unwrap();
    }
    out
}

/// On a project whose output depends on which files share a checker,
/// `--fast` gives Go's `--checkers 4` output in each of 5 runs: with 7
/// source files its count is 4 on every machine (at most one checker per
/// 32 files, at least 4). `--fast --checkers N` gives Go's output for N in
/// each of 3 runs, for each other N from 2 to 7. The `--checkers 1` run
/// shows that the port's output also depends on the split.
///
/// The checkers of `--fast` share out the files while they check, so the
/// files of each checker change from run to run. The TS5114 errors make
/// `--fast` check again with Go's split. `GOPORT_STORE_ORDER=<seed>` is a
/// random order of the files. Without `--fast` it does nothing.
#[test]
fn same_output_on_every_run() {
    let mut files = vec![("deep.ts".to_string(), format!("{REC_TS}\n"))];
    files.extend((1..=6).map(|i| {
        (
            format!("f{i}.ts"),
            format!("import type {{ Rec }} from \"./deep\";\nexport type T{i} = Rec<300>;\n"),
        )
    }));
    files.push((
        "tsconfig.json".into(),
        r#"{ "compilerOptions": { "noEmit": true, "strict": true, "skipLibCheck": true, "types": [], "lib": ["es2015"] }, "files": ["deep.ts", "f1.ts", "f2.ts", "f3.ts", "f4.ts", "f5.ts", "f6.ts"] }"#.into(),
    ));
    let dir = scratch("same", &files);
    let check_with = |args: &[&str], vars: &[(&str, &str)], checkers: usize, label: &str| {
        let output = tsgo(&dir, args, vars);
        assert_eq!(stdout(&output), split_go(checkers), "{label}");
        assert_eq!(output.status.code(), Some(2), "{label}");
    };
    let check =
        |args: &[&str], checkers: usize, label: &str| check_with(args, &[], checkers, label);
    check(&["--checkers", "1"], 1, "--checkers 1");
    for run in 0..5 {
        check(&["--fast"], 4, &format!("--fast, run {run}"));
    }
    for checkers in [2, 3, 5, 6, 7] {
        let count = checkers.to_string();
        for run in 0..3 {
            let label = format!("--fast --checkers {checkers}, run {run}");
            check(&["--fast", "--checkers", &count], checkers, &label);
        }
    }
    for seed in ["1", "2", "3", "4", "5"] {
        let vars = [("GOPORT_STORE_ORDER", seed)];
        check_with(&["--fast"], &vars, 4, &format!("--fast, order {seed}"));
        check_with(&[], &vars, 4, &format!("order {seed} without --fast"));
    }
    // In a build the second check starts behind the other projects
    // (`BuildTask::check_again`). The errors have the order of the build.
    let projects = ["1.json", "2.json", "3.json"];
    for project in projects {
        fs::copy(dir.join("tsconfig.json"), dir.join(project)).unwrap();
    }
    for run in 0..3 {
        let args = [&["-b", "--force", "--fast"], &projects[..]].concat();
        let text = stdout(&tsgo(&dir, &args, &[]));
        assert_eq!(text, split_go(4).repeat(3), "-b --fast, run {run}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The name of a program, its files and the output of Go.
type Program = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);

/// Programs for which a shortcut of a property or module lookup, or another
/// order of two types, gave another answer than Go.
const LOOKUPS: &[Program] = &[
    // The property list of an intersection did not keep a property with the
    // name of a member of `Object`. With 10 other object types in the union,
    // the check of `u` then found `Function & string` for `constructor`.
    (
        "object-member",
        &[(
            "a.ts",
            "interface A0 { k: 0 } interface A1 { k: 1 } interface A2 { k: 2 } interface A3 { k: 3 }
interface A4 { k: 4 } interface A5 { k: 5 } interface A6 { k: 6 } interface A7 { k: 7 }
interface A8 { k: 8 } interface A9 { k: 9 }
type I = { k: 10 } & { constructor: string };
export const i: I = { k: 10, constructor: \"x\" };
export const u: I | A0 | A1 | A2 | A3 | A4 | A5 | A6 | A7 | A8 | A9 = {
  k: 10, constructor: \"x\"
};
",
        )],
        "",
    ),
    // `props.ts` finds the module `*.vue` before `extra.ts` adds to it.
    (
        "augmentation",
        &[
            (
                "a.d.ts",
                "declare module \"*.vue\" { export interface Props { id: string } }\n",
            ),
            ("b.ts", "export { Props, Extra } from \"./button.vue\";\n"),
            (
                "props.ts",
                "export {};\ndeclare module \"./b\" { interface Props { size: number } }\n",
            ),
            (
                "extra.ts",
                "export {};\ndeclare module \"./button.vue\" { interface Extra { color: string } }\n",
            ),
            (
                "use.ts",
                "import type { Extra, Props } from \"./b\";
export const extra: Extra = { color: \"red\" };
export const props: Props = { id: \"a\", size: 1 };
",
            ),
        ],
        "",
    ),
    // The types of the shared names are made in Go's order.
    (
        "order",
        &[(
            "a.ts",
            "interface I0 { get b(): typeof two; c(p: 1): void }
interface I1 { b?: string; c: typeof m }
class C { m?: boolean }
declare let z: I1 & (I1 | I0) & C;
const m = z.m;
const two = 1;
export { m, two };
",
        )],
        "",
    ),
    // Both `p` are optional, and Go makes the type of `p` all the same.
    (
        "circular",
        &[(
            "a.ts",
            "type A = { p?: typeof x; q: number };
type B = { p?: string };
declare const a: A & B;
export const x = a.q;
",
        )],
        "a.ts(1,12): error TS2502: 'p' is referenced directly or indirectly in its own type annotation.
a.ts(4,14): error TS7022: 'x' implicitly has type 'any' because it does not have a type annotation and is referenced directly or indirectly in its own initializer.
",
    ),
    // The enum in `c.ts` needs `n`, and another file asks for its value first.
    (
        "used-import",
        &[
            (
                "d.ts",
                "import { z } from \"./c\";\nexport declare function n(): number;\nexport const q = z;\n",
            ),
            (
                "a.ts",
                "import { k } from \"./b\";\nexport interface I { a: A }\nexport enum A { x = k }\n",
            ),
            (
                "b.ts",
                "import { E } from \"./c\";\nimport { A } from \"./a\";\nexport const k = E.v;\nexport const y = A.x;\n",
            ),
            (
                "c.ts",
                "import { n } from \"./d\";\nimport { y } from \"./b\";
export enum E { v = 1, w = n.length }\nexport const z = y;\n",
            ),
        ],
        "",
    ),
    // `from[key]` can be undefined, `T[K]` not. Each is a subtype of the
    // other, and Go keeps the one that it makes first. (With only one file,
    // `--fast` is the default mode.)
    (
        "two-forms",
        &[
            (
                "a.ts",
                "declare const names: { [key: string]: string };
function get<T, K extends keyof T>(from: T, key: K, plain: boolean) {
  return plain ? (from[key] as T[K]) : from[key];
}
export const name: number = get(names, \"a\", true);
",
            ),
            ("b.ts", "export {};\n"),
        ],
        "a.ts(5,14): error TS2322: Type 'string | undefined' is not assignable to type 'number'.
  Type 'undefined' is not assignable to type 'number'.
",
    ),
    // `T` is a subtype of `Bad`, and each part of `Bad` of the other: no type
    // is left in the union. Go gives `any` then.
    (
        "emptied-union",
        &[
            (
                "a.ts",
                "type Named = { name: string } | { id: number };
type Bad = Named & { kind: \"circle\" } & { kind: \"square\" };
function pick<T extends Bad>(first: T, rest: Bad, useFirst: boolean) {
  return useFirst ? first : rest;
}
declare const given: any;
export const size: number = pick(given, given, true).length;
",
            ),
            ("b.ts", "export {};\n"),
        ],
        "",
    ),
];

/// Each mode gives the output of Go on `LOOKUPS`.
#[test]
fn lookups_give_the_output_of_go_in_each_mode() {
    for (name, files, go) in LOOKUPS {
        let owned: Vec<_> = files.iter().map(|&(f, t)| (f.into(), t.into())).collect();
        let dir = scratch(name, &owned);
        for mode in [&[][..], &["--singleThreaded"], &["--fast"]] {
            let mut args = "--strict --noEmit --target esnext --module preserve --lib esnext"
                .split(' ')
                .collect::<Vec<_>>();
            args.extend(["--noUncheckedIndexedAccess", "--noUnusedLocals"]);
            args.extend(mode);
            args.extend(files.iter().map(|(file, _)| file));
            assert_eq!(stdout(&tsgo(&dir, &args, &[])), *go, "{name} {mode:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// Go evaluates `LibraryManagedAttributes` again for each `<div>`. Here a
/// later evaluation only adds its counts (`checker/managed_memo.rs`).
const ELEMENTS: &str = "interface Array<T> { length: number }
interface Boolean {} interface CallableFunction {} interface Function {} interface IArguments {}
interface NewableFunction {} interface Number {} interface Object {} interface RegExp {} interface String {}
declare namespace JSX {
  interface Element { e: 1 }
  interface IntrinsicElements { div: { a?: (p: number) => void } }
  type LibraryManagedAttributes<C, P> =
    C extends { memo: infer M } ? M : C extends new (p: infer Q) => infer R ? P & { r?: R } : never;
}
const list = [<div />, <div a={p => p} />, <div a={p => p} />, <div a={p => p.toFixed} />];
";

/// The first question for the type of `module.exports` leaves an entry on the
/// stack of Go, and that hides the circle of `exports.b`. Each file needs the
/// entry, also when the job of another file has found the type.
#[test]
fn an_export_of_an_export_has_its_type_in_each_file() {
    let files = [
        (
            "w.js",
            "const m = require('./j');\nmodule.exports.z = m.b;\n",
        ),
        (
            "j.js",
            "module.exports.a = function a() {};\nmodule.exports.b = module.exports.a;\n",
        ),
        (
            "tsconfig.json",
            r#"{"compilerOptions": {"checkJs": true, "noCheck": true, "declaration": true,
                "types": [], "outDir": "out"}, "files": ["w.js", "j.js"]}"#,
        ),
    ];
    let files = files.map(|(name, text)| (name.to_string(), text.to_string()));
    let dir = scratch("exports", &files);
    for args in [&["-p", "."] as &[&str], &["-p", ".", "--fast"]] {
        let output = tsgo(&dir, args, &[]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
        for (file, line) in [("w", "var z: () => void;"), ("j", "var b: () => void;")] {
            let text = fs::read_to_string(dir.join(format!("out/{file}.d.ts"))).unwrap();
            assert!(text.contains(line), "{args:?} {file}: {text}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The counts of `ELEMENTS` are those of Go.
#[test]
fn elements_add_the_counts_of_go() {
    let dir = scratch("elements", &[("a.tsx".into(), ELEMENTS.into())]);
    let args =
        "a.tsx --noEmit --noLib --jsx preserve --strict --singleThreaded --extendedDiagnostics";
    let text = stdout(&tsgo(&dir, &args.split(' ').collect::<Vec<_>>(), &[]));
    let counts: Vec<_> = text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| ["Symbols", "Types", "Instantiations"].contains(name))
        .map(|(name, count)| (name, count.trim()))
        .collect();
    let go = [
        ("Symbols", "79"),
        ("Types", "127"),
        ("Instantiations", "108"),
    ];
    assert_eq!(counts, go, "{text}");
    fs::remove_dir_all(&dir).unwrap();
}

/// 40 times a key and an interface that need each other. Go reports the
/// wrong value of `size` when a checker meets the key before the interface,
/// as it does with every number of checkers. A checker of `--fast` can meet
/// the interface first. Then it makes the key while the interface has no
/// member yet, finds no error, and nothing reports the circle. Its sign
/// (`OrderSigns::silent`) makes `--fast` check again with Go's split.
#[test]
fn silent_circle_loses_no_error() {
    let mut files: Vec<(String, String)> = (0..40)
        .flat_map(|i| {
            [
                (
                    format!("key{i}.ts"),
                    format!(
                        "import type {{ Options }} from \"./options{i}\";
export function define<N extends string>(name: N, options?: Options): N {{ return name; }}
export const KEY = define(\"size\", {{ size: () => 1 }});
"
                    ),
                ),
                (
                    format!("options{i}.ts"),
                    format!(
                        "import {{ KEY }} from \"./key{i}\";
export interface Options {{ [KEY]: \"small\"; }}
"
                    ),
                ),
                (
                    format!("get{i}.ts"),
                    format!(
                        "import type {{ Options }} from \"./options{i}\";
export declare const options: Options;
export function get() {{ return options; }}
"
                    ),
                ),
            ]
        })
        .collect();
    files.push((
        "tsconfig.json".into(),
        r#"{ "compilerOptions": { "noEmit": true, "strict": true, "skipLibCheck": true, "types": [], "lib": ["es2015"] }, "include": ["*.ts"] }"#.into(),
    ));
    let dir = scratch("circle", &files);
    // Go's output with 1, 2, 3, 4, 5 and 8 checkers (`typescript@7.1.0-beta`).
    let mut go: Vec<String> = (0..40)
        .map(|i| format!("key{i}.ts(3,37): error TS2322: Type '() => number' is not assignable to type '\"small\"'.\n"))
        .collect();
    go.sort();
    let go = go.concat();
    let check = |args: &[&str], vars: &[(&str, &str)], label: &str| {
        assert_eq!(stdout(&tsgo(&dir, args, vars)), go, "{label}");
    };
    check(&[], &[], "no --fast");
    for run in 0..3 {
        check(&["--fast"], &[], &format!("--fast, run {run}"));
    }
    for seed in ["1", "2", "3"] {
        let vars = [("GOPORT_STORE_ORDER", seed)];
        check(&["--fast"], &vars, &format!("--fast, order {seed}"));
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// After an edit, Go prints the declarations of the changed file and checks it
/// then, with the same checker. Only that order gives this error: the first run
/// has none.
#[test]
fn a_run_after_an_edit_finds_the_errors_of_go() {
    let text = "export function listen({ server: { port = 8080 } } = { server: {} }): number { return port; }\n";
    let config = r#"{ "compilerOptions": { "incremental": true, "noEmit": true, "strict": true, "types": [], "lib": ["es2015"] }, "files": ["a.ts", "b.ts"] }"#;
    let files = [
        ("a.ts", text),
        ("b.ts", "export {};\n"),
        ("tsconfig.json", config),
    ];
    let dir = scratch(
        "edit",
        &files.map(|(name, text)| (name.into(), text.into())),
    );
    assert_eq!(stdout(&tsgo(&dir, &["--fast"], &[])), "");
    fs::write(dir.join("a.ts"), format!("// An edit.\n{text}")).unwrap();
    let output = tsgo(&dir, &["--fast"], &[]);
    let go = "a.ts(2,36): error TS2339: Property 'port' does not exist on type '{}'.\n";
    assert_eq!(stdout(&output), go);
    assert_eq!(output.status.code(), Some(2));
    fs::remove_dir_all(&dir).unwrap();
}

/// Go checks `create.ts` first, where the circle of `create` begins. The job of
/// `use.ts` can enter the circle at another place, and no error tells it.
#[test]
fn a_circle_of_two_files_has_the_outputs_of_go() {
    let create = "export function create() { return (next: ReturnType<typeof create>) => null; }\n";
    let use_ = "import { create } from './create';\nexport const app = { start() { return create(); } };\nexport const n: number = app.start();\n";
    let more =
        "import { create } from './create';\nexport const more = { create: () => create };\n";
    let files = [("create.ts", create), ("use.ts", use_), ("more.ts", more)];
    let files = files.map(|(name, text)| (name.into(), text.into()));
    let dir = scratch("circle_dts", &files);
    for implicit_any in ["true", "false"] {
        let args = "create.ts use.ts more.ts --declaration --outDir out --fast --noImplicitAny";
        let args: Vec<_> = args.split(' ').chain([implicit_any]).collect();
        let error = "use.ts(3,14): error TS2322: Type '(next: ReturnType<typeof create>) => null' is not assignable to type 'number'.\n";
        assert_eq!(stdout(&tsgo(&dir, &args, &[])), error, "{args:?}");
        let dts = fs::read_to_string(dir.join("out/use.d.ts")).unwrap();
        let start = "start(): (next: ReturnType<typeof create>) => null;";
        assert!(dts.contains(start), "{args:?}: {dts}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// While a checker of Go is at a method of a literal, `typeof this` in its
/// parameters has the type that the literal has so far. The declaration file
/// shows both types: that one, and in it the one of the ended literal.
#[test]
fn the_type_of_this_in_a_literal_is_printed_as_in_go() {
    let make = "export const make = () => ({
    get(cb: (d: typeof this.a) => void) {}, run(cb: (self: typeof this) => void) {}, set(other: typeof this) {},
});
";
    let use_ = "import { make } from './make';\nexport function f() { const api = { inner: make() }; return { api }; }\n";
    let files = [("make.ts", make), ("use.ts", use_)];
    let files = files.map(|(name, text)| (name.into(), text.into()));
    let dir = scratch("this_dts", &files);
    let dts = |out: &str, more: &[&str], threads: &str| {
        let args = "use.ts --declaration --emitDeclarationOnly --noCheck --strict --target esnext";
        let args: Vec<_> = args.split(' ').chain(["--outDir", out]).collect();
        let vars = [("GOPORT_STORE_THREADS", threads)];
        let output = tsgo(&dir, &[&args[..], more].concat(), &vars);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
        fs::read_to_string(dir.join(out).join("use.d.ts")).unwrap()
    };
    let go = dts("out", &[], "4");
    assert_eq!(go.matches("get(cb").count(), 5, "{go}");
    for threads in ["1", "2", "4", "8"] {
        assert_eq!(dts("fast", &["--fast"], threads), go, "{threads} threads");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The text of a program without `--fast`, with `checkers`. With `--fast` the
/// text is the same in the order of the program, in the other order and in
/// random orders of the files, with 1 and 4 threads.
///
/// Where the answer of Go depends on the number of checkers, it is 4 for a file
/// that is checked again (`place_in_line`), and 16 for the other ones: then no
/// file has another one before it.
fn text_in_each_order(name: &str, files: &[(&str, &str)], args: &[&str], checkers: &str) -> String {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|&(name, text)| (name.into(), text.into()))
        .collect();
    let dir = scratch(name, &files);
    let options = [
        "--noEmit",
        "--strict",
        "--target",
        "esnext",
        "--module",
        "esnext",
        "--moduleResolution",
        "bundler",
    ];
    let args = [&options[..], args].concat();
    let text = stdout(&tsgo(
        &dir,
        &[&args[..], &["--checkers", checkers]].concat(),
        &[],
    ));
    let args = [&args[..], &["--fast"]].concat();
    assert_eq!(stdout(&tsgo(&dir, &args, &[])), text, "{name}");
    for order in ["", "rev", "1", "2", "3", "4"] {
        for threads in ["1", "4"] {
            let mut vars = vec![("GOPORT_STORE_THREADS", threads)];
            if !order.is_empty() {
                vars.push(("GOPORT_STORE_ORDER", order));
            }
            let label = format!("{name}: order {order:?}, {threads} threads");
            assert_eq!(stdout(&tsgo(&dir, &args, &vars)), text, "{label}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
    text
}

/// `w` has an error only when a check comes to the circle through `w`, as that
/// of `d.ts` does. Go gives `d.ts` and `b.ts` to two checkers, so this error
/// does not show.
#[test]
fn an_error_of_a_circle_shows_as_in_go() {
    let files = [
        ("a.ts", "import { y } from './b';\nexport var x = y;\n"),
        (
            "b.ts",
            "import { x } from './a';\nimport './d';\nexport var y = [x, 1 as any ? w : 1];\nexport var w = { a: x };\n",
        ),
        ("d.ts", "import { w } from './b';\nexport const n = w;\n"),
    ];
    let text = text_in_each_order("circle_error", &files, &["a.ts"], "16");
    assert_eq!(text.matches(": error TS").count(), 3, "{text}");
    assert!(!text.contains("b.ts(4,"), "{text}");
}

/// Without `noImplicitAny` the circle in `f` is no error, so nothing uses the
/// directive. The shared store finds it, and takes it out at the end.
#[test]
fn an_error_that_is_taken_out_uses_no_directive() {
    let files = [
        (
            "a.ts",
            "// @ts-expect-error\nexport function f(n: number) { return n > 0 ? f(n - 1) : 0; }\n",
        ),
        (
            "b.ts",
            "import { f } from './a';\nexport const x: string = f(1);\n",
        ),
    ];
    let args = ["b.ts", "--noImplicitAny", "false"];
    let text = text_in_each_order("hidden_error", &files, &args, "16");
    assert_eq!(
        text,
        "a.ts(1,1): error TS2578: Unused '@ts-expect-error' directive.\n"
    );
}

/// A walk over the exports of `top.ts` finds an error in `all.ts`. It is no error of
/// each file that imports from `top.ts`: such a file makes the exports again, and a
/// program with 6,000 of these files needed 14 GB.
#[test]
fn a_repeated_export_is_no_error_of_each_reader() {
    let reader = "import { b } from './top';\nexport const r: number = b;\n";
    let files = [
        ("x.ts", "export const a = 1;\nexport const b = 1;\n"),
        ("y.ts", "export const a = 2;\n"),
        ("z.ts", "export const a = 3;\n"),
        (
            "all.ts",
            "export * from './x';\nexport * from './y';\nexport * from './z';\n",
        ),
        ("top.ts", "export * from './x';\nexport * from './all';\n"),
        ("r1.ts", reader),
        ("r2.ts", reader),
    ];
    let args = ["r1.ts", "r2.ts", "--lib", "es2015"];
    let text = text_in_each_order("repeated_export", &files, &args, "4");
    assert_eq!(text.matches("error TS2308").count(), 3, "{text}");

    let texts = files.map(|(name, text)| (name.into(), text.into()));
    let dir = scratch("repeated_export_stats", &texts);
    let args = [&args[..], &["--noEmit", "--fast"]].concat();
    let vars = [("GOPORT_STORE_STATS", "1"), ("GOPORT_STORE_THREADS", "1")];
    let output = tsgo(&dir, &args, &vars);
    let stats = String::from_utf8_lossy(&output.stderr);
    let line = "store: private at the end of a file: 0";
    assert!(stats.lines().any(|l| l.trim_end() == line), "{stats}");
    fs::remove_dir_all(&dir).unwrap();
}

/// The Effect plugin reads the relation errors that the check of a file finds. A checker of
/// Go does not find them again when an earlier file has asked for the value.
#[test]
fn only_the_first_file_that_needs_a_value_finds_its_relation_error() {
    let types = "interface Promise<T> {}
declare const Id: unique symbol;
interface Effect<out A, out E = never, out R = never> { readonly [Id]: { readonly _A: (_: never) => A; readonly _E: (_: never) => E; readonly _R: (_: never) => R } }
declare function fail<E>(error: E): Effect<never, E>;
declare function run<A>(effect: Effect<A>): A;
";
    let texts = [
        ("types.d.ts", types),
        ("v.ts", "const x = run(fail('no'));\n"),
        ("u.ts", "const y = x;\n"),
        ("w.ts", "const z = x;\n"),
    ];
    for (order, is_first) in [
        (&["v.ts", "u.ts"][..], true),
        (&["u.ts", "v.ts"], false),
        (&["v.ts", "w.ts", "u.ts"], true),
        (&["u.ts", "v.ts", "w.ts"], false),
    ] {
        let config = format!(
            r#"{{ "compilerOptions": {{ "plugins": [{{ "name": "@effect/language-service" }}] }}, "files": ["types.d.ts", "{}"] }}"#,
            order.join(r#"", ""#)
        );
        let files = [&texts[..], &[("tsconfig.json", &*config)]].concat();
        let args = ["-p", ".", "--lib", "es5", "--checkers", "1"];
        let text = text_in_each_order("relation_error", &files, &args, "1");
        assert_eq!(
            text.matches("v.ts(1,15): error TS2345").count(),
            1,
            "{text}"
        );
        let count = text.matches("v.ts(1,15): error TS377003").count();
        assert_eq!(count, usize::from(is_first), "{order:?}: {text}");
    }
}

/// A walk from behind a `finally` block knows that `state` is open, and it keeps the
/// type of the loop. `b.ts` walks there when it asks for the type of `open`. For the
/// check of `a.ts`, which walks from inside of the block, that type is wrong.
#[test]
fn a_loop_in_a_finally_block_has_its_type_in_each_file() {
    let files = [
        (
            "a.ts",
            "type State = { kind: 'open'; port: number } | { kind: 'closed'; reason: string };
declare function connect(): State;
declare const waiters: ((text: string) => void)[];
export function open() {
    const state = connect();
    try {
        if (state.kind === 'closed') throw state.reason;
    } finally {
        for (const tell of waiters) {
            if (state.kind === 'closed') tell(state.reason);
            else tell('port ' + state.port);
        }
    }
    return state;
}
",
        ),
        (
            "b.ts",
            "import { open } from './a';\nexport const port: number = open().port;\n",
        ),
    ];
    assert_eq!(text_in_each_order("finally", &files, &["b.ts"], "16"), "");
}

/// The types that a walk leaves in an open loop stay in a checker of Go. So they are
/// the ones of the first file that asks: `run.ts` itself, or `use.ts` when `run.ts`
/// imports it.
#[test]
fn the_first_file_in_a_loop_decides_its_types() {
    let run = "export interface Idle { kind: 'idle' }
export interface Busy { kind: 'busy' }
export interface Done { kind: 'done' }
export type State = Idle | Busy | Done;
type Next<T> = T extends Idle ? Busy : T extends Busy ? Done | Idle : Idle;
declare function next<T>(state: T): Next<T>;
declare function queue<T>(state: T): T[];
declare function isIdle(state: unknown): state is Idle;
declare const idle: Idle;
declare const first: State;
export function run(count: number) {
    let seen;
    seen = first;
    let state: State = idle;
    seen = next(state);
    while (count-- > 0) {
        for (const each of queue(seen)) {
            seen = each;
            if (!isIdle(seen)) state = next<typeof state>(state);
        }
    }
    return [seen, state];
}
";
    let asks = "import { run } from './run';\nexport const states: string = run(2);\n";
    let args = ["run.ts", "use.ts", "--checkers", "1"];
    let files = [("run.ts", run), ("use.ts", asks)];
    let text = text_in_each_order("loop-walked", &files, &args, "1");
    let own = "use.ts(2,14): error TS2322: Type '(Busy | Idle)[]' is not";
    assert!(text.contains(own), "{text}");

    let run =
        format!("import type {{ Mode }} from './use';\nexport const mode: Mode = run(1);\n{run}");
    let asks = format!("{asks}export type Mode = string;\n");
    let files = [("run.ts", &*run), ("use.ts", &*asks)];
    let text = text_in_each_order("loop-asked", &files, &args, "1");
    let of_use = "run.ts(2,14): error TS2322: Type 'State[]' is not";
    assert!(text.contains(of_use), "{text}");
}

/// Go gives the names of a pattern the type of the default value. It gives them the
/// wider type of the parameter only when the same checker has asked for that before.
/// Here `b.ts` asks for it, and its checker can be the first one in the store. In
/// `c.ts` the file itself asks for it before the function.
#[test]
fn a_pattern_with_a_default_has_the_errors_of_go() {
    let files = [
        (
            "a.ts",
            "import type { Options, User } from './types';
declare const flag: boolean, given: Options, users: User[];
declare function map<T, U>(list: T[], each: (item: T) => U): U[];
export function open({ title } = flag ? { size: 1 } : given) { return title; }
export const size = ({ box: { size } = flag ? { title: '' } : given } = {}) => 1;
export function first([one] = undefined) { return one; }
export const names = map(users, ({ name = '' } = {}) => name);
",
        ),
        (
            "b.ts",
            "import { first, names, open, size } from './a';
declare const given: any;
export const all = [open(given), size({}), first(given), names];
",
        ),
        (
            "c.ts",
            "import type { Options } from './types';
declare const given: Options, maybe: Options | undefined;
load(given);
export function load({ title } = maybe ?? {}) { return title; }
",
        ),
        (
            "types.ts",
            "export interface Options { title: string; box: { size: number } }
export interface User { name: string; id: number }
",
        ),
    ];
    for strict in ["true", "false"] {
        let args = ["a.ts", "b.ts", "c.ts", "--strict", strict];
        let text = text_in_each_order("pattern", &files, &args, "16");
        let errors: Vec<&str> = text
            .lines()
            .filter_map(|line| line.split(": ").nth(1))
            .collect();
        let codes = ["TS2353", "TS2339", "TS2353", "TS2488", "TS2322", "TS2339"];
        assert_eq!(errors, codes.map(|code| format!("error {code}")), "{text}");
    }
}

/// A union has only the older one of two types of one literal. `current` has the
/// widened type of its literal, and `commands[0]` the regular one, which gets
/// `help?: undefined` from the other `return`. In `latest.ts` the literal has a third
/// type, the one of `last`, with `error?: undefined`.
#[test]
fn a_literal_that_is_kept_and_returned_has_the_properties_of_go() {
    let files = [
        (
            "args.ts",
            "export function parse(argv: string[]) {
  const commands = [];
  let current;
  current = { name: 'root' };
  commands.push(current);
  if (argv.length === 0) return commands[0];
  const last = current;
  if (argv[0] === 'last') return last;
  return { help: true };
}
",
        ),
        (
            "main.ts",
            "import { parse } from './args';
const command = parse(['--help']);
if (command.help) console.log('help');
",
        ),
        (
            "latest.ts",
            "export function latest(lines: string[]) {
  const entries = [];
  let entry;
  for (const line of lines) {
    entry = { text: line };
    entries.push(entry);
  }
  if (lines.length > 9) return entries[0];
  const last = entry || { error: 'no lines' };
  if (lines.length > 5) return entries.pop();
  return lines.length ? last : { empty: true };
}
",
        ),
        (
            "print.ts",
            "import { latest } from './latest';
const found = latest(['a']);
if (found?.text) console.log(found.text.length);
",
        ),
    ];
    let args = ["main.ts", "print.ts"];
    assert_eq!(text_in_each_order("literal", &files, &args, "4"), "");
}

/// The first comparison asks for the variances of all types in this circle, and only from
/// then on are two of them markers. Else `store` gets an error.
#[test]
fn a_circle_of_generic_types_has_no_error() {
    let files = [
        (
            "types.ts",
            "type Maybe<T> = T | undefined;
interface Repo<T> { all: (from: Table<Table<T>>) => void }
interface Table<T> { page: Page<Repo<Maybe<T>>, Table<Row<T>>>; first: T }
export interface Page<X, V> { find: X; get: Row<Store<X>> }
export declare class Store<T> { load: (from: Repo<T>) => void }
declare class Row<T> { table: Page<Repo<T>, Store<Maybe<T>>> }
",
        ),
        (
            "d.ts",
            "import type { Page, Store } from './types';
export function page(from: Page<string, string>): Page<unknown, unknown> { return from; }
export function store(from: Store<number>): Store<unknown> { return from; }
",
        ),
    ];
    assert_eq!(text_in_each_order("markers", &files, &["d.ts"], "4"), "");
}

/// The variances of these types depend on the order in which a checker comes to them.
/// A job must see that also when the question arises in a trial of another order.
#[test]
fn circles_of_generic_types_have_the_errors_of_go() {
    let assigns = |name: &str| {
        format!(
            "import type {{ User }} from './types';
export function {name}<Id>(to: User<Id>, from: User<string>) {{ to = from; }}
"
        )
    };
    let (a, b) = (assigns("a"), assigns("b"));
    let files = [
        (
            "types.ts",
            "export interface Signal<T> { get(): T; partial: Signal<Partial<T>> }
export interface User<Id> { profile: Profile<Id> }
export type Profile<Id> = { avatar: Signal<Image<Id>> };
export interface Image<Id> { source: Signal<Source<Id>> }
export type Source<Id> = { owner: Signal<Id> };
",
        ),
        ("a.ts", &a),
        ("b.ts", &b),
        (
            "store.ts",
            "export interface Repo<T> { all: Store<T>; tables: Table<Table<T>> }
export interface Table<T> { first: T; page: Store<T> }
export interface Store<T> { load: (from: Repo<T>) => void; repo: () => Store<T | undefined> }
",
        ),
        (
            "c.ts",
            "import type { Store } from './store';
export function change(from: Store<string>): Store<number> { return from; }
",
        ),
    ];
    let args = ["a.ts", "b.ts", "c.ts"];
    let text = text_in_each_order("variances", &files, &args, "4");
    assert!(text.starts_with("c.ts(2,62): error TS2322:"), "{text}");
    assert_eq!(text.matches("error TS").count(), 1, "{text}");

    // `Page` is computed in the circle only when `Table` or `Store` is asked first.
    let files = [
        (
            "types.ts",
            "export interface Repo<T> { load: { [P in keyof T]: string }; tables: Table<T | undefined> }
export interface Table<T> { next: T; rows: Store<T>; first: Page<string, string, T> }
export type Page<K, X, V> = { get: Store<X | undefined> };
export interface Store<T> { load: (from: Repo<T>) => void; history: (value: T) => void }
",
        ),
        (
            "a.ts",
            "import type { Table } from './types';
export function a(from: Table<1>): Table<string> { return from; }
",
        ),
        (
            "b.ts",
            "import type { Repo } from './types';
export function b(from: Repo<string>): Repo<1> { return from; }
",
        ),
        (
            "c.ts",
            "import type { Page } from './types';
export function c(from: Page<never, never, never>): Page<string, string, string> { return from; }
",
        ),
    ];
    let text = text_in_each_order("pages", &files, &args, "4");
    assert!(!text.contains("c.ts"), "{text}");
    assert_eq!(text.matches("error TS").count(), 2, "{text}");

    // The test of this circle needs too many comparisons. What it has found by then must
    // not go out to other files.
    let files = [
        (
            "types.ts",
            "export interface Repo<T> { first: Store<Table<T>>; load: (item: Page<Repo<T>>) => void; tables: Table<Table<T>> }
export interface Table<T> { rows: Partial<T> }
export type Page<V> = { rows: Partial<V>; parent: Row<Store<V>> };
export interface Store<T> { repo: Repo<T>; load: (from: Repo<T>) => void }
export interface Row<T> { table: Store<T>; value: T }
",
        ),
        (
            "a.ts",
            "import type { Table } from './types';
export function a(from: Table<string>): Table<undefined> { return from; }
",
        ),
        (
            "b.ts",
            "import type { Page } from './types';
export function b(from: Page<Date>): Page<Date | undefined> { return from; }
",
        ),
    ];
    let args = ["--lib", "es2022", "types.ts", "a.ts", "b.ts"];
    let text = text_in_each_order("limit", &files, &args, "4");
    assert!(text.starts_with("a.ts(2,60): error TS2322:"), "{text}");
    assert_eq!(text.matches("error TS").count(), 1, "{text}");
}

/// `Repo` is asked first in `a.ts`, and `Page` in `b.ts`. Go computes other types of the
/// circle with each of them, so what one says is not known for all.
#[test]
fn a_circle_of_generic_types_says_only_what_go_finds_with_its_first_type() {
    let files = [
        (
            "types.ts",
            "export interface Repo<T> { load: Store<T>; tables: Table<T> }
export interface Table<T> { rows: Row<T> }
export type Page<K, X, V> = { get: (value: Store<X>) => 1; find: Row<X> };
export type Store<T> = { load: { [P in keyof T]: string } };
export type Row<T> = { previous: Page<string, T, number> };
",
        ),
        (
            "a.ts",
            "import type { Repo } from './types';
export function a(from: Repo<Date>): Repo<object> { return from; }
",
        ),
        (
            "b.ts",
            "import type { Page } from './types';
export function b(from: Page<1, 1, 1>): Page<1, string, 1> { return from; }
",
        ),
    ];
    let args = ["types.ts", "a.ts", "b.ts"];
    let text = text_in_each_order("asked_first", &files, &args, "4");
    assert!(text.contains("a.ts(2,53): error TS2322:"), "{text}");
    assert!(text.contains("b.ts(2,62): error TS2322:"), "{text}");
    assert_eq!(text.matches("error TS").count(), 2, "{text}");
}

/// The check of the type in `f0` closes a circle, and nothing in the value of
/// `f0` tells it. `m1.ts` is the first file. `S` and the type of `f0` must not be
/// known to the others then: they lose the errors of the circle.
#[test]
fn a_circle_in_the_check_of_a_type_loses_no_error() {
    let files = [
        (
            "m0.ts",
            "import * as m1 from './m1';\nimport * as m2 from './m2';\nexport type t2 = keyof m2.i1;\nexport class k0 { static S = m1.f0(null); }\n",
        ),
        (
            "m1.ts",
            "import * as m0 from './m0';\nimport * as m3 from './m3';\nexport import f0 = m3.f0;\nexport class k0 extends m0.k0 { static readonly S = 'x'; static [m0.k0.S] = {}; }\n",
        ),
        (
            "m2.ts",
            "import * as m0 from './m0';\nimport * as m1 from './m1';\nexport type t2 = m0.t2;\nexport interface i1 { [m1.k0.S]: 1 }\n",
        ),
        (
            "m3.ts",
            "import * as m2 from './m2';\nexport function f0(a: null) { return null! as { y?: m2.t2 }; }\n",
        ),
    ];
    let text = text_in_each_order("circle_in_check", &files, &["m3.ts"], "4");
    for error in ["m0.ts(3,13): error TS2456", "m0.ts(4,26): error TS7022"] {
        assert!(text.contains(error), "{text}");
    }
}

/// The base of `Row` needs a type that asks for a member of `Row`: an element of
/// a tuple, the type of `made`. For `use.ts`, which asks for `Row` first, that is no
/// circle, because Go knows the declared members of `Row` then. For the file of that
/// type it is one, and no other file must take the error away.
#[test]
fn a_member_that_the_base_of_its_type_asks_for_loses_no_error() {
    let check = |files: [(&str, &str); 3], errors: &[&str]| {
        let names = files.map(|file| file.0);
        let text = text_in_each_order("base_asks", &files, &names, "4");
        assert_eq!(text.lines().count(), errors.len(), "{text}");
        for error in errors {
            assert!(text.contains(error), "{text}");
        }
    };
    let pair = "type Named = { id: number };
type Pair = [name: Named, kind: Row extends Named ? 1 : 2];
";
    check(
        [
            ("row.ts", "interface Row extends Pair { id: string }\n"),
            ("pair.ts", pair),
            ("use.ts", "declare const row: Row;\nrow.id;\n"),
        ],
        &["pair.ts(2,13): error TS4110"],
    );
    let row = "interface Base<Q> { q: Q }
type Kind<T> = T extends { made: { id: number } } ? 1 : 2;
interface Row<T> extends Base<Kind<T>> { id: string }
interface Has { made: typeof made }
";
    let made = "declare const given: Row<Has>;\nconst made = { id: given.id };\n";
    check(
        [
            ("row.ts", row),
            ("made.ts", made),
            ("use.ts", "declare const row: Row<Has>;\nrow.id;\n"),
        ],
        &["row.ts(4,17): error TS2502", "made.ts(2,7): error TS7022"],
    );
}

/// The type of `p` asks for a conditional type without its constraint. Each file
/// takes that type from the store, and its error is another one when the type
/// has its constraint. The first program has no error in Go 7.1. In Go 7.2 it has
/// one also without the store, so the second program is the one that shows the
/// fault there.
#[test]
fn the_type_of_another_file_has_no_other_constraint() {
    let check = |types: &str, uses: [&str; 2]| {
        let [f0, f1] = uses.map(|text| {
            format!("import type {{ K }} from './a';\nexport const f: K = (p) => {{ {text} }};\n")
        });
        let files = [("a.ts", types), ("f0.ts", &f0), ("f1.ts", &f1)];
        text_in_each_order("constraint", &files, &["f0.ts", "f1.ts"], "4")
    };
    let types = r#"export type D2<S> = S extends "a" ? 1 : 2;
export type C1<T> = T extends string ? "a" : "b";
export type C2<T, U> = T extends string ? T : U;
export type G1<S> = [S] extends [string] ? S : 1;
export type K = <T, U>(p: C2<C2<D2<T>, (U extends 1 ? 1 : U)>, G1<C1<U>>>) => void;
"#;
    let error = "(2,34): error TS2367: This comparison appears to be unintentional because the types \
        'C2<C2<D2<T>, U extends 1 ? 1 : U>, G1<C1<U>>>' and '2' have no overlap.\n";
    assert_eq!(
        check(types, ["if (p === 2) {}"; 2]),
        format!("f0.ts{error}f1.ts{error}")
    );
    let types = "export type G1<S> = [S] extends [string] ? S : 1;
export type K = <U>(p: Extract<Extract<Extract<G1<U>, string>, string>, U>) => void;
";
    assert_eq!(
        check(types, ["p.length;", "const x: 1 = p;"]),
        "f1.ts(2,36): error TS2322: Type 'Extract<Extract<Extract<G1<U>, string>, string>, U>' is not assignable to type '1'.
  Type 'string & G1<U>' is not assignable to type '1'.
"
    );
}

/// The variances of `Obj` and `Val` depend on which of them is asked first. A
/// checker of Go with both files has them from the check of `lib.ts`. (Angular
/// has this in `ast_value.ts`.)
#[test]
fn the_first_file_of_a_checker_decides_the_variances_of_a_circle() {
    let lib = "type Rec<T> = T extends Record<string, any> ? T : never;
export class Obj<T extends object> {
    static parse<T extends object>(): Obj<T> { return new Obj<T>(); }
    object<K extends keyof T & string>(k: K): Obj<Rec<T[K]>> { return new Obj<Rec<T[K]>>(); }
    value<K extends keyof T & string>(k: K): Val<T[K]> { return new Val<T[K]>(''); }
}
export class Val<T> {
    brand: T = null!;
    constructor(readonly text: string) {}
    object(this: T extends object ? this : never): Obj<Rec<T>> { return Obj.parse<Rec<T>>(); }
    list(): Val<unknown>[] { return ['a'].map((it) => new Val(it)); }
}
";
    let user = "import { Obj } from './lib';
declare function f(o: Obj<{ a: 1; b: 1 }>): void;
export const g = (o: Obj<{ a: 1 }>) => f(o);
";
    let files = [("lib.ts", lib), ("use.ts", user)].map(|(name, text)| (name.into(), text.into()));
    let dir = scratch("circle_of_variances", &files);
    for (checkers, errors) in [("1", 0), ("4", 1)] {
        let args = [
            "--noEmit",
            "--strict",
            "--checkers",
            checkers,
            "use.ts",
            "--fast",
        ];
        let text = stdout(&tsgo(&dir, &args[..args.len() - 1], &[]));
        assert_eq!(text.matches(": error TS").count(), errors, "{text}");
        for threads in ["1", "4"] {
            let fast = tsgo(&dir, &args, &[("GOPORT_STORE_THREADS", threads)]);
            let label = format!("{checkers} checkers, {threads} threads");
            assert_eq!(stdout(&fast), text, "{label}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// `Control` and `Form` are a circle, and most jobs compute its variances only for
/// themselves. In Go a file has them from the first file of its checker that asks.
/// `use01.ts` asks for `Control` first, and the others ask for `Form` first. Before
/// ts#65030 `Control` lost a mark then, and with it the errors. Now each file has
/// them. (react-hook-form has this in `useFormContext.tsx`. With 16 files or less
/// each one decides for itself.)
#[test]
fn the_first_file_of_a_checker_decides_variances_that_stay_in_a_job() {
    let lib = "export type Values = Record<string, any>;
type DeepRequired<T> = T extends Date ? T : { [K in keyof T]-?: NonNullable<DeepRequired<T[K]>> };
type ErrorsImpl<T> = { [K in keyof T]?: T[K] extends Date ? ErrorsImpl<T[K]> : any };
type Errors<T> = Partial<ErrorsImpl<DeepRequired<T>>>;
type DeepPartial<T> = T | { [K in keyof T]?: T[K] | DeepPartial<T[K]> };
type IsAny<T> = 0 extends 1 & T ? true : false;
type DeepMap<T, V> = IsAny<T> extends true ? any : T extends object ? { [K in keyof T]: DeepMap<any, V> } : V;
type State<T extends Values> = { fields: Partial<Readonly<DeepMap<DeepPartial<T>, boolean>>>; errors: Errors<T> };
type Observer<T> = { next: (value: T) => void };
type Subject<T> = { subscribe: (value: Observer<T>) => any } & Observer<T>;
export type Control<A extends Values = Values, B = any, C = A> = { state: Subject<Partial<State<A>>>; options: Partial<{ form?: Omit<Form<A, C>, 'formState'> }> };
export type Form<A extends Values = Values, B = any, C = A> = { formState: State<A>; control: Control<A, C> };
";
    let first = "import type { Control, Values } from './lib';
export const f = <T extends Values, C, V>(a: Control | null) => a as Control<T, C, V>;
";
    let user = "import type { Control, Form, Values } from './lib';
export const f = <T extends Values, C, V>(a: Form<T, C, V>) => a as Form;
export const g = <T extends Values, C, V>(a: Control<T, C, V>) => a as Control;
";
    let names: Vec<String> = (1..=20).map(|i| format!("use{i:02}.ts")).collect();
    let mut files = vec![
        ("lib.ts".into(), lib.into()),
        (names[0].clone(), first.into()),
    ];
    files.extend(names[1..].iter().map(|name| (name.clone(), user.into())));
    let dir = scratch("circle_in_jobs", &files);
    let mut args = vec!["--noEmit", "--strict", "--exactOptionalPropertyTypes"];
    args.extend(names.iter().map(String::as_str));
    let text = stdout(&tsgo(&dir, &args, &[]));
    let later = text.lines().filter(|line| !line.starts_with("use01.ts"));
    let later = later.filter(|line| line.contains(": error TS")).count();
    assert_eq!(later, 2 * (names.len() - 1), "{text}");
    args.push("--fast");
    for order in ["rev", "1", "2", "3"] {
        for threads in ["1", "4", "16"] {
            let vars = [
                ("GOPORT_STORE_THREADS", threads),
                ("GOPORT_STORE_ORDER", order),
            ];
            let label = format!("order {order:?}, {threads} threads");
            assert_eq!(stdout(&tsgo(&dir, &args, &vars)), text, "{label}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// `SortOf<Row<T>>` has no `T` in its type, only in its alias. So in Go
/// `Page<string>` and `Page<number>` keep `SortOf<Row<T>>` for `sort`, and a
/// comparison reads the arguments of the alias.
#[test]
fn a_comparison_reads_the_arguments_of_an_alias() {
    let page = "interface Sort<K> { by: K; order: 'asc' | 'desc' }
type SortOf<T> = Pick<Sort<keyof T>, 'by'>;
interface Row<T> { id: string; value: T }
type Page<T> = { sort: SortOf<Row<T>> };
interface User { id: string; value: string }
export function change(from: Page<string>): Page<number> { return from; }
export function open(from: { sort: SortOf<User> }): Page<string> { return from; }
";
    let text = text_in_each_order("alias", &[("page.ts", page)], &["page.ts"], "4");
    assert!(text.starts_with("page.ts(7,68): error TS2322:"), "{text}");
}

/// The array of `Flags<T[]>` has no type variables, but the mapped type had
/// some. So Go makes a new union for `Flag`, with this name.
#[test]
fn a_union_with_a_mapped_array_gets_the_name_of_its_alias() {
    let lib = "type Flags<A extends unknown[]> = { [K in keyof A]: { on: boolean } };
export type FlagsOf<T> = {} extends {} ? Flags<T[]> | null : never;
";
    let main = "import type { FlagsOf } from './lib';
type Flag = FlagsOf<number>;
declare const flag: Flag;
export const text: string = flag;
";
    let files = [("lib.ts", lib), ("main.ts", main)];
    let text = text_in_each_order("mapped", &files, &["main.ts"], "4");
    assert!(text.contains("Type 'Flag' is not assignable"), "{text}");
}

/// `root` and the result of `child` are one type for us. In Go the type of `root` is
/// known before `Node<string>` is made, so it stays `Keys<Leaf<T>>` there, and that
/// is an error. A comparison that is known already must not hide it.
#[test]
fn a_member_keeps_the_open_alias_of_its_type() {
    let main = "export {};
interface Box<T> { value: T }
type Keys<T> = Omit<Box<keyof T>, 'id'>;
type Leaf<T> = { next: () => Keys<T> };
type UserLeaf = { next: () => Keys<'x'> };
interface Node<T> { child: () => Keys<Leaf<T>>; root: Keys<Leaf<T>> }
interface UserNode { child: () => Keys<UserLeaf>; root: Keys<UserLeaf> }
declare function read<T>(key: Keys<T>, node: Node<T>): T;
declare const key: Keys<string>;
declare const node: UserNode;
read(key, node);
";
    let text = text_in_each_order("open-alias", &[("main.ts", main)], &["main.ts"], "4");
    assert!(text.contains("main.ts(11,11): error TS2345"), "{text}");
}

/// The start of the checker resolves `export = n1` for the augmentation, so it meets
/// the error of `m1.ts` before any file is checked.
#[test]
fn an_error_that_the_start_of_the_checker_finds_is_not_lost() {
    let m1 = "const config = { base: class {} };\nclass A extends config.bas {}\nnamespace A { export const q = 1; }\nexport = A;\n";
    let files = [
        (
            "m0.ts",
            "export {};\ndeclare module './m2' { interface Extra { a: 1 } }\n",
        ),
        ("m1.ts", m1),
        ("m2.ts", "import * as n1 from './m1';\nexport = n1;\n"),
    ];
    let args = ["m0.ts", "m1.ts", "m2.ts", "--module", "commonjs"];
    let text = text_in_each_order("start-error", &files, &args, "4");
    assert!(
        text.starts_with("m1.ts(2,24): error TS2551") && text.lines().count() == 1,
        "{text}"
    );
}

/// `n1` is a copy of the module, because `m1.ts` has a default export. In Go it knows
/// that `f` comes from an `export type *` only after `n1.T` has asked for its exports.
#[test]
fn a_use_of_a_module_copy_in_another_file_makes_no_error() {
    let files = [
        ("m0.ts", "export function f() {}\nexport type T = 1;\n"),
        ("m1.ts", "export type * from './m0';\nexport default {};\n"),
        (
            "m2.ts",
            "import { n1 } from './m3';\nexport const t: n1.T = 1;\n",
        ),
        (
            "m3.ts",
            "import * as n1 from './m1';\nexport { n1 };\nn1.f();\n",
        ),
    ];
    let args = ["m0.ts", "m1.ts", "m2.ts", "m3.ts"];
    assert_eq!(text_in_each_order("module-copy", &files, &args, "4"), "");
}

/// The start of the checker asks for the type of `* as n2`, so each file has the one with
/// `default`. And the declarations of `m4.ts` make `ns` visible for the files before it.
#[test]
fn what_a_checker_knows_already_counts_for_each_file() {
    let default = [
        (
            "m0.ts",
            "import * as n2 from './m2.js';\nexport = n2;\ndeclare module './m0.js' { interface X {} }\n",
        ),
        (
            "m1.mts",
            "import * as n from './m2.js';\nexport const x = n.default.x;\n",
        ),
        (
            "m2.ts",
            "export function f() {}\nexport default { x: 1 };\n",
        ),
    ];
    let visible = [
        (
            "m1.ts",
            "export {};\ndeclare module './m4' { interface I { a: 1 } const q1: I; }\n",
        ),
        (
            "m4.ts",
            "namespace ns { export interface I { b: 1 } export const z = 1; }\nexport = ns;\n",
        ),
    ];
    let options = "--target es2022 --declaration --outDir out --fast --module";
    for (module, files) in [("nodenext", &default[..]), ("commonjs", &visible)] {
        let texts: Vec<_> = (files.iter())
            .map(|&(name, text)| (name.into(), text.into()))
            .collect();
        let dir = scratch(module, &texts);
        let names = files.iter().map(|&(name, _)| name);
        let args: Vec<&str> = names.chain(options.split(' ')).chain([module]).collect();
        assert_eq!(stdout(&tsgo(&dir, &args, &[])), "", "{module}");
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// Go asks for the constraints of the type parameters of a reference at each comparison.
/// The question for `R<T>` in `q` closes a circle, although `p` has asked before. In the
/// second program another file has asked for `V`.
#[test]
fn each_comparison_asks_for_the_constraints() {
    let key = "interface R<U> { a: U }
interface N { a: unknown }
declare function need(n: N): number;
declare function need(n: number): string;
class C<T extends C<any>['p'] | C<any>['q']> {
  declare r: R<T>;
  get p() { return need(this.r); }
  get q() { return need(this.r); }
}
type X = C<number>['q'];
";
    let text = text_in_each_order("key", &[("key.ts", key)], &["key.ts"], "4");
    for error in [
        "key.ts(5,19): error TS2313",
        "key.ts(7,7): error TS7023",
        "key.ts(8,7): error TS7023",
    ] {
        assert!(text.contains(error), "{text}");
    }

    let reader = "import { A1 } from './m2';\nexport const x: A1<number> = null as any;\n";
    let files = [
        (
            "m1.ts",
            "export class C0<T, S> { b: string }\nexport type A4<T, W extends any[]> = C0<[], W> extends { b: W } ? 1 : 2;\n",
        ),
        (
            "m2.ts",
            "import { A4 } from './m1';\nexport type A1<T> = 1 extends A4<T, infer V> ? true : {};\n",
        ),
        ("m3.ts", reader),
        ("m4.ts", reader),
        ("m5.ts", reader),
        ("m6.ts", reader),
    ];
    let options = ["--strict", "false", "--skipLibCheck"];
    let args = [&files.map(|(name, _)| name)[..], &options].concat();
    assert_eq!(
        text_in_each_order("infer-v", &files, &args, "4"),
        "m2.ts(2,37): error TS2344: Type 'V' does not satisfy the constraint 'any[]'.\n"
    );
}

/// Each class has a list or a map of the next one, and a method without a return
/// type. Only when a check asks for the type of a method at another place than Go,
/// the type needs itself, and it is `any`: a false error in `row.ts`, and none in
/// `report.ts`.
#[test]
fn methods_of_classes_in_a_circle_have_the_return_types_of_go() {
    let calls = [
        (
            "report.ts",
            "import { Row } from './row';\nconst row = new Row<string>();\nexport const count: number = row.sceneItems();\nexport const size = row.sceneItems().lenght;\n",
        ),
        (
            "queue.ts",
            "export class Queue<T> {\n  items: T[] = [];\n  add(value: T) { this.items.push(value); return this; }\n}\n",
        ),
        (
            "axis.ts",
            "import type { Row } from './row';\nimport type { Task } from './task';\nexport class Axis<T> {\n  tasks: Task<T>[] = [];\n  row?: Row<T>;\n}\n",
        ),
        (
            "task.ts",
            "import type { Row } from './row';\nexport class Task<T> {\n  rows: Row<T>[] = [];\n}\n",
        ),
        (
            "scene.ts",
            "import type { Task } from './task';\nimport type { Tree } from './tree';\nexport class Scene<T> {\n  taskByName = new Map<string, Task<T>>();\n  items: T[] = [];\n  tree?: Tree<T>;\n}\n",
        ),
        (
            "row.ts",
            "import { Axis } from './axis';\nimport { Queue } from './queue';\nimport type { Scene } from './scene';\nexport class Row<T> extends Queue<T> {\n  scenes: Scene<T>[] = [];\n  sceneItems() { return this.scenes.flatMap((scene) => scene.items); }\n  groupBy<K>(key: (value: T) => K) {\n    const groups = new Map<K, Axis<T>>();\n    for (const item of this.items) {\n      const k = key(item);\n      if (!groups.has(k)) groups.set(k, new Axis<T>());\n    }\n    return groups;\n  }\n}\n",
        ),
        (
            "tree.ts",
            "import type { Scene } from './scene';\nexport class Tree<T> {\n  scenes: Scene<T>[] = [];\n}\n",
        ),
    ];
    let text = text_in_each_order("circle_of_methods", &calls, &["report.ts"], "4");
    let errors = [
        "report.ts(3,14): error TS2322: Type 'string[]' is not assignable to type 'number'.\n",
        "report.ts(4,38): error TS2551: Property 'lenght' does not exist on type 'string[]'. Did you mean 'length'?\n",
    ];
    assert_eq!(text, errors.concat());
}

/// `Signal` and `Post` need each other, and all files compare them. An error names the
/// first property that its own file has found, also when another file was faster.
#[test]
fn an_error_has_the_reason_of_go_when_other_files_compare_the_same_types() {
    let query = "import type { Post, PostNext, Query, Signal } from './model';\nexport function next(from: Signal<Query<Post>>): Signal<Query<PostNext>> { return from; }\n";
    let lens = "import type { Lens, Post, PostNext } from './model';\nexport function last(from: Lens<PostNext>): Lens<Post> { return from; }\n";
    let model = "export interface Signal<T> {\n  listen(fn: (value: Query<T>) => string): string;\n  merge(...others: Signal<T>): T;\n}\nexport interface Lens<T> { update: (fn: () => T) => void }\nexport interface Query<T> { error: Errors<T>; keys: keyof T }\nexport type Errors<T> = { [K in keyof T]?: string };\nexport interface Post { id: string; owner: Signal<Post>; meta: 1; name: string }\nexport interface PostNext { id: string; owner: Signal<PostNext>; meta: 1; name: PostNext }\n";
    let files = [
        ("query1.ts", query),
        ("query2.ts", query),
        ("lens1.ts", lens),
        ("lens2.ts", lens),
        ("model.ts", model),
    ];
    let roots = ["lens1.ts", "lens2.ts", "query1.ts", "query2.ts"];
    let text = text_in_each_order("same_types", &files, &roots, "4");
    let reason = "error TS2322: Type 'Lens<PostNext>' is not assignable to type 'Lens<Post>'.
  Type 'Post' is not assignable to type 'PostNext'.
    Types of property 'name' are incompatible.
      Type 'string' is not assignable to type 'PostNext'.
";
    let errors = [
        &format!("lens1.ts(2,58): {reason}"),
        &format!("lens2.ts(2,58): {reason}"),
        "model.ts(3,9): error TS2370: A rest parameter must be of an array type.\n",
    ];
    assert_eq!(text, errors.concat());
}

/// Two chains of chains are not related. Go sees that only after it has looked into types that
/// are nested too deep for a checker of other files. There it meets the limit of instantiations.
#[test]
fn a_comparison_that_fails_keeps_the_error_of_nested_types() {
    let main = "class Chain<A> {\n  next: A extends { id: { [K in A]: any } } ? A : Chain<[Chain<Chain<A>>]>;\n  visit: [A, (it: A extends Chain<A> ? bigint : any) => void];\n}\nChain<Chain<Chain<bigint>> extends Chain<Chain<'ab'>> ? 'x' : never>;\n";
    let text = text_in_each_order("nested_limit", &[("main.ts", main)], &["main.ts"], "4");
    let deep = "main.ts(5,1): error TS2589: Type instantiation is excessively deep and possibly infinite.\n";
    assert!(text.ends_with(deep), "{text}");
}

/// The text of the first error of each `a` file needs a type of its `b` file. When another
/// job makes that type at the same time, the statement is lost and runs again, with a new type
/// for the literal. The error about the literal of the lost run must go with it.
#[test]
fn a_type_that_is_not_iterable_has_one_error() {
    let lib = "export interface Box<T> { map(f: (x: T) => string): string }
export declare function box<T>(v: T): Box<T>;
export declare function act(a: string): string;
export declare function self(t: string, f: () => void): string;
";
    let mut files = vec![("lib.ts".to_string(), lib.to_string())];
    for i in 0..24 {
        let b = "export async function b() { return async (x) => 1; }\n";
        let a = format!(
            "import {{ act, box, self }} from \"./lib\";
import {{ b }} from \"./b{i}\";
export const s = self(act({{ p: (x) => b }}), function () {{
  return box({{ b: function* () {{ yield this; }}, v: this.a }}).map(function* ([]) {{}});
}});
"
        );
        files.extend([(format!("a{i}.ts"), a), (format!("b{i}.ts"), b.into())]);
    }
    let config = r#"{ "compilerOptions": { "noEmit": true, "skipLibCheck": true, "types": [], "target": "esnext" } }"#;
    files.push(("tsconfig.json".into(), config.into()));
    let dir = scratch("not_iterable", &files);
    let want = stdout(&tsgo(&dir, &["--singleThreaded"], &[]));
    assert_eq!(want.matches("error TS2488").count(), 24, "{want}");
    for threads in ["16", "4", "2", "16"] {
        let vars = [("GOPORT_STORE_THREADS", threads)];
        let output = tsgo(&dir, &["--fast"], &vars);
        assert_eq!(stdout(&output), want, "{threads} threads");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The keys of an object as a tuple. A checker of other files can have another constraint at
/// each level of this type. To look at both at each level would not end.
#[test]
fn a_tuple_of_the_keys_of_an_object_ends() {
    let main = "type Prepend<E, T extends any[]> = Extract<T extends unknown ? ((first: E, ...rest: T) => void) extends (...args: infer R) => void ? R : never : never, any[]>;
export type Keys<T, K = keyof T> = { 0: []; 1: Prepend<K, Keys<T, Exclude<keyof T, K>>> }[[K] extends [never] ? 0 : 1];
";
    let text = text_in_each_order("keys_tuple", &[("main.ts", main)], &["main.ts"], "4");
    assert_eq!(text, "");
}

/// The type of all paths into an object asks thousands of times what a checker of other
/// files has. A file has a limit for that (`MOST_FOR_OTHERS` in `checker/job_order.rs`):
/// without it `--fast` takes 20 times as long as the default mode.
#[test]
fn the_paths_into_an_object_need_no_long_check() {
    let main = "type Join<K, P> = K extends string | number ? P extends string | number ? `${K}${'' extends P ? '' : '.'}${P}` : never : never;
type Prev = [never, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, ...0[]];
export type Paths<T, D extends number = 10> = [D] extends [never] ? never : T extends object
  ? { [K in keyof T]-?: K extends string | number ? `${K}` | Join<K, Paths<T[K], Prev[D]>> : never }[keyof T] : '';
export function get<T extends object>(value: T, path: Paths<T>): unknown { return [value, path]; }
";
    let dir = scratch("paths", &[("main.ts".into(), main.into())]);
    let time_of = |mode: &[&str]| {
        let args = [&["main.ts", "--noEmit", "--strict"], mode].concat();
        let start = Instant::now();
        assert_eq!(stdout(&tsgo(&dir, &args, &[])), "");
        start.elapsed()
    };
    let (check, fast) = (time_of(&[]), time_of(&["--fast"]));
    // It needs twice the time. The rest is for a busy machine.
    assert!(
        fast < check * 6 + Duration::from_secs(1),
        "{check:?}, {fast:?}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// `this.get` and `p.get` are subtypes of each other. Go keeps the one of the instance,
/// which can be written outside of the class.
#[test]
fn a_union_of_a_member_and_its_instance_keeps_the_instance() {
    let main = "declare const c: boolean;\nexport class Box<T> {\n  get = (key: any | T) => 1;\n  both(p: Box<string>) { return c ? this.get : p.get; }\n}\n";
    let dir = scratch("instance_dts", &[("main.ts".into(), main.into())]);
    let args = ["main.ts", "--declaration", "--outDir", "out", "--fast"];
    assert_eq!(stdout(&tsgo(&dir, &args, &[])), "");
    let dts = fs::read_to_string(dir.join("out/main.d.ts")).unwrap();
    let both = "both(p: Box<string>): (key: any | string) => number;";
    assert!(dts.contains(both), "{dts}");
    fs::remove_dir_all(&dir).unwrap();
}

/// `index.ts` gives `ApiModules` a second symbol. Go adds the member with the
/// computed name to the symbol that is asked first. (The packages of
/// `@reduxjs/toolkit` have this form.)
#[test]
fn a_member_with_a_computed_name_is_added_as_in_go() {
    let files = [
        (
            "api.ts",
            "import type { CoreModule } from './core';
export interface ApiModules<A> {}
export declare type ModuleName = keyof ApiModules<any>;
export declare type Module<Name extends ModuleName> = { name: Name; init<A>(api: Api<A, ModuleName>): void };
export declare type Api<A, Enhancers extends ModuleName = CoreModule> = ApiModules<A>[Enhancers] & {
    inject<N>(_: { over?: N }): Api<A & N, Enhancers>;
};
",
        ),
        (
            "core.ts",
            "import type { Module } from './api';
export declare const coreName: unique symbol;
export declare type CoreModule = typeof coreName;
declare module './api' { interface ApiModules<A> { [coreName]: { reducer: A } } }
export declare const coreModule: () => Module<CoreModule>;
",
        ),
        (
            "index.ts",
            "export type { Api, ApiModules, Module } from './api';\nexport { coreModule, coreName } from './core';\n",
        ),
        (
            "react.ts",
            "import type { Module } from './api';
export declare const reactName: unique symbol;
export declare type ReactModule = typeof reactName;
declare module './index' { interface ApiModules<A> { [reactName]: { hook: A } } }
export declare const reactModule: () => Module<ReactModule>;
",
        ),
        (
            "use.ts",
            "import type { Api, coreName } from './index';
import type { reactName } from './react';
export declare const api: Api<string, typeof coreName | typeof reactName>;
",
        ),
    ];
    let text = text_in_each_order("late_member", &files, &["use.ts"], "4");
    assert_eq!(text.matches(": error TS2344").count(), 3, "{text}");
}

/// Functions and variables with inferred types of each form that a checker of
/// `--fast` reads from the file of another checker.
const INFERRED_TS: &str = r#"export interface Box<T> { value: T; next?: Box<T> }
export type Pair<A, B> = [first: A, second?: B];
export type Tagged<T> = { readonly tag: "t"; of: T } | { tag: "none" };
export enum Color { Red, Green = "g" }
export class Point {
  constructor(public x: number, public y: number) {}
  static origin() { return new Point(0, 0); }
  move(by: number) { return { from: this.x, to: new Point(this.x + by, this.y) }; }
}
const flag = Math.random() > 0.5;
export function literals() { return flag ? "yes" : flag ? 3 : 123n; }
export function object() { return { a: 1, b: { c: "x" as const, list: [1, "2"] }, "d-e": undefined }; }
export const made = object();
export const nested = { inner: made, call: () => made.b, method(n: number) { return { n, made }; } };
export function either() { return flag ? { kind: "a" as const, a: 1 } : { kind: "b" as const, b: Color.Green }; }
export function box() { const b = nested.call(); return { b, box: undefined as Box<typeof b> | undefined }; }
export function pair() { return undefined as unknown as Pair<Color, typeof Color.Red>; }
export function tagged() { return undefined as unknown as Tagged<Pair<string, number>>; }
export function generic<T extends string>(t: T) { return { t, tuple: [t, 1] as const }; }
export function mapped() { return undefined as unknown as { readonly [K in "a" | "b"]?: K }; }
export function functions() { return { arrow: (n: number, s?: string) => ({ n, s }), klass: Point }; }
export function both() { return undefined as unknown as Point & { extra: () => void } & Tagged<1>; }
export function* yields() { yield 1; yield "a"; }
export async function later() { return either(); }
function two<T>(t: T): [T, T] { return [t, t]; }
export const twice = two({ x: 1 });
export function same() { return undefined as unknown as (typeof twice)[0] | (typeof twice)[1]; }
export type Deep<T> = { readonly [K in keyof T]: T[K] extends object ? Deep<T[K]> : T[K] };
export type Wrap<T> = T extends string ? Box<Deep<{ t: T }>> : Box<T | number>;
export function wrap<T>(t: T) { return { t, w: undefined as unknown as Wrap<T>, d: undefined as unknown as Deep<typeof made> }; }
export const calls = [1, 2].map((n) => ({ n, made, twice }));
export type Answer<T> = { json: T };
declare function answer<T>(): Answer<T>;
export function ask<T>() { return answer<T>(); }
export function read<T>(answer: ReturnType<typeof ask<T>>) { return answer.json; }
export type Half<T, U> = { a: U } | { b: U[] };
export function half<T>(t: T) { return flag ? [1].map((n) => (m: 1) => n + m) : (h: Half<T[], null>) => t; }
export interface Chain<T> { of: T; next?: Chain<T[]>; end(): T }
export interface Link<T> { of: 1; next?: Link<T>; end(): T }
export function chain() { return undefined as unknown as Chain<symbol>; }
export function link<T>(l: Link<T>) { return l.end(); }
export class Holder<T> { constructor(public held: Half<T[], null>) {} }
export function holder() { return flag ? (n: number) => n : undefined as unknown as Holder<1>; }
export declare const other: Holder<string>;
export function second<F, T>(first: F, t: T) { return t; }
export type Count<N, T extends N[] = []> = T["length"] extends N ? T : Count<N, [...T, N]>;
"#;

/// A cycle error stops the shared check: the checkers end one after the
/// other, and the program is checked again.
const CYCLE_TS: &str = "export function first() { return second(); }
function second() { return Math.random() > 0.5 ? first() : 1; }
";

/// A checker of `--fast` prints an inferred type of another file as Go does:
/// the errors of 12 files print each type, with the files split in several
/// ways.
#[test]
fn inferred_types_are_those_of_go() {
    let types = [
        "literals()",
        "object()",
        "made",
        "nested",
        "nested.method(1)",
        "either()",
        "box()",
        "pair()",
        "tagged()",
        "generic(\"g\")",
        "mapped()",
        "functions()",
        "both()",
        "yields()",
        "later()",
        "Point.origin().move(1)",
        "twice",
        "same()",
        "wrap(\"w\")",
        "wrap(a.made)",
        "calls",
        // No file but `a.ts` names the alias, and an inference reads it.
        "read(a.ask<{ n: 1 }>())",
        // Go prints the type parameter of `half`: its check gave `h` a type.
        "half(1)",
        // The inference stops where a type node made no `Chain`. Two errors.
        "link(a.chain())",
        // The union in `holder` gives `held` a type, so Go prints `T` again.
        "second(a.holder(), a.other.held)",
    ];
    let mut files = vec![("a.ts".to_string(), INFERRED_TS.to_string())];
    for i in 0..12 {
        let mut text = String::from("import * as a from \"./a\";\n");
        // The checker of an odd file does other work first, so it finds the
        // types of the others.
        for k in 0..i % 2 * 8 {
            let n = 200 + i * 8 + k;
            writeln!(text, "export const n{k}: a.Count<{n}>[\"length\"] = {n};").unwrap();
        }
        for k in 0..types.len() {
            // Each file asks for the types in another order.
            let k = (k * 7 + i) % types.len();
            writeln!(text, "export const v{k}: never = a.{};", types[k]).unwrap();
        }
        files.push((format!("u{i}.ts"), text));
    }
    files.push((
        "tsconfig.json".into(),
        r#"{ "compilerOptions": { "noEmit": true, "strict": true, "skipLibCheck": true, "noErrorTruncation": true, "types": [], "lib": ["es2020"] } }"#.into(),
    ));
    for cycle in [false, true] {
        if cycle {
            files.push(("b.ts".into(), CYCLE_TS.into()));
        }
        let dir = scratch("shared", &files);
        let want = stdout(&tsgo(&dir, &["--singleThreaded"], &[]));
        let errors = 12 * (types.len() + 1) + if cycle { 2 } else { 0 };
        assert_eq!(want.matches("error TS").count(), errors, "{want}");
        for seed in 0..8 {
            let order = format!("{seed}");
            let vars = [("GOPORT_STORE_ORDER", order.as_str())];
            let output = tsgo(&dir, &["--fast", "--checkers", "8"], &vars);
            assert_eq!(stdout(&output), want, "order {order}, cycle: {cycle}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// Go keeps each result from the time when the variances of a circle of types were open,
/// and the last one for two types counts: also for a union, an intersection or a function
/// (`Checker::add_odd_results`, `Checker::settle_doubt`).
#[test]
fn a_circle_of_types_keeps_what_go_has_found_in_it() {
    let config = r#"{ "compilerOptions": { "noEmit": true, "strict": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "types": [], "lib": ["es5"] }, "files": [FILES] }"#;
    let programs: [(&str, &[(&str, &str)]); 3] = [
        (
            "use.ts(2,14): error TS2322",
            &[
                (
                    "lib.ts",
                    "export interface I0<T> { a: (x: T) => void; n0: I2<T> }
export interface I1<T> { n0?: I0<T> }
export interface I2<T> { n0: I1<T>; n1: I2<(x: T) => void> }
export interface I3<T> { n1?: I0<T> }
",
                ),
                (
                    "use.ts",
                    "import type { I3 } from \"./lib\";
export const v1: I3<number> = null! as I3<unknown>;
",
                ),
            ],
        ),
        (
            "",
            &[
                (
                    "lib.ts",
                    "type Maybe<T> = T | undefined;
export interface Repo<T> { tables: Table<Maybe<T>>; load: (from: Page<T | null>) => void }
export interface Table<T> { rows: Partial<T>; page?: Page<Table<Maybe<T>>>; first: Page<T> }
export declare class Page<V> { find: () => V; rows: Repo<V> }
export interface Row<T> { value?: Page<T>; cells: { [P in keyof T]: T[P] } }
",
                ),
                (
                    "use.ts",
                    "import type { Page, Row } from \"./lib\";
export function a(from: Page<string>): Page<string | undefined> { return from; }
export function b(from: Row<\"a\">): Row<string> { return from; }
",
                ),
            ],
        ),
        (
            "",
            &[
                (
                    "box.ts",
                    "import type { Both } from \"./both\";
export declare class Box<T> { made: Both<(y: T) => string> }
",
                ),
                (
                    "both.ts",
                    "import type { Box } from \"./box\";
export type Both<T> = { b?: Box<T> & T };
",
                ),
                (
                    "use.ts",
                    "import type { Both } from \"./both\";
type One<T> = T & 1;
export interface Empty<T> {}
export type Use<T> = { b?: One<Both<T>> };
declare function read(x: Use<Empty<string>>): string;
export const k = read(null! as Use<string>);
",
                ),
            ],
        ),
    ];
    for (error, program) in programs {
        let mut files: Vec<_> = (program.iter())
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect();
        let names: Vec<_> = files.iter().map(|(name, _)| format!("{name:?}")).collect();
        files.push((
            "tsconfig.json".into(),
            config.replace("FILES", &names.join(", ")),
        ));
        let dir = scratch("circle_results", &files);
        let want = stdout(&tsgo(&dir, &["--pretty", "false"], &[]));
        assert_eq!(want.contains("error"), !error.is_empty(), "{want}");
        assert!(want.starts_with(error), "{want}");
        for threads in ["1", "4"] {
            let vars = [("GOPORT_STORE_THREADS", threads)];
            let output = tsgo(&dir, &["--fast", "--pretty", "false"], &vars);
            assert_eq!(stdout(&output), want, "{threads} threads");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
