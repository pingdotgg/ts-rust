// Go: internal/rules/schema_sync.go, schema_sync_in_effect.go

use super::prelude::*;

/// The functions that run at once, and the ones of Effect v3 and v4 that give
/// an Effect.
static METHODS: [(ExportMember, [&str; 2]); 4] = [
    (ExportMember::new("decodeSync"), ["decode", "decodeEffect"]),
    (
        ExportMember::new("decodeUnknownSync"),
        ["decodeUnknown", "decodeUnknownEffect"],
    ),
    (ExportMember::new("encodeSync"), ["encode", "encodeEffect"]),
    (
        ExportMember::new("encodeUnknownSync"),
        ["encodeUnknown", "encodeUnknownEffect"],
    ),
];

pub static SCHEMA_SYNC: Rule = Rule {
    name: "schemaSync",
    default_severity: Severity::Off,
    codes: &[377130],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let mut name = skip_parentheses(call.expression());
        if name.kind() == SyntaxKind::ElementAccessExpression {
            name = name.argument_expression();
        }
        let modules = [&SCHEMA, &PARSE_RESULT, &SCHEMA_PARSER];
        if let Some(method) = effect_method(ctx.tp, name, &modules) {
            let text = get_text_of_node(call.expression());
            ctx.report_node(call.expression(), diag::X_0_executes_synchronously_Use_Schema_1_to_compose_this_operation_through_Effect_without_throwing_effect_schemaSync, &[&text, method]);
        }
    }),
};

pub static SCHEMA_SYNC_IN_EFFECT: Rule = Rule {
    name: "schemaSyncInEffect",
    default_severity: Severity::Suggestion,
    codes: &[377037],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let callee = call.expression();
        let Some(method) = effect_method(ctx.tp, callee, &[&PARSE_RESULT, &SCHEMA_PARSER]) else {
            return;
        };
        let flags = ctx.tp.get_effect_context_flags(call);
        if flags.intersects(EffectContextFlags::IN_EFFECT) {
            let text = get_text_of_node(callee);
            ctx.report_node(callee, diag::X_0_is_used_inside_an_Effect_generator_Schema_1_preserves_the_typed_Effect_error_channel_for_this_operation_without_throwing_effect_schemaSyncInEffect, &[&text, method]);
        }
    }),
};

fn effect_method(tp: &mut TypeParser<'_>, name: Node, modules: &[&Module]) -> Option<&'static str> {
    let is_v4 = tp.supported_effect_version() == EffectMajorVersion::V4;
    let mut methods = METHODS.iter();
    let (_, new) =
        methods.find(|(method, _)| modules.iter().any(|module| tp.is_api(name, module, method)))?;
    Some(new[usize::from(is_v4)])
}
