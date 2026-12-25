//! The typed rules of `--lint headless` that are not about enums (`src/lint/rules`).
//! What each case expects is what the `tsrs` 7.1.0-beta of T3 Code answers.

use std::fmt::Write as _;
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ts_goport::lint::frames::{Finding, Source};
use ts_goport::lint::rules;
use ts_goport::lint::walk::RuleSet;
use ts_goport::prelude::*;

/// What `rule` finds in each of `texts`, which are files of one project.
fn lint(rule: &str, options: &str, texts: &[&str]) -> Vec<Vec<Finding>> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let (process, next) = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let dir = std::env::temp_dir().join(format!("lint_typed_rules_{process}_{next}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let names: Vec<_> = (0..texts.len()).map(|i| format!("{i}.ts")).collect();
    for (name, text) in names.iter().zip(texts) {
        fs::write(dir.join(name), text).unwrap();
    }
    let config = format!(
        r#"{{"compilerOptions":{{"lib":["esnext"],"types":[],{options}}},"files":{names:?}}}"#
    );
    fs::write(dir.join("tsconfig.json"), config).unwrap();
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
    fs::remove_dir_all(dir).unwrap();
    found
}

/// The text at each finding, then `: ` and the end of its message from `from` on
/// (all of it is in `the_whole_finding`), then the labels as `[text at it: label]`.
fn lines(text: &str, found: &[Finding], from: &str) -> Vec<String> {
    let at = |range: TextRange| {
        let at = |pos: i32| usize::try_from(pos).unwrap();
        &text[at(range.pos())..at(range.end())]
    };
    let line = |finding: &Finding| {
        let mut line = at(finding.range.unwrap()).to_string();
        if let Some(start) = finding.text.find(from).filter(|_| !from.is_empty()) {
            line += ": ";
            line += &finding.text[start..];
        }
        for label in &finding.labels {
            write!(line, " [{}: {}]", at(label.range), label.text).unwrap();
        }
        line
    };
    found.iter().map(line).collect()
}

/// Checks each text against the lines that it must give.
fn check(rule: &str, from: &str, cases: &[(&str, &[&str])]) {
    let texts: Vec<_> = cases
        .iter()
        .map(|(text, _)| format!("export {{}};\n{text}\n"))
        .collect();
    let texts: Vec<_> = texts.iter().map(String::as_str).collect();
    let found = lint(rule, r#""strict":true"#, &texts);
    let mut wrong = Vec::new();
    for ((text, found), (_, expected)) in texts.iter().zip(&found).zip(cases) {
        let lines = lines(text, found, from);
        if lines != *expected {
            wrong.push(format!(
                "{text}  found    {lines:?}\n  expected {expected:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Each message with its help: the id, the text, the help and the labels.
#[test]
fn the_whole_finding() {
    let whole = |rule: &str, text: &str| {
        let [found] = &lint(rule, r#""strict":true"#, &[text])[..] else {
            panic!("one file");
        };
        let [finding] = &found[..] else {
            panic!("{found:?}");
        };
        assert!(matches!(finding.source, Source::Rule(name) if name == rule));
        let labels = finding.labels.iter().map(|label| &label.text[..]);
        let mut whole = vec![&finding.id[..], &finding.text[..], &finding.help[..]];
        whole.extend(labels);
        whole.join("\n")
    };
    assert_eq!(
        whole("no-array-delete", "delete [1][0];"),
        "noArrayDelete
Using the `delete` operator with an array expression is unsafe.

This expression evaluates to an array."
    );
    assert_eq!(
        whole("no-for-in-array", "for (const a in [1]) {}"),
        "forInViolation
For-in loops over arrays skips holes, returns indices as strings, and may visit the prototype chain or other enumerable properties.
Use a more robust iteration method such as for-of or array.forEach instead."
    );
    assert_eq!(
        whole("no-unsafe-unary-minus", "-'a';"),
        "unaryMinus
Argument of unary negation should be assignable to number | bigint but is \"a\" instead.
"
    );
    assert_eq!(
        whole("no-unnecessary-template-expression", "(`${'a'}`);"),
        "noUnnecessaryTemplateExpression
Template literal expression is unnecessary and can be simplified.
"
    );
    let defaults = |text: &str| whole("no-useless-default-assignment", text);
    assert_eq!(
        defaults("const { a = 2 } = { a: 1 as number };"),
        "uselessDefaultAssignment
Default value is useless because the property has type `number` (not nullish). This default assignment will never be used.
Remove the default assignment
Default value
property type `number` is not nullish"
    );
    assert_eq!(
        defaults("const f: (a: boolean) => void = (a = true) => {};"),
        "uselessDefaultAssignment
Default value is useless because the parameter is not nullish. This default assignment will never be used.
Remove the default assignment
Default value"
    );
    assert_eq!(
        defaults("function f(a = undefined) {}"),
        "uselessUndefined
Default value is useless because it is undefined. Optional parameters are already undefined by default.
Remove the default assignment"
    );
    assert_eq!(
        defaults("const { a = undefined } = {} as { a?: 1 };"),
        "uselessUndefined
Default value is useless because it is undefined. Optional properties are already undefined by default.
Remove the default assignment"
    );
    assert_eq!(
        defaults("function f(a: 1 | undefined = undefined) {}"),
        "preferOptionalSyntax
Using `= undefined` to make a parameter optional adds unnecessary runtime logic.
"
    );
}

#[test]
fn no_array_delete() {
    let label = "This expression evaluates to an array.";
    let found = |array: &str| format!("delete [{array}: {label}]");
    let (a, b) = (found("a"), found("(a)"));
    check(
        "no-array-delete",
        "",
        &[
            ("declare const a: string[]; delete a[0];", &[&a]),
            (
                "declare const a: [1, 2?]; void  delete /* c */ (((a)[0]));",
                &[&b],
            ),
            (
                "declare const a: string[] | readonly [1] | undefined; delete a![0]; delete a?.[0];",
                &[&found("a!")],
            ),
            ("declare const a: 1[] & { b: 1 }; delete a['b'];", &[&a]),
            (
                "function f<T extends number[]>(a: T) { delete a[0]; }",
                &[&a],
            ),
            // One type that is no array, a class that extends it, and an
            // intersection in a union.
            (
                "declare const a: string[] | { 0?: 1 }; delete a[0];
                 class B extends Array<1> {} delete new B()[0];
                 declare const c: (1[] & { b: 1 }) | 2[]; delete c[0];",
                &[],
            ),
            // Not an element.
            (
                "declare const a: string[], b: { c?: 1[] }; delete b.c; delete b['c'];
                 delete a[0].length; delete a[0]!;",
                &[],
            ),
        ],
    );
}

#[test]
fn no_for_in_array() {
    check(
        "no-for-in-array",
        "",
        &[
            // The range has no comment before the loop, and all up to the `)`.
            (
                "/* a */ for ( const a in [1] ) /* b */ {}",
                &["for ( const a in [1] )"],
            ),
            (
                "for (const a in 'abc');\nfor (var b in new Uint8Array(1));\nlet c; for (c in ({} as ArrayLike<1>));",
                &[
                    "for (const a in 'abc')",
                    "for (var b in new Uint8Array(1))",
                    "for (c in ({} as ArrayLike<1>))",
                ],
            ),
            // One type of a union is enough, also in an intersection.
            (
                "declare const a: { b: 1 } | ({ c: 1 } & 1[]) | null; for (const b in a!);",
                &["for (const b in a!)"],
            ),
            (
                "function f<T extends [1]>(a: T) { for (const b in a); for (const b in arguments); }",
                &["for (const b in a)", "for (const b in arguments)"],
            ),
            (
                "declare const a: { [b: number]: 1; length: string }, b: { length: 1 }, c: Record<string, 1>, d: any;
                 for (const e in a); for (const e in b); for (const e in c); for (const e in d); for (const e of [1]);",
                &[],
            ),
        ],
    );
}

#[test]
fn no_unsafe_unary_minus() {
    check(
        "no-unsafe-unary-minus",
        "but is",
        &[
            // The text has the first bad type of a union.
            (
                "declare const a: boolean, b: number | string | null, c: { d?: 1 }; -a; - ( b ); -c.d;",
                &[
                    "-a: but is false instead.",
                    "- ( b ): but is null instead.",
                    "-c.d: but is undefined instead.",
                ],
            ),
            (
                "function f<T extends string, U, V extends number>(a: T, b: U, c: V) { -a; -b; -c; }",
                &["-a: but is string instead.", "-b: but is U instead."],
            ),
            (
                "-/* a */-new Date();",
                &["-new Date(): but is Date instead."],
            ),
            // An intersection does not have the flags of its types.
            (
                "declare const a: number & { b: 1 }; -a;",
                &["-a: but is number & { b: 1; } instead."],
            ),
            (
                "enum E { A } declare const a: any, b: never, c: 1n | 2, d: string;
                 -a; -b; -c; -E.A; -1; +d; ~d; !d;",
                &[],
            ),
        ],
    );
}

#[test]
fn no_unnecessary_template_expression() {
    const A: &str =
        "declare const a: string, b: 'x' | 'y', c: string & { d: 1 }, e: number, f: 'x' | 1;\n";
    let with = |text: &str| format!("{A}{text}");
    let values = with("(`${a}${b}`); (`${b}`); (`${c}`); (`${e}`); (`${f}`); (`${(a)}`);");
    let parameters = "function f<T extends string, U extends 'x' | 1, V>(a: T, b: U, c: V) { return [`${a}`, `${b}`, `${c}`]; }";
    let comments = with(
        "(`${/* a */ 'a'}`); (`${'a' // a\n}b`); (`${/* a */ a}`); (`${a /* a */}`); (`${a + /* a */ 'a'}`);",
    );
    // The space at the end of a line.
    let line_ends =
        "(`a${' '}\nb`); (`a${''}\r\nb`); (`a${'c '}\nb`); (`a${' '} \nb`); (`a${`\t`}\n`);";
    check(
        "no-unnecessary-template-expression",
        "",
        &[
            // A value alone is not needed when it is a string.
            (&values, &["${b}", "${c}", "${(a)}"]),
            (parameters, &["${a}"]),
            // The end of the range is one byte after the value.
            (&with("(`${  a  }`);"), &["${  a "]),
            // Only the parts that are literals, from the last to the first.
            (
                "(`a ${1} ${2n} ${/a/} ${true}`); (`${null} ${undefined} ${NaN} ${Infinity} ${'a'} ${ `b` } `);",
                &[
                    "${true}", "${/a/}", "${2n}", "${1}", "${ `b` }", "${'a'}", "${Infinity}",
                    "${NaN}", "${undefined}", "${null}",
                ],
            ),
            ("(`a ${('b')} ${-1} ${this} ${{}}`);", &[]),
            // A template in a template: first the outer one.
            (
                "(`a${`b${'c'}`}${1}`);",
                &["${1}", "${`b${'c'}`}", "${'c'}"],
            ),
            // The text of the template is empty, but not its source.
            (&with("(`\\\n${a}`); (`${a}\\\n`);"), &["${a}", "${a}"]),
            (&comments, &["${a + /* a */ 'a'}"]),
            (line_ends, &["${'c '}", "${' '}"]),
            // A tag gets the parts.
            (&with("String.raw`${a}${'a'}`; `${a}``b`;"), &[]),
            // In a type, only a literal.
            (
                "enum E { A = 'a' }
                 type A = `${'a'}`; type B = `a${1} ${undefined} ${`b${string}`} ${E.A}`; type C = `${ string }`;
                 type D<T extends string> = `${T}`; type F = `${E}`; type G = `${E.A}`; type H = `${E.A | 'b'}`;",
                &["${'a'}", "${undefined}", "${1}", "${ string "],
            ),
        ],
    );
}

#[test]
fn no_useless_default_assignment_in_a_pattern() {
    let used = |value: &str, name: &str, t: &str| {
        format!("{value} [{value}: Default value] [{name}: property type `{t}` is not nullish]")
    };
    let number = |name: &str| used("1", name, "number");
    check(
        "no-useless-default-assignment",
        "",
        &[
            (
                "declare const v: { a: number; b?: number; c: number | undefined; d: any; e: unknown; f: null };
                 const { a = 1, b = 2, c = 3, d = 4, e = 5, f = (6), g = 7 } = v;",
                &[&number("a"), "(6) [(6): Default value]"],
            ),
            // The name can be a literal. An identifier in brackets counts as its text.
            (
                "declare const v: { a: number; 'b-b': number; 0: number }, a: 'b-b';
                 const { 'a': c = 1, ['b-b']: d = 1, 0: e = 1, [a]: f = 1, ['a' + '']: g = 1 } = v;",
                &[&number("c"), &number("d"), &number("e"), &number("f")],
            ),
            // Only one type has its name in the text.
            (
                "declare const v: { a: 1 | 2; b: 1[]; c: { d: 1 }; e: () => void; f: Date & { g: 1 }; h: {} };
                 const { a = 1, b = [], c = { d: 1 }, e = f, h = 2 } = v; function f() {} const { f: g = null! } = v;",
                &[
                    "1 [1: Default value]",
                    &used("[]", "b", "1[]"),
                    &used("{ d: 1 }", "c", "{ d: 1; }"),
                    &used("f", "e", "() => void"),
                    &used("2", "h", "{}"),
                    "null! [null!: Default value]",
                ],
            ),
            // The value gives the type, and not the annotation. A property that some
            // branch of the value does not have can be missing.
            (
                "const { a = 1 }: { a?: number } = { a: 0 as number };
                 const { b = 1, c = 1 } = a ? { b: 0 as number, c: 2 } : ({ b: a });",
                &[&number("a"), &number("b")],
            ),
            // Patterns in patterns, and the parameters of each function.
            (
                "declare const v: { a: { b: number; c: [number, { d: number }]; e?: { f: number } } };
                 const { a: { b = 1, c: [c = 1, { d = 1 } = {} as never], e: { f = 1 } = { f: 0 } } } = v;
                 class C { constructor({ a = 1 }: { a: number }) {} set m([a = 1]: number[]) {} }
                 function f(this: C, { b = 1 }: { b: number }, [c = 1]: [number, 2?] = [2]) {}",
                &[
                    &number("b"),
                    &number("c"),
                    &used("{} as never", "{ d = 1 }", "{ d: number; }"),
                    &number("d"),
                    &number("a"),
                    &number("b"),
                    &number("c"),
                ],
            ),
            // The elements that a tuple always has. After a rest element the type is of
            // all elements that can be at this place.
            (
                "declare const v: [number, 2?, ...3[]], w: [string, ...string[], 3, null], x: number[];
                 const [a = 1, b = 1, c = 1] = v; const [d = '', e = '', f = 1, g = 1] = w; const [h = 1] = x;",
                &[
                    &number("a"),
                    &used("''", "d", "string"),
                    "'' ['': Default value]",
                    "1 [1: Default value]",
                ],
            ),
            // No type is known in a loop, a `catch` and an assignment.
            (
                "for (const { a = 1 } of [{ a: 2 }]) {} try {} catch ({ a = 1 }) {}
                 let b; ({ b = 1 } = { b: 2 }); [b = 1] = [2];",
                &[],
            ),
        ],
    );
}

#[test]
fn no_useless_default_assignment_of_a_parameter() {
    let used = |value: &str, name: &str, t: &str| {
        format!("{value} [{value}: Default value] [{name}: parameter type `{t}` is not nullish]")
    };
    check(
        "no-useless-default-assignment",
        "",
        &[
            // Only the context of a function expression says what comes in.
            (
                "type F = (a: string, b?: number, c: number | undefined, ...d: number[]) => void;
                 const f: F = (a = 'x', b = 1, c = 2, d = 3, e = 4) => {};
                 const g: F = function (a: string = 'y') {}; function h(a = 'x') {}
                 const i: { m: F; n(a: string): void } = { m(a = 'x') {}, n: (a = 'z') => {} };",
                &[
                    &used("'x'", "a", "string"),
                    &used("'y'", "string", "string"),
                    &used("'z'", "a", "string"),
                ],
            ),
            // A default value in the context says nothing.
            (
                "const v = { f(a: string, b = 1) {} }; v.f = (a, b = 2) => {};",
                &[&used("2", "b", "number")],
            ),
            // Each signature must give the parameter. The text has the first type.
            (
                "interface F { (a: string, b: string): void; (a: number): void } interface G<T> { (a: T): void }
                 const f: F = (a: string | number = 1, b = '') => {}; const g: G<any> = (a = 1) => {};
                 declare function h(f: <T>(a: T, b: T[]) => void): void; h((a = 1 as never, b = []) => {});",
                &[
                    &used("1", "string | number", "string"),
                    &used("[]", "b", "T[]"),
                ],
            ),
            // `undefined` has no use anywhere.
            (
                "const f = (a = (undefined), b: string | undefined = undefined, c: string = undefined, d: any = undefined) => {};
                 class C { m(a = undefined, { b = undefined }: any) {} }",
                &["(undefined)", "undefined", "undefined", "undefined", "undefined", "undefined"],
            ),
        ],
    );
}

/// Without `strictNullChecks` the types say less. The rule reports that once for
/// each file, and still runs.
#[test]
fn no_useless_default_assignment_needs_strict_null_checks() {
    let lint = |options: &str| {
        // The type of `b` is `number` without `strictNullChecks`, but it is optional.
        let text =
            "const { a = 1 } = { a: 2 };\ndeclare const v: { b?: number }; const { b = 1 } = v;\n";
        let found = lint("no-useless-default-assignment", options, &[text, ""]);
        let ids = |found: &Vec<Finding>| {
            let id = |finding: &Finding| (finding.id.to_string(), finding.range.unwrap());
            found.iter().map(id).collect::<Vec<_>>()
        };
        found.iter().map(ids).collect::<Vec<_>>()
    };
    let no_check = || ("noStrictNullCheck".to_string(), TextRange::new(0, 0));
    let default = || {
        (
            "uselessDefaultAssignment".to_string(),
            TextRange::new(12, 13),
        )
    };
    let strict = r#""strict":false,"strictNullChecks":true"#;
    assert_eq!(lint(strict), [vec![default()], vec![]]);
    assert_eq!(
        lint(r#""strict":false"#),
        [vec![no_check(), default()], vec![no_check()]]
    );
}
