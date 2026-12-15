//! Port of Effect-TS/tsgo `internal/completions` (effect-tsgo 0.51.1,
//! `47cb1ed7`): the items that are added to the completions of TypeScript.

use crate::effect::ls::completion::{CompletionContext, parse_accessed_expression_for_completion};
use crate::effect::typeparser::*;
use crate::ls::prelude::*;

mod effect_diagnostics_comment;
mod self_in_classes;

use effect_diagnostics_comment::complete_comment;
use self_in_classes::{EFFECT_SQL_AND_RPC, SCHEMA_DATA_AND_CONTEXT, complete_class};

// Go: completions/completions.go All
/// The completions, in the order of their items.
pub static ALL: &[fn(&mut CompletionContext<'_, '_>)] = &[
    |ctx| complete_class(ctx, &SCHEMA_DATA_AND_CONTEXT),
    complete_generator,
    complete_comment,
    complete_duration,
    |ctx| complete_class(ctx, &EFFECT_SQL_AND_RPC),
    complete_brand,
];

const VARIABLE: lsproto::CompletionItemKind = lsproto::CompletionItemKind::VARIABLE;

// Go: completions/gen_function_star.go, completions/fn_function_star.go
/// `gen` after the dot of an object with that function, and `fn` after the one
/// of `Effect`.
fn complete_generator(ctx: &mut CompletionContext<'_, '_>) {
    let (sf, position) = (ctx.source_file, ctx.position);
    let Some(result) = parse_accessed_expression_for_completion(sf, position) else {
        return;
    };
    let object = result.accessed_object;
    // Without a dot this can be after the end of the file: no range for it.
    let start = object.end() + 1;
    if has_function(ctx.tp, object, "gen") {
        let range = ctx.range_to_cursor(start);
        let snippet = "gen(function*(){${0}})".to_string();
        ctx.add(
            range,
            VARIABLE,
            "gen(function*(){})".to_string(),
            snippet,
            None,
        );
    }
    if get_text_of_node(object) != find_effect_module_identifier(sf) {
        return;
    }
    let range = ctx.range_to_cursor(start);
    let name = name_of_variable(result.outer_node);
    if !name.is_empty() {
        let label = format!(r#"fn("{name}")"#);
        let snippet = format!("{label}(function*(${{1}}){{${{0}}}})");
        ctx.add(range, VARIABLE, label, snippet, None);
    }
    for method in ["fn", "fnUntraced"] {
        let label = format!("{method}(function*(){{}})");
        let snippet = format!("{method}(function*(${{1}}){{${{0}}}})");
        ctx.add(range, VARIABLE, label, snippet, None);
    }
}

fn has_function(tp: &mut TypeParser<'_>, object: Node, name: &str) -> bool {
    let t = tp.get_type_at_location(object);
    if t.is_nil() {
        return false;
    }
    let property = tp.checker.get_property_of_type_exported(t, name);
    if property.is_nil() {
        return false;
    }
    let t = tp.checker.get_type_of_symbol_at_location(property, object);
    let signatures = tp.checker.get_signatures_of_type(t, SignatureKind::CALL);
    !signatures.is_empty()
}

// Go: completions/fn_function_star.go findEnclosingVariableName
/// The name of the variable whose declaration has `node` in it, or "".
fn name_of_variable(node: Node) -> String {
    let name = find_ancestor_kind(node, SyntaxKind::VariableDeclaration).name();
    if name.kind() != SyntaxKind::Identifier {
        return String::new();
    }
    get_text_of_node(name)
}

// Go: completions/schema_brand.go
/// `brand("name")` after the dot of `Schema` in the variable `name`.
fn complete_brand(ctx: &mut CompletionContext<'_, '_>) {
    let (sf, position) = (ctx.source_file, ctx.position);
    let Some(result) = parse_accessed_expression_for_completion(sf, position) else {
        return;
    };
    let object = result.accessed_object;
    if object.kind() != SyntaxKind::Identifier
        || ctx.tp.supported_effect_version() != EffectMajorVersion::V3
        || get_text_of_node(object) != find_module_identifier(sf, "Schema")
    {
        return;
    }
    let name = name_of_variable(result.outer_node);
    if !name.is_empty() {
        let range = ctx.range_to_cursor(object.end() + 1);
        let label = format!(r#"brand("{name}")"#);
        ctx.add(range, VARIABLE, label.clone(), label, None);
    }
}

const DURATION_UNITS: [&str; 8] = [
    "nanos", "micros", "millis", "seconds", "minutes", "hours", "days", "weeks",
];

// Go: completions/duration_input.go
/// The units in a text whose type is the one of a duration: a union that has
/// `${number} nanos`.
fn complete_duration(ctx: &mut CompletionContext<'_, '_>) {
    let (sf, position) = (ctx.source_file, ctx.position);
    let token = astnav::find_preceding_token(sf, position);
    if token.is_nil() || !is_string_text_containing_node(token) {
        return;
    }
    let (start, end) = (get_token_pos_of_node(token, sf, false), token.end());
    let is_inside = start < position && position < end;
    if !is_inside && !(position == end && is_unterminated_literal(token)) || !is_expression(token) {
        return;
    }
    let checker = &mut *ctx.tp.checker;
    let t = checker.get_contextual_type_exported(token, ContextFlags::NONE);
    if t.is_nil() || !t.flags().intersects(TypeFlags::UNION) {
        return;
    }
    let is_duration = t.types().into_iter().any(|member| {
        // PORT: Go `strings.TrimSpace` trims Unicode White_Space, as `str::trim` does.
        member.flags().intersects(TypeFlags::TEMPLATE_LITERAL)
            && matches!(&member.as_template_literal_type().texts()[..], [_, text] if text.trim() == "nanos")
    });
    if !is_duration {
        return;
    }
    // Between the quotes.
    let range = ctx.range(start + 1, (end - 1).max(start + 1) - (start + 1));
    for unit in DURATION_UNITS {
        let kind = lsproto::CompletionItemKind::CONSTANT;
        ctx.add(
            range,
            kind,
            unit.to_string(),
            format!("${{0}} {unit}"),
            None,
        );
    }
}
