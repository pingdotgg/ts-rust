//! The binder reference resolver as a `TransformReferenceResolver`.
//!
//! PORT: Go `getScriptTransformers` builds
//! `binder.NewReferenceResolver(options, binder.ReferenceResolverHooks{})`
//! for isolated modules. With no hooks it reads only the symbols of the
//! binder, so it needs no checker and runs on any thread: on the file's
//! checker thread, or on the program's emit pool (`emitter::program_emit`).

use crate::prelude::*;

use super::transformer::TransformReferenceResolver;
use crate::binder::reference_resolver::ReferenceResolver;

/// Go `binder.NewReferenceResolver(options, binder.ReferenceResolverHooks{})`.
pub struct BinderReferenceResolver(RefCell<BinderSymbols>);

impl BinderReferenceResolver {
    #[must_use]
    pub fn new(options: &'static CompilerOptions) -> Self {
        Self(RefCell::new(BinderSymbols::new(options)))
    }
}

impl TransformReferenceResolver for BinderReferenceResolver {
    fn get_referenced_export_container(&self, node: Node, prefix_locals: bool) -> Node {
        self.0
            .borrow_mut()
            .get_referenced_export_container(node, prefix_locals)
    }

    fn get_referenced_import_declaration(&self, node: Node) -> Node {
        self.0.borrow_mut().get_referenced_import_declaration(node)
    }

    fn get_referenced_value_declaration(&self, node: Node) -> Node {
        self.0.borrow_mut().get_referenced_value_declaration(node)
    }

    fn get_referenced_value_declarations(&self, node: Node) -> Vec<Node> {
        self.0.borrow_mut().get_referenced_value_declarations(node)
    }

    fn get_element_access_expression_name(&self, expression: Node) -> String {
        self.0
            .borrow_mut()
            .get_element_access_expression_name(expression)
    }

    fn get_referenced_member_value_declaration(&self, node: Node) -> Node {
        self.0
            .borrow_mut()
            .get_referenced_member_value_declaration(node)
    }
}
