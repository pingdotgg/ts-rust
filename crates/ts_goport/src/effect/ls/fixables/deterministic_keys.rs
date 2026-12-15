//! Port of Effect-TS/tsgo `internal/fixables/deterministic_keys.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::deterministic_keys::deterministic_key;

pub static DETERMINISTIC_KEYS_FIX: Fixable = Fixable {
    error_codes: &[377049],
    fix_ids: &["deterministicKeys_fix"],
    fix: Fix::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let m = deterministic_key(ctx.tp, ctx.options, ctx.source_file, class);
        let Some((literal, expected)) = m.filter(|(literal, _)| ctx.touches(*literal)) else {
            return;
        };
        let description = format!("Replace '{}' with '{expected}'", literal.text());
        ctx.action(&description, &mut |tracker| {
            let flags = literal.token_flags() & TokenFlags::SINGLE_QUOTE;
            let new = tracker.node_factory().new_string_literal(&*expected, flags);
            tracker.replace(literal, new);
        });
    }),
};
