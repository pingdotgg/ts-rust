// Go: internal/rules/unsafe_effect_type_assertion.go

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

pub static UNSAFE_EFFECT_TYPE_ASSERTION: Rule = Rule {
    name: "unsafeEffectTypeAssertion",
    default_severity: Severity::Off,
    codes: &[377075],
    run: run_unsafe_effect_type_assertion,
};

fn run_unsafe_effect_type_assertion(ctx: &mut RuleContext<'_, '_>) {
    for m in analyze_unsafe_effect_type_assertion(ctx.tp, ctx.source_file) {
        let related = m
            .channels
            .iter()
            .map(|c| ctx.related(m.location_node, diag::The_0_channel_is_narrowed_from_1_to_2_effect_unsafeEffectTypeAssertion, &[c.name, c.original, c.asserted]))
            .collect();
        ctx.report_related(m.location, diag::This_type_assertion_unsafely_narrows_the_error_or_requirements_channels_effect_unsafeEffectTypeAssertion, &[], related);
    }
}

#[derive(Clone, Debug)]
pub struct UnsafeEffectTypeAssertionChannel {
    pub name: &'static str,
    pub original: &'static str,
    pub asserted: &'static str,
}

#[derive(Clone, Debug)]
pub struct UnsafeEffectTypeAssertionMatch {
    pub source_file: Node,
    pub location: TextRange,
    pub assertion_node: Node,
    pub expression_node: Node,
    pub location_node: Node,
    pub channels: Vec<UnsafeEffectTypeAssertionChannel>,
}

// Go: rules/unsafe_effect_type_assertion.go AnalyzeUnsafeEffectTypeAssertion
pub fn analyze_unsafe_effect_type_assertion(
    tp: &mut TypeParser<'_>,
    sf: Node,
) -> Vec<UnsafeEffectTypeAssertionMatch> {
    if sf.is_nil() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    fn parse_effect_stream_or_layer(tp: &mut TypeParser<'_>, t: TypeId) -> (TypeId, TypeId, bool) {
        if let Some(effect) = tp.effect_type(t) {
            return (effect.e, effect.r, true);
        }
        if let Some(stream) = tp.stream_type(t) {
            return (stream.e, stream.r, true);
        }
        if let Some(layer) = tp.layer_type(t) {
            return (layer.e, layer.r_in, true);
        }
        (TypeId::NIL, TypeId::NIL, false)
    }
    // PERF: Go walks the tree with a stack of nodes; this stack holds node
    // order indexes and pushes and pops at the same points.
    let order = tp.node_order(sf);
    let mut nodes_to_visit: Vec<u32> = order.children(0).collect();

    while let Some(i) = nodes_to_visit.pop() {
        let node = order.node(i);
        nodes_to_visit.extend(order.children(i));

        if node.kind() != SyntaxKind::AsExpression
            && node.kind() != SyntaxKind::TypeAssertionExpression
        {
            continue;
        }

        let expr = node.expression();
        if expr.is_nil() {
            continue;
        }

        let original_type = tp.get_type_at_location(expr);
        let asserted_type = tp.get_type_at_location(node);
        if original_type.is_nil() || asserted_type.is_nil() {
            continue;
        }

        let (original_e, original_r, ok) = parse_effect_stream_or_layer(tp, original_type);
        if !ok {
            continue;
        }

        let (asserted_e, asserted_r, ok) = parse_effect_stream_or_layer(tp, asserted_type);
        if !ok {
            continue;
        }

        let mut channels = Vec::with_capacity(2);
        if original_e.is_some()
            && asserted_e.is_some()
            && !is_any_type(original_e)
            && !tp.checker.is_type_assignable_to(original_e, asserted_e)
        {
            channels.push(UnsafeEffectTypeAssertionChannel {
                name: "error",
                original: tp.type_text(original_e),
                asserted: tp.type_text(asserted_e),
            });
        }
        if original_r.is_some()
            && asserted_r.is_some()
            && !is_any_type(original_r)
            && !tp.checker.is_type_assignable_to(original_r, asserted_r)
        {
            channels.push(UnsafeEffectTypeAssertionChannel {
                name: "requirements",
                original: tp.type_text(original_r),
                asserted: tp.type_text(asserted_r),
            });
        }
        if channels.is_empty() {
            continue;
        }

        let mut location_node = node;
        let type_node = node.type_();
        if type_node.is_some() {
            location_node = type_node;
        }

        matches.push(UnsafeEffectTypeAssertionMatch {
            source_file: sf,
            location: get_error_range_for_node(sf, node),
            assertion_node: node,
            expression_node: expr,
            location_node,
            channels,
        });
    }

    matches
}

// Go: rules/unsafe_effect_type_assertion.go isAnyType
fn is_any_type(t: TypeId) -> bool {
    t.is_some() && t.flags().intersects(TypeFlags::ANY)
}
