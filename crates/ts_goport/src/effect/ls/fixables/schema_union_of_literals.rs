//! Port of Effect-TS/tsgo `internal/fixables/schema_union_of_literals.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::schema_union_of_literals::analyze_schema_union_of_literals;

// Go: fixables/schema_union_of_literals.go:12 SchemaUnionOfLiteralsFix
pub static SCHEMA_UNION_OF_LITERALS_FIX: Fixable = Fixable {
    error_codes: &[377038],
    fix_ids: &["schemaUnionOfLiterals_fix"],
    fix: Fix::Popped(
        &[SyntaxKind::CallExpression],
        run_schema_union_of_literals_fix,
    ),
};

// Go: fixables/schema_union_of_literals.go:20 runSchemaUnionOfLiteralsFix
fn run_schema_union_of_literals_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_schema_union_of_literals(ctx.tp, ctx.source_file, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }

    let union_call_node = m.union_call_node;
    let first_literal_expression = m.first_literal_expression;
    let all_literal_args = &m.all_literal_args;

    ctx.action(
        "Replace with a single Schema.Literal call",
        &mut |tracker| {
            let f = tracker.node_factory();
            let cloned_expression = f.deep_clone_node(first_literal_expression);
            let cloned_args: Vec<Node> = all_literal_args
                .iter()
                .map(|&arg| f.deep_clone_node(arg))
                .collect();
            let new_call = call(f, cloned_expression, &cloned_args);
            tracker.replace_by_new(union_call_node, new_call);
        },
    );
}
