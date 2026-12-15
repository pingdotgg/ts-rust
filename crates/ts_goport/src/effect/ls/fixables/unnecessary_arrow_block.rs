//! Port of Effect-TS/tsgo `internal/fixables/unnecessary_arrow_block.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_arrow_block::only_returned;

pub static UNNECESSARY_ARROW_BLOCK_FIX: Fixable = Fixable {
    error_codes: &[377084],
    fix_ids: &["unnecessaryArrowBlock_fix"],
    fix: Fix::Nodes(&[SyntaxKind::ArrowFunction], |ctx, node| {
        let (sf, body, returned) = (ctx.source_file, node.body(), only_returned(node));
        if returned.is_nil() || !ctx.touches(body) {
            return;
        }
        let text = get_source_text_of_node_from_source_file(sf, returned, false);
        let insert_at = ctx.byte_pos_to_lsp_position(body.pos());
        ctx.action("Use a concise arrow body", &mut |tracker| {
            tracker.delete_range(sf, TextRange::new(body.pos(), body.end()));
            tracker.insert_text(sf, insert_at, &format!("({text})"));
        });
    }),
};
