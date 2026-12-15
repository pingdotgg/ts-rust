//! Small Go functions that live outside the ported ranges (emitresolver.go,
//! nodebuilderimpl.go, symbolaccessibility.go) but that ported checker code
//! calls. Also the checker's flow nodes.

use crate::prelude::*;

impl Checker {
    /// Go `&ast.FlowNode{Flags: flags, Node: node, Antecedent: antecedent}` in the checker.
    pub fn new_synthetic_flow_node(
        &mut self,
        flags: FlowFlags,
        node: Node,
        antecedent: FlowNodeId,
    ) -> FlowNodeId {
        let flow = FlowNodeId::alloc(&self.heap);
        flow.set_flags(flags);
        flow.set_node(node);
        flow.set_antecedent(antecedent);
        flow
    }

    // Go: checker/emitresolver.go:383 isConstEnumOrConstEnumOnlyModule
    pub fn is_const_enum_or_const_enum_only_module(&self, s: SymbolId) -> bool {
        self.is_const_enum_symbol(s)
            || s
                .flags()
                .intersects(SymbolFlags::CONST_ENUM_ONLY_MODULE)
    }

    // Go: checker/symbolaccessibility.go:657 compareSymbolChainsWorker
    pub fn compare_symbol_chains_worker(&mut self, a: &[SymbolId], b: &[SymbolId]) -> i32 {
        let chain_len = a.len() as i32 - b.len() as i32;
        if chain_len != 0 {
            return chain_len;
        }
        for idx in 0..a.len() {
            let comparison = self.compare_symbols(a[idx], b[idx]);
            if comparison != 0 {
                return comparison;
            }
        }
        0
    }
}

// Go: checker/nodebuilderimpl.go:1194 TryGetModuleSpecifierFromDeclaration
pub fn try_get_module_specifier_from_declaration(node: Node) -> Node {
    let res = try_get_module_specifier_from_declaration_worker(node);
    if res.is_nil() || !is_string_literal(res) {
        return Node::NIL;
    }
    res
}

// Go: checker/nodebuilderimpl.go:1202 tryGetModuleSpecifierFromDeclarationWorker
fn try_get_module_specifier_from_declaration_worker(node: Node) -> Node {
    match node.kind() {
        SyntaxKind::VariableDeclaration | SyntaxKind::BindingElement => {
            let module_call = find_ancestor(node.initializer(), |n| {
                is_require_call(n, true /*requireStringLiteralLikeArgument*/) || is_import_call(n)
            });
            if module_call.is_nil() {
                return Node::NIL;
            }
            module_call.arguments().get(0)
        }
        SyntaxKind::ImportDeclaration
        | SyntaxKind::ExportDeclaration
        | SyntaxKind::JsDocImportTag => node.module_specifier(),
        SyntaxKind::ImportEqualsDeclaration => {
            let r = node.module_reference();
            if r.kind() != SyntaxKind::ExternalModuleReference {
                return Node::NIL;
            }
            r.expression()
        }
        SyntaxKind::ImportClause | SyntaxKind::NamespaceExport => node.parent().module_specifier(),
        SyntaxKind::NamespaceImport | SyntaxKind::ExportSpecifier => {
            node.parent().parent().module_specifier()
        }
        SyntaxKind::ImportSpecifier => node.parent().parent().parent().module_specifier(),
        SyntaxKind::ImportType => {
            if is_literal_import_type_node(node) {
                return node.argument().literal();
            }
            Node::NIL
        }
        _ => {
            crate::gostd::debug::assert_never(&crate::gostd::debug::kind_string(node.kind()), None)
        }
    }
}
