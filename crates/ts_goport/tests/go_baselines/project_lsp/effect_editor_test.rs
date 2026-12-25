//! What the Effect refactors and completions of effect-tsgo 0.76.2 do in another way
//! than those of 0.51.1. An edit names a module as the file reaches it, which can be
//! `X.Effect`. A function that is not the whole value of a statement is replaced where
//! it is. A class of Effect 4 gets a brand, and its key follows the key patterns.
//!
//! The project has a small stand-in for the `effect` package. The texts are the answers of
//! the Go tsc of `@effect/tsgo` 0.76.2 for our TypeScript pin on the same project. The Go
//! cases with the real package run through `scripts/effect/ls-cases.mjs`, and
//! `scripts/effect/editor.py` compares the editor of T3 Code.

use std::rc::Rc;

use ts_goport::ls::LanguageService;
use ts_goport::lsp::lsproto;
use ts_goport::project::Session;

use super::projecttestutil::{self, files};
use super::util::*;

const MAIN: &str = "/home/projects/p/main.ts";
const MAIN_URI: &str = "file:///home/projects/p/main.ts";

const CONFIG: &str = r#"{"compilerOptions":{"strict":true,"target":"ESNext","module":"ESNext","moduleResolution":"bundler","types":[],"plugins":[{"name":"@effect/language-service","keyPatterns":[{"target":"error","pattern":"package-identifier"},{"target":"taggedClass","pattern":"identifier"}]}]}}"#;
const INDEX: &str = r#"export * as Effect from "./Effect.js"
export * as Schema from "./Schema.js"
export { pipe } from "./Function.js"
"#;
const EFFECT: &str = r#"export interface Variance<A, E, R> {
  readonly _A: (_: never) => A
  readonly _E: (_: never) => E
  readonly _R: (_: never) => R
}
export interface Effect<A, E = never, R = never> {
  readonly "~effect/Effect": Variance<A, E, R>
  [Symbol.iterator](): Generator<Effect<A, E, R>, A, any>
}
export declare function succeed<A>(value: A): Effect<A>
export declare function gen<Eff extends Effect<any, any, any>, AEff>(f: () => Generator<Eff, AEff, never>): Effect<AEff>
"#;

/// A session with `text` in main.ts, without its `|`, the language service and the place
/// of the `|`.
fn open_main(text: &str) -> (Rc<Session>, LanguageService, String, lsproto::Position) {
    let (before, after) = text.split_once('|').expect("a cursor");
    let line = before.matches('\n').count() as u32;
    let character = before.rsplit('\n').next().unwrap_or_default().len() as u32;
    let text = [before, after].concat();
    let (session, _) = projecttestutil::setup(files(&[
        ("/home/projects/p/tsconfig.json", CONFIG),
        ("/home/projects/p/package.json", r#"{"name":"@app/core"}"#),
        (MAIN, &text),
        (
            "/home/projects/p/node_modules/effect/package.json",
            r#"{"name":"effect","version":"4.0.0","types":"./index.d.ts"}"#,
        ),
        ("/home/projects/p/node_modules/effect/index.d.ts", INDEX),
        ("/home/projects/p/node_modules/effect/Effect.d.ts", EFFECT),
        (
            "/home/projects/p/node_modules/effect/Schema.d.ts",
            "export {}\n",
        ),
        (
            "/home/projects/p/node_modules/effect/Function.d.ts",
            "export declare function pipe<A, B>(a: A, ab: (a: A) => B): B\n",
        ),
    ]));
    open(&session, MAIN_URI, &text);
    let service = session
        .get_language_service(&projecttestutil::with_request_id(&bg()), &uri(MAIN_URI))
        .unwrap_or_else(|err| panic!("{}", err.error()));
    (
        session,
        service,
        text,
        lsproto::Position { line, character },
    )
}

/// What main.ts is after the refactor `name` at the `|`, or None when it is not offered.
fn refactored(name: &str, text: &str) -> Option<String> {
    let (_session, service, text, at) = open_main(text);
    let params = lsproto::CodeActionParams {
        text_document: lsproto::TextDocumentIdentifier { uri: uri(MAIN_URI) },
        range: lsproto::Range { start: at, end: at },
        context: Some(lsproto::CodeActionContext::default()),
        ..Default::default()
    };
    let actions = service
        .provide_code_actions(&projecttestutil::with_request_id(&bg()), &params)
        .unwrap_or_else(|err| panic!("{}", err.error()));
    let kind = format!("refactor.rewrite.effect.{name}");
    let mut actions = actions
        .command_or_code_action_array
        .unwrap_or_default()
        .into_iter()
        .map(|action| action.code_action.expect("a code action"));
    let action = actions.find(|action| action.kind.as_ref().is_some_and(|k| k.0 == kind))?;
    let mut changes = action.edit?.changes?;
    let edits = changes.shift_remove(&uri(MAIN_URI)).expect("the edits");
    let offset = |at: lsproto::Position| {
        let lines = text.split_inclusive('\n').take(at.line as usize);
        lines.map(str::len).sum::<usize>() + at.character as usize
    };
    let edits = edits.into_iter().map(|edit| edit.expect("an edit"));
    let mut edits: Vec<_> = edits
        .map(|edit| {
            (
                offset(edit.range.start)..offset(edit.range.end),
                edit.new_text,
            )
        })
        .collect();
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut text = text.clone();
    for (range, new) in edits {
        text.replace_range(range, &new);
    }
    Some(text)
}

/// The texts that the Effect completions put at the `|`.
fn completed(text: &str) -> Vec<String> {
    let (_session, service, _, at) = open_main(text);
    let request = projecttestutil::with_request_id(&bg());
    let answer = service.provide_completion(&request, &uri(MAIN_URI), at, None);
    let answer = answer.unwrap_or_else(|err| panic!("{}", err.error()));
    let items = answer.list.map(|list| list.items).unwrap_or_default();
    let items = items
        .into_iter()
        .filter(|item| item.sort_text.as_deref() == Some("11"));
    items
        .filter(|item| item.insert_text_format == Some(lsproto::InsertTextFormat::SNIPPET))
        .map(|item| {
            item.text_edit
                .and_then(|edit| edit.text_edit)
                .expect("an edit")
                .new_text
        })
        .collect()
}

child_test! {
    // Go: typeparser/module_identifier.go FindModuleReferenceForPackage. A type import has no
    // values.
    fn a_module_has_the_name_that_the_file_gives_it() {
        let load = "declare function one(): Promise<number>\nexport const load = async| () => await one()\n";
        let made = |imports: &str, name: &str| refactored(name, &format!("{imports}{load}")).expect("an edit");
        let barrel = "import * as X from \"effect\"\n";
        assert_eq!(made(barrel, "asyncAwaitToGenTryPromise"), r#"import * as X from "effect"
declare function one(): Promise<number>
export class Error1 extends X.Data.TaggedError("Error1")<{
    cause: unknown;
}> {}

export const load = () => X.Effect.gen(function* () {
    return yield* X.Effect.tryPromise({ try: () => one(), catch: cause => new Error1({ cause }) });
});
"#);
        assert!(made(barrel, "asyncAwaitToFn").ends_with(r#"
export const load = X.Effect.fn("load")(function* () {
    return yield* X.Effect.promise(() => one());
});
"#));
        let both = "import type * as Effect from \"effect/Effect\"\nimport * as Eff from \"effect/Effect\"\n";
        assert!(made(both, "asyncAwaitToGen").ends_with(r#"
export const load = () => Eff.gen(function* () {
    return yield* Eff.promise(() => one());
});
"#));
        let wrap = "import * as X from \"effect\"\nexport const a = X.Effect.succeed|(1)\n";
        assert_eq!(
            refactored("wrapWithEffectGen", wrap).as_deref(),
            Some("import * as X from \"effect\"\nexport const a = X.Effect.gen(function*() { return yield* X.Effect.succeed(1) })\n")
        );
        let unnecessary = "import * as Eff from \"effect/Effect\"\nexport const a = Eff.gen|(function*() { yield* Eff.succeed(1) })\n";
        assert_eq!(
            refactored("removeUnnecessaryEffectGen", unnecessary).as_deref(),
            Some("import * as Eff from \"effect/Effect\"\nexport const a = Eff.asVoid(Eff.succeed(1))\n")
        );
    }
}

child_test! {
    // Go: refactors/async_await_to_gen.go replaceExpressionViaStatement
    fn a_function_inside_a_value_is_replaced_in_place() {
        let start = "import * as Effect from \"effect/Effect\"\ndeclare function one(): Promise<number>\n";
        let made = |name: &str, text: &str| {
            let made = refactored(name, &[start, text].concat()).expect("an edit");
            made.strip_prefix(start).expect("the same start").to_string()
        };
        assert_eq!(
            made("asyncAwaitToGen", "export const a = { task: async| () => await one() }"),
            "export const a = { task: () => Effect.gen(function* () {\n    return yield* Effect.promise(() => one());\n}) }"
        );
        assert_eq!(
            made("asyncAwaitToFn", "export const a = 1, b = async| () => await one()"),
            "export const a = 1, b = Effect.fn(\"b\")(function* () {\n    return yield* Effect.promise(() => one());\n})"
        );
        let named = "import { gen } from \"effect/Effect\"\nexport const a = { b: () => gen|(function*() { return 1 }) }";
        assert_eq!(
            refactored("effectGenToFn", named).as_deref(),
            Some("import { gen } from \"effect/Effect\"\nexport const a = { b: Effect.fn(function* () { return 1; }) }")
        );
    }
}

child_test! {
    // Go: rewriter/tracker.go pendingBeforeText. The new class gets the indentation of the
    // statement after it, or stays on its line.
    fn a_new_class_has_the_place_of_its_statement() {
        let start = "import * as Effect from \"effect/Effect\"\ndeclare function one(): Promise<number>\n";
        let class = "export class Error1 extends Data.TaggedError(\"Error1\")<{\n    cause: unknown;\n}> {}";
        let new = "() => Effect.gen(function* () {\n    return yield* Effect.tryPromise({ try: () => one(), catch: cause => new Error1({ cause }) });\n});";
        for (before, after) in [("void 0; ", " "), ("  // text\n  ", "\n\n  ")] {
            let text = format!("{start}{before}export const a = async| () => await one()");
            assert_eq!(
                refactored("asyncAwaitToGenTryPromise", &text),
                Some(format!("{start}{before}{class}{after}export const a = {new}"))
            );
        }
    }
}

child_test! {
    // Go: typeparser/pipeable.go PipeAcceptsFunctions. The method `pipe` of a stream takes
    // another stream.
    fn a_method_pipe_has_to_take_functions() {
        let made = |pipe: &str| {
            let text = format!("import {{ pipe }} from \"effect\"\ndeclare const box: {{ {pipe} }}\nexport const a = pipe|(box, (s) => s)");
            let made = refactored("togglePipeStyle", &text)?;
            made.rsplit('\n').next().map(str::to_string)
        };
        assert_eq!(made("pipe(target: { write(): void }): void"), None);
        assert_eq!(made("pipe(): void"), None);
        assert_eq!(
            made("pipe<B>(f: (self: string) => B): B").as_deref(),
            Some("export const a = box.pipe((s) => s)")
        );
        assert_eq!(
            made("pipe<F extends () => void>(...f: F[]): void").as_deref(),
            Some("export const a = box.pipe((s) => s)")
        );
    }
}

child_test! {
    // Go: completions/effect_schema_self_in_classes.go, effect_data_classes.go
    fn a_class_of_effect_4_has_a_brand_and_a_key() {
        for (import, schema) in [
            ("import { Schema } from \"effect\"", "Schema"),
            ("import { Schema as S } from \"effect\"", "S"),
            ("import * as X from \"effect\"", "X.Schema"),
        ] {
            let made = completed(&format!("{import}\nclass Foo extends {schema}.|"));
            let brand = "Foo, { readonly brand: unique symbol }";
            assert_eq!(made, [
                format!("{schema}.Class<{brand}>(\"Foo\")({{${{0}}}}){{}}"),
                format!("{schema}.TaggedError<{brand}>()(\"@app/core/main/Foo\", {{${{0}}}}){{}}"),
                format!("{schema}.TaggedClass<{brand}>()(\"Foo\", {{${{0}}}}){{}}"),
                format!("{schema}.Error<{brand}>(\"Foo\")({{${{0}}}}){{}}"),
                format!("{schema}.Opaque<{brand}>()(${{0}}){{}}"),
            ]);
        }
        assert_eq!(completed("import \"effect\"\nclass Foo extends Data.|"), [
            r#"Data.TaggedError("@app/core/main/Foo")<{${0}}>{}"#,
            r#"Data.TaggedClass("Foo")<{${0}}>{}"#,
        ]);
        assert_eq!(completed("import * as X from \"effect\"\nconst made = X.Effect.|"), [
            "gen(function*(){${0}})",
            r#"fn("made")(function*(${1}){${0}})"#,
            "fn(function*(${1}){${0}})",
            "fnUntraced(function*(${1}){${0}})",
        ]);
    }
}
