//! Go `ast/ast.go`: the access kind of a reference, and the JSDoc of a node.

use super::factory::import_attributes_list;
use crate::prelude::*;

// ── Access kinds ──────────────────────────────────────────────────────

// Go: ast.go:1193 IsWriteOnlyAccess
#[must_use]
pub fn is_write_only_access(node: Node) -> bool {
    access_kind(node) == AccessKind::WRITE
}

// Go: ast.go:1197 IsWriteAccess
#[must_use]
pub fn is_write_access(node: Node) -> bool {
    access_kind(node) != AccessKind::READ
}

// Go: ast.go:1201 IsWriteAccessForReference
#[must_use]
pub fn is_write_access_for_reference(node: Node) -> bool {
    let decl = get_declaration_from_name(node);
    (decl.is_some() && declaration_is_write_access(decl))
        || node.kind() == SyntaxKind::DefaultKeyword
        || is_write_access(node)
}

// Go: ast.go:1206 GetDeclarationFromName
/// The declaration that `name` names, or nil.
#[must_use]
pub fn get_declaration_from_name(name: Node) -> Node {
    if name.is_nil() || name.parent().is_nil() {
        return Node::NIL;
    }
    let parent = name.parent();
    match name.kind() {
        SyntaxKind::StringLiteral
        | SyntaxKind::NoSubstitutionTemplateLiteral
        | SyntaxKind::NumericLiteral
        | SyntaxKind::Identifier => {
            // Go: the literal kinds check for a computed property name, then
            // fall through to the Identifier case.
            if name.kind() != SyntaxKind::Identifier && is_computed_property_name(parent) {
                return parent.parent();
            }
            if is_declaration(parent) {
                if parent.name() == name {
                    return parent;
                }
                return Node::NIL;
            }
            if is_qualified_name(parent) {
                let tag = parent.parent();
                if is_js_doc_parameter_tag(tag) && tag.name() == parent {
                    return tag;
                }
                return Node::NIL;
            }
            let bin_exp = parent.parent();
            if is_binary_expression(bin_exp)
                && get_assignment_declaration_kind(bin_exp) != JSDeclarationKind::NONE
            {
                // (binExp.left as BindableStaticNameExpression).symbol || binExp.symbol
                let left = bin_exp.left();
                let left_has_symbol = left.is_some() && left.symbol().is_some();
                if (left_has_symbol || bin_exp.symbol().is_some())
                    && get_name_of_declaration(bin_exp) == name
                {
                    return bin_exp;
                }
            }
        }
        SyntaxKind::PrivateIdentifier => {
            if is_declaration(parent) && parent.name() == name {
                return parent;
            }
        }
        _ => {}
    }
    Node::NIL
}

// Go: ast.go:1252 declarationIsWriteAccess
fn declaration_is_write_access(decl: Node) -> bool {
    if decl.is_nil() {
        return false;
    }
    // Consider anything in an ambient declaration to be a write access since it may be coming from JS.
    if decl.flags().intersects(NodeFlags::AMBIENT) {
        return true;
    }
    match decl.kind() {
        SyntaxKind::BinaryExpression
        | SyntaxKind::BindingElement
        | SyntaxKind::ClassDeclaration
        | SyntaxKind::ClassExpression
        | SyntaxKind::DefaultKeyword
        | SyntaxKind::EnumDeclaration
        | SyntaxKind::EnumMember
        | SyntaxKind::ExportSpecifier
        | SyntaxKind::ImportClause
        | SyntaxKind::ImportEqualsDeclaration
        | SyntaxKind::ImportSpecifier
        | SyntaxKind::InterfaceDeclaration
        | SyntaxKind::JsDocCallbackTag
        | SyntaxKind::JsDocTypedefTag
        | SyntaxKind::JsxAttribute
        | SyntaxKind::ModuleDeclaration
        | SyntaxKind::NamespaceExportDeclaration
        | SyntaxKind::NamespaceImport
        | SyntaxKind::NamespaceExport
        | SyntaxKind::Parameter
        | SyntaxKind::ShorthandPropertyAssignment
        | SyntaxKind::TypeAliasDeclaration
        | SyntaxKind::JsTypeAliasDeclaration
        | SyntaxKind::TypeParameter => true,
        // In `({ x: y } = 0);`, `x` is not a write access.
        SyntaxKind::PropertyAssignment => {
            !is_array_literal_or_object_literal_destructuring_pattern(decl.parent())
        }
        // Functions are writes if they provide a value (have a body).
        SyntaxKind::FunctionDeclaration
        | SyntaxKind::FunctionExpression
        | SyntaxKind::Constructor
        | SyntaxKind::MethodDeclaration
        | SyntaxKind::GetAccessor
        | SyntaxKind::SetAccessor => decl.body().is_some(),
        // Variables and properties are writes if they have an initializer or are in a catch clause.
        SyntaxKind::VariableDeclaration | SyntaxKind::PropertyDeclaration => {
            decl.initializer().is_some() || is_catch_clause(decl.parent())
        }
        SyntaxKind::MethodSignature
        | SyntaxKind::PropertySignature
        | SyntaxKind::JsDocPropertyTag
        | SyntaxKind::JsDocParameterTag => false,
        // Preserve TS behavior: crash on unexpected kinds.
        _ => panic!("Unhandled case in declarationIsWriteAccess"),
    }
}

// Go: ast.go:1331 IsArrayLiteralOrObjectLiteralDestructuringPattern
#[must_use]
pub fn is_array_literal_or_object_literal_destructuring_pattern(node: Node) -> bool {
    if !(is_array_literal_expression(node) || is_object_literal_expression(node)) {
        return false;
    }
    let parent = node.parent();
    // [a, b, c] = someExpression;
    if is_binary_expression(parent)
        && parent.left() == node
        && parent.operator_token().kind() == SyntaxKind::EqualsToken
    {
        return true;
    }
    // for ([a, b, c] of expression)
    if is_for_of_statement(parent) && parent.initializer() == node {
        return true;
    }
    // {x, a: {a, b, c} } = someExpression
    if is_property_assignment(parent) {
        return is_array_literal_or_object_literal_destructuring_pattern(parent.parent());
    }
    // [x, [a, b, c] ] = someExpression
    is_array_literal_or_object_literal_destructuring_pattern(parent)
}

// Go: ast.go:1355 accessKind
fn access_kind(node: Node) -> AccessKind {
    let parent = node.parent();
    let write_if = |cond: bool| {
        if cond {
            AccessKind::WRITE
        } else {
            AccessKind::READ
        }
    };
    match parent.kind() {
        SyntaxKind::ParenthesizedExpression | SyntaxKind::ArrayLiteralExpression => {
            access_kind(parent)
        }
        SyntaxKind::PrefixUnaryExpression | SyntaxKind::PostfixUnaryExpression => {
            match parent.operator() {
                SyntaxKind::PlusPlusToken | SyntaxKind::MinusMinusToken => AccessKind::READ_WRITE,
                _ => AccessKind::READ,
            }
        }
        SyntaxKind::BinaryExpression => {
            if parent.left() == node {
                let operator = parent.operator_token().kind();
                if is_assignment_operator(operator) {
                    if operator == SyntaxKind::EqualsToken {
                        return AccessKind::WRITE;
                    }
                    return AccessKind::READ_WRITE;
                }
            }
            AccessKind::READ
        }
        SyntaxKind::PropertyAccessExpression => {
            if parent.name() != node {
                return AccessKind::READ;
            }
            access_kind(parent)
        }
        SyntaxKind::PropertyAssignment => {
            let parent_access = access_kind(parent.parent());
            // In `({ x: varname }) = { x: 1 }`, the left `x` is a read, the right `x` is a write.
            if node == parent.name() {
                return reverse_access_kind(parent_access);
            }
            parent_access
        }
        SyntaxKind::ShorthandPropertyAssignment => {
            // Assume it's the local variable being accessed, since we don't check public properties for --noUnusedLocals.
            if node == parent.object_assignment_initializer() {
                return AccessKind::READ;
            }
            access_kind(parent.parent())
        }
        SyntaxKind::ForInStatement | SyntaxKind::ForOfStatement => {
            write_if(node == parent.initializer())
        }
        // Also a nil parent.
        _ => AccessKind::READ,
    }
}

// Go: ast.go:1416 reverseAccessKind
fn reverse_access_kind(a: AccessKind) -> AccessKind {
    if a == AccessKind::READ {
        AccessKind::WRITE
    } else if a == AccessKind::WRITE {
        AccessKind::READ
    } else if a == AccessKind::READ_WRITE {
        AccessKind::READ_WRITE
    } else {
        panic!("Unhandled case in reverseAccessKind")
    }
}

// Go: ast.go:1757 IsTypeOrJSTypeAliasDeclaration
#[must_use]
pub fn is_type_or_js_type_alias_declaration(node: Node) -> bool {
    node.kind() == SyntaxKind::TypeAliasDeclaration
        || node.kind() == SyntaxKind::JsTypeAliasDeclaration
}

// Go: ast.go:1803 IsImportDeclarationOrJSImportDeclaration
#[must_use]
pub fn is_import_declaration_or_js_import_declaration(node: Node) -> bool {
    node.kind() == SyntaxKind::ImportDeclaration || node.kind() == SyntaxKind::JsImportDeclaration
}

// Go: ast.go:1829 IsAnyExportAssignment
#[must_use]
pub fn is_any_export_assignment(node: Node) -> bool {
    node.kind() == SyntaxKind::ExportAssignment
}

// ── JSDoc ─────────────────────────────────────────────────────────────

impl Node {
    // Go: ast.go:1488 JSDoc
    /// The JSDoc nodes of this node. Pass `Node::NIL` for `file` to walk up
    /// to the source file. The parse of `file` must be complete
    /// (`register_source_file`).
    // PORT: Go resolves a lazy cache miss with the parser hook
    // `parseJSDocForNode`. Here `program::resolve_lazy_js_doc` does it.
    #[must_use]
    pub fn js_doc(self, file: Node) -> NodeSlice {
        self.js_doc_or(file, crate::program::resolve_lazy_js_doc)
    }

    // Go: ast.go:1506 EagerJSDoc
    /// JSDoc nodes that are already parsed and cached. It never parses.
    // PORT: Go keeps the JSDoc of a lazy parse in `jsdocCache`. Here each
    // thread has its own (`program::cached_lazy_js_doc`).
    #[must_use]
    pub fn eager_js_doc(self, file: Node) -> NodeSlice {
        self.js_doc_or(file, |_, node| crate::program::cached_lazy_js_doc(node))
    }

    /// The JSDoc in the cache of the parse, or `lazy(file, node)`.
    fn js_doc_or(self, file: Node, lazy: fn(Node, Node) -> NodeSlice) -> NodeSlice {
        if !self.flags().intersects(NodeFlags::HAS_JS_DOC) {
            return NodeSlice::NIL;
        }
        let file = if file.is_nil() {
            get_source_file_of_node(self)
        } else {
            file
        };
        // Go: a factory SourceFile has no `jsdocCache`: `copyFrom` does not
        // copy it.
        if file.is_nil() || is_synthetic_node(file) {
            return NodeSlice::NIL;
        }
        let (cached, is_lazy) = with_source_file_info(file, |info| {
            (info.jsdoc_cache.get(&self).copied(), info.has_lazy_js_doc)
        });
        match cached {
            Some(jsdocs) => jsdocs,
            None if is_lazy => lazy(file, self),
            None => NodeSlice::NIL,
        }
    }
}

// ── Import attributes ─────────────────────────────────────────────────

impl Node {
    // Go: ast.go:2142 (*ImportAttributesNode).GetResolutionModeOverride
    /// The `resolution-mode` from an import attributes node, and whether
    /// one was given. The node can be nil.
    // PORT: Go `grammarErrorOnNode` is a nil-able func; `None` is Go nil.
    #[must_use]
    pub fn get_resolution_mode_override(
        self,
        grammar_error_on_node: Option<
            &mut dyn FnMut(Node, &'static crate::diagnostics::Message, Vec<String>) -> bool,
        >,
    ) -> (ResolutionMode, bool) {
        if self.is_nil() {
            return (RESOLUTION_MODE_NONE, false);
        }
        let attributes = import_attributes_list(self).nodes();
        let attribute = attributes
            .into_iter()
            .find(|attribute| attribute.name().text() == "resolution-mode");
        let Some(elem) = attribute else {
            return (RESOLUTION_MODE_NONE, false);
        };
        let value = elem.value();
        if !is_string_literal_like(value) {
            return (RESOLUTION_MODE_NONE, false);
        }
        if value.text() != "import" && value.text() != "require" {
            if let Some(grammar_error_on_node) = grammar_error_on_node {
                grammar_error_on_node(
                    value,
                    diag::X_resolution_mode_should_be_either_require_or_import,
                    Vec::new(),
                );
            }
            return (RESOLUTION_MODE_NONE, false);
        }
        if value.text() == "import" {
            (RESOLUTION_MODE_ESM, true)
        } else {
            (RESOLUTION_MODE_COMMON_JS, true)
        }
    }
}
