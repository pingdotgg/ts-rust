//! Port of Effect-TS/tsgo `internal/rules/schema_union_of_literals.go`.

use super::prelude::*;


/// SchemaUnionOfLiterals detects Schema.Union(...) calls where all arguments
/// are Schema.Literal(...) calls and suggests combining them into a single
/// Schema.Literal call. This rule is V3-only and disabled by default.
pub static SCHEMA_UNION_OF_LITERALS: Rule = Rule {
    name: "schemaUnionOfLiterals",
    default_severity: Severity::Off,
    codes: &[377038],
    only: Some(EffectMajorVersion::V3),
    check: Check::Popped(&[SyntaxKind::CallExpression], |ctx, node| {
        if let Some(m) = analyze_schema_union_of_literals(ctx.tp, ctx.source_file, node) {
        ctx.report_node(m.at, diag::This_Schema_Union_contains_multiple_Schema_Literal_members_and_can_be_simplified_to_a_single_Schema_Literal_call_effect_schemaUnionOfLiterals, &[]);
    }
    }),
};


/// SchemaUnionOfLiteralsMatch holds the AST nodes needed by both the diagnostic rule
/// and the quick-fix for the schemaUnionOfLiterals pattern.
#[derive(Default)]
pub struct SchemaUnionOfLiteralsMatch {
    /// Where the rule reports it.
    pub at: Node,
    /// The full Schema.Union(...) call expression to be replaced
    pub union_call_node: Node,
    /// The callee expression (Schema.Literal) from the first argument
    pub first_literal_expression: Node,
    /// All arguments collected from every Schema.Literal(...) call, in order
    pub all_literal_args: Vec<Node>,
}

/// AnalyzeSchemaUnionOfLiterals finds all Schema.Union(...) calls where every argument
/// is a Schema.Literal(...) call, returning matches with captured nodes for diagnostics and fixes.
// Go: rules/schema_union_of_literals.go AnalyzeSchemaUnionOfLiterals
pub fn analyze_schema_union_of_literals(
    tp: &mut TypeParser<'_>,
    sf: Node,
    node: Node,
) -> Option<SchemaUnionOfLiteralsMatch> {

            let (m, ok) = analyze_schema_union_of_literals_node(tp, sf, node);
            if ok {
                return Some(m);
            }
    None
}

/// analyzeSchemaUnionOfLiteralsNode checks if a call expression is Schema.Union(...)
/// where all arguments are Schema.Literal(...) calls.
// Go: rules/schema_union_of_literals.go analyzeSchemaUnionOfLiteralsNode
fn analyze_schema_union_of_literals_node(
    tp: &mut TypeParser<'_>,
    sf: Node,
    node: Node,
) -> (SchemaUnionOfLiteralsMatch, bool) {
    let call = node;

    // Check if this is Schema.Union
    if !tp.is_schema_api(call.expression(), member!("Union")) {
        return (SchemaUnionOfLiteralsMatch::default(), false);
    }

    // Must have at least 2 arguments
    if call.argument_list().is_nil() || call.argument_list().nodes().len() < 2 {
        return (SchemaUnionOfLiteralsMatch::default(), false);
    }

    let mut first_literal_expression = Node::NIL;
    let mut all_literal_args: Vec<Node> = Vec::new();

    // Check that every argument is a call expression referencing Schema.Literal
    for (i, arg) in call.argument_list().nodes().iter().enumerate() {
        if arg.is_nil() || arg.kind() != SyntaxKind::CallExpression {
            return (SchemaUnionOfLiteralsMatch::default(), false);
        }
        let arg_call = arg;
        if !tp.is_schema_api(
            arg_call.expression(),
            member!("Literal"),
        ) {
            return (SchemaUnionOfLiteralsMatch::default(), false);
        }

        if i == 0 {
            first_literal_expression = arg_call.expression();
        }

        // Collect all arguments from this Schema.Literal(...) call
        if arg_call.argument_list().is_some() {
            all_literal_args.extend(arg_call.argument_list().nodes().iter());
        }
    }

    (
        SchemaUnionOfLiteralsMatch {
            at: node,
            union_call_node: node,
            first_literal_expression,
            all_literal_args,
        },
        true,
    )
}
