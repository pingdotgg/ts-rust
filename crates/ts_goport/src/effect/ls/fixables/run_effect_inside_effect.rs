//! Port of Effect-TS/tsgo `internal/fixables/run_effect_inside_effect.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::run_effect_inside_effect::run_in_generator;

pub static RUN_EFFECT_INSIDE_EFFECT_FIX: Fixable = Fixable {
    error_codes: &[377025, 377074],
    fix_ids: &["runEffectInsideEffect_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if node.arguments().is_empty() {
            return;
        }
        let run = run_in_generator(ctx.tp, node.expression(), node);
        let Some(run) = run.filter(|run| run.in_function && ctx.touches(node.expression())) else {
            return;
        };
        let sf = ctx.source_file;
        let is_v4 = ctx.tp.supported_effect_version() == EffectMajorVersion::V4;
        let (description, getter, new_name) = if is_v4 {
            let description = "Use the current services to run the Effect";
            (description, member!("context"), "effectContext")
        } else {
            (
                "Use a runtime to run the Effect",
                member!("runtime"),
                "effectRuntime",
            )
        };
        let block = run.generator.body();
        let known = yielded_name(ctx.tp, block, getter);
        let argument = node.arguments().at(0).pos();
        let insert_at = ctx.byte_pos_to_lsp_position(argument);
        ctx.action(description, &mut |tracker| {
            let effect = find_module_identifier(sf, "Effect");
            let name = known.as_deref().unwrap_or(new_name);
            if known.is_none() {
                insert_yield(tracker, block, &effect, getter.name, name);
            }
            let start = get_token_pos_of_node(node.expression(), sf, false);
            tracker.delete_range(sf, TextRange::new(start, argument));
            let method = run.method;
            let new = if is_v4 {
                format!("{effect}.{method}With({name})(")
            } else {
                let runtime = find_module_identifier(sf, "Runtime");
                format!("{runtime}.{method}({name}, ")
            };
            tracker.insert_text(sf, insert_at, &new);
        });
    }),
};

/// The last name in `const name = yield* Effect.getter()` in the block.
fn yielded_name(tp: &mut TypeParser<'_>, block: Node, getter: &ExportMember) -> Option<String> {
    let mut found = None;
    for statement in block.statements() {
        if statement.kind() != SyntaxKind::VariableStatement {
            continue;
        }
        let declarations = statement.declaration_list().declarations().nodes();
        let declaration = declarations.at(0);
        let value = declaration.initializer();
        if declarations.len() == 1
            && value.kind() == SyntaxKind::YieldExpression
            && value.asterisk_token().is_some()
            && value.expression().kind() == SyntaxKind::CallExpression
            && declaration.name().kind() == SyntaxKind::Identifier
            && tp.is_effect_api(value.expression().expression(), getter)
        {
            found = Some(get_text_of_node(declaration.name()));
        }
    }
    found
}

/// Puts `const name = yield* Effect.getter<never>()` at the start of the block.
fn insert_yield(tracker: &mut Tracker, block: Node, effect: &str, getter: &str, name: &str) {
    let f = tracker.node_factory();
    let never = f.new_keyword_type_node(SyntaxKind::NeverKeyword);
    let got = f.new_call_expression(
        access(f, f.new_identifier(effect), getter),
        Node::NIL,
        f.new_node_list(&[never]),
        f.new_node_list(&[]),
        NodeFlags::NONE,
    );
    let value = f.new_yield_expression(f.new_token(SyntaxKind::AsteriskToken), got);
    let name = f.new_identifier(name);
    let declaration = f.new_variable_declaration(name, Node::NIL, Node::NIL, value);
    let list = f.new_node_list(&[declaration]);
    let list = f.new_variable_declaration_list(list, NodeFlags::CONST);
    let statement = f.new_variable_statement(ModifierList::NIL, list);
    set_parent_in_children(statement);
    let options = NodeOptions {
        prefix: "\n".to_string(),
        suffix: "\n".to_string(),
        ..NodeOptions::default()
    };
    let sf = get_source_file_of_node(block);
    tracker.insert_node_at(sf, block.statements().at(0).pos(), statement, options);
}
