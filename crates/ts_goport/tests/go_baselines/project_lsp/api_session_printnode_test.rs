//! Port of Go `internal/api/session_printnode_test.go` (ts#65447): the emit
//! nodes of `printNode`.

use ts_goport::api::{
    self, NodeIndexMap, PrintEmitNode, PrintNodeParams, PrintSynthesizedComment, encoder,
};
use ts_goport::ast::TextRange;
use ts_goport::astdata::SyntaxKind;
use ts_goport::core::Node;
use ts_goport::flags::ScriptKind;
use ts_goport::frontend::parser::{self, SourceFileParseOptions};
use ts_goport::frontend::tspath::Path;
use ts_goport::gostd::errors;
use ts_goport::printer::{EmitContext, EmitFlags, SynthesizedComment};

use super::api_util::nil_error;

// Go: session_printnode_test.go:16 encodePrintNodeForTest
fn encode_print_node_for_test() -> String {
    encode_statement_for_test("type T = { a: string; b: number };")
}

// Go: session_printnode_test.go:21 encodeStatementForTest
fn encode_statement_for_test(text: &'static str) -> String {
    let source_file = parser::parse_source_file(
        &SourceFileParseOptions {
            file_name: "/test.ts".to_string(),
            path: Path::from("/test.ts"),
            ..Default::default()
        },
        text,
        ScriptKind::TS,
    );
    let statement = source_file.root.statements().get(0);
    let (data, _) = nil_error(encoder::encode_node(statement, source_file.root));
    api::base64_std_encoding_encode_to_string(&data)
}

/// Go `[]PrintSynthesizedComment{{Kind: kind, Text: text}}`.
fn comment(kind: i32, text: &str) -> PrintSynthesizedComment {
    PrintSynthesizedComment {
        kind,
        text: text.to_string(),
        ..Default::default()
    }
}

/// Go `decodePrintNode(..)` of the test node with `assert.ErrorIs(t, err, ErrClientError)`.
fn client_error(emit_nodes: NodeIndexMap<PrintEmitNode>, name: &str) {
    let result = api::decode_print_node(
        &encode_print_node_for_test(),
        &emit_nodes,
        &Default::default(),
    );
    let err = result.err().unwrap_or_else(|| panic!("{name}: no error"));
    assert!(
        errors::is(&err, &api::ERR_CLIENT_ERROR),
        "{name}: {}",
        err.error()
    );
}

child_test! {
    // Go: session_printnode_test.go:32 TestDecodePrintNodeAppliesEmitNodes
    fn decode_print_node_applies_emit_nodes() {
        // The encoded root node is at index 1.
        let comments = vec![
            comment(SyntaxKind::SingleLineCommentTrivia.0.into(), " single line"),
            comment(SyntaxKind::MultiLineCommentTrivia.0.into(), " block "),
        ];
        let emit_node = PrintEmitNode {
            emit_flags: EmitFlags::SINGLE_LINE.0,
            leading_comments: comments.clone(),
            trailing_comments: comments.clone(),
        };
        let (node, emit_context) = nil_error(api::decode_print_node(
            &encode_print_node_for_test(),
            &vec![(1, Some(emit_node))],
            &Default::default(),
        ));
        assert_eq!(node.kind(), SyntaxKind::TypeAliasDeclaration);
        assert_eq!(emit_context.emit_flags(node), EmitFlags::SINGLE_LINE);
        assert_eq!(emit_context.get_synthetic_leading_comments(node).len(), comments.len());
        assert_eq!(emit_context.get_synthetic_trailing_comments(node).len(), comments.len());
    }
}

child_test! {
    // Go: session_printnode_test.go:50 TestDecodePrintNodeRejectsNullEmitNode
    fn decode_print_node_rejects_null_emit_node() {
        client_error(vec![(1, None)], "null");
    }
}

child_test! {
    // Go: session_printnode_test.go:57 TestDecodePrintNodeRejectsUnknownEmitNodeIndex
    fn decode_print_node_rejects_unknown_emit_node_index() {
        client_error(vec![(1 << 20, Some(Default::default()))], "unknown index");
    }
}

child_test! {
    // Go: session_printnode_test.go:64 TestDecodePrintNodeRejectsInvalidCommentKind
    fn decode_print_node_rejects_invalid_comment_kind() {
        for (name, kind) in [
            ("unknown", 0),
            ("identifier", SyntaxKind::Identifier.0.into()),
            ("negative", -1),
            (
                "out of range",
                1 << 16 | i32::from(SyntaxKind::SingleLineCommentTrivia.0),
            ),
        ] {
            let comments = vec![comment(kind, " comment")];
            let leading = PrintEmitNode {
                leading_comments: comments.clone(),
                ..Default::default()
            };
            let trailing = PrintEmitNode {
                trailing_comments: comments,
                ..Default::default()
            };
            client_error(vec![(1, Some(leading))], name);
            client_error(vec![(1, Some(trailing))], name);
        }
    }
}

// Go: session_printnode_test.go:95 printStatementWithComments
// printStatementWithComments decodes a statement the way handlePrintNode does, lets the caller
// attach synthetic comments to one of its nodes, and prints it without a source file.
fn print_statement_with_comments(
    text: &'static str,
    attach: impl FnOnce(Node, &EmitContext),
) -> String {
    let (node, emit_context) = nil_error(api::decode_print_node(
        &encode_statement_for_test(text),
        &Vec::new(),
        &Default::default(),
    ));
    attach(node, &emit_context);
    api::new_node_printer(&PrintNodeParams::default(), emit_context).emit(node, Node::NIL)
}

// Go: session_printnode_test.go:103 singleLineComment
fn single_line_comment(text: &str) -> Vec<SynthesizedComment> {
    vec![SynthesizedComment {
        kind: SyntaxKind::SingleLineCommentTrivia,
        loc: TextRange::new(-1, -1),
        has_leading_new_line: false,
        has_trailing_new_line: false,
        text: text.to_string(),
    }]
}

/// The first statement in the body of `function`.
fn first_of_body(function: Node) -> Node {
    function.body().statements().get(0)
}

child_test! {
    // Go: session_printnode_test.go:107 TestPrintNodeTrailingSingleLineCommentInSingleLineObject
    fn print_node_trailing_single_line_comment_in_single_line_object() {
        let output = print_statement_with_comments(
            "const o = { a: 1, b: 2 };",
            |statement, emit_context| {
                let declaration = statement.declaration_list().declarations().nodes().get(0);
                let object = declaration.initializer();
                emit_context.set_synthetic_trailing_comments(
                    object.properties().get(0),
                    single_line_comment(" note"),
                );
            },
        );
        assert_eq!(output, "const o = { a: 1 // note\n    , b: 2 };");
    }
}

child_test! {
    // Go: session_printnode_test.go:117 TestPrintNodeLeadingSingleLineCommentOnReturnOperand
    fn print_node_leading_single_line_comment_on_return_operand() {
        let output =
            print_statement_with_comments("function f() { return 1; }", |function, emit_context| {
                emit_context.set_synthetic_leading_comments(
                    first_of_body(function).expression(),
                    single_line_comment(" comment"),
                );
            });
        assert_eq!(output, "function f() { return (\n// comment\n1); }");
    }
}

child_test! {
    // Go: session_printnode_test.go:127 TestPrintNodeLeadingSingleLineCommentOnThrowOperand
    fn print_node_leading_single_line_comment_on_throw_operand() {
        let output =
            print_statement_with_comments("function f() { throw e; }", |function, emit_context| {
                emit_context.set_synthetic_leading_comments(
                    first_of_body(function).expression(),
                    single_line_comment(" comment"),
                );
            });
        assert_eq!(output, "function f() { throw (\n// comment\ne); }");
    }
}

child_test! {
    // Go: session_printnode_test.go:137 TestPrintNodeLeadingSingleLineCommentOnReturnLeftmostOperand
    fn print_node_leading_single_line_comment_on_return_leftmost_operand() {
        let output = print_statement_with_comments(
            "function f() { return a.b; }",
            |function, emit_context| {
                emit_context.set_synthetic_leading_comments(
                    first_of_body(function).expression().expression(),
                    single_line_comment(" comment"),
                );
            },
        );
        assert_eq!(output, "function f() { return (\n// comment\na).b; }");
    }
}
