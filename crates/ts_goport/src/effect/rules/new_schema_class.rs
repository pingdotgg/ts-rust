//! Port of Effect-TS/tsgo `internal/rules/new_schema_class.go`.

use super::prelude::*;


/// NewSchemaClass suggests using the Schema make API instead of direct
/// construction with new for Schema classes.
pub static NEW_SCHEMA_CLASS: Rule = Rule {
    name: "newSchemaClass",
    default_severity: Severity::Off,
    codes: &[377094],
    only: Some(EffectMajorVersion::V4),
    check: Check::Nodes(&[SyntaxKind::NewExpression], |ctx, node| {
        if let Some(m) = analyze_new_schema_class(ctx.tp, node) {
        ctx.report_node(m.at, diag::This_Schema_class_is_constructed_with_new_0_make_can_be_used_to_construct_the_Schema_class_instance_effect_newSchemaClass, &[m.class_text]);
    }
    }),
};


pub struct NewSchemaClassMatch {
    /// Where the rule reports it.
    pub at: Node,
    pub new_node: Node,
    pub class_expr: Node,
    pub class_text: &'static str,
    pub arguments: NodeSlice,
}

// Go: rules/new_schema_class.go AnalyzeNewSchemaClass
pub fn analyze_new_schema_class(
    tp: &mut TypeParser<'_>,
    node: Node,
) -> Option<NewSchemaClassMatch> {
            if node.expression().is_some() && is_v4_schema_class_expression(tp, node.expression()) {
                return Some(NewSchemaClassMatch {
                    at: node.expression(),
                    new_node: node,
                    class_expr: node.expression(),
                    class_text: tp.text_of(node.expression()),
                    arguments: node.arguments(),
                });
            }
    None
}

// Go: rules/new_schema_class.go isV4SchemaClassExpression
fn is_v4_schema_class_expression(tp: &mut TypeParser<'_>, expr: Node) -> bool {
    if expr.is_nil() {
        return false;
    }

    let t = tp.get_type_at_location(expr);
    if t.is_nil() || !tp.is_of_kind(t, EffectKind::Schema) {
        return false;
    }

    if tp
        .checker
        .get_signatures_of_type(t, SignatureKind::CONSTRUCT)
        .is_empty()
    {
        return false;
    }

    tp.get_type_of_property_by_name(t, "make").is_some()
}
