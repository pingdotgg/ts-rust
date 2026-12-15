//! Port of the hover hook of Effect-TS/tsgo `etslshooks/init.go`
//! (effect-tsgo 0.51.1): `afterQuickInfo`, `formatLayerHover`,
//! `isDeclarationName` and `formatEffectTypeParams`. Option `quickinfo`
//! (default true).

use crate::effect::etscore::{EffectPluginOptions, Switch};
use crate::effect::layergraph::*;
use crate::effect::rulerunner::enabled_options;
use crate::effect::typeparser::*;
use crate::prelude::*;

// Go: etslshooks/init.go:183 afterQuickInfo
/// Called by `ls/hover.rs` after the quick info and documentation of a hover
/// are built (Effect-TS/tsgo patch 012). It adds the Effect type parameters
/// to the documentation of an Effect-typed node, and answers a hover on
/// `yield*` in an Effect generator. Returns the quick info, the
/// documentation and the node whose range the hover takes (`Node::NIL`:
/// keep the range).
// PORT: Go also passes the program and the symbol. The type parser takes
// the checker's program (the same program), and Go does not read the symbol.
// Go makes the type parser before the plugin check; here it is made after
// it, so a project without the plugin does not touch the checker.
pub fn after_quick_info(
    c: &mut Checker,
    sf: Node,
    node: Node,
    mut quick_info: String,
    mut documentation: String,
    is_markdown: bool,
) -> (String, String, Node) {
    let mut range_node = Node::NIL;
    let options = enabled_options(c.compiler_options);
    if let Some(options) = options.filter(|options| options.is_on(Switch::Quickinfo)) {
        let tp = &mut TypeParser::new(c.program, c);
        let yielded = yielded_at(tp, node);
        let t = tp.get_type_at_location(yielded);
        let added = if let Some(effect) = tp.effect_yieldable_type(t) {
            quick_info = format!("(yield*) {}", tp.full_name(t));
            documentation = String::new();
            range_node = yielded.parent();
            effect_text(tp, &effect, is_markdown)
        } else {
            let t = tp.get_type_at_location(node);
            if tp.layer_type(t).is_some() && is_declaration_name(node) {
                layer_text(tp, sf, node.parent().initializer(), is_markdown, options)
            } else if let Some(effect) = tp.effect_type(t) {
                effect_text(tp, &effect, is_markdown)
            } else {
                return (quick_info, documentation, range_node);
            }
        };
        if !documentation.is_empty() {
            documentation.insert(0, '\n');
        }
        documentation.insert_str(0, &added);
    }
    (quick_info, documentation, range_node)
}

/// The expression of the `yield*` of an Effect generator that `node` is, or is
/// a token of.
fn yielded_at(tp: &mut TypeParser<'_>, node: Node) -> Node {
    let yield_node = match node.kind() {
        SyntaxKind::YieldKeyword | SyntaxKind::AsteriskToken => node.parent(),
        _ => node,
    };
    let can_yield = EffectContextFlags::CAN_YIELD_EFFECT;
    if yield_node.kind() == SyntaxKind::YieldExpression
        && yield_node.asterisk_token().is_some()
        && yield_node.expression().is_some()
        && tp
            .get_effect_context_flags(yield_node)
            .intersects(can_yield)
    {
        return yield_node.expression();
    }
    Node::NIL
}

// Go: etslshooks/init.go formatLayerHover
/// The services of the layer that `value` makes, and links to diagrams of it.
fn layer_text(
    tp: &mut TypeParser<'_>,
    sf: Node,
    value: Node,
    is_markdown: bool,
    options: &EffectPluginOptions,
) -> String {
    let mut text = String::new();
    if value.is_nil() {
        return text;
    }
    let depth = i32::try_from(options.get_layer_graph_follow_depth());
    let extract = ExtractLayerGraphOptions {
        follow_symbols_depth: depth.unwrap_or(i32::MAX),
        ..ExtractLayerGraphOptions::default()
    };
    let graph = extract_layer_graph(tp, value, sf, extract);
    let services = format_quick_info(tp, &graph, sf);
    let fence = if is_markdown { "```\n" } else { "" };
    if !services.is_empty() {
        text = format!("{fence}{services}\n{fence}");
    }
    if options.is_on(Switch::NoExternal) {
        return text;
    }
    let nested = format_nested_layer_graph(tp, &graph, sf);
    let outline = format_outline_graph(&extract_outline_graph(tp, &graph), sf);
    let base_url = options.get_mermaid_base_url();
    let mut separator = "";
    for (title, diagram) in [("Show full graph", nested), ("Show outline", outline)] {
        if diagram.is_empty() {
            continue;
        }
        let url = encode_mermaid_url(&base_url, &diagram);
        if is_markdown {
            text += &format!("{separator}[{title}]({url})");
            separator = " - ";
        } else {
            text += &format!("{{@link {url} {title}}}\n\n");
        }
    }
    if !separator.is_empty() {
        text += "\n\n";
    }
    text
}

// Go: etslshooks/init.go isDeclarationName
/// The node is the name of a variable or a property.
fn is_declaration_name(node: Node) -> bool {
    let parent = node.parent();
    let kinds = [
        SyntaxKind::VariableDeclaration,
        SyntaxKind::PropertyDeclaration,
    ];
    kinds.contains(&parent.kind()) && parent.name() == node
}

// Go: etslshooks/init.go formatEffectTypeParams
/// The three type parameters of an Effect.
fn effect_text(tp: &mut TypeParser<'_>, effect: &Effect, is_markdown: bool) -> String {
    let [a, e, r] = [effect.a, effect.e, effect.r].map(|t| tp.full_name(t));
    if is_markdown {
        format!(
            "```ts\n/* Effect Type Parameters */\ntype Success = {a}\ntype Failure = {e}\ntype Requirements = {r}\n```\n"
        )
    } else {
        format!("Effect Type Parameters:\n  Success = {a}\n  Failure = {e}\n  Requirements = {r}\n")
    }
}
