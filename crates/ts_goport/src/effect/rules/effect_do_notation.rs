// Go: internal/rules/effect_do_notation.go

use super::prelude::*;

pub static EFFECT_DO_NOTATION: Rule = Rule {
    name: "effectDoNotation",
    default_severity: Severity::Off,
    codes: &[377085],
    only: None,
    check: Check::File(|ctx| {
        let kinds = &[
            SyntaxKind::Identifier,
            SyntaxKind::QualifiedName,
            SyntaxKind::PropertyAccessExpression,
            SyntaxKind::StringLiteral,
            SyntaxKind::NoSubstitutionTemplateLiteral,
        ];
        // `Do` in `Effect.Do` is not reported again.
        let mut end = 0;
        for node in ctx.tp.nodes_of(ctx.source_file, kinds) {
            if node.pos() >= end && ctx.tp.is_effect_api(node, member!("Do")) {
                ctx.report_node(node, diag::This_uses_the_Effect_do_emulation_Effect_gen_or_Effect_fn_achieve_the_same_result_with_native_JS_scopes_effect_effectDoNotation, &[]);
                end = node.end();
            }
        }
    }),
};
