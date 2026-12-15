// Go: internal/rules/scope_in_layer_effect.go

use super::prelude::*;

/// ScopeInLayerEffect suggests the scoped APIs when a layer keeps Scope in its
/// requirements.
pub static SCOPE_IN_LAYER_EFFECT: Rule = Rule {
    name: "scopeInLayerEffect",
    default_severity: Severity::Warning,
    codes: &[377031],
    only: Some(EffectMajorVersion::V3),
    check: Check::File(|ctx| {
        for node in layers_with_scope(ctx.tp, ctx.source_file) {
            ctx.report_node(node, diag::This_layer_construction_leaves_Scope_in_the_requirement_set_The_scoped_API_removes_Scope_from_the_resulting_requirements_effect_scopeInLayerEffect, &[]);
        }
    }),
};

/// The calls and the classes with a layer that requires Scope. What is in one
/// of them does not count.
pub fn layers_with_scope(tp: &mut TypeParser<'_>, sf: Node) -> Vec<Node> {
    let mut found: Vec<Node> = Vec::new();
    let kinds = &[SyntaxKind::CallExpression, SyntaxKind::ClassDeclaration];
    for node in tp.nodes_popped(sf, kinds) {
        let inner = found
            .last()
            .is_some_and(|outer| outer.pos() <= node.pos() && node.end() <= outer.end());
        if inner {
            continue;
        }
        let t = if node.kind() == SyntaxKind::CallExpression {
            layer_effect_type(tp, node)
        } else {
            default_layer_type(tp, node)
        };
        if let Some(layer) = tp.layer_type(t)
            && tp
                .unroll_union_members(layer.r_in)
                .into_iter()
                .any(|member| tp.is_scope_type(member))
        {
            found.push(node);
        }
    }
    found
}

fn layer_effect_type(tp: &mut TypeParser<'_>, call: Node) -> TypeId {
    let makers = [
        member!("effect"),
        member!("effectDiscard"),
        member!("effectContext"),
    ];
    if makers
        .into_iter()
        .any(|maker| tp.is_layer_api(call.expression(), maker))
    {
        tp.get_type_at_location(call)
    } else {
        TypeId::NIL
    }
}

/// The type of `Class.Default`.
fn default_layer_type(tp: &mut TypeParser<'_>, class: Node) -> TypeId {
    if class.name().is_nil() || class.heritage_clauses().is_nil() {
        return TypeId::NIL;
    }
    let symbol = tp.get_symbol_at_location(class.name());
    if symbol.is_nil() {
        return TypeId::NIL;
    }
    let checker = &mut tp.checker;
    let class_type = checker.get_type_of_symbol_at_location(symbol, class);
    if class_type.is_nil() {
        return TypeId::NIL;
    }
    let default = checker.get_property_of_type_exported(class_type, "Default");
    if default.is_nil() {
        return TypeId::NIL;
    }
    checker.get_type_of_symbol_at_location(default, class)
}
