//! Port of Effect-TS/tsgo `internal/typeparser` at `@effect/tsgo@0.51.1`
//! (`47cb1ed7`), with the changes up to 0.76.2 (`5902600c`) that the rules of T3
//! Code need. It recognizes Effect values, services, layers, schemas and call
//! shapes from checker types. One file per Go file, in Go order.
//!
//! Go `Cached(&tp.links.X, key, compute)` is `self.kept(key, compute)`.

use crate::prelude::*;

mod api_stability_inheritance;
mod api_stability_p1;
mod api_stability_p2;
mod api_stability_p3;
mod api_stability_safety;
pub mod checker_integration;
mod class_parent;
mod constant_evaluation;
mod could_be_strict_effect;
mod data_first_signature;
mod effect_context;
mod effect_fn_opportunity;
mod effect_gen;
mod effect_types;
mod expression_stability;
mod function_node;
mod get_type_at_location;
mod helpers;
mod identity_forwarder;
mod import_style;
mod lazy_expression;
mod links;
mod module_identifier;
mod modules;
mod native_array;
mod node_order;
mod object_literal;
mod packagejson;
mod pipeable;
mod pipeable_signature_shape;
mod piping_flow;
mod reconstruct;
mod returning_dispatch;
mod syntax;
mod type_traits;
mod unique_types_map;
mod unroll_members;

pub use api_stability_inheritance::*;
pub use api_stability_p1::*;
pub use api_stability_p2::*;
pub use api_stability_p3::*;
pub use api_stability_safety::*;
pub use class_parent::*;
pub use constant_evaluation::*;
pub use could_be_strict_effect::*;
pub use data_first_signature::*;
pub use effect_context::*;
pub use effect_fn_opportunity::*;
pub use effect_gen::*;
pub use effect_types::*;
pub use expression_stability::*;
pub use function_node::*;
pub use get_type_at_location::*;
pub use helpers::*;
pub use identity_forwarder::*;
pub use import_style::*;
pub use lazy_expression::*;
pub use links::*;
pub use module_identifier::*;
pub use modules::*;
pub use node_order::*;
pub use object_literal::*;
pub use packagejson::*;
pub use pipeable::*;
pub use pipeable_signature_shape::*;
pub use piping_flow::*;
pub use reconstruct::*;
pub use returning_dispatch::*;
pub use syntax::*;
pub use type_traits::*;
pub use unroll_members::*;

/// Go `TypeParser`. It borrows the checker for one rule run.
pub struct TypeParser<'c> {
    pub program: &'static GoProgram,
    pub checker: &'c mut Checker,
    /// PORT: the node order of the file the rules run on
    /// (`TypeParser::node_order`). Not in Go.
    pub node_order: Option<Rc<NodeOrder>>,
    /// The flow steps of that file.
    steps: StepsOfFile,
    /// The nodes of that file that use a global (`rules::globals`).
    pub global_uses: (Node, List<Node>),
    /// What the types in that file have (`TypeParser::file_has`).
    traits: (Node, TypeTraits),
}

impl<'c> TypeParser<'c> {
    // Go: typeparser/type_parser.go NewTypeParser
    pub fn new(program: &'static GoProgram, checker: &'c mut Checker) -> Self {
        if checker.effect_links.is_none() {
            checker.effect_links = Some(Box::default());
        }
        TypeParser {
            program,
            checker,
            node_order: None,
            steps: StepsOfFile::default(),
            global_uses: (Node::NIL, List::NIL),
            traits: (Node::NIL, TypeTraits::NONE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_cache_slots_keep_cached_nil() {
        let f = NodeFactory::new();
        let nodes = [f.new_identifier("a"), f.new_identifier("b")];

        let mut types: LinkStore<TypeId> = LinkStore::default();
        for node in nodes {
            assert!(types.try_get(node).is_none());
            types.set(node, TypeId::NIL);
            assert_eq!(types.try_get(node), Some(TypeId::NIL));
        }

        let mut table = LinkTable::default();
        for node in nodes {
            let key = LinkKey::new(Topic::Opportunity, node, 0);
            assert_eq!(table.get(&key), None);
            table.insert(key, 1);
            assert_eq!(table.get(&key), Some(&1));
            table.insert(key, 0);
            assert_eq!(table.get(&key), Some(&0));
        }
    }
}
