//! The binder reference resolver as a `TransformReferenceResolver`.
//!
//! PORT: Go `getScriptTransformers` builds
//! `binder.NewReferenceResolver(options, binder.ReferenceResolverHooks{})`
//! for isolated modules. With no hooks it reads only the symbols of the
//! binder, so it needs no checker and runs on any thread: on the file's
//! checker thread, or on the program's emit pool (`emitter::program_emit`).

use crate::prelude::*;

use super::transformer::TransformReferenceResolver;
use crate::binder::reference_resolver::{
    ReferenceResolver, ReferenceResolverHooks, new_reference_resolver,
};

/// The `NameResolverHost` of a resolver with no hooks. It has the memory of
/// the transient `arguments` symbol, and no checker: `hook_checker` panics.
#[derive(Default)]
pub struct BinderSymbols {
    heap: Bump,
}

impl NameResolverHost for BinderSymbols {
    fn symbol_heap(&self) -> &Bump {
        &self.heap
    }

    fn hook_checker(&mut self) -> &mut Checker {
        panic!("the binder reference resolver has no checker");
    }
}

/// Go `binder.NewReferenceResolver(options, hooks)` as a transform resolver.
pub struct BinderReferenceResolver {
    resolver: RefCell<ReferenceResolver>,
    /// The symbols the resolver reads, for one file's transforms.
    symbols: RefCell<BinderSymbols>,
}

// Go: binder/referenceresolver.go:37 NewReferenceResolver
// PORT: Go `getScriptTransformers` passes empty hooks, so this takes none.
// A hook would need the checker, which `BinderSymbols` does not have.
#[must_use]
pub fn new_binder_reference_resolver(options: &'static CompilerOptions) -> BinderReferenceResolver {
    BinderReferenceResolver {
        resolver: RefCell::new(new_reference_resolver(
            options,
            ReferenceResolverHooks::default(),
        )),
        symbols: RefCell::new(BinderSymbols::default()),
    }
}

impl TransformReferenceResolver for BinderReferenceResolver {
    fn get_referenced_export_container(&self, node: Node, prefix_locals: bool) -> Node {
        self.resolver.borrow_mut().get_referenced_export_container(
            &mut *self.symbols.borrow_mut(),
            node,
            prefix_locals,
        )
    }

    fn get_referenced_import_declaration(&self, node: Node) -> Node {
        self.resolver
            .borrow_mut()
            .get_referenced_import_declaration(&mut *self.symbols.borrow_mut(), node)
    }

    fn get_referenced_value_declaration(&self, node: Node) -> Node {
        self.resolver
            .borrow_mut()
            .get_referenced_value_declaration(&mut *self.symbols.borrow_mut(), node)
    }

    fn get_referenced_value_declarations(&self, node: Node) -> Vec<Node> {
        self.resolver
            .borrow_mut()
            .get_referenced_value_declarations(&mut *self.symbols.borrow_mut(), node)
    }

    fn get_element_access_expression_name(&self, expression: Node) -> String {
        self.resolver
            .borrow()
            .get_element_access_expression_name(&mut *self.symbols.borrow_mut(), expression)
    }

    fn get_referenced_member_value_declaration(&self, node: Node) -> Node {
        self.resolver
            .borrow()
            .get_referenced_member_value_declaration(&mut *self.symbols.borrow_mut(), node)
    }
}
