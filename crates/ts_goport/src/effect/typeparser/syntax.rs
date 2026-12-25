//! Short questions on syntax that many rules ask. The answer for a nil node is
//! no.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::atom::Atom;

/// The parameter is one name without `...` and without a default value.
#[must_use]
pub fn is_plain_parameter(parameter: Node) -> bool {
    parameter.name().kind() == SyntaxKind::Identifier
        && parameter.dot_dot_dot_token().is_nil()
        && parameter.initializer().is_nil()
}

/// A function with these parameters can ignore the value that it gets: there
/// are none, or the first one is plain and not `this`.
// Go: rules/map_const_to_as.go isIgnorableMapParameterList
#[must_use]
pub fn can_ignore_parameters(parameters: &[Node]) -> bool {
    let first = parameters.at(0);
    first.is_nil() || !is_this_parameter(first) && is_plain_parameter(first)
}

/// The node is the identifier `name`.
#[must_use]
pub fn is_identifier_named(node: Node, name: &str) -> bool {
    node.kind() == SyntaxKind::Identifier && get_text_of_node(node) == name
}

/// The text of an identifier. `other` for another node.
#[must_use]
pub fn name_or(node: Node, other: &'static str) -> &'static str {
    match node.kind() {
        SyntaxKind::Identifier => Atom::new(&get_text_of_node(node)).as_str(),
        _ => other,
    }
}

/// The expression without the parentheses, `as`, `satisfies` and `!` around it.
#[must_use]
pub fn unwrap_expression(mut node: Node) -> Node {
    while matches!(
        node.kind(),
        SyntaxKind::ParenthesizedExpression
            | SyntaxKind::SatisfiesExpression
            | SyntaxKind::AsExpression
            | SyntaxKind::NonNullExpression
            | SyntaxKind::TypeAssertionExpression
    ) {
        node = node.expression();
    }
    node
}

/// The expression without the parentheses, `as`, `<T>` and `satisfies` around
/// it. `x!` stays.
// Go: rules/effect_sleep_zero_to_yield_now.go UnwrapZeroDurationExpression
#[must_use]
pub fn unwrap_typed_expression(node: Node) -> Node {
    skip_outer_expressions(
        node,
        OuterExpressionKinds::OEK_PARENTHESES
            | OuterExpressionKinds::OEK_TYPE_ASSERTIONS
            | OuterExpressionKinds::OEK_SATISFIES,
    )
}

/// The node that has the type of `node`, when that is another one. A rule that
/// asks for the type of every node can leave `node` out: its walk comes to the
/// other one too. Nil when `node` has a type of its own.
///
/// - `b` in `a.b` has the type of `a.b`.
/// - The name of a variable, a parameter, a property or a member of an object
///   literal has the type of its declaration.
/// - `(x)` and `x satisfies T` have the type of `x`.
// Go: typeparser/type_equivalent_node.go TypeEquivalentNode
#[must_use]
pub fn type_equivalent_node(node: Node) -> Node {
    let parent = node.parent();
    if parent.is_nil() {
        return Node::NIL;
    }
    match node.kind() {
        SyntaxKind::ParenthesizedExpression | SyntaxKind::SatisfiesExpression => node.expression(),
        SyntaxKind::Identifier if parent.name() == node => match parent.kind() {
            SyntaxKind::PropertyAccessExpression if is_part_of_type_node(parent) => Node::NIL,
            SyntaxKind::PropertyAccessExpression
            | SyntaxKind::VariableDeclaration
            | SyntaxKind::Parameter
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::PropertyAssignment
            | SyntaxKind::ShorthandPropertyAssignment => parent,
            _ => Node::NIL,
        },
        _ => Node::NIL,
    }
}

/// The call that `node` is, maybe in parentheses. Nil for another node.
/// `new f(x)` has `arguments()` and an `expression()` too, but it is no call.
#[must_use]
pub fn call_in(node: Node) -> Node {
    let node = skip_parentheses(node);
    if node.kind() == SyntaxKind::CallExpression {
        node
    } else {
        Node::NIL
    }
}

/// `node` reads the `this`, `super` or `new.target` of `function`.
// Go: typeparser/uses_function_own_bindings.go usesThisContainerKeywords
fn reads_this_of(function: Node, node: Node) -> bool {
    match node.kind() {
        SyntaxKind::Unknown => return false,
        SyntaxKind::ThisKeyword | SyntaxKind::SuperKeyword => {
            return get_this_container(node, false, false) == function;
        }
        SyntaxKind::MetaProperty => {
            return node.keyword_token() == SyntaxKind::NewKeyword
                && get_new_target_container(node) == function;
        }
        // Nothing of another function runs with the `this` of the outer one.
        SyntaxKind::FunctionExpression | SyntaxKind::FunctionDeclaration if node != function => {
            return false;
        }
        // Of a member only its decorators, the ones of its parameters and its
        // computed name do.
        SyntaxKind::MethodDeclaration
        | SyntaxKind::GetAccessor
        | SyntaxKind::SetAccessor
        | SyntaxKind::Constructor
        | SyntaxKind::PropertyDeclaration
        | SyntaxKind::ClassStaticBlockDeclaration
            if node != function =>
        {
            let reads = |part: Node| reads_this_of(function, part);
            let name = node.name();
            return node.modifier_nodes().iter().any(reads)
                || name.kind() == SyntaxKind::ComputedPropertyName && reads(name)
                || is_function_like(node)
                    && node.parameters().iter().any(|parameter| {
                        let mut modifiers = parameter.modifier_nodes().iter();
                        modifiers.any(reads)
                    });
        }
        _ => {}
    }
    node.for_each_child(|child| reads_this_of(function, child))
}

/// Reads a node of a list that can be too short.
pub trait NodeAt {
    /// Nil when there is no such node.
    fn at(&self, index: usize) -> Node;
}

impl NodeAt for [Node] {
    fn at(&self, index: usize) -> Node {
        self.get(index).copied().unwrap_or_default()
    }
}

impl TypeParser<'_> {
    /// `node` is a name of `symbol`.
    pub fn is_name_of(&mut self, node: Node, symbol: SymbolId) -> bool {
        node.kind() == SyntaxKind::Identifier && {
            let actual = self.get_symbol_at_location(node);
            actual.is_some()
                && symbol.is_some()
                && self
                    .checker
                    .get_symbol_if_same_reference(actual, symbol)
                    .is_some()
        }
    }

    /// The names of `symbol` in `root`, in the order of the source. `a` in `{ a }`
    /// is one for the variable `a`, not for the property.
    // Go: typeparser/references_to_symbol.go ReferencesToSymbol
    pub fn references_to_symbol(&mut self, root: Node, symbol: SymbolId) -> Vec<Node> {
        fn visit(tp: &mut TypeParser<'_>, node: Node, symbol: SymbolId, found: &mut Vec<Node>) {
            let parent = node.parent();
            let actual = match node.kind() {
                SyntaxKind::Identifier
                    if parent.kind() == SyntaxKind::ShorthandPropertyAssignment
                        && parent.name() == node =>
                {
                    tp.checker.get_shorthand_assignment_value_symbol(parent)
                }
                SyntaxKind::Identifier => tp.get_symbol_at_location(node),
                _ => SymbolId::NIL,
            };
            if same_symbol_reference(tp.checker, actual, symbol) {
                found.push(node);
            }
            node.for_each_child(|child| {
                visit(tp, child, symbol, found);
                false
            });
        }
        let mut found = Vec::new();
        if root.is_some() && symbol.is_some() {
            visit(self, root, symbol, &mut found);
        }
        found
    }

    /// `node` has a name of `symbol` in it.
    pub fn mentions(&mut self, node: Node, symbol: SymbolId) -> bool {
        !self.references_to_symbol(node, symbol).is_empty()
    }

    /// `root` in `function` reads something that `function` itself gives: its
    /// `this`, `super`, `new.target` or `arguments`, or the name of the function
    /// expression. An arrow function has none of them. The parameters do not count.
    // Go: typeparser/uses_function_own_bindings.go UsesFunctionOwnBindings
    pub fn uses_function_own_bindings(&mut self, function: Node, root: Node) -> bool {
        if function.kind() == SyntaxKind::ArrowFunction {
            return false;
        }
        if function.kind() == SyntaxKind::FunctionExpression {
            let name = self.get_symbol_at_location(function.name());
            if self.mentions(root, name) {
                return true;
            }
        }
        let arguments = self.checker.get_arguments_symbol();
        self.references_to_symbol(root, arguments)
            .into_iter()
            .any(|name| get_this_container(name, false, false) == function)
            || reads_this_of(function, root)
    }

    pub fn is_effect_expression(&mut self, node: Node) -> bool {
        let t = self.get_type_at_location(node);
        self.effect_type(t).is_some()
    }

    /// `node` is the name `symbol`, maybe in parentheses.
    pub fn refers_to(&mut self, node: Node, symbol: SymbolId) -> bool {
        self.is_name_of(skip_parentheses(node), symbol)
    }

    /// The symbol of a plain parameter that nothing assigns. Nil for another
    /// one.
    pub fn unassigned_parameter(&mut self, parameter: Node) -> SymbolId {
        if !is_plain_parameter(parameter) {
            return SymbolId::NIL;
        }
        let symbol = self.get_symbol_at_location(parameter.name());
        if symbol.is_some() && self.checker.is_symbol_assigned(symbol) {
            return SymbolId::NIL;
        }
        symbol
    }

    /// The call `Effect.member(x)` with one argument and no type arguments,
    /// maybe in parentheses. Nil for another node.
    pub fn effect_call(&mut self, node: Node, member: &ExportMember) -> Node {
        let call = call_in(node);
        let found = call.arguments().len() == 1
            && call.type_arguments().is_empty()
            && self.is_effect_api(call.expression(), member);
        if found { call } else { Node::NIL }
    }

    /// The type of the class or the variable `name`, as `location` sees it.
    pub fn type_of_name(&mut self, name: Node, location: Node) -> TypeId {
        let symbol = self.get_symbol_at_location(name);
        if symbol.is_nil() {
            return TypeId::NIL;
        }
        self.checker
            .get_type_of_symbol_at_location(symbol, location)
    }

    /// The type of the property `name` of `t`, as `location` sees it.
    pub fn type_of_property(&mut self, t: TypeId, name: &str, location: Node) -> TypeId {
        if t.is_nil() {
            return TypeId::NIL;
        }
        let property = self.checker.get_property_of_type_exported(t, name);
        if property.is_nil() {
            return TypeId::NIL;
        }
        self.checker
            .get_type_of_symbol_at_location(property, location)
    }

    pub fn is_callable(&mut self, t: TypeId) -> bool {
        let kind = SignatureKind::CALL;
        t.is_some() && !self.checker.get_signatures_of_type(t, kind).is_empty()
    }

    /// What the first call signature of `t` returns.
    pub fn first_return_type(&mut self, t: TypeId) -> TypeId {
        if t.is_nil() {
            return TypeId::NIL;
        }
        let signatures = self.checker.get_signatures_of_type(t, SignatureKind::CALL);
        let Some(&first) = signatures.first() else {
            return TypeId::NIL;
        };
        self.checker.get_return_type_of_signature(first)
    }

    /// `test` holds for what a call signature of `t` returns.
    pub fn returns(
        &mut self,
        t: TypeId,
        test: &mut dyn FnMut(&mut TypeParser<'_>, TypeId) -> bool,
    ) -> bool {
        let signatures = self.checker.get_signatures_of_type(t, SignatureKind::CALL);
        signatures.iter().any(|&signature| {
            let returned = self.checker.get_return_type_of_signature(signature);
            test(self, returned)
        })
    }

    /// `returns` for a member of `t`.
    pub fn member_returns(
        &mut self,
        t: TypeId,
        test: &mut dyn FnMut(&mut TypeParser<'_>, TypeId) -> bool,
    ) -> bool {
        let members = self.unroll_union_members(t);
        members.into_iter().any(|member| self.returns(member, test))
    }

    /// What the call gives. Nil for another node.
    pub fn type_of_call(&mut self, call: Node) -> TypeId {
        let signature = self.checker.get_resolved_signature_exported(call);
        if signature.is_nil() {
            return TypeId::NIL;
        }
        self.checker.get_return_type_of_signature(signature)
    }

    /// What a function with a body returns, for overloads the union of all.
    /// `of_guard`: for `x is T` it is `T`.
    // Go: typeparser/expected_and_real_type.go GetInferredReturnType
    pub fn return_type_of(&mut self, function: Node, of_guard: bool) -> TypeId {
        if function.body().is_nil() {
            return TypeId::NIL;
        }
        let t = self.get_type_at_location(function);
        if t.is_some() {
            let checker = &mut self.checker;
            let signatures = checker.get_signatures_of_type(t, SignatureKind::CALL);
            // One signature can be of the value that a getter gives, so nothing
            // asks for its return type here.
            if signatures.len() > 1 {
                let returned = signatures
                    .iter()
                    .map(|&signature| checker.get_return_type_of_signature(signature));
                let returned: Vec<TypeId> = returned.collect();
                return checker.get_union_type(&returned);
            }
        }
        let signature = self.checker.get_signature_from_declaration(function);
        if signature.is_nil() {
            return TypeId::NIL;
        }
        if of_guard {
            let guard = self.checker.get_type_predicate_of_signature(signature);
            if guard.is_some() && guard.type_().is_some() {
                return guard.type_();
            }
        }
        self.checker.get_return_type_of_signature(signature)
    }

    /// The first member of the union `t` that is an Effect, or nil.
    pub fn first_effect_of(&mut self, t: TypeId) -> TypeId {
        let mut members = self.unroll_union_members(t).into_iter();
        members
            .find(|&member| self.strict_is_effect_type(member))
            .unwrap_or_default()
    }

    /// `node` is one of these functions of the Effect module.
    pub fn is_one_of_effect(&mut self, node: Node, members: &[ExportMember]) -> bool {
        members
            .iter()
            .any(|member| self.is_effect_api(node, member))
    }

    /// `node` is in the generator of an `Effect.gen` or an `Effect.fn`.
    pub fn can_yield_effect(&mut self, node: Node) -> bool {
        let flags = self.get_effect_context_flags(node);
        flags.intersects(EffectContextFlags::CAN_YIELD_EFFECT)
    }

    /// What `t` returns when it has one call signature.
    pub fn single_return_type(&mut self, t: TypeId) -> TypeId {
        if t.is_nil() {
            return TypeId::NIL;
        }
        let kind = SignatureKind::CALL;
        match *self.checker.get_signatures_of_type(t, kind) {
            [one] => self.checker.get_return_type_of_signature_exported(one),
            _ => TypeId::NIL,
        }
    }

    /// The members of the union `t` that are not assignable to `target`.
    pub fn members_outside(&mut self, t: TypeId, target: TypeId) -> Vec<TypeId> {
        let mut members = self.unroll_union_members(t).to_vec();
        members.retain(|&member| !self.checker.is_type_assignable_to(member, target));
        members
    }

    /// `A | B`
    pub fn union_text(&mut self, types: &[TypeId]) -> String {
        let names = types
            .iter()
            .map(|&t| self.checker.type_to_string_exported(t));
        names.collect::<Vec<_>>().join(" | ")
    }
}
