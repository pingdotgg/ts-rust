//! `no-useless-default-assignment`: a default value that is never used.
//!
//! The functions here give the type of a value that is there before the default.
//! Nil says that nothing is known, or that the default can be used.

use crate::lint::context::{LintContext, parts};
use crate::lint::rules::TypedRule;
use crate::prelude::SyntaxKind as K;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-useless-default-assignment",
    kinds: &[K::BindingElement, K::Parameter],
    start: Some(start),
    check,
};

fn start(ctx: &mut LintContext<'_>) {
    let options = options();
    if !options.get_strict_option_value(options.strict_null_checks) {
        let text = "This rule requires the `strictNullChecks` compiler option to be turned on to function correctly.";
        ctx.report(TextRange::new(0, 0), "noStrictNullCheck", text);
    }
}

fn check(ctx: &mut LintContext<'_>, node: Node) {
    if node.initializer().is_nil() {
        return;
    }
    let value = skip_parentheses(node.initializer());
    let is_parameter = node.kind() == K::Parameter;
    if value.kind() == K::Identifier && value.text() == "undefined" {
        report_undefined(ctx, node, is_parameter);
        return;
    }
    let (word, t) = if is_parameter {
        ("parameter", expected_parameter(ctx, node))
    } else if node.parent().kind() == K::ObjectBindingPattern {
        ("property", element_type(ctx, node))
    } else {
        ("property", tuple_element(ctx, node))
    };
    if t.is_some() && !can_be_undefined(t) {
        report(ctx, node, word, t);
    }
}

fn report_undefined(ctx: &mut LintContext<'_>, node: Node, is_parameter: bool) {
    let range = ctx.trim(node.initializer());
    if is_parameter
        && node.type_().is_some()
        && can_be_undefined(ctx.checker.get_type_from_type_node(node.type_()))
    {
        let text =
            "Using `= undefined` to make a parameter optional adds unnecessary runtime logic.";
        ctx.report(range, "preferOptionalSyntax", text);
        return;
    }
    let text = if is_parameter {
        "Default value is useless because it is undefined. Optional parameters are already undefined by default."
    } else {
        "Default value is useless because it is undefined. Optional properties are already undefined by default."
    };
    ctx.report(range, "uselessUndefined", text)
        .help("Remove the default assignment");
}

fn report(ctx: &mut LintContext<'_>, node: Node, word: &str, t: TypeId) {
    let simple = TypeFlags::STRING_LIKE
        | TypeFlags::NUMBER_LIKE
        | TypeFlags::BOOLEAN_LIKE
        | TypeFlags::BIG_INT_LIKE
        | TypeFlags::ES_SYMBOL_LIKE;
    let is_simple = !t
        .flags()
        .intersects(TypeFlags::UNION | TypeFlags::INTERSECTION)
        && (t.flags().intersects(simple) || !t.symbol().name().is_empty());
    let name = is_simple.then(|| ctx.checker.type_to_string_exported(t));
    let reason = match &name {
        Some(name) => format!("has type `{name}` (not nullish)"),
        None => "is not nullish".to_string(),
    };
    let text = format!(
        "Default value is useless because the {word} {reason}. This default assignment will never be used."
    );
    let range = ctx.trim(node.initializer());
    // Only a parameter can have a type.
    let target = if node.type_().is_some() {
        node.type_()
    } else {
        node.name()
    };
    let target = ctx.trim(target);
    let report = ctx
        .report(range, "uselessDefaultAssignment", text)
        .help("Remove the default assignment")
        .label(range, "Default value");
    if let Some(name) = name {
        report.label(target, format!("{word} type `{name}` is not nullish"));
    }
}

fn can_be_undefined(t: TypeId) -> bool {
    t.flags().intersects(TypeFlags::ANY | TypeFlags::UNKNOWN)
        || parts(t, TypeFlags::UNION).any(|part| part.flags().intersects(TypeFlags::UNDEFINED))
}

/// The type that the context of a function expression gives for its parameter
/// `node`. A default value in the context does not make a parameter optional:
/// later versions of `tsgolint` say that it does.
fn expected_parameter(ctx: &mut LintContext<'_>, node: Node) -> TypeId {
    let function = node.parent();
    if !matches!(function.kind(), K::ArrowFunction | K::FunctionExpression) {
        return TypeId::NIL;
    }
    let checker = &mut *ctx.checker;
    let context = checker.get_contextual_type(function, ContextFlags::NONE);
    if context.is_nil() {
        return TypeId::NIL;
    }
    let signatures = checker.get_signatures_of_type(context, SignatureKind::CALL);
    if signatures.is_empty() || signatures[0].declaration() == function {
        return TypeId::NIL;
    }
    let index = index_of(function.parameters(), node);
    let mut first = TypeId::NIL;
    for signature in signatures {
        let Some(&parameter) = signature.parameters().get(index) else {
            return TypeId::NIL;
        };
        let declaration = parameter.value_declaration();
        let is_rest =
            declaration.kind() == K::Parameter && declaration.dot_dot_dot_token().is_some();
        if is_rest || parameter.flags().intersects(SymbolFlags::OPTIONAL) {
            return TypeId::NIL;
        }
        let t = checker.get_type_of_symbol(parameter);
        if t.flags().intersects(TypeFlags::TYPE_PARAMETER) || can_be_undefined(t) {
            return TypeId::NIL;
        }
        if first.is_nil() {
            first = t;
        }
    }
    first
}

/// The type of the element `node` of an array pattern when the value is a tuple
/// that always has the element.
fn tuple_element(ctx: &mut LintContext<'_>, node: Node) -> TypeId {
    let pattern = node.parent();
    let tuple = source_type(ctx, pattern);
    if !ctx.checker.is_tuple_type(tuple) {
        return TypeId::NIL;
    }
    let types = ctx.checker.get_type_arguments(tuple);
    let infos = tuple.target().element_infos();
    let length = types.len().min(infos.len());
    let index = index_of(pattern.elements(), node);
    if index >= length.min(tuple.target().min_length() as usize) {
        return TypeId::NIL;
    }
    // After a rest element the place in the tuple is not known: the type can be
    // the one of each element up to the last that can be at `index`.
    let fixed = tuple.target().fixed_length() as usize;
    let (mut start, mut end) = (index, index + 1);
    if index >= fixed {
        (start, end) = (fixed, fixed);
        let mut position = fixed;
        while end < length && position <= index {
            if infos[end].flags().intersects(ElementFlags::REQUIRED) {
                position += 1;
            }
            end += 1;
        }
    }
    let types = &types[start..end];
    if types.iter().any(|&t| can_be_undefined(t)) {
        return TypeId::NIL;
    }
    ctx.checker.get_union_type(types)
}

/// The type of the value that the pattern `pattern` takes apart.
fn source_type(ctx: &mut LintContext<'_>, pattern: Node) -> TypeId {
    let parent = pattern.parent();
    match parent.kind() {
        K::VariableDeclaration if parent.initializer().is_some() => {
            ctx.type_at(parent.initializer())
        }
        K::Parameter => {
            let function = parent.parent();
            if !is_function_like(function) {
                return TypeId::NIL;
            }
            let signature = ctx.checker.get_signature_from_declaration(function);
            let mut index = index_of(function.parameters(), parent);
            if signature.this_parameter().is_some() && is_this_parameter(function.parameters()[0]) {
                index -= 1;
            }
            match signature.parameters().get(index) {
                Some(&parameter) => ctx.checker.get_type_of_symbol(parameter),
                None => TypeId::NIL,
            }
        }
        K::BindingElement => element_type(ctx, parent),
        _ => TypeId::NIL,
    }
}

/// The type of the part of the value that the binding element `node` names.
fn element_type(ctx: &mut LintContext<'_>, node: Node) -> TypeId {
    let pattern = node.parent();
    let source = source_type(ctx, pattern);
    if source.is_nil() {
        return TypeId::NIL;
    }
    if pattern.kind() == K::ArrayBindingPattern {
        let index = index_of(pattern.elements(), node);
        if ctx.checker.is_tuple_type(source)
            && let Some(&t) = ctx.checker.get_type_arguments(source).get(index)
        {
            return t;
        }
        return ctx.checker.get_number_index_type(source);
    }
    let Some(name) = property_name(node.property_name_or_name()) else {
        return TypeId::NIL;
    };
    let property = ctx.checker.get_property_of_type(source, name);
    if property.is_nil() {
        return TypeId::NIL;
    }
    // An optional property is always there when each branch of the value has it.
    let declaration = pattern.parent();
    if property.flags().intersects(SymbolFlags::OPTIONAL)
        && !(declaration.kind() == K::VariableDeclaration
            && all_branches_have(declaration.initializer(), name))
    {
        return TypeId::NIL;
    }
    ctx.checker.get_type_of_symbol_at_location(property, node)
}

fn all_branches_have(value: Node, name: &str) -> bool {
    let value = skip_parentheses(value);
    match value.kind() {
        K::ObjectLiteralExpression => value
            .properties()
            .iter()
            .any(|property| property_name(property.name()) == Some(name)),
        K::ConditionalExpression => {
            all_branches_have(value.when_true(), name)
                && all_branches_have(value.when_false(), name)
        }
        _ => false,
    }
}

/// The text of a name. `[a]` counts as `a`, as in `tsgolint`.
fn property_name(mut name: Node) -> Option<&'static str> {
    if name.kind() == K::ComputedPropertyName {
        name = name.expression();
    }
    (name.kind() == K::Identifier || is_literal_expression(name)).then(|| name.text())
}

fn index_of(nodes: NodeSlice, node: Node) -> usize {
    let index = nodes.iter().position(|other| other == node);
    index.expect("a node is in the list of its parent")
}
