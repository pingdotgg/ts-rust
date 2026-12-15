// Go: internal/rules/new_schema_class.go

use super::prelude::*;

pub static NEW_SCHEMA_CLASS: Rule = Rule {
    name: "newSchemaClass",
    default_severity: Severity::Off,
    codes: &[377094],
    only: Some(EffectMajorVersion::V4),
    check: Check::Nodes(&[SyntaxKind::NewExpression], |ctx, new| {
        let class = new.expression();
        if has_make(ctx.tp, class) {
            ctx.report_node(class, diag::This_Schema_class_is_constructed_with_new_0_make_can_be_used_to_construct_the_Schema_class_instance_effect_newSchemaClass, &[&get_text_of_node(class)]);
        }
    }),
};

/// `class` is a Schema class: `class.make(..)` gives an instance.
pub fn has_make(tp: &mut TypeParser<'_>, class: Node) -> bool {
    let t = tp.get_type_at_location(class);
    t.is_some()
        && tp.is_of_kind(t, EffectKind::Schema)
        && !tp
            .checker
            .get_signatures_of_type(t, SignatureKind::CONSTRUCT)
            .is_empty()
        && tp.get_type_of_property_by_name(t, "make").is_some()
}
