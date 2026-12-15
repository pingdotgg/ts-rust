// Go: internal/rules/catch_to_ignore.go

use super::prelude::*;

/// CatchToIgnore suggests using Effect.ignore when a catch handler returns
/// Effect.void.
pub static CATCH_TO_IGNORE: Rule = Rule {
    name: "catchToIgnore",
    default_severity: Severity::Suggestion,
    codes: &[377099],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if let Some(m) = catch_to_ignore(ctx.tp, step) {
            let old = if m.method == "ignore" {
                "catch"
            } else {
                "catchCause"
            };
            ctx.report_node(step.callee(), diag::Effect_1_expresses_ignored_failure_more_directly_than_Effect_0_returning_Effect_void_effect_catchToIgnore, &[old, m.method]);
        }
    }),
};

pub fn catch_to_ignore(tp: &mut TypeParser<'_>, step: Step) -> Option<Replaced> {
    let method = if tp.is_effect_api(step.callee(), member!("catch")) {
        "ignore"
    } else if tp.is_effect_api(step.callee(), member!("catchCause")) {
        "ignoreCause"
    } else {
        return None;
    };
    let returned = lazy_expression(*step.args().first()?, LazyExpressionFlags::NONE);
    if !tp.is_effect_api(skip_parentheses(returned), member!("void")) {
        return None;
    }
    let effect = tp.strict_effect_type(step.out_type())?;
    is_void_like(effect.a).then_some(Replaced {
        method,
        arguments: Default::default(),
    })
}

// Go: rules.isVoidLikeEffectSuccess
fn is_void_like(t: TypeId) -> bool {
    let flags = t.flags();
    flags.intersects(TypeFlags::VOID_LIKE | TypeFlags::NEVER)
        || flags.intersects(TypeFlags::UNION)
            && !t.types().is_empty()
            && t.types().iter().all(|&member| is_void_like(member))
}
