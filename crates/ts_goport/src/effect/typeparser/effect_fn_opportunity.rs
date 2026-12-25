//! Port of Effect-TS/tsgo `internal/typeparser/effect_fn_opportunity.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): the functions that return an Effect and
//! can be made with `Effect.fn`.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::atom::Atom;
use goport_cell::heap_struct;

heap_struct! {
    /// Go `EffectFnOpportunityResult`.
    pub struct EffectFnOpportunity: (32) {
        function, set_function: Node = 0;
        /// The name of the function, or of the property that has it.
        name, set_name: Node = 4;
        /// The generator when the function only returns an `Effect.gen`.
        generator_function, set_generator_function: Node = 8;
        /// The `Effect` of that `Effect.gen`.
        effect_module, set_effect_module: Node = 12;
        /// The functions that are applied to that `Effect.gen`.
        pipe_arguments, set_pipe_arguments: List<Node> = 16;
        /// The name of the span when the last of them is `Effect.withSpan`.
        explicit_trace, set_explicit_trace: Node = 20;
        /// The name of the function.
        suggested_trace, set_suggested_trace: Atom = 24;
        /// `Service.name` for a member of a layer, the name for an export, or "".
        inferred_trace, set_inferred_trace: Atom = 28;
    }
}

/// The last of the ancestors of `node` when they have these kinds, the parent
/// first. Nil when they do not.
fn ancestor(mut node: Node, kinds: &[SyntaxKind]) -> Node {
    for &kind in kinds {
        node = node.parent();
        if node.kind() != kind {
            return Node::NIL;
        }
    }
    node
}

fn is_function_expression(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::ArrowFunction | SyntaxKind::FunctionExpression
    )
}

impl TypeParser<'_> {
    // Go: typeparser/effect_fn_opportunity.go IsInsideEffectFn
    /// `node` is the function of an `Effect.fn` without options.
    pub fn is_inside_effect_fn(&mut self, node: Node) -> bool {
        let call = node.parent();
        call.kind() == SyntaxKind::CallExpression
            && call.arguments().at(0) == node
            && self.effect_fn_call(call).is_some()
    }

    // Go: typeparser/effect_fn_opportunity.go ParseEffectFnOpportunity
    pub fn effect_fn_opportunity(&mut self, node: Node) -> Option<EffectFnOpportunity> {
        self.kept_some(LinkKey::new(Topic::Opportunity, node, 0), &mut |tp| {
            tp.find_effect_fn_opportunity(node)
        })
    }

    fn find_effect_fn_opportunity(&mut self, node: Node) -> Option<EffectFnOpportunity> {
        let kind = node.kind();
        let is_declaration = kind == SyntaxKind::FunctionDeclaration;
        if !is_declaration && !is_function_expression(node)
            || node.asterisk_token().is_some()
            || kind == SyntaxKind::FunctionExpression && node.name().is_some()
            || node.type_().is_some()
            || self.is_inside_effect_fn(node)
        {
            return None;
        }
        let t = self.get_type_at_location(node);
        let returned = self.single_return_type(t);
        let mut members = self.unroll_union_members(returned).into_iter();
        if returned.is_nil() || !members.all(|member| self.strict_is_effect_type(member)) {
            return None;
        }
        let parent = node.parent();
        let mut name = get_name_of_declaration(node);
        if name.is_nil()
            && (parent.kind() == SyntaxKind::PropertyDeclaration
                || parent.kind() == SyntaxKind::PropertyAssignment && parent.initializer() == node)
        {
            name = parent.name();
        }
        if !matches!(
            name.kind(),
            SyntaxKind::Identifier | SyntaxKind::StringLiteral
        ) {
            return None;
        }
        let trace = get_text_of_node(name);
        if trace.is_empty() {
            return None;
        }
        let service = self.service_with_method(node);
        if is_declaration && self.is_used_before(node) {
            return None;
        }
        let found = EffectFnOpportunity::alloc(&self.checker.heap);
        found.set_function(node);
        found.set_name(name);
        found.set_suggested_trace(Atom::new(&trace));
        if !service.is_empty() {
            found.set_inferred_trace(Atom::new(&[&service, ".", &trace].concat()));
        } else if is_export(node) {
            found.set_inferred_trace(found.suggested_trace());
        }
        let body = node.body();
        if let Some(generator) = self.returned_generator(node, found) {
            let steps = found.pipe_arguments();
            if !steps.is_empty() && self.is_parameter_used(node, steps) {
                return None;
            }
            found.set_generator_function(generator);
            return Some(found);
        }
        let is_long = body.kind() == SyntaxKind::Block && body.statements().len() > 5;
        (body.is_some() && (!service.is_empty() || is_long)).then_some(found)
    }

    // Go: typeparser/effect_fn_opportunity.go tryParseGenOpportunity
    /// The generator when `function` only returns `Effect.gen(..)`, maybe with
    /// functions applied to it.
    fn returned_generator(&mut self, function: Node, found: EffectFnOpportunity) -> Option<Node> {
        let mut subject = function.body();
        if subject.kind() == SyntaxKind::Block {
            let &[statement] = &subject.statements()[..] else {
                return None;
            };
            subject = statement.expression();
            if statement.kind() != SyntaxKind::ReturnStatement {
                return None;
            }
        }
        let mut outer = List::NIL;
        if let Some(pipe) = self.parse_pipe_call(subject) {
            (subject, outer) = (pipe.subject(), pipe.args());
        }
        let call = self.effect_gen_call(subject)?;
        let mut steps = call.pipe_arguments();
        for step in outer {
            steps = steps.with(&self.checker.heap, step);
        }
        let is_spread = |step: Node| step.kind() == SyntaxKind::SpreadElement;
        if call.options_node().is_some() || steps.into_iter().any(is_spread) {
            return None;
        }
        found.set_effect_module(call.effect_module());
        found.set_pipe_arguments(steps);
        let last = steps.last().copied().unwrap_or_default();
        found.set_explicit_trace(self.argument_of(last, member!("withSpan")));
        Some(call.generator_function())
    }

    /// A name under `node` is one of a symbol for which `test` holds. `skip`
    /// cuts a node off.
    fn has_symbol(
        &mut self,
        node: Node,
        skip: &dyn Fn(Node) -> bool,
        test: &dyn Fn(&mut Checker, SymbolId) -> bool,
    ) -> bool {
        if skip(node) {
            return false;
        }
        let symbol = match node.kind() {
            SyntaxKind::Identifier => self.get_symbol_at_location(node),
            SyntaxKind::ShorthandPropertyAssignment if !skip(node.name()) => {
                self.checker.get_shorthand_assignment_value_symbol(node)
            }
            _ => SymbolId::NIL,
        };
        symbol.is_some() && test(self.checker, symbol)
            || node.for_each_child(|child| self.has_symbol(child, skip, test))
    }

    // Go: typeparser/effect_fn_opportunity.go isFunctionReferencedBeforeDeclaration
    fn is_used_before(&mut self, function: Node) -> bool {
        let name = function.name();
        let symbol = self.get_symbol_at_location(name);
        let mut scope = function.parent();
        if matches!(
            scope.kind(),
            SyntaxKind::CaseClause | SyntaxKind::DefaultClause
        ) {
            scope = scope.parent();
        }
        if symbol.is_nil() || scope.is_nil() {
            return false;
        }
        let skip = |node: Node| {
            // The class that a class extends is a value.
            let is_type = is_type_node(node)
                && !is_expression_with_type_arguments_in_class_extends_clause(node);
            node.pos() >= function.pos()
                || is_type
                || node.kind() == SyntaxKind::ExportDeclaration
                || node.kind() == SyntaxKind::Identifier && node.text() != name.text()
        };
        scope.for_each_child(|child| {
            self.has_symbol(child, &skip, &|c, used| {
                same_symbol_reference(c, used, symbol)
            })
        })
    }

    // Go: typeparser/effect_fn_opportunity.go areParametersReferencedIn
    fn is_parameter_used(&mut self, function: Node, nodes: List<Node>) -> bool {
        let parameters = function.parameters();
        let (Some(first), Some(last)) = (parameters.first(), parameters.last()) else {
            return false;
        };
        let is_parameter = |_: &mut Checker, symbol: SymbolId| {
            symbol
                .declarations()
                .iter()
                .any(|place| place.pos() >= first.pos() && place.end() <= last.end())
        };
        nodes
            .into_iter()
            .any(|node| self.has_symbol(node, &|_| false, &is_parameter))
    }

    // Go: typeparser/effect_fn_opportunity.go tryGetLayerInferredTraceName
    /// The name of the service when `function` is a method of the object that
    /// a layer or a service class makes the service from, or "".
    fn service_with_method(&mut self, function: Node) -> String {
        let property = [
            SyntaxKind::PropertyAssignment,
            SyntaxKind::ObjectLiteralExpression,
        ];
        let object = ancestor(function, &property);
        if object.is_nil() || function.parent().initializer() != function {
            return String::new();
        }
        let block = ancestor(object, &[SyntaxKind::ReturnStatement, SyntaxKind::Block]);
        let service = if block.is_nil() {
            self.service_of_object(object)
        } else if is_function_expression(block.parent()) {
            self.service_of_function(block.parent())
        } else {
            Node::NIL
        };
        if service.is_nil() {
            return String::new();
        }
        if service.kind() == SyntaxKind::ThisKeyword {
            let class = find_ancestor_kind(service, SyntaxKind::ClassDeclaration);
            if class.name().is_some() {
                return get_text_of_node(class.name());
            }
        }
        get_text_of_node(service)
    }

    /// The service in `Layer.succeed(service, { .. })` or `service.of({ .. })`.
    // Go: typeparser/effect_fn_opportunity.go tryMatchLayerSucceedInference, tryMatchOfInference
    fn service_of_object(&mut self, object: Node) -> Node {
        let call = object.parent();
        let service = self.service_of_layer(call, member!("succeed"), object);
        if service.is_some() {
            return service;
        }
        let method = method_of(call.expression());
        let service = module_of(call.expression());
        if call.kind() != SyntaxKind::CallExpression
            || call.arguments().at(0) != object
            || !is_identifier_named(method, "of")
        {
            return Node::NIL;
        }
        let t = self.get_type_at_location(service);
        if self.is_of_kind(t, EffectKind::Tag) || self.is_of_kind(t, EffectKind::Service) {
            return service;
        }
        Node::NIL
    }

    /// The service in `Layer.sync(service, function)`, in
    /// `Layer.effect(service, Effect.gen(function))` or the name of the class
    /// that has `{ make: Effect.gen(function) }`.
    // Go: typeparser/effect_fn_opportunity.go tryMatchLayerSyncInference, tryMatchLayerEffectInference, tryMatchServiceMapMakeInference
    fn service_of_function(&mut self, function: Node) -> Node {
        let call = function.parent();
        let service = self.service_of_layer(call, member!("sync"), function);
        let generator = self.effect_gen_call(call);
        if service.is_some()
            || generator.is_none_or(|parsed| parsed.generator_function() != function)
        {
            return service;
        }
        let parent = call.parent();
        let service = self.service_of_layer(parent, member!("effect"), call);
        if service.is_some()
            || parent.kind() != SyntaxKind::PropertyAssignment
            || parent.initializer() != call
            || !is_identifier_named(parent.name(), "make")
        {
            return service;
        }
        let class = find_ancestor_kind(parent, SyntaxKind::ClassDeclaration);
        if class.name().is_some() && self.class_parent(class, &CONTEXT_SERVICE).is_some() {
            return class.name();
        }
        Node::NIL
    }

    // Go: typeparser/effect_fn_opportunity.go verifyLayerMethodAtCall
    /// The service in `Layer.method(service, made)` or
    /// `Layer.method(service)(made)`.
    fn service_of_layer(&mut self, call: Node, method: &ExportMember, made: Node) -> Node {
        let callee = call.expression();
        let (layer, place) = if callee.kind() == SyntaxKind::CallExpression {
            (callee, 0)
        } else {
            (call, 1)
        };
        if call.kind() == SyntaxKind::CallExpression
            && call.arguments().at(place) == made
            && self.is_layer_api(layer.expression(), method)
        {
            return layer.arguments().at(0);
        }
        Node::NIL
    }
}

/// `export function f` or `export const f = ..`
fn is_export(function: Node) -> bool {
    if function.kind() == SyntaxKind::FunctionDeclaration {
        return has_syntactic_modifier(function, ModifierFlags::EXPORT);
    }
    let variable = function.parent();
    let list = variable.parent();
    let kinds = [
        SyntaxKind::VariableDeclaration,
        SyntaxKind::VariableDeclarationList,
        SyntaxKind::VariableStatement,
    ];
    let statement = ancestor(function, &kinds);
    statement.is_some()
        && variable.initializer() == function
        && variable.name().kind() == SyntaxKind::Identifier
        && has_syntactic_modifier(statement, ModifierFlags::EXPORT)
        && list.flags().intersects(NodeFlags::CONST)
}
