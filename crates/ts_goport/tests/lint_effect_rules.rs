//! `tsgo --lint headless` with Effect rules that read what the check of a file has
//! found: they must not depend on the order of the files, and not ask again.

use std::fs;
use std::io::Write as _;
use std::process::{Command, Stdio};

const CONFIG: &str = r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","target":"es2022"}}"#;

/// The rules look only at the name of the package and at this property.
const EFFECT: &str = r#"export interface Effect<out A, out E = never, out R = never> {
  readonly "~effect/Effect": {
    readonly _A: (_: never) => A;
    readonly _E: (_: never) => E;
    readonly _R: (_: never) => R;
  };
}
export declare const start: <A>(effect: Effect<A>) => Effect<A>;
export declare const failing: Effect<number, "boom">;
export declare const needing: Effect<number, never, "service">;
export declare const suspend: <A, E, R>(make: () => Effect<A, E, R>) => Effect<A, E, R>;
export declare const read: (path: string) => Effect<string>;
"#;

/// The types of `first` and `second` come from calls with an error in them. The check
/// of a generic call says it only once.
const SERVICE: &str = "import { failing, needing, start } from 'effect/Effect';
export const first = start(failing);
export const second = start(needing);
";

const USE: &str = "import { first, second } from './SERVICE';
export const all = [first, second];
";

/// The answer to a lint of a new project with the files `sources`, by name and text.
fn lint(test: &str, sources: &[(String, String)], rules: &[&str]) -> String {
    let dir = format!("lint_effect_rules_{}_{test}", std::process::id());
    let dir = std::env::temp_dir().join(dir);
    let _ = fs::remove_dir_all(&dir);
    let package = dir.join("node_modules/effect");
    fs::create_dir_all(&package).unwrap();
    let name = r#"{"name":"effect","version":"4.0.0","exports":{"./*":"./*.d.ts"}}"#;
    fs::write(package.join("package.json"), name).unwrap();
    fs::write(package.join("Effect.d.ts"), EFFECT).unwrap();
    fs::write(dir.join("tsconfig.json"), CONFIG).unwrap();
    let mut files = Vec::new();
    for (name, text) in sources {
        files.push(dir.join(name));
        fs::write(dir.join(name), text).unwrap();
    }
    let rule = |rule: &&str| format!(r#"{{"name":"effecttsgo/{rule}"}}"#);
    let rules = rules.iter().map(rule).collect::<Vec<_>>().join(",");
    // The Debug text of a path of ASCII is a JSON string.
    let request = format!(
        r#"{{"version":2,"configs":[{{"file_paths":{files:?},"rules":[{rules}]}}],
        "source_overrides":null,"report_syntactic":true,"report_semantic":true}}"#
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
    fs::remove_dir_all(dir).unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The check goes by name. When a file that uses the service comes first, its check
/// finds the errors in the service.
#[test]
fn a_file_that_another_one_uses_first() {
    let rules = ["missing-effect-context", "missing-effect-error"];
    for service in ["a_service", "z_service"] {
        // So many files use it that each checker has one of them.
        let mut sources = vec![(format!("{service}.ts"), SERVICE.to_string())];
        let user = |i| (format!("use{i}.ts"), USE.replace("SERVICE", service));
        sources.extend((0..8).map(user));
        let answer = lint(service, &sources, &rules);
        for (rule, argument) in [("context", "needing"), ("error", "failing")] {
            let pos = SERVICE.find(&format!("{argument})")).unwrap();
            let end = pos + argument.len();
            let finding = format!(
                r#""range":{{"pos":{pos},"end":{end}}},"rule":"effecttsgo/missing-effect-{rule}""#
            );
            assert_eq!(answer.matches(&finding).count(), 1, "{service}: {answer}");
        }
        assert_eq!(answer.matches("effecttsgo/").count(), 2, "{answer}");
        assert_eq!(answer.matches("TS2345").count(), 2, "{answer}");
    }
}

/// The type of `made` goes in a circle, so it is `any` once the check is done. The rule
/// sees the type that `made` had in the check, as the error on `path` does.
#[test]
fn a_type_that_changes_after_the_check() {
    let source = "import { read, suspend } from 'effect/Effect';
export const make = suspend(() => {
  const made = suspend(() => make);
  return read(made.path);
});
";
    let sources = [("a.ts".to_string(), source.to_string())];
    let answer = lint("circle", &sources, &["any-unknown-in-error-context"]);
    assert!(
        answer.contains("TS7022") && answer.contains("TS2339"),
        "{answer}"
    );
    for part in ["suspend(() => make)", "made.path"] {
        let pos = source.find(part).unwrap();
        let end = pos + part.trim_end_matches(".path").len();
        let finding = format!(
            r#""range":{{"pos":{pos},"end":{end}}},"rule":"effecttsgo/any-unknown-in-error-context""#
        );
        assert_eq!(answer.matches(&finding).count(), 1, "{part}: {answer}");
    }
}
