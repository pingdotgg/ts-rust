//! What the type parser of the Effect rules (`effect::typeparser`) says about
//! small programs: the questions on syntax and symbols that rules share. The
//! packages in `PACKAGES` have only the exports by which a module is known.
//!
//! A program lives as long as its process, so there is one program and one test.

use std::fs;
use std::path::Path;
use std::thread::Builder;

use ts_goport::effect::typeparser::*;
use ts_goport::prelude::*;
use ts_goport::program;

/// What a case asks. The answer is a text.
type Question = fn(&mut TypeParser<'_>, Node) -> String;

/// The question, a program, and the answer.
const CASES: &[(Question, &str, &str)] = &[
    // `this`, `super`, `arguments`, `new.target` and the name of a function.
    (
        own_bindings,
        "const fn = function(this: unknown) { return () => this }",
        "yes",
    ),
    (
        own_bindings,
        "const fn = function() { return () => arguments.length }",
        "yes",
    ),
    (
        own_bindings,
        "const fn = function() { return { arguments } }",
        "yes",
    ),
    (
        own_bindings,
        "const fn = function() { return new.target }",
        "yes",
    ),
    (
        own_bindings,
        "const o = { fn() { return super.toString() } }",
        "yes",
    ),
    (
        own_bindings,
        "const fn = function me() { return () => me.length }",
        "yes",
    ),
    (
        own_bindings,
        "const fn = function me() { const me = 1; return me }",
        "no",
    ),
    (own_bindings, "function fn(): unknown { return fn }", "no"),
    (
        own_bindings,
        "const outer = function(this: unknown) { const fn = () => [this, arguments]; return fn }",
        "no",
    ),
    (
        own_bindings,
        "const fn = function() { return function(this: unknown) { return [this, new.target, arguments] } }",
        "no",
    ),
    (
        own_bindings,
        "const fn = function() { return class { a = this; b() { return super.toString() } } }",
        "no",
    ),
    (
        own_bindings,
        "const fn = function(this: any) { return class { [this.x]() {} } }",
        "yes",
    ),
    (
        own_bindings,
        "const fn = function(this: any) { return class extends this.Base {} }",
        "yes",
    ),
    (
        own_bindings,
        "declare const dec: (x: unknown) => any; const fn = function(this: any) { return class { m(@dec(this) a: number) {} } }",
        "yes",
    ),
    (
        own_bindings,
        "const fn = function(o: { arguments: number }) { return [o.arguments, import.meta.url] }",
        "no",
    ),
    // The names of the first parameter of `fn` in its body, with their parents.
    (
        references,
        "const fn = (a: number) => [a, { a }, { a: 1 }, (a: string) => a]",
        "[a, { a }, { a: 1 }, (a: string) => a]; a",
    ),
    (
        references,
        "const fn = (a: { b: number }) => { a.b = 1; { const a = 2; void a } }",
        "a.b",
    ),
    // Values that are the same at `at` as where the source has them.
    (
        stable,
        "at(-1); at(-1n); at(- -1); at(+1); at(!1)",
        "yes yes no no no",
    ),
    (
        stable,
        "const a = 1; let b = 1; at(a); at((b)); () => at(a)",
        "yes no yes",
    ),
    (stable, "() => at(a); at(a); const a = 1", "no no"),
    (
        stable,
        "declare const a: number; declare let b: number; at(a); at(b)",
        "yes no",
    ),
    (
        stable,
        "enum E { A } const o = { A: 1 } as const; at(E.A); at(E['A']); at(o.A)",
        "yes no no",
    ),
    (
        stable,
        "at(undefined); { const undefined = 1 as any; at(undefined) } (undefined: number) => at(undefined)",
        "yes no no",
    ),
    (stable, "for (const a of [1]) at(a)", "no"),
    // What a function returns when its body is only that.
    (
        returned,
        "const fn = () => 1",
        "plain 1 | many 1 | at most one 1",
    ),
    (
        returned,
        "const fn = (a: number, b: number) => a",
        "plain a | many a | at least one a",
    ),
    (
        returned,
        "const fn = (a: number) => { return a }",
        "plain a | many a | at most one a | at least one a",
    ),
    (returned, "const fn = <T>(a: T) => a", "generic a"),
    (
        returned,
        "const fn = () => { const a = 1; return a }",
        "many a",
    ),
    (
        returned,
        "const fn = (a: number) => { if (a) return 1; return 2 }",
        "-",
    ),
    (
        returned,
        "const fn = () => { const f = () => { return 1 }; return f }",
        "many f",
    ),
    (returned, "const fn = async () => 1", "-"),
    // A function that only selects what it returns.
    (
        dispatch,
        "const fn = (x: any) => x._tag === 'A' ? 1 : Predicate.isTagged(x, 'B') ? 2 : 3",
        "x is 'A': 1, x is 'B': 2, else 3",
    ),
    (
        dispatch,
        "const fn = <T>(x: any) => { if (Predicate.isTagged('A')(x)) return 1; return 2 }",
        "x is 'A': 1, else 2",
    ),
    (
        dispatch,
        "const fn = (x: any) => Predicate?.isTagged(x, 'A') ? 1 : 2",
        "if Predicate?.isTagged(x, 'A'): 1, else 2",
    ),
    (
        dispatch,
        "const fn = (x: any) => Predicate.isTagged(...x as [any, 'A']) ? 1 : 2",
        "if Predicate.isTagged(...x as [any, 'A']): 1, else 2",
    ),
    (
        dispatch,
        "const fn = (x: any) => { switch (x._tag) { case 'A': return 1; default: return 3; case 'B': { return 2 } } }",
        "-",
    ),
    (
        dispatch,
        "const fn = (x: any) => { switch (x._tag) { default: return 3; case 'A': return 1; case 'B': return 2 } }",
        "x is 'A': 1, x is 'B': 2, else 3",
    ),
    (
        dispatch,
        "const fn = (x: any) => { switch (x) { case 1: return 1 } }",
        "x === 1: 1",
    ),
    // The property `a` of an object literal.
    (property_a, "const fn = { a: 1, b: 2, 'a': 3 }", "3"),
    (
        property_a,
        "const fn = ({ ['a']: 1 } as const) satisfies object",
        "1",
    ),
    (property_a, "const o = {}; const fn = { ...o, a: 1 }", "1"),
    (property_a, "const o = {}; const fn = { a: 1, ...o }", "-"),
    (
        property_a,
        "const k = 'a' as string; const fn = { a: 1, [k]: 2 }",
        "-",
    ),
    (property_a, "const fn = { a: 1, a() {} }", "-"),
    (property_a, "const a = 1; const fn = { a }", "-"),
    // The nodes that have the type of another one.
    (
        equivalents,
        "const v = (1); v.toFixed; type T = typeof v.toFixed",
        "v -> v = (1), (1) -> 1, toFixed -> v.toFixed",
    ),
    (
        equivalents,
        "function f(p: number) {} class C { q = 1 } ({ r: 2 }) satisfies {}",
        "p -> p: number, q -> q = 1, ({ r: 2 }) satisfies {} -> ({ r: 2 }), ({ r: 2 }) -> { r: 2 }, r -> r: 2",
    ),
    // The method `push` of an array of the language.
    (
        pushes,
        "const a: number[] = []; a.push(1); a['push'](1); a?.push(1); a.concat(1)",
        "a.push a['push'] a?.push",
    ),
    (
        pushes,
        "class L { push(x: number) {} } new L().push(1); class M extends Array<number> {} new M().push(1)",
        "new M().push",
    ),
    (
        pushes,
        "class M extends Array<number> { push(...x: number[]) { return 1 } } new M().push(1); declare const u: number[] | string[]; u.push('' as never)",
        "u.push",
    ),
    // Modules that are known by what they export.
    (apis, "at(identity)", "Function.identity direct"),
    (apis, "const own = identity; at(own)", "Function.identity"),
    (
        apis,
        "at(Effect.Function.identity)",
        "Function.identity direct",
    ),
    (
        apis,
        "at(Metric.update); at(Duration.zero); at(Exit.isFailure); at(Predicate.isTagged)",
        "Metric.update, Duration.zero, Exit.isFailure, Predicate.isTagged",
    ),
    (
        apis,
        "at(Cause.fail); at(NodeRuntime.runMain); at((x: number) => x)",
        "Cause.fail, platform.runMain, -",
    ),
    // The parts of `class A extends make(..)`.
    (
        parents,
        "class A extends Data.TaggedError('A')<{ b: number }> {}",
        "TaggedError 'A' type { b: number }",
    ),
    (
        parents,
        "class A extends Data.Error<{ b: number }> {} class B extends Data.Error {}",
        "Error type { b: number }, Error",
    ),
    (
        parents,
        "const D = { Error: class {} }; { const Data = D; class A extends Data.Error {} }",
        "-",
    ),
    (
        parents,
        "export default class extends Data.TaggedClass('B') {}",
        "TaggedClass 'B'",
    ),
];

const HEAD: &str = r#"import * as Effect from "effect"
import { Cause, Data, Duration, Exit, Metric, Predicate, identity } from "effect"
import * as NodeRuntime from "@effect/platform-node"
declare const at: (value: unknown) => void
void [Effect, Cause, Data, Duration, Exit, Metric, Predicate, identity, NodeRuntime, at]
"#;

const PACKAGES: &[(&str, &str)] = &[
    (
        "effect/package.json",
        r#"{"name":"effect","version":"4.1.2","types":"index.d.ts"}"#,
    ),
    (
        "effect/index.d.ts",
        "export { identity } from './Function.js'
export * as Function from './Function.js'
export * as Cause from './Cause.js'
export * as Data from './Data.js'
export * as Duration from './Duration.js'
export * as Exit from './Exit.js'
export * as Metric from './Metric.js'
export * as Predicate from './Predicate.js'
",
    ),
    (
        "effect/Function.d.ts",
        "export declare const identity: <A>(a: A) => A
export declare const dual: unknown, pipe: unknown, flow: unknown
",
    ),
    (
        "effect/Cause.d.ts",
        "export interface Cause {}
export declare const isCause: unknown, fail: unknown, die: unknown, empty: unknown
",
    ),
    (
        "effect/Data.d.ts",
        "export declare const TaggedEnum: unknown
export declare const Error: new <A = {}>(a: A) => A
export declare const TaggedError: (tag: string) => new <A = {}>(a: A) => A
export declare const TaggedClass: (tag: string) => new <A = {}>(a: A) => A
",
    ),
    (
        "effect/Duration.d.ts",
        "export interface Duration {}
export declare const zero: Duration, millis: unknown, isDuration: unknown
",
    ),
    (
        "effect/Exit.d.ts",
        "export interface Exit {}
export declare const isExit: unknown, isFailure: unknown, isSuccess: unknown, failCause: unknown
",
    ),
    (
        "effect/Metric.d.ts",
        "export interface Metric {}
export declare const update: unknown, counter: unknown, gauge: unknown, withConstantInput: unknown
",
    ),
    (
        "effect/Predicate.d.ts",
        "export interface Predicate {}
export interface Refinement {}
export declare const hasProperty: unknown
export declare const isTagged: any
",
    ),
    (
        "@effect/platform-node/package.json",
        r#"{"name":"@effect/platform-node","version":"4.1.2","types":"index.d.ts"}"#,
    ),
    (
        "@effect/platform-node/index.d.ts",
        "export declare const runMain: unknown\n",
    ),
];

#[test]
fn the_type_parser_answers() {
    let dir = std::env::temp_dir().join(format!("goport-effect-syntax-{}", std::process::id()));
    let write = |path: &Path, text: &str| {
        fs::create_dir_all(path.parent().expect("a parent dir")).expect("make a dir");
        fs::write(path, text).expect("write a file");
    };
    for (path, text) in PACKAGES {
        write(&dir.join("node_modules").join(path), text);
    }
    for (i, (_, text, _)) in CASES.iter().enumerate() {
        write(&dir.join(format!("case{i}.ts")), &format!("{HEAD}{text}\n"));
    }
    let config = dir.join("tsconfig.json");
    write(
        &config,
        r#"{"compilerOptions":{"target":"esnext","module":"nodenext","strict":true,"noEmit":true}}"#,
    );
    let config = fs::canonicalize(config).expect("the config");
    // The compiler wants a large stack.
    let stack = ts_goport::gostd::stack::max_stack_size();
    let asked = Builder::new().stack_size(stack).spawn(move || ask(&config));
    let wrong = asked.expect("start a thread").join().expect("no panic");
    fs::remove_dir_all(&dir).expect("remove the dir");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The cases with a wrong answer.
fn ask(config: &Path) -> Vec<String> {
    let path = |path: &Path| {
        let path = path.to_str().expect("a UTF-8 path").replace('\\', "/");
        path.trim_start_matches("//?/").to_string()
    };
    let one_thread = |options: &mut CompilerOptions| options.single_threaded = Tristate::True;
    let program = program::try_load_with(&path(config), one_thread).expect("load the program");
    let mut wrong = Vec::new();
    for (i, &(question, text, expected)) in CASES.iter().enumerate() {
        let file = path(&config.with_file_name(format!("case{i}.ts")));
        let sf = program::get_source_file(&file);
        assert!(sf.is_some(), "{file} is in the program");
        let answer = program::with_type_checker_for_file(sf, move |checker| {
            question(&mut TypeParser::new(program, checker), sf)
        });
        if answer != expected {
            wrong.push(format!(
                "{text}\n  expected {expected}\n  actual   {answer}"
            ));
        }
    }
    wrong
}

fn text(node: Node) -> String {
    get_text_of_node(node)
}

fn or_none(text: String) -> String {
    if text.is_empty() { "-".into() } else { text }
}

fn yes(is: bool) -> &'static str {
    if is { "yes" } else { "no" }
}

/// All nodes of the case, without the ones of `HEAD`.
fn nodes(sf: Node, kinds: &[SyntaxKind]) -> Vec<Node> {
    fn walk(node: Node, kinds: &[SyntaxKind], found: &mut Vec<Node>) {
        if kinds.contains(&node.kind())
            && usize::try_from(node.end()).is_ok_and(|end| end > HEAD.len())
        {
            found.push(node);
        }
        node.for_each_child(|child| {
            walk(child, kinds, found);
            false
        });
    }
    let mut found = Vec::new();
    walk(sf, kinds, &mut found);
    found
}

/// The function or the object literal with the name `fn`.
fn named_fn(sf: Node) -> Node {
    let names = nodes(sf, &[SyntaxKind::Identifier]);
    let name = names.into_iter().find(|name| name.text() == "fn");
    let declaration = name.expect("a `fn`").parent();
    if declaration.kind() == SyntaxKind::VariableDeclaration {
        skip_parentheses(declaration.initializer())
    } else {
        declaration
    }
}

/// The arguments of the calls of `at`.
fn arguments_of_at(sf: Node) -> Vec<Node> {
    let calls = nodes(sf, &[SyntaxKind::CallExpression]).into_iter();
    calls
        .filter(|call| is_identifier_named(call.expression(), "at"))
        .map(|call| call.arguments().at(0))
        .collect()
}

fn own_bindings(tp: &mut TypeParser<'_>, sf: Node) -> String {
    let function = named_fn(sf);
    yes(tp.uses_function_own_bindings(function, function.body())).into()
}

fn references(tp: &mut TypeParser<'_>, sf: Node) -> String {
    let function = named_fn(sf);
    let symbol = tp.get_symbol_at_location(function.parameters().at(0).name());
    let found = tp.references_to_symbol(function.body(), symbol);
    let found: Vec<_> = found.into_iter().map(|name| text(name.parent())).collect();
    found.join("; ")
}

fn stable(tp: &mut TypeParser<'_>, sf: Node) -> String {
    let answers = arguments_of_at(sf)
        .into_iter()
        .map(|value| yes(tp.is_expression_value_stable_at_location(value, value.parent())));
    answers.collect::<Vec<_>>().join(" ")
}

fn returned(_: &mut TypeParser<'_>, sf: Node) -> String {
    let function = named_fn(sf);
    let forms = [
        ("plain", LazyExpressionFlags::NONE),
        ("many", LazyExpressionFlags::MULTI_STATEMENT),
        ("at most one", LazyExpressionFlags::AT_MOST_ONE_PARAMETER),
        ("at least one", LazyExpressionFlags::AT_LEAST_ONE_PARAMETER),
        ("generic", LazyExpressionFlags::TYPE_PARAMETERS),
    ];
    let answers = forms.map(|(name, flags)| match lazy_expression(function, flags) {
        Node::NIL => String::new(),
        // A form that takes more than the plain one has nothing to say here.
        _ if name == "generic" && lazy_expression(function, forms[0].1).is_some() => String::new(),
        value => format!("{name} {}", text(value)),
    });
    let answers = answers.into_iter().filter(|answer| !answer.is_empty());
    or_none(answers.collect::<Vec<_>>().join(" | "))
}

fn dispatch(tp: &mut TypeParser<'_>, sf: Node) -> String {
    let Some(returning) = tp.parse_returning_dispatch(named_fn(sf), true) else {
        return "-".into();
    };
    let branches = returning.dispatch.branches.into_iter().map(|branch| {
        let condition = if branch.tag_subject.is_some() {
            format!("{} is {}", text(branch.tag_subject), text(branch.tag_value))
        } else if branch.value.is_some() {
            format!("{} === {}", text(branch.subject), text(branch.value))
        } else {
            format!("if {}", text(branch.subject))
        };
        format!("{condition}: {}", text(branch.result))
    });
    let mut answer = branches.collect::<Vec<_>>().join(", ");
    if returning.dispatch.fallback.is_some() {
        answer.push_str(", else ");
        answer.push_str(&text(returning.dispatch.fallback));
    }
    answer
}

fn property_a(_: &mut TypeParser<'_>, sf: Node) -> String {
    match object_literal_property_initializer(named_fn(sf), "a") {
        Node::NIL => "-".into(),
        value => text(value),
    }
}

fn equivalents(_: &mut TypeParser<'_>, sf: Node) -> String {
    let kinds = [
        SyntaxKind::Identifier,
        SyntaxKind::ParenthesizedExpression,
        SyntaxKind::SatisfiesExpression,
    ];
    let found = nodes(sf, &kinds).into_iter().filter_map(|node| {
        let other = type_equivalent_node(node);
        other
            .is_some()
            .then(|| format!("{} -> {}", text(node), text(other)))
    });
    found.collect::<Vec<_>>().join(", ")
}

fn pushes(tp: &mut TypeParser<'_>, sf: Node) -> String {
    let calls = nodes(sf, &[SyntaxKind::CallExpression]).into_iter();
    let callees = calls.map(Node::expression);
    let found = callees.filter(|&callee| tp.is_native_array_method(callee, "push"));
    found.map(text).collect::<Vec<_>>().join(" ")
}

fn apis(tp: &mut TypeParser<'_>, sf: Node) -> String {
    let answers = arguments_of_at(sf).into_iter().map(|node| {
        if tp.is_function_api(node, member!("identity")) {
            let direct = tp.is_direct_function_api(node, member!("identity"));
            return if direct {
                "Function.identity direct"
            } else {
                "Function.identity"
            };
        }
        if tp.is_metric_api(node, member!("update")) {
            "Metric.update"
        } else if tp.is_duration_api(node, member!("zero")) {
            "Duration.zero"
        } else if tp.is_exit_api(node, member!("isFailure")) {
            "Exit.isFailure"
        } else if tp.is_predicate_api(node, member!("isTagged")) {
            "Predicate.isTagged"
        } else if tp.is_cause_api(node, member!("fail")) {
            "Cause.fail"
        } else if tp.is_platform_api(node, member!("runMain")) {
            "platform.runMain"
        } else {
            "-"
        }
    });
    answers.collect::<Vec<_>>().join(", ")
}

fn parents(tp: &mut TypeParser<'_>, sf: Node) -> String {
    let makers = [
        ("TaggedError", &DATA_TAGGED_ERROR),
        ("TaggedClass", &DATA_TAGGED_CLASS),
        ("Error", &DATA_ERROR),
    ];
    let mut found = Vec::new();
    for class in nodes(sf, &[SyntaxKind::ClassDeclaration]) {
        for (name, maker) in makers {
            let Some(parent) = tp.class_parent(class, maker) else {
                continue;
            };
            let mut answer = name.to_string();
            if parent.key.is_some() {
                answer.push(' ');
                answer.push_str(&text(parent.key));
            }
            if parent.fields_type.is_some() {
                answer.push_str(" type ");
                answer.push_str(&text(parent.fields_type));
            }
            found.push(answer);
        }
    }
    or_none(found.join(", "))
}
