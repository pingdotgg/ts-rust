//! `no-unsafe-enum-assignment`: a value that is not of the enum where an enum is expected.
//!
//! Each kind of node gives a *receiver*, the type that a place expects, and a *sender*,
//! the expression of the value. `enums::mismatch` compares the two types. The receiver
//! comes first, because most of them have no enum (`enums::can_mismatch`): then nobody asks
//! for the type of the sender.

use crate::lint::context::LintContext;
use crate::lint::enums::{has_enum_member, is_slow};
use crate::lint::rules::TypedRule;
use crate::prelude::SyntaxKind as K;
use crate::prelude::*;
use goport_cell::small::{SmallVec, smallvec};

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unsafe-enum-assignment",
    kinds: &[
        K::ArrayLiteralExpression,
        K::ArrowFunction,
        K::AsExpression,
        K::BinaryExpression,
        K::BindingElement,
        K::CallExpression,
        K::ElementAccessExpression,
        K::JsxAttribute,
        K::NewExpression,
        K::ObjectLiteralExpression,
        K::Parameter,
        K::PostfixUnaryExpression,
        K::PrefixUnaryExpression,
        K::PropertyDeclaration,
        K::ReturnStatement,
        K::SatisfiesExpression,
        K::ShorthandPropertyAssignment,
        K::TaggedTemplateExpression,
        K::TypeAssertionExpression,
        K::VariableDeclaration,
    ],
    start: None,
    check,
};

/// The name of a message and its text before the names of the enums.
type Message = (&'static str, &'static str);

const ACCESS: Message = (
    "unsafeEnumAccess",
    "The computed key used here does not have a shared enum type with the expected enum",
);
const ARGUMENT: Message = (
    "unsafeEnumArgument",
    "The argument passed here does not have a shared enum type with the expected enum",
);
const ASSERTION: Message = (
    "unsafeEnumAssertion",
    "The value asserted here does not have a shared enum type with the expected enum",
);
const ASSIGNMENT: Message = (
    "unsafeEnumAssignment",
    "The value assigned here does not have a shared enum type with the expected enum",
);
const MUTATION: Message = (
    "unsafeEnumMutation",
    "This mutation can produce a value outside of the expected enum",
);
const RETURN: Message = (
    "unsafeEnumReturn",
    "The value returned here does not have a shared enum type with the expected enum",
);

/// A few types.
type Types = SmallVec<[TypeId; 4]>;

fn check(ctx: &mut LintContext<'_>, node: Node) {
    match node.kind() {
        K::VariableDeclaration => {
            if !has_type_of_initializer(node) {
                check_initializer(ctx, node, node.initializer());
            }
        }
        K::Parameter | K::BindingElement => check_initializer(ctx, node, node.initializer()),
        K::ShorthandPropertyAssignment => {
            check_initializer(ctx, node, node.object_assignment_initializer());
        }
        K::PropertyDeclaration => check_class_property(ctx, node),
        K::BinaryExpression => check_binary_expression(ctx, node),
        K::PrefixUnaryExpression => {
            if matches!(node.operator(), K::PlusPlusToken | K::MinusMinusToken) {
                check_mutation(ctx, node.operand(), node);
            }
        }
        K::PostfixUnaryExpression => check_mutation(ctx, node.operand(), node),
        K::AsExpression | K::TypeAssertionExpression => {
            check_against_type_node(ctx, node, ASSERTION);
        }
        K::SatisfiesExpression => {
            if !ctx.enums.reported.contains(&node) {
                check_against_type_node(ctx, node, ASSIGNMENT);
            }
        }
        K::ReturnStatement => {
            if node.expression().is_some() {
                check_return(ctx, node.expression(), node);
            }
        }
        K::ArrowFunction => {
            // PERF: without a type node the type is the one of the body.
            let is_inferred = node.type_().is_nil() && !is_in_js_file(node) && !is_slow();
            if !is_block(node.body()) && !is_inferred {
                check_return(ctx, node.body(), node.body());
            }
        }
        K::CallExpression | K::NewExpression => {
            // `new A` has no arguments.
            if !node.arguments().is_empty() {
                check_arguments(ctx, node, node.arguments().iter(), 0);
            }
        }
        K::TaggedTemplateExpression => {
            // The first parameter gets the texts.
            let template = node.template();
            if is_template_expression(template) {
                let values = template.template_spans().nodes();
                check_arguments(ctx, node, values.iter().map(Node::expression), 1);
            }
        }
        K::JsxAttribute => {
            let value = node.initializer();
            if value.is_some() && is_jsx_expression(value) && value.expression().is_some() {
                check_in_context(ctx, value.expression(), value.expression());
            }
        }
        K::ArrayLiteralExpression | K::ObjectLiteralExpression => check_literal(ctx, node),
        K::ElementAccessExpression => check_key(ctx, node),
        _ => {}
    }
}

// ── The places ────────────────────────────────────────────────────────

fn check_initializer(ctx: &mut LintContext<'_>, node: Node, initializer: Node) {
    if initializer.is_some() && !is_literal(skip_parentheses(initializer)) {
        let receiver = ctx.type_at(node.name());
        check_value(ctx, receiver, initializer, node, ASSIGNMENT);
    }
}

/// Is the type of the variable the one of its initializer, but with `string` for `"a"` and
/// `number` for `1`? Then the initializer is always right.
///
/// PERF: this is so for nearly all variables. It saves the search for an enum in large types.
fn has_type_of_initializer(variable: Node) -> bool {
    variable.type_().is_nil()
        && !is_in_js_file(variable)
        && !is_slow()
        // The first declaration gives the type.
        && variable.symbol().declarations().len() <= 1
}

fn check_against_type_node(ctx: &mut LintContext<'_>, node: Node, message: Message) {
    let receiver = ctx.type_at(node.type_());
    check_value(ctx, receiver, node.expression(), node, message);
}

fn check_binary_expression(ctx: &mut LintContext<'_>, node: Node) {
    if !is_assignment_expression(node, false) {
        return;
    }
    match node.operator_token().kind() {
        K::EqualsToken
        | K::AmpersandAmpersandEqualsToken
        | K::AmpersandEqualsToken
        | K::QuestionQuestionEqualsToken
        | K::CaretEqualsToken
        | K::BarEqualsToken
        | K::BarBarEqualsToken => {
            let receiver = ctx.type_at(node.left());
            check_value(ctx, receiver, node.right(), node, ASSIGNMENT);
        }
        _ => check_mutation(ctx, node.left(), node),
    }
}

/// `node` calculates a new value for `target`.
fn check_mutation(ctx: &mut LintContext<'_>, target: Node, node: Node) {
    let t = ctx.type_at(target);
    if has_enum_member(ctx.constraint(t)) {
        report(ctx, node, MUTATION, &[t]);
    }
}

fn check_return(ctx: &mut LintContext<'_>, sender: Node, node: Node) {
    if is_literal(skip_parentheses(sender)) {
        return;
    }
    let mut function = sender.parent();
    while function.is_some() && !is_function_like_declaration(function) {
        function = function.parent();
    }
    if function.is_nil() {
        return;
    }
    let is_async = is_async_function(function);
    let signature = ctx.checker.get_signature_from_declaration(function);
    let mut receiver = ctx.checker.get_return_type_of_signature(signature);
    if is_async {
        receiver = ctx.checker.get_awaited_type(receiver);
    }
    if receiver.is_nil() || !ctx.can_mismatch(receiver) {
        return;
    }
    let mut t = ctx.type_at(sender);
    if is_async {
        t = ctx.checker.get_awaited_type(t);
    }
    if t.is_some() {
        check_typed_value(ctx, receiver, sender, Some(t), node, RETURN);
    }
}

/// `skipped`: how many parameters get no value from `arguments`.
fn check_arguments(
    ctx: &mut LintContext<'_>,
    call: Node,
    arguments: impl Iterator<Item = Node>,
    skipped: usize,
) {
    let mut parameters = Parameters::of_call(ctx, call);
    parameters.next = skipped;
    for argument in arguments {
        if is_spread_element(argument) {
            let spread = ctx.type_at(argument.expression());
            if ctx.checker.is_tuple_type(spread) {
                check_spread_tuple(ctx, &mut parameters, argument, spread);
                continue;
            }
        }
        if let Some(receiver) = parameters.next() {
            check_value(ctx, receiver, argument, argument, ARGUMENT);
        }
    }
}

fn check_spread_tuple(
    ctx: &mut LintContext<'_>,
    parameters: &mut Parameters,
    argument: Node,
    spread: TypeId,
) {
    let mut expected = Types::new();
    for element in ctx.arguments_of(spread) {
        if let Some(receiver) = parameters.next()
            && ctx.mismatch(element, receiver)
        {
            expected.push(receiver);
        }
    }
    if !expected.is_empty() {
        report(ctx, argument, ARGUMENT, &expected);
    }
    let flags = spread.target().as_tuple_type().combined_flags();
    parameters.is_open |= flags.intersects(ElementFlags::VARIABLE);
}

/// The values in an array or object literal. The place of the literal gives their types.
fn check_literal(ctx: &mut LintContext<'_>, literal: Node) {
    if ctx.enums.reported.contains(&literal) {
        return;
    }
    // PERF: with it, the checker does not ask for the type of the literal at each value.
    ctx.checker.push_cached_contextual_type(literal);
    let mut values: SmallVec<[(TypeId, Node, Node); 8]> = SmallVec::new();
    let mut add = |ctx: &mut LintContext<'_>, place: Node, sender: Node, node: Node| {
        if is_literal(skip_parentheses(sender)) {
            return;
        }
        let receiver = ctx.checker.get_contextual_type(place, ContextFlags::NONE);
        if receiver.is_some() {
            values.push((receiver, sender, node));
        }
    };
    if is_array_literal_expression(literal) {
        for element in literal.elements() {
            if !is_omitted_expression(element) {
                add(ctx, element, element, element);
            }
        }
    } else {
        for property in literal.properties() {
            match property.kind() {
                K::PropertyAssignment => {
                    add(
                        ctx,
                        property.initializer(),
                        property.initializer(),
                        property,
                    );
                }
                K::ShorthandPropertyAssignment => {
                    add(ctx, property.name(), property.name(), property);
                }
                K::SpreadAssignment => add(ctx, literal, property.expression(), property),
                _ => {}
            }
        }
    }
    ctx.checker.pop_contextual_type();
    for (receiver, sender, node) in values {
        check_value(ctx, receiver, sender, node, ASSIGNMENT);
    }
}

fn check_in_context(ctx: &mut LintContext<'_>, sender: Node, node: Node) {
    if is_literal(skip_parentheses(sender)) {
        return;
    }
    let receiver = ctx.checker.get_contextual_type(sender, ContextFlags::NONE);
    if receiver.is_some() {
        check_value(ctx, receiver, sender, node, ASSIGNMENT);
    }
}

/// The base class and the interfaces of a class say more about a property than its own
/// type.
fn check_class_property(ctx: &mut LintContext<'_>, node: Node) {
    let initializer = node.initializer();
    if initializer.is_nil() {
        return;
    }
    let inherited = inherited_types(ctx, node);
    let is_mismatch = !inherited.is_empty()
        && inherited
            .iter()
            .all(|&receiver| is_unsafe(ctx, receiver, initializer, None));
    if is_mismatch {
        report(ctx, node, ASSIGNMENT, &inherited);
        mark_reported(ctx, initializer);
        return;
    }
    let receiver = ctx.type_at(node);
    check_value(ctx, receiver, initializer, node, ASSIGNMENT);
}

/// The types that the class of `property` inherits for it.
fn inherited_types(ctx: &mut LintContext<'_>, property: Node) -> Types {
    let mut types = Types::new();
    let clauses = get_heritage_clauses(property.parent()).nodes();
    if clauses.is_empty() {
        return types;
    }
    let Some(name) = member_name(ctx, property.name()) else {
        return types;
    };
    let is_static = is_static(property);
    for clause in clauses {
        if is_static && clause.token() != K::ExtendsKeyword {
            continue;
        }
        for base in clause.types().nodes() {
            let base = ctx.type_at(if is_static { base.expression() } else { base });
            let member = ctx.checker.get_property_of_type(base, &*name);
            if member.is_some() {
                types.push(ctx.checker.get_type_of_symbol(member));
            }
        }
    }
    types
}

fn member_name(ctx: &mut LintContext<'_>, name: Node) -> Option<String> {
    match name.kind() {
        K::Identifier | K::StringLiteral | K::NumericLiteral => Some(name.text().to_string()),
        K::ComputedPropertyName => match ctx.type_at(name.expression()).literal_value()? {
            LiteralValue::String(value) => Some(value.as_str().to_string()),
            LiteralValue::Number(value) => Some(value.to_string()),
            _ => None,
        },
        _ => None,
    }
}

/// `a[key]`: the type node of `a` can say that its keys are of an enum.
fn check_key(ctx: &mut LintContext<'_>, node: Node) {
    let object = ctx
        .checker
        .get_symbol_at_location_exported(node.expression());
    let mut expected = Types::new();
    for declaration in object.declarations() {
        add_key_types(ctx, declaration, &mut expected);
    }
    if expected.is_empty() {
        return;
    }
    let key = node.argument_expression();
    let t = ctx.type_at(key);
    let is_mismatch = expected.iter().all(|&receiver| {
        ctx.mismatch(t, receiver) || !ctx.checker.is_type_assignable_to(t, receiver)
    });
    if is_mismatch {
        // `tsgolint` reports also when the keys are of no enum. The text then has no name.
        report(ctx, key, ACCESS, &expected);
    }
}

fn add_key_types(ctx: &mut LintContext<'_>, declaration: Node, expected: &mut Types) {
    let has_type = matches!(
        declaration.kind(),
        K::GetAccessor
            | K::Parameter
            | K::PropertyDeclaration
            | K::PropertySignature
            | K::VariableDeclaration
    );
    if !has_type || declaration.type_().is_nil() {
        return;
    }
    let node = declaration.type_();
    match node.kind() {
        K::TypeReference => {
            // An alias such as `Record<Key, Value>`.
            let t = ctx.checker.get_type_from_type_node(node);
            let is_mapped = t.flags().intersects(TypeFlags::OBJECT)
                && t.object_flags().intersects(ObjectFlags::MAPPED);
            if !is_mapped {
                return;
            }
            let has_new_names = |declaration: Node| {
                is_mapped_type_node(declaration) && declaration.name_type().is_some()
            };
            if t.symbol().declarations().into_iter().any(has_new_names) {
                return;
            }
            let keys = ctx.checker.get_constraint_type_from_mapped_type(t);
            if has_enum_member(ctx.constraint(keys)) {
                expected.push(keys);
            }
        }
        K::MappedType => {
            let keys = node.type_parameter().constraint();
            if keys.is_some() {
                expected.push(ctx.checker.get_type_from_type_node(keys));
            }
        }
        K::TypeLiteral => {
            for member in node.members() {
                let name = member.name();
                if name.is_some() && is_computed_property_name(name) {
                    expected.push(ctx.type_at(name.expression()));
                }
            }
        }
        _ => {}
    }
}

// ── The parameters of a call ──────────────────────────────────────────

/// The types that a call expects, one after the other.
struct Parameters {
    /// Those before the rest parameter.
    fixed: SmallVec<[TypeId; 8]>,
    /// The elements of the rest parameter when it is a tuple, else the type of each value.
    rest: Types,
    next: usize,
    /// There was a spread of any number of values. So it is not known which parameter gets
    /// the next one: it is the last one.
    is_open: bool,
}

impl Parameters {
    fn of_call(ctx: &mut LintContext<'_>, call: Node) -> Self {
        let mut parameters = Parameters {
            fixed: SmallVec::new(),
            rest: Types::new(),
            next: 0,
            is_open: false,
        };
        let signature = ctx
            .checker
            .get_resolved_signature(call, None, CheckMode::NORMAL);
        for parameter in signature.parameters() {
            let t = ctx.checker.get_type_of_symbol_at_location(parameter, call);
            let is_rest = parameter.declarations().first().is_some_and(|declaration| {
                is_parameter_declaration(*declaration) && declaration.dot_dot_dot_token().is_some()
            });
            if !is_rest {
                parameters.fixed.push(t);
                continue;
            }
            let t = ctx.constraint(t);
            let element = ctx.checker.get_number_index_type(t);
            parameters.rest = if ctx.checker.is_tuple_type(t) {
                ctx.arguments_of(t).into_iter().collect()
            } else if element.is_some() {
                smallvec![element]
            } else {
                smallvec![t]
            };
            break;
        }
        parameters
    }

    fn next(&mut self) -> Option<TypeId> {
        let index = self.next;
        self.next += 1;
        if self.is_open || index >= self.fixed.len() {
            let last = self.rest.last();
            let rest = index.checked_sub(self.fixed.len());
            let known = rest.filter(|_| !self.is_open);
            return known.and_then(|i| self.rest.get(i)).or(last).copied();
        }
        Some(self.fixed[index])
    }
}

// ── The comparison ────────────────────────────────────────────────────

fn is_literal(node: Node) -> bool {
    matches!(
        node.kind(),
        K::ArrayLiteralExpression | K::ObjectLiteralExpression
    )
}

/// Reports `node` when the value of `sender` is not of the enums in `receiver`. Not for an
/// array or object literal: each value in it has a check of its own (`check_literal`).
fn check_value(
    ctx: &mut LintContext<'_>,
    receiver: TypeId,
    sender: Node,
    node: Node,
    message: Message,
) {
    check_typed_value(ctx, receiver, sender, None, node, message);
}

/// `check_value` with the type of the value, when it is not the one of `sender`.
fn check_typed_value(
    ctx: &mut LintContext<'_>,
    receiver: TypeId,
    sender: Node,
    t: Option<TypeId>,
    node: Node,
    message: Message,
) {
    let sender = skip_parentheses(sender);
    if !is_literal(sender) && is_unsafe(ctx, receiver, sender, t) {
        report(ctx, node, message, &[receiver]);
        mark_reported(ctx, sender);
    }
}

fn is_unsafe(ctx: &mut LintContext<'_>, receiver: TypeId, sender: Node, t: Option<TypeId>) -> bool {
    if !ctx.can_mismatch(receiver) {
        return false;
    }
    let t = t.unwrap_or_else(|| ctx.type_at(sender));
    ctx.mismatch(t, receiver) && !is_safe_bitwise(ctx, sender, receiver)
}

/// Is `node` made with `&`, `|`, `^` and `~` from values that `receiver` allows? The type
/// of such an expression is `number`.
fn is_safe_bitwise(ctx: &mut LintContext<'_>, node: Node, receiver: TypeId) -> bool {
    let node = skip_parentheses(node);
    let mut is_safe = |operand: Node| {
        is_safe_bitwise(ctx, operand, receiver) || {
            let t = ctx.type_at(operand);
            !ctx.is_direct_mismatch(t, receiver)
        }
    };
    match node.kind() {
        K::BinaryExpression => {
            let operator = node.operator_token().kind();
            matches!(operator, K::AmpersandToken | K::CaretToken | K::BarToken)
                && is_safe(node.left())
                && is_safe(node.right())
        }
        K::PrefixUnaryExpression => node.operator() == K::TildeToken && is_safe(node.operand()),
        _ => false,
    }
}

fn report(ctx: &mut LintContext<'_>, node: Node, (id, text): Message, receivers: &[TypeId]) {
    let names = ctx.enum_names(receivers);
    let mut range = ctx.trim(node);
    if is_parameter_declaration(node) {
        // Without the modifiers.
        range = TextRange::new(ctx.trim(node.name()).pos(), range.end());
    }
    ctx.report(range, id, format!("{text} {names}."));
}

/// `value` has a finding. The literals in it get no second one.
fn mark_reported(ctx: &mut LintContext<'_>, value: Node) {
    let value = skip_parentheses(value);
    ctx.enums.reported.insert(value);
    match value.kind() {
        K::ArrayLiteralExpression => {
            for element in value.elements() {
                mark_reported(ctx, element);
            }
        }
        K::ObjectLiteralExpression => {
            for property in value.properties() {
                mark_reported(ctx, property);
            }
        }
        K::ConditionalExpression => {
            mark_reported(ctx, value.when_true());
            mark_reported(ctx, value.when_false());
        }
        K::BinaryExpression => {
            if matches!(
                value.operator_token().kind(),
                K::AmpersandAmpersandToken | K::BarBarToken | K::QuestionQuestionToken
            ) {
                mark_reported(ctx, value.left());
                mark_reported(ctx, value.right());
            }
        }
        K::PropertyAssignment => mark_reported(ctx, value.initializer()),
        K::ShorthandPropertyAssignment => mark_reported(ctx, value.name()),
        K::SpreadElement
        | K::SpreadAssignment
        | K::AsExpression
        | K::TypeAssertionExpression
        | K::NonNullExpression
        | K::SatisfiesExpression => mark_reported(ctx, value.expression()),
        _ => {}
    }
}
