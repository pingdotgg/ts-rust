//! Port of Effect-TS/tsgo `internal/fixables/prefer_typed_schema_decoder.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::prefer_typed_schema_decoder::{typed_inputs, typed_name};

pub static PREFER_TYPED_SCHEMA_DECODER_FIX: Fixable = Fixable {
    error_codes: &[377112],
    fix_ids: &["preferTypedSchemaDecoder_fix"],
    fix: Fix::File(|ctx| {
        for (node, unknown) in typed_inputs(ctx.tp, ctx.source_file) {
            let typed = typed_name(unknown);
            if ctx.touches(node)
                && node.parent().kind() == SyntaxKind::PropertyAccessExpression
                && ctx.action(&format!("Replace with {typed}"), &mut |tracker| {
                    let new = tracker.node_factory().new_identifier(&*typed);
                    tracker.replace(node, new);
                })
            {
                return;
            }
        }
    }),
};
