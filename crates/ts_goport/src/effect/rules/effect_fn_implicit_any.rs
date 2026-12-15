// Go: internal/rules/effect_fn_implicit_any.go

use super::prelude::*;

pub static EFFECT_FN_IMPLICIT_ANY: Rule = Rule {
    name: "effectFnImplicitAny",
    default_severity: Severity::Error,
    codes: &[377062],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let options = ctx.program.options;
        if !options.get_strict_option_value(options.no_implicit_any) {
            return;
        }
        let Some(found) = ctx.tp.effect_fn_call(call) else {
            return;
        };
        if is_callback_expected(ctx.tp, call) {
            return;
        }
        for parameter in found.function_node().parameters() {
            if parameter.type_().is_some() || parameter.initializer().is_some() {
                continue;
            }
            let name = parameter.name();
            let mut text = declaration_name_to_string(name);
            if text.is_empty() {
                text.push_str("parameter");
            }
            ctx.report_node(name, diag::Parameter_0_implicitly_has_type_any_in_Effect_fn_Effect_fnUntraced_or_Effect_fnUntracedEager_No_parameter_type_is_available_from_an_explicit_annotation_or_contextual_function_type_effect_effectFnImplicitAny, &[&text]);
        }
    }),
};

/// The code around the call gives the types of the parameters.
fn is_callback_expected(tp: &mut TypeParser<'_>, call: Node) -> bool {
    let t = tp.checker.get_contextual_type(call, ContextFlags::NONE);
    tp.unroll_union_members(t)
        .into_iter()
        .any(|member| tp.is_callable(member))
}
