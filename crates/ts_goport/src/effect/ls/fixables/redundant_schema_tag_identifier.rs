//! Port of Effect-TS/tsgo `internal/fixables/redundant_schema_tag_identifier.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::redundant_schema_tag_identifier::redundant_identifier;

pub static REDUNDANT_SCHEMA_TAG_IDENTIFIER_REMOVE_IDENTIFIER_FIX: Fixable = Fixable {
    error_codes: &[377045],
    fix_ids: &["redundantSchemaTagIdentifier_removeIdentifier"],
    fix: Fix::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let key = redundant_identifier(ctx.tp, class);
        if key.is_nil() || !ctx.touches(key) {
            return;
        }
        let sf = ctx.source_file;
        let description = format!("Remove redundant identifier '{}'", key.text());
        ctx.action(&description, &mut |tracker| {
            let start = get_token_pos_of_node(key, sf, false);
            tracker.delete_range(sf, TextRange::new(start, key.end()));
        });
    }),
};
