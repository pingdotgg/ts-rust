//! Port of Effect-TS/tsgo `internal/fixables/prefer_unsafe_constructor.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::prefer_unsafe_constructor::analyze_prefer_unsafe_constructor;

// Go: fixables/prefer_unsafe_constructor.go:14 PreferUnsafeConstructorFix
pub static PREFER_UNSAFE_CONSTRUCTOR_FIX: Fixable = Fixable {
    error_codes: &[377109],
    fix_ids: &["preferUnsafeConstructor_fix"],
    fix: Fix::Nodes(
        &[SyntaxKind::CallExpression],
        run_prefer_unsafe_constructor_fix,
    ),
};

// Go: fixables/prefer_unsafe_constructor.go:24 runPreferUnsafeConstructorFix
fn run_prefer_unsafe_constructor_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_prefer_unsafe_constructor(ctx.tp, ctx.source_file, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }
    if m.inner_callee.kind() != SyntaxKind::PropertyAccessExpression {
        return;
    }

    ctx.action(
        &format!("Replace with {}", m.unsafe_callee_text),
        &mut |tracker| {
            let outer_start = get_token_pos_of_node(m.outer_call, sf, false);
            let inner_start = get_token_pos_of_node(m.inner_call, sf, false);
            tracker.delete_range(sf, TextRange::new(outer_start, inner_start));
            let unsafe_name = tracker.node_factory().new_identifier(m.unsafe_name);
            tracker.replace(m.inner_callee_name, unsafe_name);
            tracker.delete_range(sf, TextRange::new(m.inner_call.end(), m.outer_call.end()));
        },
    );
}
