// Go: internal/rules/map_some_catch_no_such_element.go

use super::map_some_to_as_some::map_some_to_as_some;
use super::prelude::*;
use super::result_dispatch::catch_handler_returns_none;
use super::timeout_catch_tag_to_timeout_or_else::has_only_tags;

/// MapSomeCatchNoSuchElement suggests using Effect.catchNoSuchElement instead of
/// a success in Option.some and a NoSuchElementError that becomes Option.none.
pub static MAP_SOME_CATCH_NO_SUCH_ELEMENT: Rule = Rule {
    name: "mapSomeCatchNoSuchElement",
    default_severity: Severity::Suggestion,
    codes: &[377167],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if let Some(catch) = catch_after_some(ctx.tp, step) {
            ctx.report_node(catch.callee(), diag::Use_Effect_catchNoSuchElement_instead_of_wrapping_successes_in_Option_some_and_catching_NoSuchElementError_into_Option_none_effect_mapSomeCatchNoSuchElement, &[]);
        }
    }),
};

/// `some` puts the success in an `Option.some`. The step after it, when that is
/// `Effect.catchTag("NoSuchElementError", () => Effect.succeedNone)`.
fn catch_after_some(tp: &mut TypeParser<'_>, some: Step) -> Option<Step> {
    let steps = some.flow().transformations();
    let &catch = steps.get(some.index() as usize + 1)?;
    if some.has_type_arguments()
        || catch.has_type_arguments()
        || catch.args().len() != 2
        || !tp.step_calls(some, 0, member!("asSome")) && !maps_to_some(tp, some)
    {
        return None;
    }
    let tag = skip_parentheses(catch.args()[0]);
    if tag.kind() != SyntaxKind::StringLiteral
        || tag.text() != "NoSuchElementError"
        || !tp.step_calls(catch, 2, member!("catchTag"))
    {
        return None;
    }
    // A pattern reads the error, and a return type can change the result.
    let handler = parse_lazy_expression(catch.args()[1], LazyExpressionFlags::NONE)?;
    let mut parameters = handler.params.iter();
    if handler.node.type_().is_some()
        || !parameters.all(|parameter| parameter.name().kind() == SyntaxKind::Identifier)
        || !catch_handler_returns_none(tp, handler.node)
    {
        return None;
    }
    let input = tp.strict_effect_type(some.input_type())?;
    can_catch_no_such_element(tp, input.e).then_some(catch)
}

/// `Effect.map(Option.some)`, without a return type on a function.
// Go: rules/map_some_catch_no_such_element.go mapSomeCatchWrapsSome
fn maps_to_some(tp: &mut TypeParser<'_>, step: Step) -> bool {
    map_some_to_as_some(tp, step).is_some()
        && parse_lazy_expression(step.args()[0], LazyExpressionFlags::NONE)
            .is_none_or(|mapper| mapper.node.type_().is_nil())
}

/// `catchTag` looks at the tag and `catchNoSuchElement` at the brand, so each
/// member that can have the tag must have the brand. One member has it.
// Go: rules/map_some_catch_no_such_element.go noSuchElementErrorCatchable
fn can_catch_no_such_element(tp: &mut TypeParser<'_>, error_type: TypeId) -> bool {
    if error_type.is_nil() || error_type.flags().intersects(TypeFlags::NEVER) {
        return false;
    }
    let mut found = false;
    let mut members = tp.unroll_union_members(error_type).into_iter();
    members.all(|member| {
        let brand = tp.get_type_of_property_by_name(member, "~effect/Cause/NoSuchElementError");
        found |= brand.is_some();
        has_only_tags(tp, member, &|tag| {
            tag != "NoSuchElementError" || brand.is_some()
        })
    }) && found
}
