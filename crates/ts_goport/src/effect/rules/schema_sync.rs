//! Port of Effect-TS/tsgo `internal/rules/schema_sync.go`.

use super::prelude::*;


// SchemaSync discourages synchronous Schema decoding and encoding in any context.
pub static SCHEMA_SYNC: Rule = Rule {
    name: "schemaSync",
    default_severity: Severity::Off,
    codes: &[377130],
    only: None,
    check: Check::File(run_schema_sync),
};

fn run_schema_sync(ctx: &mut RuleContext<'_, '_>) {
    let mut methods = &super::schema_sync_in_effect::SYNC_TO_EFFECT_METHOD_V3;
    if ctx.tp.supported_effect_version() == EffectMajorVersion::V4 {
        methods = &super::schema_sync_in_effect::SYNC_TO_EFFECT_METHOD_V4;
    }

    fn visit(
        ctx: &mut RuleContext<'_, '_>,
        methods: &[(ExportMember, &str)],
        node: Node,
    ) {
            let callee = node.expression();
            let mut reference = skip_parentheses(callee);
            if reference.kind() == SyntaxKind::ElementAccessExpression {
                reference = reference.argument_expression();
            }
            // PORT: Go ranges over a map (random order). A reference names one
            // member, so at most one entry matches and the order does not
            // change the result.
            for (sync_name, effect_name) in methods {
                if ctx
                    .tp
                    .is_schema_api(reference, sync_name)
                    || ctx
                        .tp
                        .is_parse_result_api(reference, sync_name)
                    || ctx
                        .tp
                        .is_schema_parser_api(reference, sync_name)
                {
                    ctx.report_node(callee, diag::X_0_executes_synchronously_Use_Schema_1_to_compose_this_operation_through_Effect_without_throwing_effect_schemaSync, &[&get_source_text_of_node_from_source_file(ctx.source_file, callee, false), &effect_name]);
                    break;
                }
            }
        }
    let sf = ctx.source_file;
    for n in ctx.tp.nodes_of(sf, &[SyntaxKind::CallExpression]) {
        visit(ctx, methods, n);
    }
}
