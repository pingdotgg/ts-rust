//! Port of Effect-TS/tsgo `internal/typeparser/piping_flow.go` at
//! `@effect/tsgo@0.76.2` (`5902600c`): the flows of a file, that is, a value
//! and the functions that are applied to it one after the other, by `pipe` or
//! by calls.
//!
//! PORT: a flow, a step and a parsed call are objects in the heap of the
//! checker (Go: pointers and slices). A copy is a handle.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::list::Word;
use goport_cell::{heap_struct, scalar_enum};

/// Go `TransformationKind`: how a step is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransformationKind {
    /// `pipe(subject, step)`
    Pipe,
    /// `subject.pipe(step)`
    Pipeable,
    /// `step(subject, args)`
    DataFirst,
    /// `step(args, subject)`
    DataLast,
    /// `step(args)(subject)` or `step(subject)`
    Call,
    /// `step(subject, args)` of a function with one signature, where only the
    /// subject is required. It has no form for `pipe`.
    CallWithOptionals,
    /// `Effect.fn(subject, step)`
    EffectFn,
    /// `Effect.fnUntraced(subject, step)`
    EffectFnUntraced,
}

scalar_enum!(TransformationKind:
    Pipe Pipeable DataFirst DataLast Call CallWithOptionals EffectFn; EffectFnUntraced
);

heap_struct! {
    /// Go `PipingFlowTransformation`: one step of a flow.
    pub struct Step: (32) {
        /// The function that is applied, such as `Effect.map`.
        callee, set_callee: Node = 0;
        /// The type arguments that the call has.
        type_arguments, set_type_arguments: NodeList = 4;
        /// The arguments, empty for a constant or a call with one argument.
        args, set_args: List<Node> = 8;
        /// The type after this step (may be nil).
        out_type, set_out_type: TypeId = 12;
        /// The step after this one, while the flow is built from its end.
        next, set_next: Step = 16;
        kind, set_kind: TransformationKind = 20;
        flow, set_flow: PipingFlow = 24;
        /// The place in the flow.
        index, set_index: u32 = 28;
    }

    /// Go `PipingFlow`: a value and the steps that are applied to it.
    pub struct PipingFlow: (20) {
        /// The outermost expression of the flow.
        node, set_node: Node = 0;
        subject_node, set_subject_node: Node = 4;
        /// May be nil.
        subject_type, set_subject_type: TypeId = 8;
        transformations, set_transformations: Grow<Step> = 12;
        /// The first step, while the flow is built from its end.
        first, set_first: Step = 16;
    }

    /// Go `ParsedPipeCallResult`, `ParsedDataFirstOrLastCall` and
    /// `ParsedSingleArgCallResult`: a call that applies functions to a value.
    pub struct Applied: (28) {
        node, set_node: Node = 0;
        subject, set_subject: Node = 4;
        kind, set_kind: TransformationKind = 8;
        /// The function. Nil for a pipe: there each argument is one.
        callee, set_callee: Node = 12;
        /// The other arguments, or the steps of a pipe.
        args, set_args: List<Node> = 16;
        /// The type after each step of a pipe. Can be too short.
        out_types, set_out_types: List<TypeId> = 20;
        /// The call that can have type arguments.
        source, set_source: Node = 24;
    }
}

fn is_effect_fn_step(kind: TransformationKind) -> bool {
    matches!(
        kind,
        TransformationKind::EffectFn | TransformationKind::EffectFnUntraced
    )
}

/// See `TypeParser::steps` and `TypeParser::steps_of_packages`.
#[derive(Default)]
pub(super) struct StepsOfFile {
    file: Node,
    all: List<Step>,
    of_packages: List<Step>,
    others: List<Step>,
}

impl Step {
    /// The `Effect` of `Effect.map`.
    #[must_use]
    pub fn module(self) -> Node {
        module_of(self.callee())
    }

    /// The type before this step.
    #[must_use]
    pub fn input_type(self) -> TypeId {
        if self.index() == 0 {
            return self.flow().subject_type();
        }
        self.flow().transformations()[self.index() as usize - 1].out_type()
    }

    #[must_use]
    pub fn has_type_arguments(self) -> bool {
        !self.type_arguments().nodes().is_empty()
    }
}

/// The `Effect` of `Effect.map`. Nil for a name.
#[must_use]
pub fn module_of(callee: Node) -> Node {
    if callee.kind() == SyntaxKind::PropertyAccessExpression {
        callee.expression()
    } else {
        Node::NIL
    }
}

/// The `map` of `Effect.map`. Nil for a name.
#[must_use]
pub fn method_of(callee: Node) -> Node {
    if callee.kind() == SyntaxKind::PropertyAccessExpression {
        callee.name()
    } else {
        Node::NIL
    }
}

impl PipingFlow {
    fn new(heap: &Bump, node: Node) -> Self {
        let flow = Self::alloc(heap);
        flow.set_node(node);
        flow
    }

    /// Adds a step at the end.
    fn add(self, heap: &Bump, step: Step) {
        let steps = self.transformations();
        step.set_flow(self);
        step.set_index(steps.len() as u32);
        self.set_transformations(steps.push(heap, step));
    }

    // Go: typeparser/piping_flow.go PipingFlow.TransformationInputNode
    /// The expression that a step is applied to, as the source has it. Nil
    /// when it is the step before in a pipe.
    #[must_use]
    pub fn transformation_input_node(self, index: usize) -> Node {
        let step = self.transformations()[index];
        let mut call = step_call(step);
        if step.kind() == TransformationKind::Call {
            call = applied_call_of(call);
        }
        let arguments = call.arguments();
        let input = match step.kind() {
            TransformationKind::Call if arguments.len() == 1 => arguments.at(0),
            TransformationKind::DataFirst | TransformationKind::CallWithOptionals => {
                arguments.at(0)
            }
            TransformationKind::DataLast => arguments.last().unwrap_or_default(),
            _ => Node::NIL,
        };
        if input.is_nil() && index == 0 {
            return self.subject_node();
        }
        input
    }
}

// Go: typeparser/piping_flow.go AppliedCallExpression
/// The outermost call of `f(..)(..)`, also of `(f(..))(..)`.
#[must_use]
pub fn applied_call_of(call: Node) -> Node {
    let mut applied = call;
    let mut callee = call;
    loop {
        let parent = callee.parent();
        let is_call = parent.kind() == SyntaxKind::CallExpression && parent.expression() == callee;
        if is_call {
            applied = parent;
        } else if parent.kind() != SyntaxKind::ParenthesizedExpression {
            return applied;
        }
        callee = parent;
    }
}

/// The call that has the arguments of the step. Nil for a constant.
// Go: typeparser/piping_flow.go pipingFlowTransformationCall
#[must_use]
pub fn step_call(step: Step) -> Node {
    let call = step.callee().parent();
    if call.kind() == SyntaxKind::CallExpression && call.expression() == step.callee() {
        return call;
    }
    Node::NIL
}

impl TypeParser<'_> {
    // Go: typeparser/piping_flow.go ParsePipeCall
    /// `pipe(subject, ...)` or `subject.pipe(...)`.
    pub fn parse_pipe_call(&mut self, node: Node) -> Option<Applied> {
        if node.kind() != SyntaxKind::CallExpression {
            return None;
        }
        let callee = node.expression();
        let is_method = callee.kind() == SyntaxKind::PropertyAccessExpression;
        // PERF: Go resolves the callee of every call. Only a name can be an
        // import with another name.
        if is_method && callee.name().text() != "pipe"
            || !is_method && callee.kind() != SyntaxKind::Identifier
        {
            return None;
        }
        self.kept_some(LinkKey::new(Topic::PipeCall, node, 0), &mut |tp| {
            let mut args = &node.arguments()[..];
            let mut subject = callee.expression();
            let mut kind = TransformationKind::Pipeable;
            if tp.is_effect_package_export(callee, member!("pipe")) {
                (subject, args) = args.split_first().map(|(&first, rest)| (first, rest))?;
                kind = TransformationKind::Pipe;
            } else if !is_method {
                return None;
            }
            // Go keeps this type. The question can report an error.
            tp.get_type_at_location(subject);
            let signature = tp.checker.get_resolved_signature_exported(node);
            let types = type_arguments_of_signature(tp.checker, signature);
            let heap = &tp.checker.heap;
            let applied = Applied::alloc(heap);
            applied.set_node(node);
            applied.set_subject(subject);
            applied.set_kind(kind);
            applied.set_args(List::new(heap, args));
            applied.set_out_types(List::new(heap, types.get(1..).unwrap_or_default()));
            Some(applied)
        })
    }

    /// `callee(subject)` with other arguments before or after `subject`, or in
    /// the call of `callee`.
    pub(super) fn applied(
        &self,
        node: Node,
        kind: TransformationKind,
        source: Node,
        subject: Node,
        args: &[Node],
    ) -> Applied {
        let heap = &self.checker.heap;
        let applied = Applied::alloc(heap);
        applied.set_node(node);
        applied.set_subject(subject);
        applied.set_kind(kind);
        applied.set_callee(source.expression());
        applied.set_args(List::new(heap, args));
        applied.set_source(source);
        applied
    }

    // Go: typeparser/piping_flow.go parseCallWithOptionals
    /// `f(subject, args)` when `f` has one signature, where only the subject is
    /// required.
    fn call_with_optionals(&mut self, node: Node) -> Option<Applied> {
        let arguments = node.arguments();
        let is_spread = |argument: Node| argument.kind() == SyntaxKind::SpreadElement;
        if arguments.len() < 2 || arguments.iter().any(is_spread) {
            return None;
        }
        let callee = self.get_type_at_location(node.expression());
        let kind = SignatureKind::CALL;
        if callee.is_nil() || self.checker.get_signatures_of_type(callee, kind).len() != 1 {
            return None;
        }
        let signature = self.checker.get_resolved_signature_exported(node);
        if signature.is_nil()
            || signature.min_argument_count() != 1
            || signature.has_rest_parameter()
            || arguments.len() > signature.parameters().len()
        {
            return None;
        }
        let kind = TransformationKind::CallWithOptionals;
        Some(self.applied(node, kind, node, arguments[0], &arguments[1..]))
    }

    // Go: typeparser/piping_flow.go parseSingleArgCall
    /// `f(subject)`, and `f(x)(subject)` when `f` also has a form
    /// `f(subject, x)`.
    fn single_arg_call(&mut self, node: Node) -> Option<Applied> {
        let &[subject] = &node.arguments()[..] else {
            return None;
        };
        if subject.kind() == SyntaxKind::SpreadElement {
            return None;
        }
        let kind = TransformationKind::Call;
        let factory = skip_parentheses(node.expression());
        if self.is_curried(factory, subject) {
            return Some(self.applied(node, kind, factory, subject, &factory.arguments()));
        }
        Some(self.applied(node, kind, node, subject, &[]))
    }

    // Go: typeparser/piping_flow.go decomposeCurriedPipeable
    fn is_curried(&mut self, factory: Node, subject: Node) -> bool {
        let arguments = factory.arguments();
        if factory.kind() != SyntaxKind::CallExpression || arguments.is_empty() {
            return false;
        }
        let pipeable = self.checker.get_resolved_signature_exported(factory);
        if !self.has_overload_with(factory.expression(), pipeable.parameters().len() + 1) {
            return false;
        }
        let symbol = self.symbol_of_signature(pipeable);
        if symbol.is_nil() {
            return false;
        }
        let callee = self.get_type_at_location(factory.expression());
        let subject = self.get_type_at_location(subject);
        if callee.is_nil() || subject.is_nil() {
            return false;
        }
        let types: Vec<TypeId> = arguments
            .iter()
            .map(|argument| self.get_type_at_location(argument))
            .collect();
        let signatures = self
            .checker
            .get_signatures_of_type(callee, SignatureKind::CALL);
        let mut overloads = signatures.to_vec();
        overloads.retain(|&signature| {
            signature != pipeable && {
                let other = self.symbol_of_signature(signature);
                same_symbol_reference(self.checker, symbol, other)
            }
        });
        self.is_piped_call(pipeable, &overloads, &types, subject)
    }

    /// The flows of `sf` in the order of the source. `with_effect_fn`: also the
    /// ones of the functions after the first argument of `Effect.fn`. A step is
    /// in one flow.
    // Go: typeparser/piping_flow.go TypeParser.PipingFlows
    pub fn piping_flows(&mut self, sf: Node, with_effect_fn: bool) -> List<PipingFlow> {
        let all = self.kept(LinkKey::new(Topic::Flows, sf, 0), &mut |tp| {
            tp.find_piping_flows(sf, true).to_bits()
        });
        let all: List<PipingFlow> = List::from_bits(all);
        if with_effect_fn {
            return all;
        }
        let flows = self.kept(LinkKey::new(Topic::FlowsOfCalls, sf, 0), &mut |tp| {
            // PERF: nearly always there is no difference.
            let has_effect_fn = all.into_iter().any(|flow| {
                let steps = flow.transformations();
                steps.iter().any(|step| is_effect_fn_step(step.kind()))
            });
            if has_effect_fn {
                return tp.find_piping_flows(sf, false).to_bits();
            }
            all.to_bits()
        });
        List::from_bits(flows)
    }

    /// The steps of all piping flows of `sf`, one flow after the other.
    pub fn steps(&mut self, sf: Node) -> List<Step> {
        self.make_steps(sf);
        self.steps.all
    }

    /// The steps whose function comes from a package with a `Module`. In a debug
    /// build also the other steps.
    pub fn steps_of_packages(&mut self, sf: Node) -> (List<Step>, List<Step>) {
        self.make_steps(sf);
        (self.steps.of_packages, self.steps.others)
    }

    fn make_steps(&mut self, sf: Node) {
        if self.steps.file == sf {
            return;
        }
        let (mut all, mut found, mut others) = (Vec::new(), Vec::new(), Vec::new());
        for flow in self.piping_flows(sf, true) {
            for step in flow.transformations() {
                all.push(step);
                // `f` in `(f as F)(x)` and in `f(a)(x)`.
                let mut callee = unwrap_expression(step.callee());
                if callee.kind() == SyntaxKind::CallExpression {
                    callee = unwrap_expression(callee.expression());
                }
                if self.is_of_packages(step.callee()) || self.is_of_packages(callee) {
                    found.push(step);
                } else if cfg!(debug_assertions) {
                    others.push(step);
                }
            }
        }
        let heap = &self.checker.heap;
        self.steps = StepsOfFile {
            file: sf,
            all: List::new(heap, &all),
            of_packages: List::new(heap, &found),
            others: List::new(heap, &others),
        };
    }

    /// The step is `Effect.member(..)` with `count` arguments.
    pub fn step_calls(&mut self, step: Step, count: usize, member: &ExportMember) -> bool {
        step.args().len() == count && self.is_effect_api(step.callee(), member)
    }

    /// The first argument of the call `Effect.member(..)`. Nil for another node.
    pub fn argument_of(&mut self, node: Node, member: &ExportMember) -> Node {
        let argument = node.arguments().at(0);
        let is_call = node.kind() == SyntaxKind::CallExpression && argument.is_some();
        if is_call && self.is_effect_api(node.expression(), member) {
            return argument;
        }
        Node::NIL
    }

    fn find_piping_flows(&mut self, sf: Node, with_effect_fn: bool) -> List<PipingFlow> {
        let order = self.node_order(sf);
        // PERF: a flow is made of calls. So the walk leaves out each child without
        // a call in it.
        let next_call = order.next_of_kind(SyntaxKind::CallExpression);
        let push_children = |queue: &mut Vec<(u32, PipingFlow)>, i: u32| {
            let children = order.children(i);
            let children = children.filter(|&child| next_call[child as usize] < order.end(child));
            queue.extend(children.map(|child| (child, PipingFlow::NIL)));
        };
        let mut flows: Vec<PipingFlow> = Vec::new();
        // What to look at, and the flow whose subject it is.
        let mut queue = Vec::new();
        push_children(&mut queue, 0);
        while let Some((i, flow)) = queue.pop() {
            let node = order.node(i);
            let unwrapped = skip_parentheses(node);
            if unwrapped != node {
                queue.push((order.index_in(i, unwrapped), flow));
                continue;
            }
            let effect_fn = self.effect_fn_flow(node, with_effect_fn);
            let applied = if effect_fn.is_none() {
                self.application(node)
            } else {
                None
            };
            if let Some((call, steps)) = effect_fn {
                flows.push(steps);
                push_children(&mut queue, order.index_in(i, call.function_node()));
                for step in call.pipe_arguments() {
                    push_children(&mut queue, order.index_in(i, step));
                }
            } else if applied.is_none() {
                push_children(&mut queue, i);
            }
            let Some(applied) = applied else {
                // The subject is found, so the flow is complete.
                if flow.is_some() {
                    self.set_subject(flow, node);
                    let mut step = flow.first();
                    while step.is_some() {
                        flow.add(&self.checker.heap, step);
                        step = step.next();
                    }
                    flows.push(flow);
                }
                continue;
            };
            let flow = if flow.is_nil() {
                PipingFlow::new(&self.checker.heap, node)
            } else {
                flow
            };
            for &step in self.steps_of(applied).iter().rev() {
                step.set_next(flow.first());
                flow.set_first(step);
            }
            queue.push((order.index_in(i, applied.subject()), flow));
            // The arguments of a call are values, so each can be a flow of its
            // own, and so can the function in `f(x)(subject)`. The steps of a
            // pipe and the other functions are no values here, but what is in
            // them can be.
            let has_values = applied.callee().is_some();
            let is_curried =
                applied.kind() == TransformationKind::Call && !applied.args().is_empty();
            if is_curried {
                queue.push((order.index_in(i, applied.callee()), PipingFlow::NIL));
            } else if has_values {
                push_children(&mut queue, order.index_in(i, applied.callee()));
            }
            for argument in applied.args() {
                let argument = order.index_in(i, argument);
                if has_values {
                    queue.push((argument, PipingFlow::NIL));
                } else {
                    push_children(&mut queue, argument);
                }
            }
        }
        crate::gostd::slices::sort_slice(&mut flows, |a, b| a.node().pos() < b.node().pos());
        List::new(&self.checker.heap, &flows)
    }

    fn set_subject(&mut self, flow: PipingFlow, subject: Node) {
        flow.set_subject_node(subject);
        flow.set_subject_type(self.get_type_at_location(subject));
    }

    /// The flow of the functions after the first argument of `Effect.fn`.
    fn effect_fn_flow(&mut self, node: Node, is_asked: bool) -> Option<(EffectFn, PipingFlow)> {
        if !is_asked {
            return None;
        }
        let call = self.effect_fn_call(node)?;
        if call.pipe_arguments().is_empty() {
            return None;
        }
        let flow = PipingFlow::new(&self.checker.heap, node);
        flow.set_subject_node(node);
        flow.set_subject_type(call.subject_type());
        let kind = if call.method().as_str() == "fn" {
            TransformationKind::EffectFn
        } else {
            TransformationKind::EffectFnUntraced
        };
        for step in self.piped_steps(kind, call.pipe_arguments(), call.out_types()) {
            flow.add(&self.checker.heap, step);
        }
        Some((call, flow))
    }

    fn application(&mut self, node: Node) -> Option<Applied> {
        if node.kind() != SyntaxKind::CallExpression {
            return None;
        }
        let pipe = self.parse_pipe_call(node);
        pipe.or_else(|| self.data_first_or_last_call(node))
            .or_else(|| self.call_with_optionals(node))
            .or_else(|| self.single_arg_call(node))
    }

    fn new_step(&self, kind: TransformationKind, callee: Node, args: List<Node>) -> Step {
        let step = Step::alloc(&self.checker.heap);
        step.set_kind(kind);
        step.set_callee(callee);
        step.set_args(args);
        step
    }

    // Go: typeparser/piping_flow.go buildArgumentTransformations
    /// The steps of a pipe: `Effect.map(f)` or `Effect.asVoid`.
    fn piped_steps(
        &self,
        kind: TransformationKind,
        steps: List<Node>,
        out_types: List<TypeId>,
    ) -> List<Step> {
        let heap = &self.checker.heap;
        List::build(heap, steps.len(), |i| {
            let node = steps[i];
            let step = if node.kind() == SyntaxKind::CallExpression {
                self.new_step(kind, node.expression(), List::new(heap, &node.arguments()))
            } else {
                self.new_step(kind, node, List::NIL)
            };
            step.set_type_arguments(type_arguments_of_call(node, step.callee()));
            step.set_out_type(out_types.get(i).copied().unwrap_or_default());
            step
        })
    }

    // Go: typeparser/piping_flow.go pipingFlowAppliedType
    fn steps_of(&mut self, applied: Applied) -> List<Step> {
        if applied.callee().is_nil() {
            return self.piped_steps(applied.kind(), applied.args(), applied.out_types());
        }
        let step = self.new_step(applied.kind(), applied.callee(), applied.args());
        step.set_type_arguments(type_arguments_of_call(applied.source(), applied.callee()));
        let node = applied.node();
        step.set_out_type(match applied.kind() {
            TransformationKind::Call | TransformationKind::CallWithOptionals => {
                self.type_of_call(node)
            }
            _ => self.get_type_at_location(node),
        });
        List::new(&self.checker.heap, &[step])
    }

    // Go: typeparser/piping_flow.go LongestPipingFlowAt
    /// The flow that ends with `node`. `None` for a node that is no expression.
    pub fn longest_piping_flow_at(
        &mut self,
        node: Node,
        with_effect_fn: bool,
    ) -> Option<PipingFlow> {
        (node.is_some() && is_expression(node))
            .then(|| self.piping_flow_at(skip_parentheses(node), with_effect_fn))
    }

    fn piping_flow_at(&mut self, node: Node, with_effect_fn: bool) -> PipingFlow {
        if let Some((_, flow)) = self.effect_fn_flow(node, with_effect_fn) {
            return flow;
        }
        if let Some(applied) = self.application(node) {
            let subject = applied.subject();
            let flow = self.longest_piping_flow_at(subject, with_effect_fn);
            let flow = flow.unwrap_or_else(|| self.flow_of_subject(subject));
            flow.set_node(node);
            for step in self.steps_of(applied) {
                flow.add(&self.checker.heap, step);
            }
            return flow;
        }
        self.flow_of_subject(node)
    }

    fn flow_of_subject(&mut self, node: Node) -> PipingFlow {
        let flow = PipingFlow::new(&self.checker.heap, node);
        self.set_subject(flow, node);
        flow
    }
}

// Go: typeparser/piping_flow.go pipingFlowTypeArguments
/// The type arguments of the call `source`, or of the call `callee`.
fn type_arguments_of_call(source: Node, callee: Node) -> NodeList {
    for call in [source, callee].map(skip_parentheses) {
        if call.kind() == SyntaxKind::CallExpression && !call.type_argument_list().is_nil() {
            return call.type_argument_list();
        }
    }
    NodeList::NIL
}

// Go: typeparser/piping_flow.go getTypeArgumentsForResolvedSignature
/// What the type parameters of the resolved `signature` stand for.
pub(crate) fn type_arguments_of_signature(c: &mut Checker, signature: SignatureId) -> Vec<TypeId> {
    let mut parameters = signature.type_parameters();
    if signature.target().is_some() {
        parameters = signature.target().type_parameters();
    }
    if signature.mapper().is_nil() || parameters.is_empty() {
        return Vec::new();
    }
    c.instantiate_types(&parameters, signature.mapper())
}
