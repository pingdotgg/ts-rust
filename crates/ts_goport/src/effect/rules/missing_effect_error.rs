// Go: internal/rules/missing_effect_error.go

use super::prelude::*;

/// MissingEffectError detects an Effect whose errors do not fit the errors that
/// its place expects.
pub static MISSING_EFFECT_ERROR: Rule = Rule {
    name: "missingEffectError",
    default_severity: Severity::Error,
    codes: &[377003],
    only: None,
    check: Check::File(|ctx| {
        for m in missing_errors(ctx.tp, ctx.source_file) {
            let missing = ctx.tp.union_text(&m.missing);
            ctx.report_node(
                m.node,
                diag::Missing_errors_0_in_the_expected_Effect_type_effect_missingEffectError,
                &[&missing],
            );
        }
    }),
};

/// An Effect with errors that its place does not expect.
pub struct MissingErrors {
    pub node: Node,
    pub missing: Vec<TypeId>,
    pub expected: TypeId,
}

pub fn missing_errors(tp: &mut TypeParser<'_>, sf: Node) -> Vec<MissingErrors> {
    let errors = tp.checker.get_relation_errors(sf).into_iter();
    let errors = errors.filter_map(|error| {
        let found = tp.effect_type(error.source);
        let expected = tp.effect_type(error.target)?.e;
        let found = found?.e;
        if found.flags().intersects(TypeFlags::NEVER) {
            return None;
        }
        let missing = tp.members_outside(found, expected);
        (!missing.is_empty()).then_some(MissingErrors {
            node: error.error_node,
            missing,
            expected,
        })
    });
    errors.collect()
}
