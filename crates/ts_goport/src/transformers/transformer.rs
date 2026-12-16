//! Port of Go `transformers/transformer.go` plus the shared transformer
//! contract (`TransformOptions`, `TransformerFactory`) from `chain.go`.
//!
//! PORT: a Go `*transformers.Transformer` is an emit context and the visitor
//! `tx.Visitor()` with the callback `tx.visit`. Here each transformer is a
//! `NodeVisitor` itself (`impl_transformer!`). Go
//! `tx.Visitor().VisitNode(n)` is `self.visit_node(n)`, and a visitor with
//! another callback is `self.with(Self::visit_x)`. Go
//! `tx.TransformSourceFile(file)` is `visit_source_file(tx, file)`.
//! The emit context lives longer than the transformers, so they have a
//! plain reference to it (`self.emit_context`).

use crate::prelude::*;

use crate::printer::EmitResolver;

// Go: binder/referenceresolver.go:9 ReferenceResolver
/// Go `binder.ReferenceResolver` as the transformers see it. The checker
/// `EmitResolver` and the binder resolver both implement it.
// PORT: the binder `ReferenceResolver` struct takes a checker on each call.
// Transformers do not hold a checker, so they use this `&self` interface.
pub trait TransformReferenceResolver {
    fn get_referenced_export_container(&self, node: Node, prefix_locals: bool) -> Node;
    fn get_referenced_import_declaration(&self, node: Node) -> Node;
    fn get_referenced_value_declaration(&self, node: Node) -> Node;
    fn get_referenced_value_declarations(&self, node: Node) -> Vec<Node>;
    fn get_element_access_expression_name(&self, expression: Node) -> String;
    fn get_referenced_member_value_declaration(&self, node: Node) -> Node;
}

/// Go `referenceResolver = emitResolver`: an `EmitResolver` used as the
/// transform reference resolver.
// PORT: Go `printer.EmitResolver` embeds `binder.ReferenceResolver`, so the
// assignment is an interface conversion. A Rust trait object cannot convert
// to an unrelated trait object, so this adapter forwards the calls.
pub struct EmitResolverReferenceResolver(pub Rc<dyn EmitResolver>);

impl TransformReferenceResolver for EmitResolverReferenceResolver {
    fn get_referenced_export_container(&self, node: Node, prefix_locals: bool) -> Node {
        self.0.get_referenced_export_container(node, prefix_locals)
    }

    fn get_referenced_import_declaration(&self, node: Node) -> Node {
        self.0.get_referenced_import_declaration(node)
    }

    fn get_referenced_value_declaration(&self, node: Node) -> Node {
        self.0.get_referenced_value_declaration(node)
    }

    fn get_referenced_value_declarations(&self, node: Node) -> Vec<Node> {
        self.0.get_referenced_value_declarations(node)
    }

    fn get_element_access_expression_name(&self, expression: Node) -> String {
        self.0.get_element_access_expression_name(expression)
    }

    fn get_referenced_member_value_declaration(&self, node: Node) -> Node {
        self.0.get_referenced_member_value_declaration(node)
    }
}

// Go: transformers/chain.go:27 TransformOptions
// PORT: Go `GetEmitModuleFormatOfFile func(file ast.HasFileName)` takes the
// source file node here. Go `CaseSensitivity` (ts#64581) is the
// `use_case_sensitive_file_names` flag; its Go zero value
// (`CaseInsensitive`) is `false`.
#[derive(Clone)]
pub struct TransformOptions<'a> {
    pub context: &'a EmitContext,
    pub compiler_options: &'static CompilerOptions,
    pub resolver: Rc<dyn TransformReferenceResolver>,
    pub emit_resolver: Rc<dyn EmitResolver>,
    pub get_emit_module_format_of_file: Rc<dyn Fn(Node) -> ModuleKind>,
    /// ts#64581: the output extension rewrites of the content mappers.
    pub content_mapper_extension_rewrites: Vec<crate::frontend::tspath::ExtensionRewrite>,
    /// ts#65047: the extension of the content mapper that takes a file, or "".
    /// `None` is Go nil.
    pub content_mapper_extension_for_file_name: Option<fn(&str) -> String>,
    pub use_case_sensitive_file_names: bool,
}

// Go: transformers/transformer.go:8 Transformer
/// A constructed transformer (Go `*transformers.Transformer`).
pub type TransformerBox<'a> = Box<dyn NodeVisitor<'a> + 'a>;

// Go: transformers/chain.go:37 TransformerFactory
/// Go `TransformerFactory`. `None` is Go nil.
pub type TransformerFactory = for<'a> fn(&TransformOptions<'a>) -> Option<TransformerBox<'a>>;

/// Makes a struct with a field `emit_context: &'a EmitContext` and a method
/// `visit(&mut self, Node) -> Node` (Go `tx.visit`) a transformer.
macro_rules! impl_transformer {
    ($t:ident) => {
        impl<'a> NodeVisitor<'a> for $t<'a> {
            fn visit(&mut self, node: Node) -> Node {
                $t::visit(self, node)
            }
            fn factory(&self) -> &'a crate::ast::NodeFactory {
                self.emit_context.factory().as_node_factory()
            }
            fn emit_context(&self) -> Option<&'a EmitContext> {
                Some(self.emit_context)
            }
        }
    };
}
pub(crate) use impl_transformer;
