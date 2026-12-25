//! `tsgo --lint headless` with the Effect rules that look at the type of each node.
//! They walk over a file only when a node has a type with the trait that they look for
//! (`src/effect/typeparser/type_traits.rs`), and the types come from the check of the
//! file. So here the type is at one place of a file only.

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const CONFIG: &str = r#"{"compilerOptions":{"strict":true,"jsx":"preserve","module":"esnext","moduleResolution":"bundler","target":"es2022"}}"#;

const EFFECT: &str = r#"export interface Effect<out A, out E = never, out R = never> {
  readonly "~effect/Effect": {
    readonly _A: (_: never) => A;
    readonly _E: (_: never) => E;
    readonly _R: (_: never) => R;
  };
}
export declare const succeed: <A>(value: A) => Effect<A>;
"#;

const LAYER: &str = r#"export interface Layer<in ROut, out E = never, out RIn = never> {
  readonly "~effect/Layer": {
    readonly _ROut: (_: ROut) => void;
    readonly _E: (_: never) => E;
    readonly _RIn: (_: never) => RIn;
  };
}
"#;

/// The values of the other files.
const VALUES: &str = r#"import type { Effect } from "effect/Effect";
import type { Layer } from "effect/Layer";
type Copy<T> = { readonly [K in keyof T]: T[K] };
type Late<T> = { readonly [K in keyof T as K]: T[K] };
export declare const values: {
  untyped: Effect<number, unknown>;
  layer: Layer<"service", any>;
  layers: Layer<"a", any> | Layer<"b", any>;
  copied: Copy<Layer<"service", any>>;
  late: Late<Layer<"service", any>>;
  picked: Pick<Layer<"service", any>, "~effect/Layer">;
  both: { name: string } & Layer<"service", any>;
  failure: Effect<number, Effect<string>>;
  promise: Effect<Promise<number>>;
  nested: Effect<Effect<number>>;
  typed: Effect<number, "error">;
  maybe?: { run(): Effect<number, unknown> };
};
export declare function take(value: unknown): void;
export declare function View(props: { value: unknown }): null;
"#;

const RULES: [&str; 4] = [
    "any-unknown-in-error-context",
    "effect-in-failure",
    "promise-in-effect-success",
    "effect-in-void-success",
];

/// The text of a file after its imports, and `<rule>: <text>` for each finding. The
/// reference (tsrs of `@effect/tsgo` 0.76.2) gives the same.
const FILES: [(&str, &[&str]); 20] = [
    ("take(values.typed);", &[]),
    (
        "take(values.untyped);",
        &["any-unknown-in-error-context: values.untyped"],
    ),
    (
        "take(values.layer);",
        &["any-unknown-in-error-context: values.layer"],
    ),
    (
        "take(values.layers);",
        &["any-unknown-in-error-context: values.layers"],
    ),
    (
        "take(values.copied);",
        &["any-unknown-in-error-context: values.copied"],
    ),
    (
        "take(values.late);",
        &["any-unknown-in-error-context: values.late"],
    ),
    (
        "take(values.picked);",
        &["any-unknown-in-error-context: values.picked"],
    ),
    (
        "take(values.both);",
        &["any-unknown-in-error-context: values.both"],
    ),
    (
        "take(values.failure);",
        &["effect-in-failure: values.failure"],
    ),
    (
        "take(values.promise);",
        &["promise-in-effect-success: values.promise"],
    ),
    ("take(values.maybe?.run());", &[]),
    (
        "take(values.maybe!.run());",
        &["any-unknown-in-error-context: values.maybe!.run()"],
    ),
    (
        "take({ value: (values.untyped) });",
        &["any-unknown-in-error-context: values.untyped"],
    ),
    (
        "const { untyped } = values;",
        &["any-unknown-in-error-context: untyped"],
    ),
    (
        "const { untyped: other } = values;",
        &["any-unknown-in-error-context: other"],
    ),
    (
        "take(<View value={values.untyped} />);",
        &["any-unknown-in-error-context: values.untyped"],
    ),
    (
        "const f = <T extends Effect<number, unknown>>(value: T) => { take({ value }); };",
        &[],
    ),
    (
        "const one: Effect<void> = values.nested;",
        &["effect-in-void-success: one"],
    ),
    (
        "const one: { value: Effect<void> } = { value: values.nested };",
        &["effect-in-void-success: value"],
    ),
    ("const one: Effect<unknown> = values.nested;", &[]),
];

const IMPORTS: &str = "import type { Effect } from 'effect/Effect';
import { View, take, values } from './values';
";

fn project() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lint_type_traits_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let package = dir.join("node_modules/effect");
    fs::create_dir_all(&package).unwrap();
    let name = r#"{"name":"effect","version":"4.0.0","exports":{"./*":"./*.d.ts"}}"#;
    fs::write(package.join("package.json"), name).unwrap();
    fs::write(package.join("Effect.d.ts"), EFFECT).unwrap();
    fs::write(package.join("Layer.d.ts"), LAYER).unwrap();
    fs::write(dir.join("tsconfig.json"), CONFIG).unwrap();
    fs::write(dir.join("values.ts"), VALUES).unwrap();
    dir
}

/// Decodes the frames: `<rule>: <text>` of each finding, by file.
fn findings(answer: &[u8]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = answer;
    while let Some((head, tail)) = rest.split_at_checked(5) {
        let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let (body, tail) = tail.split_at(length);
        rest = tail;
        let frame = String::from_utf8(body.to_vec()).unwrap();
        // The parts of a frame that the test needs: no JSON reader.
        let part = |name: &str, end: char| {
            let start = frame.find(name).unwrap_or_else(|| panic!("{frame}")) + name.len();
            let part = &frame[start..];
            part[..part.find(end).unwrap()].to_string()
        };
        let number = |name: &str, end: char| part(name, end).parse::<usize>().unwrap();
        let range = number("\"range\":{\"pos\":", ',')..number(",\"end\":", '}');
        let rule = part("\"rule\":\"effecttsgo/", '"');
        let path = part("\"file_path\":\"", '"').replace("\\\\", "\\");
        let text = fs::read_to_string(&path).unwrap()[range].to_string();
        found.push((path, format!("{rule}: {text}")));
    }
    found
}

#[test]
fn a_type_at_one_place() {
    let dir = project();
    let files: Vec<PathBuf> = (0..FILES.len())
        .map(|i| dir.join(format!("file{i}.tsx")))
        .collect();
    for (file, (text, _)) in files.iter().zip(FILES) {
        fs::write(file, [IMPORTS, text, "\nexport {};\n"].concat()).unwrap();
    }
    let rules = RULES.map(|rule| format!(r#"{{"name":"effecttsgo/{rule}"}}"#));
    // The Debug text of a path of ASCII is a JSON string.
    let request = format!(
        r#"{{"version":2,"configs":[{{"file_paths":{files:?},"rules":[{}]}}],
        "source_overrides":null,"report_syntactic":true,"report_semantic":true}}"#,
        rules.join(",")
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_tsgo"))
        .args(["--lint", "headless"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(request.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let found = findings(&output.stdout);
    for (file, (text, expected)) in files.iter().zip(FILES) {
        let of_file = found
            .iter()
            .filter(|(path, _)| *path == file.to_string_lossy());
        let of_file: Vec<&str> = of_file.map(|(_, finding)| finding.as_str()).collect();
        assert_eq!(of_file, expected, "{text}");
    }
    fs::remove_dir_all(dir).unwrap();
}
