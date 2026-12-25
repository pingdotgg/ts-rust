//! The flows (`TypeParser::piping_flows`) of the 597 Effect 4 cases of
//! Effect-TS/tsgo 0.76.2: which calls are steps, what they are applied to, and
//! the type after each one. Most Effect rules look only at the flows.
//!
//! `scripts/effect/gen-effect-pipings.mjs` writes the files in `effect_pipings`
//! from the test cases and the `.pipings.txt` baselines of that repo, and its
//! header gives the format. Do not edit them by hand.
//!
//! A program lives as long as its process, so each test runs its case in a new
//! one: this test binary again, for that test only (`CHILD` is set there). A
//! case is a new dir under the system temp dir, with links in `node_modules` to
//! the unpacked `modules.gz`, which stays there for later runs. A passing test
//! deletes its dir.
#![cfg(unix)]

use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::Builder;

use ts_goport::effect::typeparser::{PipingFlow, TypeParser};
use ts_goport::prelude::*;
use ts_goport::program;
use ts_goport::scanner_util::{
    get_ecma_line_and_utf16_character_of_position, get_source_text_of_node_from_source_file,
};

const CHILD: &str = "EFFECT_PIPINGS_CHILD";

macro_rules! cases {
    ($($case:ident,)*) => {
        #[allow(non_snake_case)]
        mod cases {
            $(
                #[test]
                fn $case() {
                    super::run(stringify!($case));
                }
            )*
        }
    };
}
include!("effect_pipings/names.rs");

fn run(name: &str) {
    if std::env::var_os(CHILD).is_some() {
        // The compiler wants a large stack.
        let name = name.to_string();
        let stack = ts_goport::gostd::stack::max_stack_size();
        let thread = Builder::new().stack_size(stack).spawn(move || check(&name));
        return thread
            .expect("start a thread")
            .join()
            .expect("the case passes");
    }
    let output = Command::new(std::env::current_exe().expect("this test binary"))
        .args(["--exact", &format!("cases::{name}"), "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("run this test binary");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The unpacked text of `effect_pipings/<name>.gz`.
fn unpacked(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/effect_pipings");
    let gz = fs::read(dir.join(name).with_extension("gz")).expect("read the .gz file");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut text)
        .expect("unpack the .gz file");
    text
}

/// The `#### <kind> <value>` sections of `text`, with their content.
fn sections(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    // The first part is the header.
    text.split("\n#### ").skip(1).map(|part| {
        let (marker, content) = part.split_once('\n').unwrap_or((part, ""));
        let (kind, value) = marker.split_once(' ').unwrap_or((marker, ""));
        (kind, value, content)
    })
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a parent dir")).expect("make the parent dir");
    fs::write(path, text).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

/// The `node_modules` dir with the packages of `modules.gz`. The first test
/// unpacks it, and so does a later one when the system took a file away.
fn modules() -> PathBuf {
    let text = unpacked("modules");
    let hash = xxhash_rust::xxh3::xxh3_64(text.as_bytes());
    let dir = std::env::temp_dir().join(format!("goport-effect-pipings-{hash:016x}"));
    let modules = dir.join("node_modules");
    let lock = fs::File::create(dir.with_extension("lock")).expect("make the lock file");
    lock.lock().expect("lock the packages");
    let is_complete = sections(&text).all(|(_, path, content)| {
        let file = fs::metadata(modules.join(path));
        file.is_ok_and(|file| file.len() == content.len() as u64)
    });
    if !is_complete {
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("remove the old packages");
        }
        for (_, path, content) in sections(&text) {
            write(&modules.join(path), content);
        }
    }
    fs::canonicalize(modules).expect("the unpacked packages")
}

fn link(modules: &Path, dir: &Path, package: &str) {
    let link = dir.join("node_modules").join(package);
    fs::create_dir_all(link.parent().expect("a parent dir")).expect("make a dir");
    symlink(modules.join(package), &link).expect("link a package");
}

fn dir_of(name: &str) -> PathBuf {
    let name = format!("goport-effect-pipings-{}-{name}", std::process::id());
    std::env::temp_dir().join(name)
}

fn check(name: &str) {
    let text = unpacked("cases");
    let modules = modules();
    let dir = dir_of(name);
    let (mut files, mut config, mut expected) = (Vec::new(), "", "");
    let of_case = sections(&text)
        .skip_while(|section| section.0 != "case" || section.1 != name)
        .skip(1)
        .take_while(|section| section.0 != "case");
    for (kind, value, content) in of_case {
        match kind {
            "file" => {
                write(&dir.join(value), content);
                files.push(value);
            }
            "links" => {
                for package in value.split(' ') {
                    link(&modules, &dir, package);
                }
            }
            "config" => config = value,
            "flows" => expected = content,
            _ => panic!("unknown section {kind}"),
        }
    }
    // Go asks for the flows of the files that it gives to the program.
    files.retain(|file| *file != config && !file.starts_with("node_modules/"));

    let real = fs::canonicalize(&dir).expect("the case has files");
    let actual = flows_of(&real, config, &files)
        .replace(&*modules.to_string_lossy(), "/node_modules")
        .replace(&*real.to_string_lossy(), "");
    if actual != expected {
        fs::write(dir.join("expected.txt"), expected).expect("write the expected text");
        fs::write(dir.join("actual.txt"), &actual).expect("write the actual text");
        let mut lines = actual.lines().zip(expected.lines()).enumerate();
        let first = lines.find(|(_, (actual, expected))| actual != expected);
        let (line, (actual, expected)) = first.unwrap_or((0, ("", "another number of lines")));
        panic!(
            "expected.txt and actual.txt in {} differ at line {}:\n{expected}\n{actual}",
            dir.display(),
            line + 1
        );
    }
    fs::remove_dir_all(&dir).expect("remove the dir of the case");
}

/// Go `generatePipingFlowBaseline`, after a check with the rules of the config.
fn flows_of(dir: &Path, config: &str, files: &[&str]) -> String {
    let config = dir.join(config);
    let config = config.to_str().expect("a UTF-8 temp dir");
    let program =
        program::try_load_with(config, |options| options.single_threaded = Tristate::True)
            .expect("load the program");
    program::get_semantic_diagnostics(Node::NIL);
    let mut all = String::new();
    for file in files {
        let file = dir.join(file);
        let file = file.to_str().expect("a UTF-8 path");
        let sf = program::get_source_file(file);
        if sf.is_nil() {
            writeln!(all, "==== {file} (0 flows) ====").expect("a text");
            continue;
        }
        all += &program::with_type_checker_for_file(sf, move |checker| {
            let flows = TypeParser::new(program, checker).piping_flows(sf, true);
            let file = source_file_file_name(sf);
            let head = format!("==== {file} ({} flows) ====\n", flows.len());
            let flows = flows.into_iter().map(|flow| text_of(checker, sf, flow));
            std::iter::once(head).chain(flows).collect::<String>()
        });
    }
    all
}

fn text_of(checker: &mut Checker, sf: Node, flow: PipingFlow) -> String {
    let source = |node| {
        let text = get_source_text_of_node_from_source_file(sf, node, false);
        text.replace("\r\n", "\\n").replace('\n', "\\n")
    };
    let mut type_text = |t: TypeId| {
        if t.is_nil() {
            return String::new();
        }
        checker.type_to_string_ex(t, Node::NIL, TypeFormatFlags::NO_TRUNCATION, None)
    };
    let place = |at| {
        let (line, character) = get_ecma_line_and_utf16_character_of_position(sf, at);
        format!("{}:{}", line + 1, character + 1)
    };
    let (node, steps) = (flow.node(), flow.transformations());
    let mut text = format!(
        "
=== Piping Flow ===
Location: {} - {}
Node: {}
Node Kind: Kind{:?}

Subject: {}
Subject Type: {}

Transformations ({}):
",
        place(node.pos()),
        place(node.end()),
        source(node),
        node.kind(),
        source(flow.subject_node()),
        type_text(flow.subject_type()),
        steps.len()
    );
    for (i, step) in steps.into_iter().enumerate() {
        let kind = format!("{:?}", step.kind());
        let args: Vec<String> = step.args().into_iter().map(source).collect();
        let args = match args.len() {
            0 => "(constant)".to_string(),
            _ => format!("[{}]", args.join(", ")),
        };
        write!(
            text,
            "  [{i}] kind: {}{}
      callee: {}
      args: {args}
      outType: {}
",
            kind[..1].to_lowercase(),
            &kind[1..],
            source(step.callee()),
            type_text(step.out_type())
        )
        .expect("a text");
    }
    text
}

/// `unwrap_identity_forwarder`, which has no baseline: `mapSomeToAsSome` finds a
/// function that only gives its argument to `Option.some`, by a call or by a
/// pipe. The tsc of Effect-TS/tsgo 0.76.2 reports the same lines.
#[test]
fn a_function_that_forwards_its_argument_can_use_a_pipe() {
    let text = r#"import { Effect, Option, pipe } from "effect"
declare const self: Effect.Effect<Effect.Effect<number>>
declare const other: Option.Option<number>
export const some = [
  Effect.map(self, (x) => Option.some(x)),
  Effect.map(self, (x) => pipe(x, Option.some)),
  Effect.map(self, (x) => x.pipe(Option.some)),
  self.pipe(Effect.map(Option.some)),
]
export const none = [
  Effect.map(self, (x) => pipe(x, Effect.asVoid, Option.some)),
  Effect.map(self, (x) => pipe(other, Option.some)),
  Effect.map(self, (x) => pipe(x, Option.some<Effect.Effect<number>>)),
]
"#;
    let config = r#"{"compilerOptions":{"target":"esnext","module":"nodenext","strict":true,"noEmit":true,"skipLibCheck":true,"plugins":[{"name":"@effect/language-service","includeSuggestionsInTsc":true}]},"files":["main.ts"]}"#;
    let dir = dir_of("forwarder");
    write(&dir.join("main.ts"), text);
    write(&dir.join("tsconfig.json"), config);
    for package in ["effect", "@standard-schema/spec"] {
        link(&modules(), &dir, package);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_tsgo"))
        .args(["-p", ".", "--pretty", "false"])
        .current_dir(&dir)
        .output()
        .expect("run tsgo");
    let output = String::from_utf8(output.stdout).expect("a UTF-8 output");
    let places: Vec<&str> = output
        .lines()
        .map(|line| line.split(": `").next().unwrap_or_default())
        .collect();
    let expected = ["(5,3)", "(6,3)", "(7,3)", "(8,13)"];
    assert_eq!(
        places,
        expected.map(|place| format!("main.ts{place}: suggestion TS377114")),
        "{output}"
    );
    fs::remove_dir_all(&dir).expect("remove the dir");
}
