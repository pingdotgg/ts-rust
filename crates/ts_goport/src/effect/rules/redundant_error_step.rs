// Go: internal/rules/redundant_map_error.go, redundant_or_die.go

use super::prelude::*;

pub static REDUNDANT_MAP_ERROR: Rule = Rule {
    name: "redundantMapError",
    default_severity: Severity::Suggestion,
    codes: &[377088, 377089],
    only: None,
    check: Check::File(|ctx| {
        let messages = [diag::This_generator_applies_the_same_inline_Effect_mapError_to_every_yielded_effect_Keep_that_Effect_mapError_inline_and_hoist_it_once_to_the_generator_result_Colon_Effect_gen_pipe_Effect_mapError_or_Effect_fn_function_Asterisk_Effect_mapError_effect_redundantMapError, diag::This_repeated_Effect_mapError_site_participates_in_the_hoistable_generator_wide_mapping_effect_redundantMapError];
        report_generators(ctx, member!("mapError"), true, messages);
    }),
};

pub static REDUNDANT_OR_DIE: Rule = Rule {
    name: "redundantOrDie",
    default_severity: Severity::Suggestion,
    codes: &[377096, 377097],
    only: None,
    check: Check::File(|ctx| {
        let messages = [diag::This_generator_applies_Effect_orDie_to_every_yielded_effect_Hoist_it_once_to_the_generator_result_Colon_Effect_gen_pipe_Effect_orDie_or_Effect_fn_function_Asterisk_Effect_orDie_effect_redundantOrDie, diag::This_repeated_Effect_orDie_site_participates_in_the_hoistable_generator_wide_orDie_effect_redundantOrDie];
        report_generators(ctx, member!("orDie"), false, messages);
    }),
};

/// A `yield*` of an Effect that has the step at its end.
#[derive(Clone, Copy)]
struct Yielded {
    node: Node,
    generator: Node,
    /// The name of the step.
    callee: Node,
    /// The argument of the step, when it has one.
    mapper: Node,
    text: &'static str,
}

/// Reports the generators for which each Effect that they yield ends with the
/// same step, so that the step can be once after the generator.
fn report_generators(
    ctx: &mut RuleContext<'_, '_>,
    method: &ExportMember,
    has_mapper: bool,
    [message, related]: [&'static Message; 2],
) {
    let flows = ctx.tp.piping_flows(ctx.source_file, true);
    let mut all: Vec<Yielded> = Vec::new();
    for flow in flows {
        all.extend(yielded_with_step(ctx.tp, flow, method, has_mapper));
    }
    let mut generators: Vec<Node> = Vec::new();
    for yielded in &all {
        if !generators.contains(&yielded.generator) {
            generators.push(yielded.generator);
        }
    }
    for generator in generators {
        let count = all
            .iter()
            .filter(|yielded| yielded.generator == generator)
            .count();
        if count < 2 {
            continue;
        }
        let mut steps: Vec<Yielded> = Vec::new();
        let is_other = for_each_yield_expression(generator.body(), &mut |node| {
            if !is_yield_of(ctx.tp, node, generator) {
                return false;
            }
            let Some(&yielded) = all.iter().find(|yielded| yielded.node == node) else {
                return true;
            };
            if has_mapper && !can_be_after(ctx.tp, yielded.mapper, yielded.mapper, generator)
                || steps
                    .first()
                    .is_some_and(|first| first.text != yielded.text)
            {
                return true;
            }
            steps.push(yielded);
            false
        });
        if !is_other && steps.len() == count {
            let steps: Vec<Node> = steps.iter().map(|yielded| yielded.callee).collect();
            let related = ctx.related_nodes(&steps, related);
            let sf = ctx.source_file;
            let start = get_token_pos_of_node(generator, sf, false);
            let keyword = TextRange::new(start, generator.asterisk_token().end());
            ctx.report_related(keyword, message, &[], related);
        }
    }
}

fn is_yield_of(tp: &mut TypeParser<'_>, node: Node, generator: Node) -> bool {
    node.asterisk_token().is_some()
        && node.expression().is_some()
        && tp.can_yield_effect(node)
        && tp.get_effect_yield_generator_function(node) == generator
}

fn yielded_with_step(
    tp: &mut TypeParser<'_>,
    flow: PipingFlow,
    method: &ExportMember,
    has_mapper: bool,
) -> Option<Yielded> {
    let step = *flow.transformations().last()?;
    let node = flow.node().parent();
    if !tp.is_effect_api(step.callee(), method) || node.kind() != SyntaxKind::YieldExpression {
        return None;
    }
    let generator = tp.get_effect_yield_generator_function(node);
    if !is_yield_of(tp, node, generator) || call_around(generator).is_nil() {
        return None;
    }
    let (mut mapper, mut text) = (Node::NIL, "");
    if has_mapper {
        mapper = unwrap_expression(step.args().at(0));
        if mapper.is_nil() {
            return None;
        }
        text = tp.text_of(mapper);
        if text.is_empty() {
            return None;
        }
    }
    Some(Yielded {
        node,
        generator,
        callee: step.callee(),
        mapper,
        text,
    })
}

/// The call `Effect.gen(generator)`.
fn call_around(generator: Node) -> Node {
    find_ancestor_kind(generator, SyntaxKind::CallExpression)
}

/// `node`, a part of `mapper`, uses nothing of the generator and nothing that
/// changes after it.
fn can_be_after(tp: &mut TypeParser<'_>, node: Node, mapper: Node, generator: Node) -> bool {
    if is_value_name(node) {
        let mut symbol = SymbolId::NIL;
        if node.parent().kind() == SyntaxKind::ShorthandPropertyAssignment {
            symbol = tp
                .checker
                .get_shorthand_assignment_value_symbol(node.parent());
        }
        if symbol.is_nil() {
            symbol = tp.get_symbol_at_location(node);
        }
        if symbol.is_some() {
            let places = symbol.declarations();
            let is_own = !places.is_empty()
                && places
                    .iter()
                    .all(|&place| is_node_descendant_of(place, mapper));
            if !is_own
                && (places
                    .iter()
                    .any(|&place| is_node_descendant_of(place, generator))
                    || !tp
                        .checker
                        .is_past_last_assignment(symbol, call_around(generator)))
            {
                return false;
            }
        }
    }
    !node.for_each_child(|child| !can_be_after(tp, child, mapper, generator))
}

/// `node` is a name that stands for a value, and not the name of a member.
fn is_value_name(node: Node) -> bool {
    let parent = node.parent();
    let is_member = match parent.kind() {
        SyntaxKind::PropertyAccessExpression => parent.name() == node,
        SyntaxKind::QualifiedName => parent.right() == node,
        _ => false,
    };
    node.kind() == SyntaxKind::Identifier
        && !is_member
        && !is_declaration_name_or_import_property_name(node)
        && !is_valid_type_only_alias_use_site(node)
}
