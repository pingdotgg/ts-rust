// Go: internal/rules/unsafe_effect_type_assertion.go

use super::prelude::*;

/// UnsafeEffectTypeAssertion detects assertions that narrow the error or the
/// requirements channel of an Effect, Stream or Layer.
pub static UNSAFE_EFFECT_TYPE_ASSERTION: Rule = Rule {
    name: "unsafeEffectTypeAssertion",
    default_severity: Severity::Off,
    codes: &[377075],
    only: None,
    check: Check::Popped(ASSERTIONS, |ctx, node| {
        let channels = narrowed_channels(ctx.tp, node);
        if channels.is_empty() {
            return;
        }
        let at = if node.type_().is_some() {
            node.type_()
        } else {
            node
        };
        let related = channels
            .iter()
            .map(|names| {
                ctx.related(
                    at,
                    diag::The_0_channel_is_narrowed_from_1_to_2_effect_unsafeEffectTypeAssertion,
                    names,
                )
            })
            .collect();
        ctx.report_related(ctx.get_error_range(node), diag::This_type_assertion_unsafely_narrows_the_error_or_requirements_channels_effect_unsafeEffectTypeAssertion, &[], related);
    }),
};

pub static ASSERTIONS: &[SyntaxKind] = &[
    SyntaxKind::AsExpression,
    SyntaxKind::TypeAssertionExpression,
];

/// The channels that the assertion narrows: the name, the old and the new type.
pub fn narrowed_channels(tp: &mut TypeParser<'_>, node: Node) -> Vec<[&'static str; 3]> {
    let original = tp.get_type_at_location(node.expression());
    let asserted = tp.get_type_at_location(node);
    let Some(original) = error_and_requirements(tp, original) else {
        return Vec::new();
    };
    let Some(asserted) = error_and_requirements(tp, asserted) else {
        return Vec::new();
    };
    let mut channels = Vec::new();
    for (i, name) in ["error", "requirements"].into_iter().enumerate() {
        let (from, to) = (original[i], asserted[i]);
        if from.is_some()
            && to.is_some()
            && !from.flags().intersects(TypeFlags::ANY)
            && !tp.checker.is_type_assignable_to(from, to)
        {
            channels.push([name, tp.type_text(from), tp.type_text(to)]);
        }
    }
    channels
}

fn error_and_requirements(tp: &mut TypeParser<'_>, t: TypeId) -> Option<[TypeId; 2]> {
    if let Some(effect) = tp.effect_type(t) {
        return Some([effect.e, effect.r]);
    }
    if let Some(stream) = tp.stream_type(t) {
        return Some([stream.e, stream.r]);
    }
    tp.layer_type(t).map(|layer| [layer.e, layer.r_in])
}
