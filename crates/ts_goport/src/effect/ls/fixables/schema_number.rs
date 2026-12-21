//! Port of Effect-TS/tsgo `internal/fixables/schema_number.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::schema_number::{NUMBER_REFERENCES, schema_number};

pub static SCHEMA_NUMBER_FIX: Fixable = Fixable {
    error_codes: &[377098],
    fix_ids: &["schemaNumber_fix"],
    fix: Fix::Nodes(NUMBER_REFERENCES, |ctx, node| {
        let sf = ctx.source_file;
        let flows = ctx.tp.piping_flows(sf, false);
        let Some((name, finite)) = schema_number(ctx.tp, flows, node) else {
            return;
        };
        let in_access = name.kind() == SyntaxKind::Identifier
            && name.parent().kind() == SyntaxKind::PropertyAccessExpression;
        if !in_access || !ctx.touches(name) {
            return;
        }
        let range = lsproto::Range {
            start: ctx.byte_pos_to_lsp_position(name.pos()),
            end: ctx.byte_pos_to_lsp_position(name.end()),
        };
        ctx.action(&format!("Replace with {finite}"), &mut |tracker| {
            tracker.replace_range_with_text(sf, range, &finite["Schema.".len()..]);
        });
    }),
};
