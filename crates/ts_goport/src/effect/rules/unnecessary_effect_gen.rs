// Go: internal/rules/unnecessary_effect_gen.go

use super::prelude::*;

/// UnnecessaryEffectGen detects an Effect.gen that only yields one effect.
pub static UNNECESSARY_EFFECT_GEN: Rule = Rule {
    name: "unnecessaryEffectGen",
    default_severity: Severity::Suggestion,
    codes: &[377017],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if unnecessary_effect_gen(ctx.tp, node).is_some() {
            ctx.report_node(node, diag::This_Effect_gen_contains_a_single_return_statement_effect_unnecessaryEffectGen, &[]);
        }
    }),
};

/// The only effect of an Effect.gen.
pub struct OnlyYield {
    pub effect: Node,
    returns: bool,
    pub effect_module: Node,
}

impl OnlyYield {
    /// The generator gives the same value as the effect. Only an edit asks this.
    // Go: rules/unnecessary_effect_gen.go UnnecessaryEffectGenSuccessIsVoid
    pub fn gives_same_value(&self, tp: &mut TypeParser<'_>) -> bool {
        if self.returns {
            return true;
        }
        let t = tp.get_type_at_location(self.effect);
        let effect = tp.effect_type(t);
        effect.is_some_and(|t| t.a.is_some() && t.a.flags().intersects(TypeFlags::VOID_LIKE))
    }
}

pub fn unnecessary_effect_gen(tp: &mut TypeParser<'_>, node: Node) -> Option<OnlyYield> {
    let generator = tp.effect_gen_call(node)?;
    let body = generator.body();
    if node.arguments().len() != 1
        || body.kind() != SyntaxKind::Block
        || body.statements().len() != 1
    {
        return None;
    }
    let statement = body.statements().at(0);
    let returns = statement.kind() == SyntaxKind::ReturnStatement;
    let yielded = statement.expression();
    let effect = yielded.expression();
    if !returns && statement.kind() != SyntaxKind::ExpressionStatement
        || yielded.kind() != SyntaxKind::YieldExpression
        || yielded.asterisk_token().is_nil()
        || effect.is_nil()
        || for_each_yield_expression(effect, &mut |inner| inner.asterisk_token().is_some())
    {
        return None;
    }
    Some(OnlyYield {
        effect,
        returns,
        effect_module: generator.effect_module(),
    })
}
