//! Port of internal/testutil/emittestutil/emittestutil.go.

use super::parsetestutil::{check_diagnostics_message, parse_type_script};
use ts_goport::ast::source_file_language_variant;
use ts_goport::frontend::parser::SourceFileParseOptions;
use ts_goport::frontend::tspath::Path;
use ts_goport::prelude::*;

/// Go `factory.NewSourceFile(ast.SourceFileParseOptions{FileName: "/file.ts",
/// Path: "/file.ts"}, "", statements, endOfFileToken)`.
pub(crate) fn new_source_file(
    f: &NodeFactory,
    statements: NodeList,
    end_of_file_token: Node,
) -> Node {
    let options = SourceFileParseOptions {
        file_name: "/file.ts".to_string(),
        path: Path("/file.ts".to_string()),
        ..Default::default()
    };
    f.new_source_file(&options, "", statements, end_of_file_token)
}

// Go: testutil/emittestutil/emittestutil.go:15 CheckEmit
/// Checks that pretty-printing the given file matches the expected output.
pub(crate) fn check_emit(
    emit_context: Option<Rc<EmitContext>>,
    file: Node,
    expected: &str,
) -> Result<(), String> {
    let mut printer = new_printer(
        PrinterOptions {
            new_line: NewLineKind::LF,
            ..Default::default()
        },
        PrintHandlers::default(),
        emit_context,
    );
    let text = printer.emit_source_file_exported(file);
    let actual = text.strip_suffix('\n').unwrap_or(&text);
    if expected != actual {
        return Err(format!(
            "assertion failed: expected != actual\n  expected: {expected:?}\n  actual:   {actual:?}"
        ));
    }
    let jsx = source_file_language_variant(file) == LanguageVariant::JSX;
    let file2 = parse_type_script(&text, jsx);
    check_diagnostics_message(file2, "error on reparse: ")
}
