//! Port of Effect-TS/tsgo `internal/rules/effect_succeed_with_void.go`.

use super::prelude::*;


/// EffectSucceedWithVoid suggests using Effect.void instead of Effect.succeed(undefined) or Effect.succeed(void 0).
pub static EFFECT_SUCCEED_WITH_VOID: Rule = Rule {
    name: "effectSucceedWithVoid",
    default_severity: Severity::Suggestion,
    codes: &[377016],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if let Some(m) = analyze_effect_succeed_with_void(ctx.tp, node) {
        ctx.report_node(m.at, diag::Effect_void_represents_the_same_outcome_as_Effect_succeed_undefined_or_Effect_succeed_void_0_effect_effectSucceedWithVoid, &[]);
    }
    }),
};


/// EffectSucceedWithVoidMatch holds the AST nodes needed by both the diagnostic rule
/// and the quick-fix for the effectSucceedWithVoid pattern.
#[derive(Clone, Debug)]
pub struct EffectSucceedWithVoidMatch {
    /// Where the rule reports it.
    pub at: Node,
    /// The Effect.succeed(...) call expression (replacement target)
    pub call_node: Node,
    /// The Effect module identifier (e.g., "Effect" in Effect.succeed)
    pub effect_module_node: Node,
}

/// isVoidExpression checks if a node is `undefined`, `void 0`, or a parenthesized version of either.
pub fn is_void_expression(node: Node) -> bool {
    // Unwrap parenthesized expressions
    let node = skip_parentheses(node);

    // Check for `undefined`
    if node.kind() == SyntaxKind::Identifier && get_text_of_node(node) == "undefined" {
        return true;
    }

    // Check for `void 0`
    if node.kind() == SyntaxKind::VoidExpression {
        let operand = node.expression();
        if operand.kind() == SyntaxKind::NumericLiteral && get_text_of_node(operand) == "0" {
            return true;
        }
    }

    false
}

/// AnalyzeEffectSucceedWithVoid finds all Effect.succeed(undefined) and Effect.succeed(void 0) calls
/// that can be replaced with Effect.void.
pub fn analyze_effect_succeed_with_void(
    tp: &mut TypeParser<'_>,
    n: Node,
) -> Option<EffectSucceedWithVoidMatch> {
            if n.expression().is_some()
                && tp.is_effect_api(n.expression(), member!("succeed"))
            {
                if n.argument_list().is_some() && !n.arguments().is_empty() {
                    let arg = n.arguments().get(0);
                    if is_void_expression(arg) {
                        let mut effect_module = Node::NIL;
                        if n.expression().kind() == SyntaxKind::PropertyAccessExpression {
                            effect_module = n.expression().expression();
                        }
                        return Some(EffectSucceedWithVoidMatch {
                            at: n,
                            call_node: n,
                            effect_module_node: effect_module,
                        });
                    }
                }
            }
    None
}
