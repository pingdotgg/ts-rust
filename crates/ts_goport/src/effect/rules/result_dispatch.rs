// Go: internal/rules/result_dispatch.go, catch_handler.go, and what catch_tag_to_catch_reason.go
// and catch_all_tag_dispatch_to_catch_tag.go do in the same way

use super::prefer_succeed_some_or_none::is_option_none_call;
use super::prelude::*;

/// A function `(error) => ..` that has an effect for some values of
/// `error._tag`, and that fails with `error` again for the other ones.
#[derive(Clone, Debug)]
pub struct TagHandler {
    pub node: Node,
    pub name: &'static str,
    pub symbol: SymbolId,
    pub branches: Vec<TagBranch>,
    /// The `error` that the function fails with.
    pub refailed: Node,
}

#[derive(Clone, Debug)]
pub struct TagBranch {
    pub tag: &'static str,
    pub result: Node,
    /// The `error` in the condition.
    pub tested: Node,
    /// The parameters of the function that gives `result`. The first ones that
    /// it does not need are empty.
    pub parameters: [&'static str; 2],
}

/// Which value has the tag: `error` or `error.reason`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tagged {
    Error,
    Reason,
}

pub fn tag_handler(tp: &mut TypeParser<'_>, node: Node, tagged: Tagged) -> Option<TagHandler> {
    let returning = tp.parse_returning_dispatch(node, false)?;
    let name = returning.params.at(0).name();
    if returning.params.len() != 1 || name.kind() != SyntaxKind::Identifier {
        return None;
    }
    let symbol = tp.get_symbol_at_location(name);
    if symbol.is_nil() {
        return None;
    }
    let mut union = tp.get_type_at_location(name);
    if tagged == Tagged::Reason {
        union = type_of_property(tp, union, "reason");
    }
    let tags = literal_tags(tp, union)?;
    let dispatch = returning.dispatch;
    if dispatch.fallback.is_nil() || !tests_one_value(tp, &dispatch.branches) {
        return None;
    }
    if tagged == Tagged::Reason && !has_tag_of(tp, dispatch.branches[0].tag_subject, symbol) {
        return None;
    }
    let mut branches: Vec<TagBranch> = Vec::new();
    for branch in dispatch.branches {
        let tag = branch.tag()?;
        let mut tested = unwrap_expression(branch.tag_subject);
        if tagged == Tagged::Reason {
            if method_of(tested).text() != "reason" {
                return None;
            }
            tested = unwrap_expression(tested.expression());
        }
        if !tp.is_name_of(tested, symbol)
            || !tags.contains(&tag)
            || branches.iter().any(|other| other.tag == tag)
            || !tp.is_effect_expression(branch.result)
        {
            return None;
        }
        branches.push(TagBranch {
            tag,
            result: branch.result,
            tested,
            parameters: [""; 2],
        });
    }
    let fail = call_in(unwrap_expression(dispatch.fallback));
    let refailed = unwrap_expression(fail.arguments().at(0));
    let refails = fail.arguments().len() == 1
        && tp.is_effect_api(fail.expression(), member!("fail"))
        && tp.is_name_of(refailed, symbol);
    refails.then(|| TagHandler {
        node: returning.node,
        name: name.text(),
        symbol,
        branches,
        refailed,
    })
}

/// Each branch tests the `_tag` of the same variable or property.
// Go: typeparser/result_dispatch.go CommonTagSubject
fn tests_one_value(tp: &mut TypeParser<'_>, branches: &[DispatchBranch]) -> bool {
    branches[1..].iter().all(|branch| {
        let first = tp.get_symbol_at_location(branches[0].tag_subject);
        let other = tp.get_symbol_at_location(branch.tag_subject);
        same_symbol_reference(tp.checker, first, other)
    })
}

/// `node` is `root` or a property in it, and its type has a `_tag`.
// Go: rules/result_dispatch.go isResultDispatchTagReference
pub fn has_tag_of(tp: &mut TypeParser<'_>, node: Node, root: SymbolId) -> bool {
    let mut object = unwrap_expression(node);
    while module_of(object).is_some() {
        object = unwrap_expression(module_of(object));
    }
    let symbol = tp.get_symbol_at_location(object);
    if !same_symbol_reference(tp.checker, symbol, root) {
        return false;
    }
    let owner = tp.get_type_at_location(unwrap_expression(node));
    if owner.is_nil() {
        return false;
    }
    let mut owners = vec![owner];
    owners.extend(tp.unroll_union_members(owner));
    let checker = &mut tp.checker;
    owners
        .into_iter()
        .any(|t| t.is_some() && checker.get_property_of_type_exported(t, "_tag").is_some())
}

/// The `_tag` of each member of a union. None when a member has no single one.
pub fn literal_tags(tp: &mut TypeParser<'_>, union: TypeId) -> Option<Vec<&'static str>> {
    if union.is_nil() || !union.flags().intersects(TypeFlags::UNION) {
        return None;
    }
    let mut tags = Vec::new();
    for member in tp.unroll_union_members(union) {
        let tag = type_of_property(tp, member, "_tag");
        if tag.is_nil() || !tag.flags().intersects(TypeFlags::STRING_LITERAL) {
            return None;
        }
        let Some(LiteralValue::String(tag)) = tag.as_literal_type().literal_value() else {
            return None;
        };
        tags.push(tp.text(&tag));
    }
    (!tags.is_empty()).then_some(tags)
}

fn type_of_property(tp: &mut TypeParser<'_>, t: TypeId, name: &str) -> TypeId {
    if t.is_nil() {
        return TypeId::NIL;
    }
    let property = tp.checker.get_type_of_property_of_type_exported(t, name);
    if property.is_some() {
        property
    } else {
        tp.get_type_of_property_by_name(t, name)
    }
}

impl TagHandler {
    /// The parts of the function can move to other functions.
    pub fn can_fix(&self, tp: &mut TypeParser<'_>) -> bool {
        self.node.kind() == SyntaxKind::ArrowFunction && !tp.checker.is_symbol_assigned(self.symbol)
    }
}

/// `handler` is an arrow function that does not read its parameter, so it can
/// become one without a parameter. Another function can read `arguments`.
// Go: rules/catch_handler.go catchHandlerIgnoresError
pub fn catch_handler_ignores_error(tp: &mut TypeParser<'_>, handler: Node) -> bool {
    let parameters = handler.parameters();
    if handler.kind() != SyntaxKind::ArrowFunction
        || get_combined_modifier_flags(handler).intersects(ModifierFlags::ASYNC)
        || !handler.type_parameters().is_empty()
        || parameters.len() > 1
    {
        return false;
    }
    if parameters.is_empty() {
        return true;
    }
    if !is_plain_parameter(parameters.at(0)) {
        return false;
    }
    let symbol = tp.get_symbol_at_location(parameters.at(0).name());
    symbol.is_some()
        && !tp.mentions(handler.body(), symbol)
        && !tp.mentions(handler.type_(), symbol)
}

/// `handler` gives `Effect.succeedNone` or `Effect.succeed(Option.none())`.
// Go: rules/catch_handler.go catchHandlerReturnsSucceedNone
pub fn catch_handler_returns_none(tp: &mut TypeParser<'_>, handler: Node) -> bool {
    let returned = lazy_expression(handler, LazyExpressionFlags::NONE);
    let Some(flow) = tp.longest_piping_flow_at(returned, false) else {
        return false;
    };
    match &*flow.transformations() {
        [] => tp.is_effect_api(flow.subject_node(), member!("succeedNone")),
        &[step] => {
            is_option_none_call(tp, flow.subject_node())
                && !step.has_type_arguments()
                && tp.step_calls(step, 0, member!("succeed"))
        }
        _ => false,
    }
}
