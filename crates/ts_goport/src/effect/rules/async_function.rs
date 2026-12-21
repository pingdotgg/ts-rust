// Go: internal/rules/async_function.go

use super::prelude::*;

static FUNCTIONS: &[SyntaxKind] = &[
    SyntaxKind::FunctionDeclaration,
    SyntaxKind::FunctionExpression,
    SyntaxKind::ArrowFunction,
    SyntaxKind::MethodDeclaration,
];

pub static ASYNC_FUNCTION: Rule = Rule {
    name: "asyncFunction",
    default_severity: Severity::Off,
    codes: &[377081],
    only: None,
    check: Check::Nodes(FUNCTIONS, |ctx, function| {
        if get_combined_modifier_flags(function).intersects(ModifierFlags::ASYNC) {
            ctx.report_node(function, diag::This_code_declares_an_async_function_consider_representing_this_async_control_flow_with_Effect_values_and_Effect_gen_effect_asyncFunction, &[]);
        }
    }),
};
