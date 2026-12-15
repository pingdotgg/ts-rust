//! Port of Effect-TS/tsgo `internal/typeparser` at `@effect/tsgo@0.51.1`
//! (`47cb1ed7`). It recognizes Effect values, services, layers, schemas and
//! call shapes from checker types. One file per Go file, in Go order.
//!
//! Go `Cached(&tp.links.X, key, compute)` is `cached!(self, x, key, compute)`.
//! The links live on the checker (Go `Checker.EffectLinks`), so every
//! `TypeParser` of one checker shares them.

use crate::prelude::*;

mod api_stability_inheritance;
mod api_stability_p1;
mod api_stability_p2;
mod api_stability_p3;
mod api_stability_safety;
mod class_parent;
pub mod checker_integration;
mod constant_evaluation;
mod could_be_strict_effect;
mod data_first_signature;
mod discover;
mod effect_context;
mod effect_fn;
mod effect_fn_opportunity;
mod effect_gen;
mod effect_types;
mod execution_flow;
mod expected_and_real_type;
mod expression_stability;
mod function_node;
mod get_type_at_location;
mod helpers;
mod identity_forwarder;
mod lazy_expression;
mod module_identifier;
mod modules;
mod node_order;
mod object_literal;
mod packagejson;
mod pipeable;
mod pipeable_signature_shape;
mod piping_flow;
mod reconstruct;
mod returning_dispatch;
mod syntax;
mod unique_types_map;
mod unroll_members;

pub use class_parent::*;
pub use effect_types::*;
pub use modules::*;
pub use syntax::*;
pub use api_stability_inheritance::*;
pub use api_stability_p1::*;
pub use api_stability_p2::*;
pub use api_stability_p3::*;
pub use api_stability_safety::*;
pub use constant_evaluation::*;
pub use could_be_strict_effect::*;
pub use data_first_signature::*;
pub use discover::*;
pub use effect_context::*;
pub use effect_fn::*;
pub use effect_fn_opportunity::*;
pub use effect_gen::*;
pub use execution_flow::*;
pub use expected_and_real_type::*;
pub use expression_stability::*;
pub use function_node::*;
pub use get_type_at_location::*;
pub use helpers::*;
pub use identity_forwarder::*;
pub use lazy_expression::*;
pub use module_identifier::*;
pub use node_order::*;
pub use object_literal::*;
pub use packagejson::*;
pub use pipeable::*;
pub use pipeable_signature_shape::*;
pub use piping_flow::*;
pub use reconstruct::*;
pub use returning_dispatch::*;
pub use unroll_members::*;

/// Go `TypeParser`. It borrows the checker for one rule run.
pub struct TypeParser<'c> {
    pub program: &'static GoProgram,
    pub checker: &'c mut Checker,
    /// PORT: the node order of the file the rules run on
    /// (`TypeParser::node_order`). Not in Go.
    pub node_order: Option<Rc<NodeOrder>>,
    /// The flow steps of that file (`TypeParser::steps`).
    pub steps: (Node, List<Step>),
}

/// Go `EffectLinks`: the per-checker caches. A present key with a `None`
/// value is a cached Go nil, as `LinkStore.TryGet` gives.
///
/// PORT: the caches keep Go's keys and entries. The large node caches are
/// `LinkStore`s, as rules ask about most nodes of a file. On the effect
/// project these caches held about 110 MB in hash maps (effcache1).
#[derive(Default)]
pub struct EffectLinks {
    pub type_at_location: LinkStore<TypeId>,
    pub parsed_types: FxHashMap<(TypeId, EffectKind), Option<[TypeId; 3]>>,
    pub reference_symbol: LinkStore<SymbolId>,
    pub module_export_reference: FxHashMap<(SymbolId, u32), bool>,
    pub pipeable_signature_shape: FxHashMap<PipeableSignatureShapeCacheKey, bool>,
    // API-stability caches. Declared lookups persist per checker: the declared
    // stability of a symbol, of a raw signature overload and of one
    // declaration, shared with the unstableApiUsage/experimentalApiUsage rules.
    // Declared lookups never trigger computed analysis. A computed stability
    // surface lives in an analysis-local ApiStabilitySession, and every
    // complete, settled, context-free concrete type or signature surface is
    // additionally published here as an immutable snapshot so a later export,
    // file or TypeParser over the same checker composes it instead of
    // recomputing. The snapshot excludes the component's own declared tag,
    // which stays in the declared caches and is re-added by each consumer; a
    // substitution-context or incomplete/blocked result is never published and
    // stays analysis-local. Ceilings, locations and diagnostics are never
    // cached.
    pub api_stability_declared_symbol: FxHashMap<SymbolId, ApiStabilityDeclaration>,
    pub api_stability_declared_signature: FxHashMap<SignatureId, ApiStabilityDeclaration>,
    pub api_stability_declared_declaration: FxHashMap<Node, ApiStabilityDeclaration>,
    pub api_stability_surface_type:
        FxHashMap<ApiStabilitySurfaceTypeKey, ApiStabilitySharedSurface>,
    pub api_stability_surface_signature: FxHashMap<SignatureId, ApiStabilitySharedSurface>,


    pub effect_gen_call: FxHashMap<Node, Option<EffectGenCallResult>>,
    pub effect_fn_call: FxHashMap<Node, Option<EffectFnCallResult>>,
    pub parse_effect_fn_opportunity: NodeOptCache<EffectFnOpportunityResult>,
    pub parse_pipe_call: FxHashMap<Node, Option<ParsedPipeCallResult>>,
    pub execution_flow: FxHashMap<Node, Option<Rc<ExecutionFlow>>>,
    pub effect_context_flags: LinkStore<EffectContextFlags>,
    pub effect_yield_generator_function: LinkStore<Node>,

    pub discover_packages_computed: bool,
    pub discover_packages_value: Vec<DiscoveredPackage>,
    pub detect_effect_version_computed: bool,
    pub detect_effect_version_value: EffectMajorVersion,
    pub package_json_for_source_file: FxHashMap<Node, Option<PackageJsonRef>>,
    pub effect_context_analyzed: FxHashMap<Node, bool>,
    pub expected_and_real_types: FxHashMap<Node, Rc<Vec<ExpectedAndRealType>>>,
    /// Go `PipingFlowsWithEffectFn` and `PipingFlowsWithoutEffectFn`.
    pub piping_flows: FxHashMap<(Node, bool), List<PipingFlow>>,
}

/// Go `core.LinkStore[*ast.Node, *T]` for a cache that rules fill for
/// nearly every node of a file and that is nil for most of them
/// (`ParseEffectFnOpportunity`): a map holds the results that are not nil.
pub struct NodeOptCache<T> {
    cached: LinkStore<()>,
    values: FxHashMap<Node, T>,
}

impl<T> Default for NodeOptCache<T> {
    fn default() -> Self {
        Self {
            cached: LinkStore::default(),
            values: FxHashMap::default(),
        }
    }
}

impl<T: Copy> NodeOptCache<T> {
    /// Go `store.TryGet(node)`: `None` when `node` is not cached.
    #[must_use]
    pub fn get(&self, node: Node) -> Option<Option<T>> {
        self.cached
            .has(node)
            .then(|| self.values.get(&node).copied())
    }

    /// Go `*store.Get(node) = value`.
    pub fn insert(&mut self, node: Node, value: Option<T>) {
        self.cached.get(node);
        match value {
            Some(value) => self.values.insert(node, value),
            None => self.values.remove(&node),
        };
    }
}

/// Go `Cached(&tp.links.<field>, key, compute)`: the cached value, or
/// `compute` stored and returned. `compute` may use the type parser.
#[macro_export]
#[doc(hidden)]
macro_rules! effect_cached {
    ($tp:expr, $field:ident, $key:expr, $compute:expr) => {{
        let key = $key;
        if let Some(value) = $tp.links().$field.get(&key) {
            value.clone()
        } else {
            let value = $compute;
            $tp.links().$field.insert(key, value.clone());
            value
        }
    }};
}
pub use crate::effect_cached as cached;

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
            steps: (Node::NIL, List::NIL),
        }
    }

    /// Go `tp.links`.
    // PERF: inlined, so a `cached!` reads the links with no call. `new` makes
    // them, so the cold path that builds them (60 maps) stays out of line
    // (effperf3 item 4).
    #[inline]
    pub fn links(&mut self) -> &mut EffectLinks {
        match self.checker.effect_links {
            Some(ref mut links) => links,
            None => new_links(&mut self.checker.effect_links),
        }
    }
}

#[cold]
#[inline(never)]
fn new_links(links: &mut Option<Box<EffectLinks>>) -> &mut EffectLinks {
    links.insert(Box::default())
}

// PORT: no Go counterpart. The node caches of `EffectLinks` keep Go's
// `Cached` meaning: a nil result is cached, and an absent key is not.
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
            *types.get(node) = TypeId::NIL;
            assert_eq!(types.try_get(node), Some(&TypeId::NIL));
        }

        let mut opt: NodeOptCache<u32> = NodeOptCache::default();
        for node in nodes {
            assert_eq!(opt.get(node), None);
            opt.insert(node, Some(1));
            assert_eq!(opt.get(node), Some(Some(1)));
            opt.insert(node, None);
            assert_eq!(opt.get(node), Some(None));
        }
    }
}
