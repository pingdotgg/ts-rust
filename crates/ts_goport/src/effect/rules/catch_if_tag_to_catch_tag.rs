// Go: internal/rules/catch_if_tag_to_catch_tag.go

use super::prelude::*;
use super::result_dispatch::literal_tags;

/// CatchIfTagToCatchTag suggests using Effect.catchTag instead of
/// Effect.catchIf with a predicate that compares the `_tag`.
pub static CATCH_IF_TAG_TO_CATCH_TAG: Rule = Rule {
    name: "catchIfTagToCatchTag",
    default_severity: Severity::Suggestion,
    codes: &[377131],
    only: None,
    check: Check::Steps(|ctx, step| {
        if catch_if_tag_to_catch_tag(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::Effect_catchTag_expresses_tagged_error_recovery_more_directly_than_Effect_catchIf_with_a_tag_equality_predicate_effect_catchIfTagToCatchTag, &[]);
        }
    }),
};

/// The tag that the predicate of the step compares.
pub fn catch_if_tag_to_catch_tag(tp: &mut TypeParser<'_>, step: Step) -> Option<&'static str> {
    if !tp.step_calls(step, 2, member!("catchIf")) {
        return None;
    }
    let predicate = parse_lazy_expression(step.args()[0], LazyExpressionFlags::NONE)?;
    if predicate.params.len() != 1 {
        return None;
    }
    let parameter = predicate.params[0].name();
    if parameter.kind() != SyntaxKind::Identifier {
        return None;
    }
    let symbol = tp.get_symbol_at_location(parameter);
    if symbol.is_nil() || tp.checker.is_symbol_assigned(symbol) {
        return None;
    }
    let (subject, value) = tp.parse_tag_match(predicate.expression);
    if !is_string_literal(value) || !tp.is_name_of(unwrap_expression(subject), symbol) {
        return None;
    }
    let t = tp.get_type_at_location(parameter);
    let tag = value.text();
    literal_tags(tp, t)?.contains(&tag).then_some(tag)
}
