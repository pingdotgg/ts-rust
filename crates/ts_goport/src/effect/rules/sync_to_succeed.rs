//! Port of Effect-TS/tsgo `internal/rules/sync_to_succeed.go`.

use super::prelude::*;


/// SyncToSucceed suggests using Effect.succeed when an Effect.sync thunk returns
/// a value that is already constant at Effect construction time.
// Go: rules/sync_to_succeed.go SyncToSucceed
pub static SYNC_TO_SUCCEED: Rule = Rule {
    name: "syncToSucceed",
    default_severity: Severity::Suggestion,
    codes: &[377103],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if let Some(m) = analyze_sync_to_succeed(ctx.tp, node) {
        ctx.report_node(m.at, diag::Effect_succeed_expresses_this_constant_value_more_directly_than_Effect_sync_effect_syncToSucceed, &[]);
    }
    }),
};


/// SyncToSucceedMatch holds the nodes needed by the diagnostic and quick fix.
// Go: rules/sync_to_succeed.go SyncToSucceedMatch
#[derive(Clone, Copy)]
pub struct SyncToSucceedMatch {
    /// Where the rule reports it.
    pub at: Node,
    pub callee: Node,
    /// Replaceable property name; nil for named imports and local aliases.
    pub callee_name: Node,
    pub thunk: Node,
    pub constant_value: Node,
}

/// AnalyzeSyncToSucceed finds Effect.sync thunks whose result is already stable
/// when the Effect is constructed.
// Go: rules/sync_to_succeed.go AnalyzeSyncToSucceed
pub fn analyze_sync_to_succeed(
    tp: &mut TypeParser<'_>,
    node: Node,
) -> Option<SyncToSucceedMatch> {
            if node.expression().is_some()
                && tp.is_effect_api(node.expression(), member!("sync"))
                && node.argument_list().is_some()
                && node.arguments().len() == 1
            {
                let lazy =
                    parse_lazy_expression(node.arguments().get(0), LazyExpressionFlags::THUNK);
                if let Some(lazy) = lazy
                    && tp.is_expression_value_stable_at_location(lazy.expression, node)
                {
                    let mut callee_name = Node::NIL;
                    if node.expression().kind() == SyntaxKind::PropertyAccessExpression {
                        callee_name = node.expression().name();
                    }
                    return Some(SyncToSucceedMatch {
                        at: node.expression(),
                        callee: node.expression(),
                        callee_name,
                        thunk: lazy.node,
                        constant_value: lazy.expression,
                    });
                }
            }
    None
}
