//! Port of internal/testutil/parsetestutil/parsetestutil.go.

use ts_goport::ast::{set_node_loc, source_file_diagnostics};
use ts_goport::frontend::core_ext::get_script_kind_from_file_name;
use ts_goport::frontend::parser::{SourceFileParseOptions, parse_source_file};
use ts_goport::frontend::tspath::Path;
use ts_goport::prelude::*;

// Go: testutil/parsetestutil/parsetestutil.go:15 ParseTypeScript
/// Simplifies parsing an input string into a SourceFile for testing purposes.
pub(crate) fn parse_type_script(text: &str, jsx: bool) -> Node {
    parse_type_script_file(text, jsx).root
}

/// `parse_type_script` for a test that reads fields of the
/// `*ast.SourceFile`, such as `ExternalModuleIndicator`.
pub(crate) fn parse_type_script_file(text: &str, jsx: bool) -> Arc<SourceFile> {
    parse_file(if jsx { "/main.tsx" } else { "/main.ts" }, text)
}

/// Go `parser.ParseSourceFile` with the script kind of the file name.
pub(crate) fn parse_file(file_name: &str, text: &str) -> Arc<SourceFile> {
    parse_source_file(
        &SourceFileParseOptions {
            file_name: file_name.to_string(),
            path: Path::from(file_name.to_string()),
            ..Default::default()
        },
        FileText::Shared(text.into()),
        get_script_kind_from_file_name(file_name),
    )
}

/// Go `diagnosticwriter.WriteFormatDiagnostics(&b, ..., &FormattingOptions{NewLine: "\n"})`
/// of the parse diagnostics of `file`, or None when there are none.
// PORT: the text is only a failure message; the port's plain formatter is
// used.
fn format_parse_diagnostics(file: Node) -> Option<String> {
    let diagnostics = source_file_diagnostics(file);
    if diagnostics.is_empty() {
        return None;
    }
    let mut b = String::new();
    ts_goport::program::write_format_diagnostics(&mut b, &diagnostics);
    Some(b)
}

// Go: testutil/parsetestutil/parsetestutil.go:25 CheckDiagnostics
/// Asserts that the given file has no parse diagnostics.
pub(crate) fn check_diagnostics(file: Node) -> Result<(), String> {
    match format_parse_diagnostics(file) {
        Some(text) => Err(text),
        None => Ok(()),
    }
}

// Go: testutil/parsetestutil/parsetestutil.go:37 CheckDiagnosticsMessage
/// Asserts that the given file has no parse diagnostics and asserts the given message.
pub(crate) fn check_diagnostics_message(file: Node, message: &str) -> Result<(), String> {
    match format_parse_diagnostics(file) {
        Some(text) => Err(format!("{message}{text}")),
        None => Ok(()),
    }
}

/// Go `&ast.NodeVisitor{}` with a closure as `Visit`.
pub(crate) struct VisitWith<'a> {
    pub(crate) factory: &'a NodeFactory,
    pub(crate) visit: &'a dyn Fn(Node) -> Node,
}

impl<'a> NodeVisitor<'a> for VisitWith<'a> {
    fn visit(&mut self, node: Node) -> Node {
        (self.visit)(node)
    }

    fn factory(&self) -> &'a NodeFactory {
        self.factory
    }
}

// Go: testutil/parsetestutil/parsetestutil.go:48 newSyntheticRecursiveVisitor
struct SyntheticRecursiveVisitor<'a>(&'a NodeFactory);

impl<'a> NodeVisitor<'a> for SyntheticRecursiveVisitor<'a> {
    fn visit(&mut self, node: Node) -> Node {
        self.visit_each_child(node)
    }

    fn factory(&self) -> &'a NodeFactory {
        self.0
    }

    fn hook_node(&mut self, node: Node) -> Option<Node> {
        if node.is_some() {
            set_node_loc(node, TextRange::undefined());
        }
        Some(self.visit_node(node))
    }

    fn hook_token(&mut self, node: Node) -> Option<Node> {
        self.hook_node(node)
    }

    fn hook_nodes(&mut self, nodes: NodeList) -> Option<NodeList> {
        if nodes.is_some() {
            nodes.set_loc(TextRange::undefined());
        }
        Some(self.visit_nodes(nodes))
    }

    fn hook_modifiers(&mut self, nodes: ModifierList) -> Option<ModifierList> {
        if nodes.is_some() {
            nodes.node_list().set_loc(TextRange::undefined());
        }
        Some(self.visit_modifiers(nodes))
    }
}

// Go: testutil/parsetestutil/parsetestutil.go:86 MarkSyntheticRecursive
/// Sets the Loc of the given node and every Node in its subtree to an undefined TextRange (-1,-1).
pub(crate) fn mark_synthetic_recursive(node: Node) {
    SyntheticRecursiveVisitor(&NodeFactory::new()).visit_node(node);
}
