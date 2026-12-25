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
        for (place, _) in layers_with_scope(ctx.tp, ctx.source_file) {
            ctx.report_node(place, diag::This_layer_construction_leaves_Scope_in_the_requirement_set_The_scoped_API_removes_Scope_from_the_resulting_requirements_effect_scopeInLayerEffect, &[]);
        }
    }),
};

/// Where the file makes a layer that requires Scope: the call and the `Layer.effect` in
/// it, or a class with such a layer and nil. A class in one of these classes does not
/// count.
pub fn layers_with_scope(tp: &mut TypeParser<'_>, sf: Node) -> Vec<(Node, Node)> {
    static MAKERS: [ExportMember; 3] = [
        ExportMember::new("effect"),
        ExportMember::new("effectDiscard"),
        ExportMember::new("effectContext"),
    ];
    let mut found: Vec<(Node, Node)> = Vec::new();
    for flow in tp.piping_flows(sf, false) {
        for step in flow.transformations() {
            let (callee, mut call) = (step.callee(), step_call(step));
            if call.is_some()
                && MAKERS.iter().any(|maker| tp.is_layer_api(callee, maker))
                && requires_scope(tp, step.out_type())
            {
                // The outer call of `Layer.effect(tag)(effect)`.
                while call.parent().kind() == SyntaxKind::CallExpression
                    && call.parent().expression() == call
                {
                    call = call.parent();
                }
                found.push((call, callee));
            }
        }
    }
    let mut outer = Node::NIL;
    for class in tp.nodes_popped(sf, &[SyntaxKind::ClassDeclaration]) {
        let inner = outer.is_some() && outer.pos() <= class.pos() && class.end() <= outer.end();
        if inner {
            continue;
        }
        let t = default_layer_type(tp, class);
        if requires_scope(tp, t) {
            outer = class;
            found.push((class, Node::NIL));
        }
    }
    found
}

fn requires_scope(tp: &mut TypeParser<'_>, t: TypeId) -> bool {
    let Some(layer) = tp.layer_type(t) else {
        return false;
    };
    let mut members = tp.unroll_union_members(layer.r_in).into_iter();
    members.any(|member| tp.is_scope_type(member))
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
