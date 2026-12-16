// Go: internal/rules/result_dispatch.go, and what catch_tag_to_catch_reason.go
// and catch_all_tag_dispatch_to_catch_tag.go do in the same way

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
    let returning = parse_returning_dispatch(node)?;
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
    let mut branches: Vec<TagBranch> = Vec::new();
    for branch in returning.dispatch.branches {
        let tag = branch.tag()?;
        let mut tested = unwrap_expression(branch.tag_subject);
        if tagged == Tagged::Reason {
            if method_of(tested).text() != "reason" {
                return None;
            }
            tested = unwrap_expression(tested.expression());
        }
        if !tp.is_name_of(tested, symbol)
            || !tp.has_tag(branch.tag_subject)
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
    let fail = unwrap_expression(returning.dispatch.fallback);
    let refailed = unwrap_expression(fail.arguments().at(0));
    let refails = fail.kind() == SyntaxKind::CallExpression
        && fail.arguments().len() == 1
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
