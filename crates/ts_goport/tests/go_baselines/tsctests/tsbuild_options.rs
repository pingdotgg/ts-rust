//! Port of the tests of `internal/execute/tsctests/tscbuild_test.go` that
//! change one compiler option and no source file (37bcb0e907ba):
//! `TestBuildExactOptionalPropertyTypes` through
//! `TestBuildInheritedPathsBasePath`.

use std::collections::BTreeMap;

use crate::support::runner::{
    FileMap, TscEdit, TscInput, WatchFilter, args, edit, file_map, no_change, run_tsc_inputs,
};
use crate::support::stringtestutil::{dedent, go_sprintf};
use crate::support::test_sys::{get_test_lib_path_for, tsc_default_lib_content};

const PROJECT: &str = "/home/src/workspaces/project";

// Go: tscbuild_test.go:1182 TestBuildExactOptionalPropertyTypes
#[test]
fn build_exact_optional_property_types() {
    let tests = [false, true].map(|exact| TscInput {
        sub_scenario: format!(
            "declaration emit when exactOptionalPropertyTypes changes from {exact} to {}",
            !exact
        ),
        files: file_map! {
            "/home/src/workspaces/project/producer/tsconfig.json" => dedent(&go_sprintf(r#"
					{
						"compilerOptions": {
							"strict": true,
							"exactOptionalPropertyTypes": %t,
							"composite": true,
							"emitDeclarationOnly": true,
							"target": "es2020",
							"module": "esnext",
							"lib": ["es5"],
							"outDir": "dist"
						},
						"files": ["index.ts"]
					}"#, &[&exact])),
            "/home/src/workspaces/project/producer/index.ts" => dedent(r"
					declare function make<T>(): { value?: T };
					export const result = make<string>();"),
            "/home/src/workspaces/project/consumer/tsconfig.json" => dedent(r#"
					{
						"compilerOptions": {
							"strict": true,
							"exactOptionalPropertyTypes": true,
							"composite": true,
							"emitDeclarationOnly": true,
							"lib": ["es5"],
							"outDir": "dist"
						},
						"references": [{ "path": "../producer" }],
						"files": ["index.ts"]
					}"#),
            "/home/src/workspaces/project/consumer/index.ts" => dedent(r#"
					import { result } from "../producer";
					export const value: typeof result = { value: undefined };"#),
        },
        command_line_args: args!["--build", "consumer", "--verbose"],
        edits: vec![
            TscEdit {
                caption: "toggle exactOptionalPropertyTypes without changing source files".into(),
                edit: edit(move |sys| {
                    sys.replace_file_text(
                        "/home/src/workspaces/project/producer/tsconfig.json",
                        &format!("\"exactOptionalPropertyTypes\": {exact}"),
                        &format!("\"exactOptionalPropertyTypes\": {}", !exact),
                    );
                }),
                ..Default::default()
            },
            no_change(),
            TscEdit {
                caption: "force rebuild with the same compiler options".into(),
                command_line_args: Some(args!["--build", "consumer", "--verbose", "--force"]),
                ..Default::default()
            },
            no_change(),
        ],
        ..Default::default()
    });
    run_tsc_inputs(
        "exactOptionalPropertyTypes",
        tests.into(),
        WatchFilter::NonWatch,
    );
}

/// The value of an option in a tsconfig.json.
#[derive(Clone, Copy)]
enum Value {
    Null,
    Bool(bool),
    Text(&'static str),
    List(&'static [&'static str]),
    Paths(&'static [(&'static str, &'static [&'static str])]),
}
use Value::{Bool, List, Null, Paths, Text};

// Go: tscbuild_test.go:1246 compilerOptionChangeTest
#[derive(Clone, Default)]
struct OptionChange {
    option: &'static str,
    /// The name of the scenario when it is not the name of the option.
    name: String,
    /// The two values. `None`: the option is not in the tsconfig.json.
    values: [Option<Value>; 2],
    options: Vec<(&'static str, Value)>,
    /// The files. A relative path starts at the directory `producer`.
    files: FileMap,
    /// The root files. `None`: all the source files of `producer`, sorted.
    roots: Option<Vec<&'static str>>,
}

// Go: tscbuild_test.go:1255 TestBuildOptionChangeShapeSignature
#[test]
fn build_option_change_shape_signature() {
    let tests = [false, true].map(|build| TscInput {
        sub_scenario: format!(
            "source edit after changing stripInternal {}",
            if build { "build" } else { "incremental" }
        ),
        cwd: PROJECT.into(),
        files: file_map! {
            "/home/src/workspaces/project/tsconfig.json" => r#"{
					"compilerOptions": {
						"composite": true, "declaration": true, "emitDeclarationOnly": true,
						"strict": true, "stripInternal": true,
						"outDir": "dist"
					},
					"files": ["a.ts", "b.ts"]
				}"#,
            "/home/src/workspaces/project/a.ts" => "export class Result {\n    /** @internal */\n    value = \"\";\n}\n",
            "/home/src/workspaces/project/b.ts" => "import { Result } from './a';\nexport const forwarded = new Result().value;\n",
        },
        command_line_args: if build {
            args!["--build", "--verbose"]
        } else {
            args!["--project", ".", "--listEmittedFiles"]
        },
        edits: vec![
            TscEdit {
                caption: "disable stripInternal without changing source files".into(),
                edit: edit(|sys| {
                    sys.replace_file_text(
                        "/home/src/workspaces/project/tsconfig.json",
                        r#""stripInternal": true"#,
                        r#""stripInternal": false"#,
                    );
                }),
                ..Default::default()
            },
            no_change(),
            TscEdit {
                caption: "restore the original declaration shape with a source edit".into(),
                edit: edit(|sys| {
                    sys.replace_file_text(
                        "/home/src/workspaces/project/a.ts",
                        "    /** @internal */\n    value = \"\";\n",
                        "",
                    );
                }),
                ..Default::default()
            },
            no_change(),
            TscEdit {
                caption: "force rebuild".into(),
                command_line_args: Some(args!["--build", "--verbose", "--force"]),
                ..Default::default()
            },
            no_change(),
        ],
        ..Default::default()
    });
    run_tsc_inputs("compilerOptionChanges", tests.into(), WatchFilter::NonWatch);
}

/// The text of a list of strings as Go's `json.Marshal` with the indent
/// `"    "` writes it at `depth`.
fn list_json(list: &[&str], depth: usize) -> String {
    if list.is_empty() {
        return "[]".to_string();
    }
    let indent = "    ".repeat(depth);
    let items: Vec<String> = list
        .iter()
        .map(|item| format!("{indent}    \"{item}\""))
        .collect();
    format!("[\n{}\n{indent}]", items.join(",\n"))
}

/// A JSON object at `depth`, with the keys in their order.
fn object_json(entries: impl Iterator<Item = (&'static str, String)>, depth: usize) -> String {
    let indent = "    ".repeat(depth);
    let entries: Vec<String> = entries
        .map(|(key, value)| format!("{indent}    \"{key}\": {value}"))
        .collect();
    format!("{{\n{}\n{indent}}}", entries.join(",\n"))
}

// Go: tscbuild_test.go:1327 testCompilerOptionChanges (the func literal `config`)
/// The tsconfig.json of `test` with this value of its option.
fn config_text(test: &OptionChange, roots: &[&str], value: Option<Value>) -> String {
    let mut options: BTreeMap<&'static str, Value> = BTreeMap::from([
        ("strict", Bool(true)),
        ("target", Text("es2020")),
        ("module", Text("esnext")),
        ("moduleResolution", Text("bundler")),
        ("composite", Bool(true)),
        ("declaration", Bool(true)),
        ("emitDeclarationOnly", Bool(true)),
        ("lib", List(&["es2020"])),
        ("rootDir", Text(".")),
        ("outDir", Text("dist")),
    ]);
    options.extend(test.options.iter().copied());
    match value {
        None => options.remove(test.option),
        Some(value) => options.insert(test.option, value),
    };
    let options = options.into_iter().map(|(name, value)| {
        let text = match value {
            Null => "null".to_string(),
            Bool(value) => value.to_string(),
            Text(text) => format!("\"{text}\""),
            List(list) => list_json(list, 2),
            Paths(paths) => object_json(
                paths.iter().map(|(name, list)| (*name, list_json(list, 3))),
                2,
            ),
        };
        (name, text)
    });
    let members = [
        ("compilerOptions", object_json(options, 1)),
        ("files", list_json(roots, 1)),
    ];
    object_json(members.into_iter(), 0)
}

/// Go `path.Join(project, "producer", file)`.
fn producer_path(file: &str) -> String {
    match file.strip_prefix("../") {
        Some(file) => format!("{PROJECT}/{file}"),
        None => format!("{PROJECT}/producer/{}", file.trim_start_matches("./")),
    }
}

// Go: tscbuild_test.go:1301 testCompilerOptionChanges
fn test_compiler_option_changes(tests: Vec<OptionChange>) {
    let mut inputs = Vec::new();
    for test in tests {
        let is_root = |file: &&String| {
            !file.starts_with('/')
                && !file.starts_with("../")
                && !file.contains("node_modules/")
                && (file.ends_with(".ts") || file.ends_with(".tsx") || file.ends_with(".js"))
        };
        // The files are in a BTreeMap, so they are sorted.
        let roots: Vec<&str> = match &test.roots {
            Some(roots) => roots.clone(),
            None => test
                .files
                .keys()
                .filter(is_root)
                .map(String::as_str)
                .collect(),
        };
        let name = if test.name.is_empty() {
            test.option
        } else {
            &test.name
        };
        for direction in 0..2 {
            let before = config_text(&test, &roots, test.values[direction]);
            let after = config_text(&test, &roots, test.values[1 - direction]);
            for build in [false, true] {
                let mut files: FileMap = test
                    .files
                    .iter()
                    .map(|(file, content)| {
                        let path = if file.starts_with('/') {
                            file.clone()
                        } else {
                            producer_path(file)
                        };
                        (path, content.clone())
                    })
                    .collect();
                files.insert(producer_path("tsconfig.json"), before.clone().into());
                let after = after.clone();
                inputs.push(TscInput {
                    sub_scenario: format!(
                        "{name} {} direction {direction}",
                        if build { "build" } else { "incremental" }
                    ),
                    cwd: PROJECT.into(),
                    files,
                    command_line_args: producer_args(build),
                    edits: vec![
                        no_change(),
                        TscEdit {
                            caption: format!(
                                "change {} without changing source files",
                                test.option
                            ),
                            edit: edit(move |sys| {
                                sys.write_file_no_error(&producer_path("tsconfig.json"), &after);
                            }),
                            ..Default::default()
                        },
                        no_change(),
                        TscEdit {
                            caption: "force rebuild with the same compiler options".into(),
                            command_line_args: Some(args![
                                "--build",
                                "producer",
                                "--verbose",
                                "--force"
                            ]),
                            ..Default::default()
                        },
                        no_change(),
                    ],
                    ..Default::default()
                });
            }
        }
    }
    run_tsc_inputs("compilerOptionChanges", inputs, WatchFilter::NonWatch);
}

/// The command line that makes the project `producer`.
fn producer_args(build: bool) -> Vec<String> {
    if build {
        args!["--build", "producer", "--verbose"]
    } else {
        args!["--project", "producer", "--listEmittedFiles"]
    }
}

const FALSE_TRUE: [Option<Value>; 2] = [Some(Bool(false)), Some(Bool(true))];

// Go: tscbuild_test.go:1376 TestBuildModuleDetectionOptionChanges
#[test]
fn build_module_detection_option_changes() {
    let test = |name: &str, files: FileMap| OptionChange {
        option: "moduleDetection",
        name: name.into(),
        values: [Some(Text("legacy")), Some(Text("force"))],
        files,
        ..Default::default()
    };
    test_compiler_option_changes(vec![
        test("moduleDetection empty", file_map! {"index.ts" => ""}),
        test(
            "moduleDetection comment",
            file_map! {"index.ts" => "// A file with no statements.\n"},
        ),
        test(
            "moduleDetection ambient module",
            file_map! {"index.ts" => "declare module 'input' { export const value: number; }\n"},
        ),
        OptionChange {
            options: vec![
                ("allowJs", Bool(true)),
                ("emitDeclarationOnly", Bool(false)),
            ],
            ..test(
                "moduleDetection CommonJS",
                file_map! {"index.js" => "exports.value = 1;\n"},
            )
        },
    ]);
}

// Go: tscbuild_test.go:1391 TestBuildTypeCheckingOptionChanges
#[test]
fn build_type_checking_option_changes() {
    let nullable = file_map! {
        "index.ts" => "declare const input: string | undefined;\nexport const result = input;\n",
    };
    let test = |option: &'static str, files: FileMap| OptionChange {
        option,
        values: FALSE_TRUE,
        files,
        ..Default::default()
    };
    let lib = get_test_lib_path_for("es2020");
    test_compiler_option_changes(vec![
        OptionChange {
            options: vec![("strictPropertyInitialization", Bool(false))],
            ..test("strictNullChecks", nullable.clone())
        },
        test("strict", nullable.clone()),
        OptionChange {
            name: "strict default".into(),
            values: [None, Some(Bool(false))],
            ..test("strict", nullable.clone())
        },
        OptionChange {
            name: "strict overridden".into(),
            options: vec![("strictNullChecks", Bool(true))],
            ..test("strict", nullable)
        },
        test(
            "noUncheckedIndexedAccess",
            file_map! {"index.ts" => "declare const input: { [key: string]: number };\nexport const result = input.value;\n"},
        ),
        test(
            "strictBindCallApply",
            file_map! {
                "index.ts" => "declare function input(value: string): number;\nexport const result = input.bind(null, 'hello');\n",
                lib.clone() => tsc_default_lib_content() + &dedent(r"
					interface Function { bind(thisArg: any, ...args: any[]): any; }
					interface CallableFunction {
						bind<T, A0, A extends any[], R>(this: (this: T, arg: A0, ...args: A) => R, thisArg: T, arg: A0): (...args: A) => R;
					}"),
            },
        ),
        test(
            "strictBuiltinIteratorReturn",
            file_map! {
                "index.ts" => "export const result = new Set<string>().values().next().value;\n",
                lib => tsc_default_lib_content() + &dedent(r"
					type BuiltinIteratorReturn = intrinsic;
					interface Set<T> {
						values(): { next(): { value: T; done?: false } | { value: BuiltinIteratorReturn; done: true } };
					}
					declare const Set: { new<T>(): Set<T> };"),
            },
        ),
        test(
            "useUnknownInCatchVariables",
            file_map! {"index.ts" => "export function result() { try { throw 1; } catch (error) { return error; } }\n"},
        ),
        test(
            "noImplicitAny",
            file_map! {"index.ts" => "export function result() { let value; value = 1; return value; }\n"},
        ),
        test(
            "noImplicitThis",
            file_map! {"index.ts" => "export const result = { value: 1, get() { return this.value; } };\n"},
        ),
        test(
            "strictFunctionTypes",
            file_map! {"index.ts" => dedent(r"
				interface Animal { name: string; }
				interface Dog extends Animal { bark(): void; }
				declare function infer<T>(a: (value: T) => void, b: (value: T) => void): T;
				declare const animal: (value: Animal) => void;
				declare const dog: (value: Dog) => void;
				export const result = infer(animal, dog);")},
        ),
        OptionChange {
            name: "decorator nullability".into(),
            options: vec![
                ("strictPropertyInitialization", Bool(false)),
                ("emitDeclarationOnly", Bool(false)),
                ("experimentalDecorators", Bool(true)),
                ("emitDecoratorMetadata", Bool(true)),
            ],
            ..test(
                "strictNullChecks",
                file_map! {"index.ts" => "declare function decorate(value: any): any;\n@decorate\nexport class Result { constructor(value: string | null) {} }\n"},
            )
        },
    ]);
}

// Go: tscbuild_test.go:1444 TestBuildModuleSuffixesOptionChanges
#[test]
fn build_module_suffixes_option_changes() {
    test_compiler_option_changes(vec![OptionChange {
        option: "moduleSuffixes",
        values: [Some(List(&["", ".native"])), Some(List(&[".native", ""]))],
        files: file_map! {
            "index.ts" => "import { make } from './factory';\nexport const result = make();\n",
            "factory.ts" => "import { Value } from './input';\nexport function make() { return new Value(); }\n",
            "input.ts" => "export class Value { private field = 1; }\n",
            "input.native.ts" => "export class Value { private field = 2; }\n",
        },
        ..Default::default()
    }]);
}

// Go: tscbuild_test.go:1459 TestBuildTargetOptionDiagnostics
#[test]
fn build_target_option_diagnostics() {
    test_compiler_option_changes(vec![OptionChange {
        option: "target",
        values: [Some(Text("es2015")), Some(Text("es2020"))],
        files: file_map! {"index.ts" => "export const result = 1n;\n"},
        ..Default::default()
    }]);
}

// Go: tscbuild_test.go:1469 TestBuildModuleOptionDiagnostics
#[test]
fn build_module_option_diagnostics() {
    let values = [Some(Text("esnext")), Some(Text("commonjs"))];
    test_compiler_option_changes(vec![
        OptionChange {
            option: "module",
            name: "module top-level await".into(),
            values,
            files: file_map! {"index.ts" => "export const result = await 1;\n"},
            ..Default::default()
        },
        OptionChange {
            option: "module",
            name: "module import attributes".into(),
            values,
            roots: Some(vec!["index.ts", "data.json"]),
            files: file_map! {
                "index.ts" => "import value from './data.json' with { type: 'json' };\nexport { value };\n",
                "data.json" => r#"{"value":1}"#,
            },
            ..Default::default()
        },
    ]);
}

// Go: tscbuild_test.go:1487 TestBuildImportHelpersOptionDiagnostics
#[test]
fn build_import_helpers_option_diagnostics() {
    test_compiler_option_changes(vec![OptionChange {
        option: "importHelpers",
        values: FALSE_TRUE,
        options: vec![
            ("target", Text("es2015")),
            ("emitDeclarationOnly", Bool(false)),
        ],
        files: file_map! {
            "index.ts" => "export async function result() { return 1; }\n",
            get_test_lib_path_for("es2020") => tsc_default_lib_content() + "\ninterface Promise<T> { then<U>(callback: (value: T) => U): Promise<U>; }\n",
        },
        ..Default::default()
    }]);
}

// Go: tscbuild_test.go:1501 TestBuildReactNamespaceOptionDiagnostics
#[test]
fn build_react_namespace_option_diagnostics() {
    test_compiler_option_changes(vec![OptionChange {
        option: "reactNamespace",
        values: [Some(Text("React")), Some(Text("Other"))],
        options: vec![("jsx", Text("react"))],
        files: file_map! {"index.tsx" => dedent(r"
				declare namespace React {
					function createElement(...args: any[]): any;
					namespace JSX { interface Element {} interface IntrinsicElements { div: {} } }
				}
				export const result = <div />;")},
        ..Default::default()
    }]);
}

// Go: tscbuild_test.go:1517 TestBuildPreserveConstEnumsOptionDiagnostics
#[test]
fn build_preserve_const_enums_option_diagnostics() {
    test_compiler_option_changes(vec![
        OptionChange {
            option: "preserveConstEnums",
            name: "preserveConstEnums namespace order".into(),
            values: FALSE_TRUE,
            files: file_map! {"index.ts" => "export namespace Value { export const enum Field { One } }\nexport class Value {}\n"},
            ..Default::default()
        },
        OptionChange {
            option: "preserveConstEnums",
            name: "preserveConstEnums namespace merge".into(),
            values: FALSE_TRUE,
            options: vec![("moduleDetection", Text("legacy"))],
            files: file_map! {
                "index.ts" => "namespace Value { export const enum Field { One } }\n",
                "other.ts" => "class Value {}\n",
            },
            ..Default::default()
        },
    ]);
}

// Go: tscbuild_test.go:1535 TestBuildLibOrderOptionChanges
#[test]
fn build_lib_order_option_changes() {
    let values = [
        Some(List(&["es5", "es2015.symbol"])),
        Some(List(&["es2015.symbol", "es5"])),
    ];
    test_compiler_option_changes(vec![
        OptionChange {
            option: "lib",
            values,
            options: vec![("libReplacement", Bool(true))],
            roots: Some(vec!["index.ts"]),
            files: file_map! {
                "index.ts" => "export const result = input();\n",
                "node_modules/@typescript/lib-es5/package.json" => r#"{"name":"@typescript/lib-es5","types":"index.d.ts"}"#,
                "node_modules/@typescript/lib-es5/index.d.ts" => tsc_default_lib_content() + "\ndeclare function input(): 'first';\n",
                "node_modules/@typescript/lib-es2015/package.json" => r#"{"name":"@typescript/lib-es2015"}"#,
                "node_modules/@typescript/lib-es2015/symbol.d.ts" => "/// <reference no-default-lib=\"true\" />\ndeclare function input(): 'second';\n",
            },
            ..Default::default()
        },
        OptionChange {
            option: "lib",
            name: "bundled lib order".into(),
            values,
            files: file_map! {
                "index.ts" => "export const result = input();\n",
                get_test_lib_path_for("es5") => tsc_default_lib_content() + "\ndeclare function input(): 'first';\n",
                get_test_lib_path_for("es2015.symbol") => "/// <reference no-default-lib=\"true\" />\ndeclare function input(): 'second';\n",
            },
            ..Default::default()
        },
    ]);
}

// Go: tscbuild_test.go:1561 TestBuildNoLibOptionChanges
#[test]
fn build_no_lib_option_changes() {
    test_compiler_option_changes(vec![OptionChange {
        option: "noLib",
        values: FALSE_TRUE,
        options: vec![("lib", Null)],
        files: file_map! {
            "index.ts" => "export const result = input();\n",
            "globals.d.ts" => "interface Boolean {} interface Function {} interface CallableFunction {} interface NewableFunction {} interface IArguments {} interface Number {} interface Object {} interface RegExp {} interface String {} interface Array<T> {} interface ReadonlyArray<T> {}\n",
            get_test_lib_path_for("es2020.full") => tsc_default_lib_content() + "\ndeclare function input(): 'library';\n",
        },
        ..Default::default()
    }]);
}

// Go: tscbuild_test.go:1576 TestBuildEmitOptionChanges
#[test]
fn build_emit_option_changes() {
    let const_enum = file_map! {
        "index.ts" => "const enum Value { Result = 1 }\nexport const result = Value.Result;\n",
    };
    let node_next = vec![
        ("module", Text("nodenext")),
        ("moduleResolution", Text("nodenext")),
    ];
    let inferred_import = file_map! {
        "package.json" => r#"{"type":"module"}"#,
        "index.ts" => "import { make } from './factory.js';\nexport const result = make();\n",
        "factory.ts" => "import { Thing } from './thing.js';\nexport function make() { return new Thing(); }\n",
        "thing.ts" => "export class Thing { private field = 1; }\n",
    };
    test_compiler_option_changes(vec![
        OptionChange {
            option: "isolatedDeclarations",
            values: FALSE_TRUE,
            files: file_map! {"index.ts" => "export const result = 1 + 2;\n"},
            ..Default::default()
        },
        OptionChange {
            option: "jsxFactory",
            values: [Some(Text("A.create")), Some(Text("B.create"))],
            options: vec![("jsx", Text("react"))],
            files: file_map! {"index.tsx" => dedent(r"
				declare namespace A { function create(...args: any[]): any; namespace JSX { interface Element { a: string; } interface IntrinsicElements { div: {}; } } }
				declare namespace B { function create(...args: any[]): any; namespace JSX { interface Element { b: number; } interface IntrinsicElements { div: {}; } } }
				export const result = <div />;")},
            ..Default::default()
        },
        OptionChange {
            option: "jsxFragmentFactory",
            values: [Some(Text("A.Fragment")), Some(Text("B.Fragment"))],
            options: vec![
                ("jsx", Text("react")),
                ("jsxFactory", Text("A.create")),
                ("emitDeclarationOnly", Bool(false)),
            ],
            files: file_map! {"index.tsx" => dedent(r"
				declare namespace A { function create(...args: any[]): any; const Fragment: any; namespace JSX { interface Element {} interface IntrinsicElements { div: {}; } } }
				declare namespace B { const Fragment: any; }
				export const result = <><div /></>;")},
            ..Default::default()
        },
        OptionChange {
            option: "isolatedModules",
            values: FALSE_TRUE,
            options: vec![("emitDeclarationOnly", Bool(false))],
            files: const_enum.clone(),
            ..Default::default()
        },
        OptionChange {
            option: "isolatedModules",
            name: "isolatedModules preserveConstEnums".into(),
            values: FALSE_TRUE,
            options: vec![
                ("emitDeclarationOnly", Bool(false)),
                ("preserveConstEnums", Bool(true)),
            ],
            files: const_enum,
            ..Default::default()
        },
        OptionChange {
            option: "rewriteRelativeImportExtensions",
            values: FALSE_TRUE,
            options: vec![
                ("emitDeclarationOnly", Bool(false)),
                ("allowImportingTsExtensions", Bool(true)),
            ],
            files: file_map! {
                "index.ts" => "export { result } from './other.ts';\n",
                "other.ts" => "export const result = 1;\n",
            },
            ..Default::default()
        },
        OptionChange {
            option: "rewriteRelativeImportExtensions",
            name: "rewriteRelativeImportExtensions inferred imports".into(),
            values: FALSE_TRUE,
            files: inferred_import.clone(),
            options: node_next.clone(),
            ..Default::default()
        },
        OptionChange {
            option: "allowImportingTsExtensions",
            values: FALSE_TRUE,
            options: node_next,
            files: inferred_import,
            ..Default::default()
        },
    ]);
}

// Go: tscbuild_test.go:1632 TestBuildResolutionOptionChanges
#[test]
fn build_resolution_option_changes() {
    const MAKE: &str = "import { make } from './factory';\nexport const result = make();\n";
    const MAKE_THING: &str =
        "import { Thing } from './thing';\nexport function make() { return new Thing(); }\n";
    const THING: &str = "export class Thing { private field = 1; }\n";
    const INPUT: &str = "export const result = input();\n";
    // The project and a directory `external` beside it.
    let external = || {
        file_map! {
            "index.ts" => "import { make } from '../external/factory';\nexport const result = make();\n",
            "../external/factory.ts" => MAKE_THING,
            "../external/thing.ts" => THING,
        }
    };
    // A package with a type that is not in its exports.
    let nested = || {
        file_map! {
            "index.ts" => MAKE,
            "factory.ts" => "import { Thing } from './node_modules/fixture/deep/nested/thing';\nexport function make() { return new Thing(); }\n",
            "node_modules/fixture/deep/nested/thing.d.ts" => "export class Thing { private field; }\n",
        }
    };
    let with = |mut files: FileMap, more: FileMap| {
        files.extend(more);
        files
    };
    let mut tests = vec![
        OptionChange {
            option: "paths",
            values: [
                Some(Paths(&[("short", &["../external/thing.ts"])])),
                Some(Paths(&[("renamed", &["../external/thing.ts"])])),
            ],
            options: vec![("rootDir", Text(".."))],
            roots: Some(vec!["index.ts"]),
            files: external(),
            ..Default::default()
        },
        OptionChange {
            option: "resolvePackageJsonImports",
            values: FALSE_TRUE,
            options: vec![("rootDir", Text(".."))],
            roots: Some(vec!["index.ts"]),
            files: with(
                external(),
                file_map! {"../package.json" => r##"{"imports":{"#thing":"./external/thing.ts"}}"##},
            ),
            ..Default::default()
        },
        OptionChange {
            option: "customConditions",
            values: [Some(List(&[])), Some(List(&["custom"]))],
            roots: Some(vec!["index.ts", "factory.ts"]),
            files: with(
                nested(),
                file_map! {
                    "node_modules/fixture/unused.d.ts" => "export {};\n",
                    "node_modules/fixture/package.json" => r#"{"name":"fixture","version":"1.0.0","exports":{"./special":{"custom":"./deep/nested/thing.d.ts","default":"./unused.d.ts"},"./fallback":"./deep/nested/thing.d.ts"}}"#,
                },
            ),
            ..Default::default()
        },
        OptionChange {
            option: "resolvePackageJsonExports",
            values: FALSE_TRUE,
            roots: Some(vec!["index.ts", "factory.ts"]),
            files: with(
                nested(),
                file_map! {"node_modules/fixture/package.json" => r#"{"name":"fixture","version":"1.0.0","exports":{"./short":"./deep/nested/thing.d.ts"}}"#},
            ),
            ..Default::default()
        },
        OptionChange {
            option: "rootDirs",
            values: [Some(List(&[])), Some(List(&["./src", "./generated"]))],
            files: file_map! {
                "src/index.ts" => "import { make } from '../generated/factory';\nexport const result = make();\n",
                "generated/factory.ts" => MAKE_THING,
                "generated/thing.ts" => THING,
            },
            ..Default::default()
        },
        OptionChange {
            option: "moduleResolution",
            values: [Some(Text("node16")), Some(Text("nodenext"))],
            options: vec![("module", Text("nodenext")), ("rootDir", Text(".."))],
            roots: Some(vec!["index.ts"]),
            files: with(
                external(),
                file_map! {"../package.json" => r##"{"imports":{"#/thing":"./external/thing.ts"}}"##},
            ),
            ..Default::default()
        },
        OptionChange {
            option: "types",
            values: [
                Some(List(&["first", "second"])),
                Some(List(&["second", "first"])),
            ],
            roots: Some(vec!["index.ts"]),
            files: file_map! {
                "index.ts" => INPUT,
                "node_modules/@types/first/index.d.ts" => "declare function input(): 'first';\n",
                "node_modules/@types/second/index.d.ts" => "declare function input(): 'second';\n",
            },
            ..Default::default()
        },
        OptionChange {
            option: "typeRoots",
            values: [
                Some(List(&["./types-a", "./types-b"])),
                Some(List(&["./types-b", "./types-a"])),
            ],
            options: vec![("types", List(&["*"]))],
            roots: Some(vec!["index.ts"]),
            files: file_map! {
                "index.ts" => INPUT,
                "types-a/first/index.d.ts" => "declare function input(): 'first';\n",
                "types-b/second/index.d.ts" => "declare function input(): 'second';\n",
            },
            ..Default::default()
        },
        OptionChange {
            option: "allowArbitraryExtensions",
            values: FALSE_TRUE,
            files: file_map! {
                "index.ts" => "import { input } from './styles.css';\nexport const result = input;\n",
                "styles.d.css.ts" => "export declare const input: { value: string };\n",
            },
            ..Default::default()
        },
        OptionChange {
            option: "deduplicatePackages",
            values: FALSE_TRUE,
            roots: Some(vec!["index.ts"]),
            files: file_map! {
                "index.ts" => "import { input as a } from 'first';\nimport { input as b } from 'second';\nexport const result = [a, b];\n",
                "node_modules/first/package.json" => r#"{"name":"first","version":"1.0.0","types":"index.d.ts"}"#,
                "node_modules/first/index.d.ts" => "export { input } from 'dependency';\n",
                "node_modules/first/node_modules/dependency/package.json" => r#"{"name":"dependency","version":"1.0.0","types":"index.d.ts"}"#,
                "node_modules/first/node_modules/dependency/index.d.ts" => "export const input: 'first';\n",
                "node_modules/second/package.json" => r#"{"name":"second","version":"1.0.0","types":"index.d.ts"}"#,
                "node_modules/second/index.d.ts" => "export { input } from 'dependency';\n",
                "node_modules/second/node_modules/dependency/package.json" => r#"{"name":"dependency","version":"1.0.0","types":"index.d.ts"}"#,
                "node_modules/second/node_modules/dependency/index.d.ts" => "export const input: 'second';\n",
            },
            ..Default::default()
        },
    ];
    for mut test in tests.clone() {
        test.values = match test.option {
            "paths" | "rootDirs" | "customConditions" => [None, test.values[1]],
            "moduleResolution" | "resolvePackageJsonExports" | "resolvePackageJsonImports" => {
                [None, test.values[0]]
            }
            _ => continue,
        };
        test.name = format!("{} unset", test.option);
        tests.push(test);
    }
    test_compiler_option_changes(tests);
}

// Go: tscbuild_test.go:1745 TestBuildInheritedPathsBasePath
#[test]
fn build_inherited_paths_base_path() {
    fn config(base: &str) -> String {
        format!(
            r#"{{
					"extends": "../configs/{base}/base.json",
					"compilerOptions": {{
						"strict": true, "module": "esnext", "moduleResolution": "bundler",
						"composite": true, "declaration": true, "emitDeclarationOnly": true,
						"rootDir": "..", "outDir": "dist"
					}},
					"files": ["index.ts"]
				}}"#
        )
    }

    let mut tests = Vec::new();
    for build in [false, true] {
        for (initial_base, next_base) in [("first", "second"), ("second", "first")] {
            tests.push(TscInput {
                sub_scenario: format!(
                    "inherited paths base {initial_base} to {next_base} {}",
                    if build { "build" } else { "incremental" }
                ),
                cwd: PROJECT.into(),
                files: file_map! {
                    producer_path("tsconfig.json") => config(initial_base),
                    producer_path("../configs/first/base.json") => r#"{"compilerOptions":{"paths":{"short":["./thing.ts"]}}}"#,
                    producer_path("../configs/second/base.json") => r#"{"compilerOptions":{"paths":{"short":["./thing.ts"]}}}"#,
                    producer_path("../configs/first/thing.ts") => "export class Thing { private field = 1; }\n",
                    producer_path("../configs/second/thing.ts") => "export class Thing { private field = 2; }\n",
                    producer_path("factory.ts") => "import { Thing } from '../configs/first/thing';\nexport function make() { return new Thing(); }\n",
                    producer_path("index.ts") => "import { make } from './factory';\nexport const result = make();\n",
                },
                command_line_args: producer_args(build),
                edits: vec![
                    no_change(),
                    TscEdit {
                        caption: "change extends without changing paths or source files".into(),
                        edit: edit(move |sys| {
                            sys.write_file_no_error(
                                &producer_path("tsconfig.json"),
                                &config(next_base),
                            );
                        }),
                        ..Default::default()
                    },
                    no_change(),
                    TscEdit {
                        caption: "force rebuild".into(),
                        command_line_args: Some(args![
                            "--build",
                            "producer",
                            "--verbose",
                            "--force"
                        ]),
                        ..Default::default()
                    },
                    no_change(),
                ],
                ..Default::default()
            });
        }
    }
    run_tsc_inputs("compilerOptionChanges", tests, WatchFilter::NonWatch);
}
