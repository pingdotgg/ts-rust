// Go: internal/rules/prefer_schema_tagged_error.go

use super::prelude::*;

/// PreferSchemaTaggedError suggests `Schema.TaggedError` for a class that extends
/// `Data.TaggedError`.
pub static PREFER_SCHEMA_TAGGED_ERROR: Rule = Rule {
    name: "preferSchemaTaggedError",
    default_severity: Severity::Off,
    codes: &[377139],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        if let Some(parent) = ctx.tp.class_parent(class, &DATA_TAGGED_ERROR) {
            let name = class.name();
            let at = if name.is_some() { name } else { parent.made };
            ctx.report_node(at, diag::Prefer_Schema_TaggedError_over_Data_TaggedError_for_an_explicit_schema_contract_effect_preferSchemaTaggedError, &[]);
        }
    }),
};
