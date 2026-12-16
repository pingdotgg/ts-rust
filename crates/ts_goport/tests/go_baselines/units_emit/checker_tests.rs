//! Ports of internal/checker/checker_test.go tests:
//! TestGetTypeAtLocationOfTypeOnlyImportClause (ts#64468) and
//! TestGetTypeAtLocationOfTypeReferenceName (ts#65761). The older
//! TestGetSymbolAtLocation is in `program_tests.rs`.
//!
//! Each test builds a program, so it runs in a child process of its own
//! (see `childprog`).

use super::childprog::{in_child, install_map_fs, new_program_with_config, source_file};
use crate::support::vfstest::MapFs;
use ts_goport::frontend::bundled;
use ts_goport::frontend::compiler::{CompilerHost, new_compiler_host};
use ts_goport::frontend::tsoptions::{ParseConfigHost, get_parsed_command_line_of_config_file};
use ts_goport::frontend::vfs::Fs;
use ts_goport::gostd::context;
use ts_goport::prelude::*;
use ts_goport::program::ls_program;

/// Go passes the compiler host, which is also a `tsoptions.ParseConfigHost`.
/// This forwards the two methods (as `program_tests.rs` does).
struct HostAsParseConfigHost(Rc<dyn CompilerHost>);

impl ParseConfigHost for HostAsParseConfigHost {
    fn fs(&self) -> Rc<dyn Fs> {
        self.0.fs()
    }
    fn get_current_directory(&self) -> String {
        self.0.get_current_directory()
    }
}

// Go: checker/checker_test.go:65 TestGetTypeAtLocationOfTypeOnlyImportClause
#[test]
fn test_get_type_at_location_of_type_only_import_clause() {
    in_child(
        module_path!(),
        "test_get_type_at_location_of_type_only_import_clause",
        || {
            let map_fs = MapFs::from_map(
                [
                    (
                        "/types.ts",
                        "export type U = number;
export default interface D { x: number }",
                    ),
                    (
                        "/main.ts",
                        r#"import type { U } from "./types";
import type * as types from "./types";
import { U as V } from "./types";
import type D from "./types";
export const u: U = 1;
export const v: V = 1;
export type W = types.U;
export type E = D;"#,
                    ),
                    (
                        "/tsconfig.json",
                        r#"
				{
					"compilerOptions": {},
					"files": ["types.ts", "main.ts"]
				}
			"#,
                    ),
                ],
                false, /*useCaseSensitiveFileNames*/
            );
            install_map_fs(&map_fs, "/");
            let fs = bundled::wrap_fs(map_fs.fs());

            let cd = "/";
            let host = new_compiler_host(cd, fs, &bundled::lib_path(), None, None, None);

            let (parsed, errors) = get_parsed_command_line_of_config_file(
                "/tsconfig.json",
                Some(&CompilerOptions::default()),
                None,
                &HostAsParseConfigHost(host),
                None,
            );
            assert_eq!(errors.len(), 0, "Expected no errors in parsed command line");

            let p =
                new_program_with_config(map_fs.fs(), cd, Rc::new(parsed.expect("parsed config")));
            let _current = ls_program::enter(&p);
            ls_program::bind_source_files(&p);
            let (c, done) = ls_program::get_type_checker(&p, &context::background());
            let file = source_file(&p, "/main.ts").root;
            let import_clause_at = |index: usize| file.statements().get(index).import_clause();
            // An import clause without a default binding has no symbol of its own. A type-only one
            // should get the same type as the equivalent regular import instead of crashing.
            let regular = c.borrow_mut().get_type_at_location(import_clause_at(2));
            for index in [0, 1] {
                let typ = c.borrow_mut().get_type_at_location(import_clause_at(index));
                assert!(
                    typ.is_some(),
                    "Expected type of import clause {index} to be non-nil"
                );
                assert_eq!(typ, regular);
            }

            let default_clause = c.borrow_mut().get_type_at_location(import_clause_at(3));
            let default_reference = c
                .borrow_mut()
                .get_type_at_location(file.statements().get(7).type_());
            assert_eq!(default_clause, default_reference);
            done.call();
        },
    );
}

// Go: checker/checker_test.go:123 TestGetTypeAtLocationOfTypeReferenceName
#[test]
fn test_get_type_at_location_of_type_reference_name() {
    in_child(
        module_path!(),
        "test_get_type_at_location_of_type_reference_name",
        || {
            let map_fs = MapFs::from_map(
                [
                    (
                        "/foo.ts",
                        r#"interface Foo { a: number }
declare namespace NS { interface Bar { b: string } }
export declare let x: Foo;
export declare let y: NS.Bar;
export declare class C implements NS.Bar { b: string }"#,
                    ),
                    (
                        "/tsconfig.json",
                        r#"
				{
					"compilerOptions": { "strict": true, "noEmit": true },
					"files": ["foo.ts"]
				}
			"#,
                    ),
                ],
                false, /*useCaseSensitiveFileNames*/
            );
            install_map_fs(&map_fs, "/");
            let fs = bundled::wrap_fs(map_fs.fs());

            let cd = "/";
            let host = new_compiler_host(cd, fs, &bundled::lib_path(), None, None, None);

            let (parsed, errors) = get_parsed_command_line_of_config_file(
                "/tsconfig.json",
                Some(&CompilerOptions::default()),
                None,
                &HostAsParseConfigHost(host),
                None,
            );
            assert_eq!(errors.len(), 0, "Expected no errors in parsed command line");

            let p =
                new_program_with_config(map_fs.fs(), cd, Rc::new(parsed.expect("parsed config")));
            let _current = ls_program::enter(&p);
            ls_program::bind_source_files(&p);
            let (c, done) = ls_program::get_type_checker(&p, &context::background());
            let file = source_file(&p, "/foo.ts").root;
            let variable_type_at = |index: usize| {
                file.statements()
                    .get(index)
                    .declaration_list()
                    .declarations()
                    .nodes()
                    .get(0)
                    .type_()
            };

            let foo_reference = variable_type_at(2);
            let foo_type = c.borrow_mut().get_type_at_location(foo_reference);
            assert_eq!(c.borrow_mut().type_to_string(foo_type), "Foo");

            let bar_reference = variable_type_at(3);
            let bar_type = c.borrow_mut().get_type_at_location(bar_reference);
            assert!(!c.borrow().is_type_any(bar_type));

            let implements_name = get_heritage_clause_element_name(
                get_implements_heritage_clause_elements(file.statements().get(4)).get(0),
            );

            // Names within a type reference should get the declared type of the referenced symbol.
            for (node, expected) in [
                (foo_reference.type_name(), foo_type),
                (bar_reference.type_name(), bar_type),
                (bar_reference.type_name().right(), bar_type),
                (implements_name, bar_type),
                (implements_name.right(), bar_type),
            ] {
                assert_eq!(
                    c.borrow_mut().get_type_at_location(node),
                    expected,
                    "Unexpected type for {:?}",
                    get_text_of_node(node)
                );
            }
            done.call();
        },
    );
}
