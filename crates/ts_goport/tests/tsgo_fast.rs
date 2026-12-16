//! Fast mode (`fast_mode.rs`, not in Go) from the command line. Without
//! `--fast` and `GOPORT_FAST=1`, tsgo keeps Go's 4 checkers. `--fast` and
//! `GOPORT_FAST=1` change the count, and `--fast` gives the same output on
//! every run. Each test runs `tsgo` in a new scratch dir with no fast-mode
//! variable set, except the ones that the test sets. A passing test deletes
//! its dir.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The variables that change the work of the checkers.
const FAST_VARS: &[&str] = &[
    "GOPORT_FAST",
    "GOPORT_FAST_NEVER_ORDER",
    "GOPORT_FAST_SPLIT",
    "GOPORT_SHARED_RULES",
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

/// Runs the bin `exe` as `tsgo` does.
fn run_bin(exe: &str, dir: &Path, args: &[&str], vars: &[(&str, &str)]) -> Output {
    let mut command = Command::new(exe);
    command.args(args).current_dir(dir);
    for var in FAST_VARS {
        command.env_remove(var);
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

/// The default path: Go's 4 checkers on 201 source files. `--fast` and
/// `GOPORT_FAST=1` start more checkers on a machine with more cores, at most
/// one per 32 source files (7), but never fewer than 4.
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

    // 7 (201 files / 32) with many cores, fewer with few cores: the unit test
    // of `fast_mode` has the numbers.
    let fast = run("flag", &["--fast"], &[]);
    assert!((4..=7).contains(&fast), "{fast} checkers");
    if std::thread::available_parallelism().is_ok_and(|cores| cores.get() >= 14) {
        assert_eq!(fast, 7);
    }
    assert_eq!(run("env", &[], &[("GOPORT_FAST", "1")]), fast);
    assert_eq!(run("flag-4", &["--fast", "--checkers", "4"], &[]), 4);
    fs::remove_dir_all(&dir).unwrap();
}

/// `tsc -b` keeps Go's 4 checkers in fast mode (it can check several
/// projects at once), in the tsc bin and in `goport_build`. A build writes
/// no trace, so the test reads `Symbols`: each checker makes its own
/// symbols, so the count shows in it. Outside a build, fast mode starts up to
/// 7 checkers on this project.
#[test]
fn build_keeps_four_checkers() {
    let dir = scratch("build", &project_201());
    let build = |exe: &str, flag: &[&str], vars: &[(&str, &str)]| {
        let mut args = vec!["-b", "--force", "--extendedDiagnostics"];
        args.extend_from_slice(flag);
        symbols(&run_bin(exe, &dir, &args, vars))
    };
    let tsc = env!("CARGO_BIN_EXE_tsgo");
    let goport_build = env!("CARGO_BIN_EXE_goport_build");
    let four = build(tsc, &[], &[]);
    assert_ne!(build(tsc, &["--checkers", "7"], &[]), four);
    for exe in [tsc, goport_build] {
        assert_eq!(build(exe, &[], &[]), four, "{exe}");
        assert_eq!(build(exe, &["--fast"], &[]), four, "{exe} --fast");
        let env = [("GOPORT_FAST", "1")];
        assert_eq!(build(exe, &[], &env), four, "{exe} GOPORT_FAST=1");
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
/// `--fast` check again with Go's split. `GOPORT_FAST_SPLIT=random:<seed>`
/// starts from a random split. Without `--fast` it does nothing.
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
        let split = format!("random:{seed}");
        let vars = [("GOPORT_FAST_SPLIT", split.as_str())];
        check_with(&["--fast"], &vars, 4, &format!("--fast, {split}"));
        check_with(&[], &vars, 4, &format!("{split} without --fast"));
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The name of a program, its files and the output of Go.
type Program = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);

/// Programs for which a shortcut of a property or module lookup gave another
/// answer than Go.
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
];

/// Programs for which Go reads the order of two types, a limit or a value
/// that is not computed yet (`checker/shared_rules.rs`). A `_user` file fills
/// caches that its import reads.
const ORDER_TS: &[(&str, &str)] = &[
    (
        "infer.ts",
        "export type Box<T> = { data: T };
export type User = { id: number; name: string };
export type Page = { rows: Box<User[]>; next: string | null };
export declare function rowsOf<R>(r: { body: Box<{ rows: Box<R[]> }> }): R[];
export declare const response: { body: Box<Page>; status: number };
export const rows = rowsOf(response);
export const names: string[] = rowsOf(response).map((user) => user.name);
export const none: null = rows;
",
    ),
    (
        "infer_user.ts",
        "import { rows } from \"./infer\";
export const first: null = rows;
",
    ),
    (
        "relation.ts",
        "export type Signal<T> = { readonly value: T; peek(): T };
export type Zip = { zip: number };
export type Customer = { zip: Signal<Zip> };
export type Order = { customer: Signal<Customer> };
export type Store = { orders: Signal<Order> };
export type Zip2 = { zip: string };
export type Customer2 = { zip: Signal<Zip2> };
export type Order2 = { customer: Signal<Customer2> };
export type Store2 = { orders: Signal<Order2> };
export declare const store: Store;
export const dto: Store2 = store;
",
    ),
    (
        "relation_user.ts",
        "import type { Store, Store2 } from \"./relation\";
declare const s: Store;
export const x: Store2 = s;
",
    ),
    (
        "levels.ts",
        "export interface H<T, D extends any[] = []> {
  h: T extends string ? { a: H<T, [...D, 1]>[\"h\"] } : never;
}
type P<A> = { p6: H<A, [1, 1, 1, 1, 1, 1]>[\"h\"]; p2: H<A, [1, 1]>[\"h\"] };
export function levels<A>(p: P<A>, s: H<A>[\"h\"]) {
  const x: { a: { a: { a: null } } } = p.p6;
  const y: { a: null } = p.p2;
  const z: { a: { a: { a: { a: { a: { a: { a: { a: { a: { a: 1 } } } } } } } } } } = s;
}
",
    ),
    (
        "levels_user.ts",
        "import { levels } from \"./levels\";
export const f: typeof levels = (p: any, s: { a: { a: { a: { a: { a: { a: 1 } } } } } }) => {};
",
    ),
    (
        "pattern.ts",
        "export function pattern({ a: { x = 0, y = 0 } } = { a: {} }) { return x; }
",
    ),
    (
        "pattern_user.ts",
        "import { pattern } from \"./pattern\";
export const q: Parameters<typeof pattern> = [{ a: { x: 1 } }];
",
    ),
    (
        "as_clause.ts",
        "export type M<T> = { [K in keyof T as Exclude<K, \"length\">]: T[K] };
export function asClause<T extends any[]>(x: M<T>, y: M<T>) {
  x = y;
  x = [1, \"s\"];
}
",
    ),
    (
        "as_clause_user.ts",
        "import type { M } from \"./as_clause\";
export const m: M<[1]> = null! as M<[string]>;
",
    ),
    (
        "chain.ts",
        "export interface Link { next: Link; value: string }
type Deep<T extends Link> = T[\"next\"][\"next\"][\"next\"][\"next\"][\"next\"][\"next\"][\"next\"][\"next\"][\"next\"][\"next\"][\"next\"][\"next\"];
export function chain<T extends Link>(deep: Deep<T>, step: T[\"next\"][\"next\"][\"next\"]) {
  step.value;
  deep.value;
}
",
    ),
    (
        "chain_user.ts",
        "import { chain } from \"./chain\";
export const c: typeof chain = (deep, step) => { deep.value; step.value; };
",
    ),
    // The import goes first, so it does not know the type of `first`. A checker
    // that knows it keeps the alias `Key<T[], string>`.
    (
        "kept.ts",
        "import type { Settings } from './kept_user';
export type Key<Row, K> = K | { raw: K };
export interface Loader<T> { first: Key<T[], string>; settings?: Settings }
",
    ),
    (
        "kept_user.ts",
        "import type { Key, Loader } from './kept';
declare const users: Loader<string>;
declare function load<Row, K>(key: Key<Row, K>): Row;
export const names: string[] = load(users.first);
export interface Settings { retries: number }
",
    ),
    (
        "restrictive.ts",
        "type W<U> = U extends string | number ? 1 : 2;
export function restrictive<T>(y: Exclude<keyof T, symbol>) {
  const x: W<Exclude<keyof T, symbol>> = 1;
  const z: string | number = y;
}
",
    ),
    (
        "symbols.ts",
        "type Early = { [N2.k]: 1; [N1.k]: 2 };
export declare const early: Early;
export declare namespace N0 { export const k: unique symbol; }
export declare namespace N1 { export const k: unique symbol; }
export declare namespace N2 { export const k: unique symbol; }
export declare const m: { [K in typeof N0.k | typeof N1.k | typeof N2.k]: K };
export const bad: string = { ...m };
",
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
        ("Symbols", "78"),
        ("Types", "126"),
        ("Instantiations", "106"),
    ];
    assert_eq!(counts, go, "{text}");
    fs::remove_dir_all(&dir).unwrap();
}

/// 40 times a key and an interface that need each other. Go reports the
/// wrong value of `size` when a checker meets the key before the interface,
/// as it does with every number of checkers. A checker of `--fast` can meet
/// the interface first. Then it makes the key while the interface has no
/// member yet, finds no error, and nothing reports the circle. That is a sign
/// (`Checker::cycle_decides`).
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
        let split = format!("random:{seed}");
        let vars = [("GOPORT_FAST_SPLIT", split.as_str())];
        check(&["--fast"], &vars, &format!("--fast, {split}"));
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The text of a program without `--fast`. With it the text is the same when each
/// file has its own checker, and in random orders.
fn text_in_each_order(name: &str, files: &[(&str, &str)], root: &str) -> String {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|&(name, text)| (name.into(), text.into()))
        .collect();
    let dir = scratch(name, &files);
    let args = [
        "--noEmit",
        "--strict",
        "--target",
        "esnext",
        "--module",
        "esnext",
        "--moduleResolution",
        "bundler",
        root,
        "--fast",
    ];
    let text = stdout(&tsgo(&dir, &args[..args.len() - 1], &[]));
    for split in ["", "alone", "random:1", "random:2", "random:3", "random:4"] {
        let vars = [("GOPORT_FAST_SPLIT", split)];
        let vars = if split.is_empty() { &[] } else { &vars[..] };
        assert_eq!(stdout(&tsgo(&dir, &args, vars)), text, "{name}: {split}");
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
    let text = text_in_each_order("circle_error", &files, "a.ts");
    assert_eq!(text.matches(": error TS").count(), 3, "{text}");
    assert!(!text.contains("b.ts(4,"), "{text}");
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
    let text = text_in_each_order("late_member", &files, "use.ts");
    assert_eq!(text.matches(": error TS2344").count(), 3, "{text}");
}

/// The variances of `AstObject` depend on the class that is asked first, and
/// `use.ts` has an error with those of `lib.ts`. Go gives the two files to two
/// checkers.
#[test]
fn a_variance_is_that_of_the_file_that_asks() {
    let files = [
        (
            "lib.ts",
            "type Obj<T> = T extends Record<string, any> ? T : never;
export class AstObject<T extends object> {
  static parse<T extends object>(): AstObject<T> { return new AstObject<T>(); }
  getObject<K extends keyof T & string>(k: K): AstObject<Obj<T[K]>> { return new AstObject<Obj<T[K]>>(); }
  getValue<K extends keyof T & string>(k: K): AstValue<T[K]> { return new AstValue<T[K]>(''); }
}
export class AstValue<T> {
  brand: T = null!;
  constructor(readonly expression: string) {}
  getObject(this: T extends object ? this : never): AstObject<Obj<T>> { return AstObject.parse<Obj<T>>(); }
  getArguments(): AstValue<unknown>[] { return ['a'].map((arg) => new AstValue(arg)); }
}
",
        ),
        (
            "use.ts",
            "import { AstObject } from './lib';
interface Part { version: string }
interface Full extends Part { decorators: string }
declare function full(o: AstObject<Full>): void;
export function f(o: AstObject<Part>) { full(o); }
",
        ),
    ];
    assert_eq!(text_in_each_order("variance", &files, "use.ts"), "");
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
            let split = format!("random:{seed}");
            let vars = [("GOPORT_FAST_SPLIT", split.as_str())];
            let output = tsgo(&dir, &["--fast", "--checkers", "8"], &vars);
            assert_eq!(stdout(&output), want, "{split}, cycle: {cycle}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// `--fast` gives the output of the default mode, also when a checker gets a
/// file before its import.
#[test]
fn the_order_of_the_files_changes_no_answer() {
    let mut files: Vec<(String, String)> = ORDER_TS
        .iter()
        .map(|&(name, text)| (name.into(), text.into()))
        .collect();
    files.push((
        "tsconfig.json".into(),
        r#"{ "compilerOptions": { "noEmit": true, "strict": true, "skipLibCheck": true, "types": [], "module": "preserve", "target": "es2020" }, "include": ["*.ts"] }"#.into(),
    ));
    let dir = scratch("file_order", &files);
    let expected = stdout(&tsgo(&dir, &[], &[]));
    assert_eq!(expected.matches(": error TS").count(), 13, "{expected}");
    for seed in 1..=8 {
        let split = format!("random:{seed}");
        let vars = [("GOPORT_FAST_SPLIT", split.as_str())];
        let output = tsgo(&dir, &["--fast", "--checkers", "2"], &vars);
        assert_eq!(stdout(&output), expected, "{split}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// With `noUnusedLocals`, a private member that only another file uses is
/// unused: Go checks the class before the file that imports it. When the class
/// imports its user, Go checks the user first, and the member has a use if one
/// checker has both files. With 2 checkers one has both.
#[test]
fn a_use_of_a_private_member_in_another_file_counts_as_in_go() {
    let user = "import { Service } from './service';
export const seen = () => new Service()['cache'];\n";
    let config = r#"{ "compilerOptions": { "noEmit": true, "strict": true, "types": [], "module": "preserve", "lib": ["es2015"], "noUnusedLocals": true }, "include": ["*.ts"] }"#;
    for (imports, go) in [
        (
            "",
            "service.ts(1,32): error TS6133: 'cache' is declared but its value is never read.\n",
        ),
        (
            "import './user'; import './z1'; import './z2'; import './z3';",
            "",
        ),
    ] {
        let service = format!("export class Service {{ private cache = 1; }}\n{imports}\n");
        let files = [
            ("z1.ts".into(), "export {};\n".into()),
            ("z2.ts".into(), "export {};\n".into()),
            ("z3.ts".into(), "export {};\n".into()),
            ("service.ts".into(), service),
            ("tsconfig.json".into(), config.into()),
            ("user.ts".into(), user.into()),
        ];
        let dir = scratch("private", &files);
        let output = tsgo(&dir, &["--checkers", "2"], &[]);
        assert_eq!(stdout(&output), go, "no --fast");
        for seed in 1..=8 {
            let split = format!("random:{seed}");
            let vars = [("GOPORT_FAST_SPLIT", split.as_str())];
            let output = tsgo(&dir, &["--fast", "--checkers", "2"], &vars);
            assert_eq!(stdout(&output), go, "{split}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// Go counts the instantiations of a statement. In `--fast` the checker of
/// `lib.ts` checks the type arguments there, and they count here too.
#[test]
fn a_limit_counts_the_work_of_another_checker() {
    let many: Vec<String> = (0..1250).map(|n| n.to_string()).collect();
    let lib = format!(
        "import type {{ Other }} from './user';
export declare const first: Other;
export const second = (x: any): Need<Many, 1> => null!;
export declare const third: any;
type Need<S, T extends Heavy<S, Many>> = {{ t: T }};
type Row<A, B> = B extends A ? 1 : 0;
export type Heavy<A, B> = A extends unknown ? Row<A, B> : never;
export type Many = {};
",
        many.join(" | ")
    );
    let user = "import * as lib from './lib';
const all: All = lib;
interface All {
  first: any;
  second: (x: any) => unknown;
  third: lib.Heavy<lib.Many, lib.Many | string>;
}
export { all };
export interface Other { x: string }
";
    let dir = scratch(
        "costly",
        &[("lib.ts".into(), lib), ("user.ts".into(), user.into())],
    );
    let args = "--strict --noEmit --target es2022 --module preserve lib.ts";
    let args: Vec<_> = args.split(' ').collect();
    let go = "user.ts(2,7): error TS2589: Type instantiation is excessively deep and possibly infinite.\n";
    assert_eq!(stdout(&tsgo(&dir, &args, &[])), go, "no --fast");
    let fast = [&["--fast"], &args[..]].concat();
    for split in ["", "random:1", "random:2"] {
        let vars = [("GOPORT_FAST_SPLIT", split)];
        assert_eq!(stdout(&tsgo(&dir, &fast, &vars)), go, "{split}");
    }
    fs::remove_dir_all(&dir).unwrap();
}
