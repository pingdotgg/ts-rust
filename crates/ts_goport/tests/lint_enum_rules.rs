//! The two enum rules of `--lint headless` (`src/lint/enums.rs`, `src/lint/rules`).
//! What each case expects is what the `tsrs` 7.1.0-beta of T3 Code answers.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ts_goport::lint::frames::Finding;
use ts_goport::lint::rules;
use ts_goport::lint::walk::RuleSet;
use ts_goport::prelude::*;

const ASSIGNMENT: &str = "no-unsafe-enum-assignment";
const COMPARISON: &str = "no-unsafe-enum-comparison";

/// What each file can use.
const GLOBALS: &str = r#"
declare enum Fruit { Apple = 0, Banana = 1, Cherry = 2 }
declare enum Nut { Almond = 0, Cashew = 1 }
declare enum Color { Red = "red", Blue = "blue" }
declare enum Flag { None = 0, A = 1, B = 2, C = 4 }
declare enum Mixed { One = 1, Two = "two" }
declare function make(): number;
declare enum Made { A = make() }
declare const yes: boolean;
declare let fruit: Fruit;
declare let color: Color;
declare let count: number;
declare let text: string;
declare let thing: any;
declare namespace JSX {
    interface Element {}
    interface IntrinsicElements { basket: { fruit?: Fruit; name?: string } }
}
"#;

/// A test, its cases, and more compiler options.
type Cases = &'static [(&'static str, &'static [&'static str])];

/// A new directory with a project: a file for each of `texts`, and `globals`.
fn project(globals: &str, texts: &[&str]) -> (PathBuf, Vec<String>) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let (process, next) = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let dir = std::env::temp_dir().join(format!("lint_enum_rules_{process}_{next}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let names: Vec<_> = (0..texts.len()).map(|i| format!("{i}.tsx")).collect();
    for (name, text) in names.iter().zip(texts) {
        fs::write(dir.join(name), text).unwrap();
    }
    fs::write(dir.join("globals.d.ts"), globals).unwrap();
    let config =
        r#"{"compilerOptions":{"lib":["esnext"],"types":[],"strict":true,"jsx":"preserve"}}"#;
    fs::write(dir.join("tsconfig.json"), config).unwrap();
    (dir, names)
}

/// What `rule` finds in each file.
fn findings(dir: &Path, names: &[String], rule: &str) -> Vec<Vec<Finding>> {
    let program = try_load_version(&dir.join("tsconfig.json").to_string_lossy(), |_| {}).unwrap();
    let rules = Arc::new(RuleSet::new(&[rules::by_name(rule).unwrap()]));
    let found = {
        let _scope = enter_program(Some(program));
        let run = |name: &String| {
            let file = get_source_file(&dir.join(name).to_string_lossy().replace('\\', "/"));
            assert!(file.is_some(), "{name}");
            let rules = Arc::clone(&rules);
            with_type_checker_for_file(file, move |checker| rules.run(checker, file))
        };
        names.iter().map(run).collect()
    };
    release_program(program);
    found
}

/// The output of `tsgo --lint headless` for all files.
fn output(dir: &Path, names: &[String], rule: &str, slow: &str) -> Vec<u8> {
    let paths: Vec<_> = names.iter().map(|name| dir.join(name)).collect();
    // The Debug text of a path of ASCII is a JSON string.
    let request = format!(
        r#"{{"version":2,"configs":[{{"file_paths":{paths:?},"rules":[{{"name":"{rule}"}}]}}],
        "source_overrides":null,"report_syntactic":false,"report_semantic":false}}"#
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_tsgo"))
        .args(["--lint", "headless"])
        .env("GOPORT_LINT_ENUMS", slow)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(request.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    output.stdout
}

/// `<id>: <text at the finding> -> <the names of the enums>`, or for a comparison
/// `<text at the finding>: <label>, <label>`.
fn line(text: &str, finding: &Finding) -> String {
    let at = |pos: i32| usize::try_from(pos).unwrap();
    let range = finding.range.unwrap();
    let place = &text[at(range.pos())..at(range.end())];
    if finding.labels.is_empty() {
        let id = finding.id.strip_prefix("unsafeEnum").unwrap();
        let (_, names) = finding.text.split_once("the expected enum ").unwrap();
        return format!("{id}: {place} -> {}", names.strip_suffix('.').unwrap());
    }
    let labels: Vec<_> = finding.labels.iter().map(|label| &label.text[..]).collect();
    format!("{place}: {}", labels.join(", "))
}

/// Checks each text against the lines that it must give. `tsgo` must give the same with and
/// without the short ways of `lint::enums`.
fn check(rule: &str, globals: &str, cases: Cases) {
    let texts: Vec<_> = cases
        .iter()
        .map(|(text, _)| format!("export {{}};\n{text}\n"))
        .collect();
    let texts: Vec<_> = texts.iter().map(String::as_str).collect();
    let (dir, names) = project(&format!("{GLOBALS}{globals}"), &texts);
    let mut wrong = Vec::new();
    for ((text, found), (_, expected)) in texts.iter().zip(findings(&dir, &names, rule)).zip(cases)
    {
        let lines: Vec<_> = found.iter().map(|finding| line(text, finding)).collect();
        if lines != *expected {
            wrong.push(format!(
                "{text}  found    {lines:?}\n  expected {expected:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let fast = output(&dir, &names, rule, "");
    assert!(!fast.is_empty());
    assert!(fast == output(&dir, &names, rule, "slow"), "{globals}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn variables_and_parameters() {
    check(
        ASSIGNMENT,
        "",
        &[
            (
                "let a: Fruit = 1;",
                &["Assignment: a: Fruit = 1 -> 'Fruit'"],
            ),
            (
                "let a: Fruit = Fruit.Apple; let b: number = Fruit.Apple;",
                &[],
            ),
            (
                "let a: Fruit = Nut.Almond;",
                &["Assignment: a: Fruit = Nut.Almond -> 'Fruit'"],
            ),
            (
                "let a: Color = \"red\";",
                &["Assignment: a: Color = \"red\" -> 'Color'"],
            ),
            // A text is never right for an enum of numbers, but this is the error of the compiler.
            ("let a: Fruit = text;", &[]),
            (
                "let a: Mixed = 1, b: Mixed = \"two\";",
                &[
                    "Assignment: a: Mixed = 1 -> 'Mixed'",
                    "Assignment: b: Mixed = \"two\" -> 'Mixed'",
                ],
            ),
            ("let a: Fruit | number = 1; let b: Fruit | 1 = 1;", &[]),
            (
                "let a: Fruit | string = 1;",
                &["Assignment: a: Fruit | string = 1 -> 'Fruit'"],
            ),
            (
                "let a: Fruit | Color = count;",
                &["Assignment: a: Fruit | Color = count -> 'Color', 'Fruit'"],
            ),
            ("let a: Fruit = thing; let b: Fruit = null!;", &[]),
            // The value of the member is not known.
            ("let a: Made = 1;", &[]),
            // No type: it is the one of the value.
            (
                "let a = 1; const b = Fruit.Apple; let c = [Fruit.Apple, 1];",
                &[],
            ),
            ("const { a } = { a: Fruit.Apple }; const [b] = [1];", &[]),
            // The first declaration gives the type.
            (
                "var a = Fruit.Apple; var a = count;",
                &["Assignment: a = count -> 'Fruit'"],
            ),
            (
                "function f(a: Fruit = 1) {}",
                &["Assignment: a: Fruit = 1 -> 'Fruit'"],
            ),
            // From the name on.
            (
                "class A { constructor(private readonly a: Fruit = 1) {} }",
                &["Assignment: a: Fruit = 1 -> 'Fruit'"],
            ),
            // The type of a parameter can come from the context.
            (
                "const f: (a?: Fruit) => void = (a = 1) => {};",
                &["Assignment: a = 1 -> 'Fruit'"],
            ),
            (
                "const { a: b = 1, c = 1 }: { a?: Fruit; c?: Fruit } = {};",
                &[
                    "Assignment: a: b = 1 -> 'Fruit'",
                    "Assignment: c = 1 -> 'Fruit'",
                ],
            ),
            (
                "let a: Fruit; ({ a = 1 } = thing);",
                &["Assignment: a = 1 -> 'Fruit'"],
            ),
            (
                "let a: Fruit; [a = 1] = thing;",
                &["Assignment: a = 1 -> 'Fruit'"],
            ),
        ],
    );
}

#[test]
fn operators() {
    check(
        ASSIGNMENT,
        "",
        &[
            ("fruit = 1;", &["Assignment: fruit = 1 -> 'Fruit'"]),
            ("fruit = (1);", &["Assignment: fruit = (1) -> 'Fruit'"]),
            (
                "fruit ??= 1; fruit ||= 1; fruit &&= 1;",
                &[
                    "Assignment: fruit ??= 1 -> 'Fruit'",
                    "Assignment: fruit ||= 1 -> 'Fruit'",
                    "Assignment: fruit &&= 1 -> 'Fruit'",
                ],
            ),
            (
                "fruit += 1; fruit <<= 1;",
                &[
                    "Mutation: fruit += 1 -> 'Fruit'",
                    "Mutation: fruit <<= 1 -> 'Fruit'",
                ],
            ),
            (
                "fruit++; --fruit; -fruit; count++;",
                &[
                    "Mutation: fruit++ -> 'Fruit'",
                    "Mutation: --fruit -> 'Fruit'",
                ],
            ),
            (
                "function f<T extends Fruit>(a: T) { a++; }",
                &["Mutation: a++ -> 'Fruit'"],
            ),
            // Flags: right when each operand is.
            (
                "let a: Flag = Flag.A | Flag.B; a = a & ~Flag.A; a = (a ^ Flag.B) | Flag.C; a |= Flag.A;",
                &[],
            ),
            (
                "let a: Flag = Flag.A | 4;",
                &["Assignment: a: Flag = Flag.A | 4 -> 'Flag'"],
            ),
            (
                "let a: Flag = Flag.A | Fruit.Apple; a &= 1;",
                &[
                    "Assignment: a: Flag = Flag.A | Fruit.Apple -> 'Flag'",
                    "Assignment: a &= 1 -> 'Flag'",
                ],
            ),
            (
                "let a: Flag = Flag.A + Flag.B;",
                &["Assignment: a: Flag = Flag.A + Flag.B -> 'Flag'"],
            ),
            (
                "1 as Fruit; <T,>(a: T) => a; (count) as Fruit;",
                &[
                    "Assertion: 1 as Fruit -> 'Fruit'",
                    "Assertion: (count) as Fruit -> 'Fruit'",
                ],
            ),
            (
                "Fruit.Apple as number; thing as Fruit; ({ a: 1 }) as { a: Fruit };",
                &["Assignment: a: 1 -> 'Fruit'"],
            ),
            (
                "1 satisfies Fruit; Fruit.Apple satisfies Fruit;",
                &["Assignment: 1 satisfies Fruit -> 'Fruit'"],
            ),
        ],
    );
}

#[test]
fn returned_values() {
    check(
        ASSIGNMENT,
        "",
        &[
            (
                "function f(): Fruit { return 1; }",
                &["Return: return 1; -> 'Fruit'"],
            ),
            ("function f() { return 1; } const g = () => 1;", &[]),
            ("const f = (): Fruit => 1;", &["Return: 1 -> 'Fruit'"]),
            ("const f = (): Fruit => (1);", &["Return: (1) -> 'Fruit'"]),
            (
                "async function f(): Promise<Fruit> { return 1; }",
                &["Return: return 1; -> 'Fruit'"],
            ),
            (
                "async function f(): Promise<Fruit> { return Promise.resolve(Fruit.Apple); }",
                &[],
            ),
            (
                "const f = async (): Promise<Fruit> => 1;",
                &["Return: 1 -> 'Fruit'"],
            ),
            (
                "class A { get a(): Fruit { return 1; } b(): Fruit { return Fruit.Apple; } }",
                &["Return: return 1; -> 'Fruit'"],
            ),
            // The type of the function is the one of all its values.
            (
                "function f() { if (yes) { return Fruit.Apple; } return count; }",
                &[],
            ),
            // The value of a variable with a type is a function.
            ("const f: () => Fruit = () => 1;", &[]),
            ("function f(): Fruit { return; }", &[]),
        ],
    );
}

#[test]
fn arguments() {
    check(
        ASSIGNMENT,
        "declare function one(a: Fruit, b?: string): void;
         declare function rest(a: string, ...b: Fruit[]): void;
         declare function pair(...a: [Fruit, Color]): void;
         declare function tag(texts: TemplateStringsArray, ...a: Fruit[]): void;
         declare function same<T>(a: T, b: T): T;
         declare function only<T extends Fruit>(a: T): T;
         declare class Basket { constructor(a: Fruit); }",
        &[
            (
                "one(1, text); one(Fruit.Apple); one(thing);",
                &["Argument: 1 -> 'Fruit'"],
            ),
            (
                "rest(\"a\", 1, Fruit.Apple, count);",
                &["Argument: 1 -> 'Fruit'", "Argument: count -> 'Fruit'"],
            ),
            (
                "pair(1, \"red\");",
                &["Argument: 1 -> 'Fruit'", "Argument: \"red\" -> 'Color'"],
            ),
            (
                "tag`${1} ${Fruit.Apple}`; tag``;",
                &["Argument: 1 -> 'Fruit'"],
            ),
            (
                "new Basket(1); new Basket(Fruit.Apple);",
                &["Argument: 1 -> 'Fruit'"],
            ),
            (
                "only(count); only(Fruit.Apple); same(1, 2); same(fruit, fruit);",
                &[],
            ),
            // A tuple gives one value for each parameter.
            (
                "const a = [1, \"red\"] as const; pair(...a);",
                &["Argument: ...a -> 'Color', 'Fruit'"],
            ),
            (
                "const a: [string, number, ...number[]] = thing; rest(...a, 1);",
                &["Argument: ...a -> 'Fruit'", "Argument: 1 -> 'Fruit'"],
            ),
            (
                "const a: number[] = []; rest(\"a\", ...a);",
                &["Argument: ...a -> 'Fruit'"],
            ),
            (
                "[1].map((a): Fruit => a); [Fruit.Apple].includes(1);",
                &["Return: a -> 'Fruit'", "Argument: 1 -> 'Fruit'"],
            ),
        ],
    );
}

#[test]
fn literals_and_attributes() {
    check(
        ASSIGNMENT,
        "",
        &[
            (
                "let a: Fruit[] = [1, , Fruit.Apple, ...[count]];",
                &[
                    "Assignment: 1 -> 'Fruit'",
                    "Assignment: ...[count] -> 'Fruit'",
                ],
            ),
            (
                "const b = 1; let a: { b: Fruit; c?: Fruit } = { b, c: 1 };",
                &["Assignment: b -> 'Fruit'", "Assignment: c: 1 -> 'Fruit'"],
            ),
            (
                "let a: { b: { c: Fruit[] } } = { b: { c: [1] } };",
                &["Assignment: 1 -> 'Fruit'"],
            ),
            (
                "const b = { c: 1 }; let a: { c: Fruit } = { ...b };",
                &["Assignment: ...b -> 'Fruit'"],
            ),
            (
                "let a: Record<string, Fruit> = { b: 1, [\"c\"]: 2 };",
                &[
                    "Assignment: b: 1 -> 'Fruit'",
                    "Assignment: [\"c\"]: 2 -> 'Fruit'",
                ],
            ),
            // One finding for the whole value, and none for what is in it.
            (
                "let a: Fruit[] = yes ? [1] : [2];",
                &["Assignment: a: Fruit[] = yes ? [1] : [2] -> 'Fruit'"],
            ),
            // A pattern has no values.
            ("let a: Fruit; ({ a } = thing); [a] = thing;", &[]),
            (
                "<basket fruit={1} name=\"a\" />; <basket fruit={Fruit.Apple} />;",
                &["Assignment: 1 -> 'Fruit'"],
            ),
        ],
    );
}

#[test]
fn class_properties() {
    check(
        ASSIGNMENT,
        "declare class Base { a: Fruit; static b: Fruit; 3: Fruit; }
         interface Shape { a: Fruit | number; c: Fruit }",
        &[
            (
                "class A { a: Fruit = 1; static b: Fruit = Fruit.Apple; }",
                &["Assignment: a: Fruit = 1; -> 'Fruit'"],
            ),
            (
                "class A extends Base { a = 1; }",
                &["Assignment: a = 1; -> 'Fruit'"],
            ),
            (
                "class A extends Base { static b = 1; static a = 1; b = 1; }",
                &["Assignment: static b = 1; -> 'Fruit'"],
            ),
            (
                "class A extends Base { [\"a\"] = 1; [3] = 1; }",
                &[
                    "Assignment: [\"a\"] = 1; -> 'Fruit'",
                    "Assignment: [3] = 1; -> 'Fruit'",
                ],
            ),
            // Right for one of the two.
            (
                "class A extends Base implements Shape { a = 1; c = 1; }",
                &["Assignment: c = 1; -> 'Fruit'"],
            ),
            (
                "class A { a = 1; #b: Fruit = 1; }",
                &["Assignment: #b: Fruit = 1; -> 'Fruit'"],
            ),
        ],
    );
}

#[test]
fn keys() {
    check(
        ASSIGNMENT,
        "declare const byFruit: Record<Fruit, string>;
         declare const byColor: { [K in Color]: string };
         declare const renamed: { [K in Fruit as `a${K}`]: string };
         type Renamed<T extends Fruit> = { [K in T as `a${K}`]: string };
         declare const alias: Renamed<Fruit>;
         declare const literal: { [Fruit.Apple]: string };
         declare const other: \"other\";
         declare const plain: { [other]: string; more: string };",
        &[
            (
                "byFruit[0]; byFruit[Fruit.Apple]; byFruit[fruit];",
                &["Access: 0 -> 'Fruit'"],
            ),
            (
                "byColor[\"red\"]; byColor[Color.Red];",
                &["Access: \"red\" -> 'Color'"],
            ),
            ("renamed[\"a0\"];", &["Access: \"a0\" -> 'Fruit'"]),
            ("alias[\"a0\"];", &[]),
            (
                "literal[0]; literal[Fruit.Apple]; literal[Fruit.Banana];",
                &["Access: 0 -> 'Fruit'", "Access: Fruit.Banana -> 'Fruit'"],
            ),
            // A mistake of tsgolint: there is no enum.
            (
                "plain[\"more\"]; plain[\"other\"];",
                &["Access: \"more\" -> "],
            ),
            (
                "function f(a: Record<Color, string>) { return a[\"red\"]; }",
                &["Access: \"red\" -> 'Color'"],
            ),
        ],
    );
}

/// The enum is inside of the type.
#[test]
fn deep_types() {
    check(
        ASSIGNMENT,
        "interface Large<T> {
            a: string; b: T; c: () => T; d?: { e: string }; f: string[]; g: Map<string, T>; h: { i: T };
            j(a: T): void;
         }
         interface Loop { next: Loop; prev?: Loop; fruit: Fruit }
         interface NumberLoop { next: NumberLoop; prev?: NumberLoop; fruit: number }
         type In<T> = { a: T };
         interface Call { (a: Fruit): void }
         interface CallWith { (): void; fruit: Fruit }",
        &[
            ("const a: Promise<number> = thing; const b: Promise<Fruit> = a;", &["Assignment: b: Promise<Fruit> = a -> 'Fruit'"]),
            ("const a: Map<string, number> = thing; const b: Map<string, Fruit> = a;", &["Assignment: b: Map<string, Fruit> = a -> 'Fruit'"]),
            ("const a: Large<number> = thing; const b: Large<Fruit> = a;", &["Assignment: b: Large<Fruit> = a -> 'Fruit'"]),
            ("const a: Large<number> = thing; const b: Large<string> = a; const c: Large<number> = a;", &[]),
            ("const a: Large<Fruit> = thing; const b: Large<number> = a;", &[]),
            ("const a: NumberLoop = thing; const b: Loop = a;", &["Assignment: b: Loop = a -> 'Fruit'"]),
            // Five steps, and one too many.
            ("const a: In<In<In<In<In<number>>>>> = thing; const b: In<In<In<In<In<Fruit>>>>> = a;", &["Assignment: b: In<In<In<In<In<Fruit>>>>> = a -> 'Fruit'"]),
            ("const a: In<In<In<In<In<In<number>>>>>> = thing; const b: In<In<In<In<In<In<Fruit>>>>>> = a;", &[]),
            // All parts of a union must have the property, and `undefined` has none.
            ("const a = { a: 1 }; const b: In<Fruit> | undefined = a;",
                &[],
            ),
            ("function f(a: { a: number }, b?: In<Fruit>) { b = a; }", &[]),
            ("const a: { a: number } = thing; const b: In<Fruit> | In<Nut> = a;", &["Assignment: b: In<Fruit> | In<Nut> = a -> 'Fruit', 'Nut'"]),
            ("const a: { a: number } = thing; const b: In<Fruit> & { b?: 1 } = a;", &["Assignment: b: In<Fruit> & { b?: 1 } = a -> 'Fruit'"]),
            // `undefined` is not in the property of the intersection.
            (
                "const a: { a: { a: number } } = thing; const b: { a?: In<Fruit> } & { a: object } = a;",
                &["Assignment: b: { a?: In<Fruit> } & { a: object } = a -> 'Fruit'"],
            ),
            // The property `a` of the union is also the one of the index signature.
            (
                "const a: In<number> = thing; const b: In<string> | { [key: string]: Fruit } = a;",
                &["Assignment: b: In<string> | { [key: string]: Fruit } = a -> 'Fruit'"],
            ),
            // Functions are not compared, but their properties are.
            ("const a: (a: number) => void = thing; const b: Call = a;", &[]),
            ("const a: { (): void; fruit: number } = thing; const b: CallWith = a;", &["Assignment: b: CallWith = a -> 'Fruit'"]),
            ("const a: number[][] = []; const b: Fruit[][] = a; const c: readonly [number] = thing; const d: readonly [Fruit] = c;", &[
                "Assignment: b: Fruit[][] = a -> 'Fruit'",
                "Assignment: d: readonly [Fruit] = c -> 'Fruit'",
            ]),
            ("const a: string[] | number[] = thing; const b: Color[] | Fruit[] = a;", &["Assignment: b: Color[] | Fruit[] = a -> 'Color', 'Fruit'"]),
            ("function f<T extends { a: number }>(a: T) { const b: In<Fruit> = a; }", &["Assignment: b: In<Fruit> = a -> 'Fruit'"]),
        ],
    );
}

/// The search for an enum also goes to the properties of texts and numbers.
#[test]
fn an_enum_in_string() {
    check(
        ASSIGNMENT,
        "interface String { fruit: Fruit }",
        &[
            (
                "const a = { fruit: count }; let b: string = a;",
                &["Assignment: b: string = a -> 'Fruit'"],
            ),
            (
                "const a = { c: { fruit: count } }; let b: { c: string } = a;",
                &["Assignment: b: { c: string } = a -> 'Fruit'"],
            ),
            ("const a = { fruit: count }; let b: number = a;", &[]),
        ],
    );
}

#[test]
fn comparisons() {
    check(
        COMPARISON,
        "",
        &[
            (
                "fruit === 1; fruit === Fruit.Apple; fruit === Nut.Almond;",
                &[
                    "fruit === 1: Left operand: Fruit, Right operand: 1",
                    "fruit === Nut.Almond: Left operand: Fruit, Right operand: Nut.Almond",
                ],
            ),
            (
                "fruit < 1; 1 >= fruit; fruit != count; fruit + 1;",
                &[
                    "fruit < 1: Left operand: Fruit, Right operand: 1",
                    "1 >= fruit: Left operand: 1, Right operand: Fruit",
                    "fruit != count: Left operand: Fruit, Right operand: number",
                ],
            ),
            (
                "color === \"red\"; color === text; color === Color.Red;",
                &[
                    "color === \"red\": Left operand: Color, Right operand: \"red\"",
                    "color === text: Left operand: Color, Right operand: string",
                ],
            ),
            // From the first token on, with the parentheses.
            (
                "(fruit) == (1);",
                &["(fruit) == (1): Left operand: Fruit, Right operand: 1"],
            ),
            // Another kind of value.
            (
                "fruit === text; color === 1; fruit === thing; Mixed.One === text;",
                &[],
            ),
            (
                "fruit === null; undefined === fruit; fruit === true; typeof fruit === \"number\"; /a/ == fruit;",
                &[],
            ),
            (
                "function f(undefined: Fruit) { return undefined === 1; }",
                &["undefined === 1: Left operand: Fruit, Right operand: 1"],
            ),
            (
                "let a: Fruit | number = thing; a === 1; a === fruit;",
                &["a === fruit: Left operand: number, Right operand: Fruit"],
            ),
            (
                "switch (fruit) { case 0: count; break; case Fruit.Banana: break; default: }",
                &["case 0: count; break;: Switch value: Fruit, Case value: 0"],
            ),
        ],
    );
}

/// The id, the text and the help of a comparison.
#[test]
fn the_messages_of_a_comparison() {
    let text = "fruit === 1; switch (fruit) { case 1: }";
    let (dir, names) = project(GLOBALS, &[text]);
    let found = findings(&dir, &names, COMPARISON);
    let lines = found[0]
        .iter()
        .map(|finding| format!("{}\n{}\n{}\n", finding.id, finding.text, finding.help));
    assert_eq!(
        lines.collect::<String>(),
        "mismatchedCondition
The two values in this comparison do not have a shared enum type.
Compare enum values to members of the same enum, or convert both sides to the same primitive type before comparing them.
mismatchedCase
The case statement does not have a shared enum type with the switch predicate.
Compare against a member of the same enum as the switch value, or normalize both sides to the same primitive representation first.
"
    );
    fs::remove_dir_all(dir).unwrap();
}
