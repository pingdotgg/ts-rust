//! `tsgo --lint headless` with Effect rules that read what the check of a file has
//! found: they must not depend on the order of the files.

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

/// The answer to a lint of a new project with the file `service` and some that use it:
/// so many that each checker has one of them.
fn lint(service: &str) -> String {
    let dir = format!("lint_effect_rules_{}_{service}", std::process::id());
    let dir = std::env::temp_dir().join(dir);
    let _ = fs::remove_dir_all(&dir);
    let package = dir.join("node_modules/effect");
    fs::create_dir_all(&package).unwrap();
    let name = r#"{"name":"effect","version":"4.0.0","exports":{"./*":"./*.d.ts"}}"#;
    fs::write(package.join("package.json"), name).unwrap();
    fs::write(package.join("Effect.d.ts"), EFFECT).unwrap();
    fs::write(dir.join("tsconfig.json"), CONFIG).unwrap();
    let mut files = vec![dir.join(format!("{service}.ts"))];
    fs::write(&files[0], SERVICE).unwrap();
    for i in 0..8 {
        files.push(dir.join(format!("use{i}.ts")));
        fs::write(&files[i + 1], USE.replace("SERVICE", service)).unwrap();
    }
    // The Debug text of a path of ASCII is a JSON string.
    let request = format!(
        r#"{{"version":2,"configs":[{{"file_paths":{files:?},"rules":[
        {{"name":"effecttsgo/missing-effect-context"}},{{"name":"effecttsgo/missing-effect-error"}}]}}],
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
    for service in ["a_service", "z_service"] {
        let answer = lint(service);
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
