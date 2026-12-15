//! Port of Effect-TS/tsgo `internal/typeparser/piping_flow.go`.
//!
//! PORT: a flow, a step and the results of the parse functions are plain data
//! in the heap of the checker (Go: pointers and slices). A copy is a handle.

use crate::checker::type_objects::scalar_enum;
use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::heap_struct;

/// Go `TransformationKind` (a Go `string` type).
/// TransformationKind represents how a transformation was expressed in source code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransformationKind {
    /// Go `TransformationKindPipe` ("pipe").
    Pipe,
    /// Go `TransformationKindPipeable` ("pipeable").
    Pipeable,
    /// Go `TransformationKindDataFirst` ("dataFirst").
    DataFirst,
    /// Go `TransformationKindDataLast` ("dataLast").
    DataLast,
    /// Go `TransformationKindCall` ("call").
    Call,
    /// Go `TransformationKindEffectFn` ("effectFn").
    EffectFn,
    /// Go `TransformationKindEffectFnUntraced` ("effectFnUntraced").
    EffectFnUntraced,
}

scalar_enum!(
    TransformationKind,
    [
        TransformationKind::Pipe,
        TransformationKind::Pipeable,
        TransformationKind::DataFirst,
        TransformationKind::DataLast,
        TransformationKind::Call,
        TransformationKind::EffectFn,
        TransformationKind::EffectFnUntraced,
    ]
);

impl TransformationKind {
    /// The Go string value of the kind.
    pub fn as_str(self) -> &'static str {
        match self {
            TransformationKind::Pipe => "pipe",
            TransformationKind::Pipeable => "pipeable",
            TransformationKind::DataFirst => "dataFirst",
            TransformationKind::DataLast => "dataLast",
            TransformationKind::Call => "call",
            TransformationKind::EffectFn => "effectFn",
            TransformationKind::EffectFnUntraced => "effectFnUntraced",
        }
    }
}

heap_struct! {
    /// Go `*PipingFlowTransformation`: a single transformation step in a piping flow.
    pub struct Step: (32) {
        /// The function being applied (e.g., Effect.map)
        callee, set_callee: Node = 0;
        /// Explicit type arguments to the transformation call, if any
        type_arguments, set_type_arguments: NodeList = 4;
        /// Arguments to the transformation, empty for constants and single-arg calls
        args, set_args: List<Node> = 8;
        /// The resulting type after this transformation (may be nil)
        out_type, set_out_type: TypeId = 12;
        /// The step after this one, while the flow is built from its end
        next, set_next: Step = 16;
        /// How the transformation was expressed
        kind, set_kind: TransformationKind = 20;
        /// The flow of the step and its place there, for a step of `piping_flows`
        flow, set_flow: PipingFlow = 24;
        index, set_index: u32 = 28;
    }

    /// Go `*PipingFlow` and `*PartialPipingFlow` (which it embeds).
    /// PipingFlow represents a complete piping flow rooted at a source expression.
    /// A partial flow, such as a prefix of a pipe call, has no `node`.
    pub struct PipingFlow: (20) {
        /// The outermost expression encompassing the entire flow
        node, set_node: Node = 0;
        /// The starting expression
        subject_node, set_subject_node: Node = 4;
        /// The type of the starting expression (may be nil)
        subject_type, set_subject_type: TypeId = 8;
        /// Ordered list of transformations
        transformations, set_transformations: List<Step> = 12;
        /// The first step, while the flow is built from its end
        first, set_first: Step = 16;
    }
}

/// Go `PipingFlowSubject`.
/// PipingFlowSubject is the starting expression of a piping flow.
#[derive(Clone, Copy, Debug, Default)]
pub struct PipingFlowSubject {
    /// The expression node
    pub node: Node,
    /// The type of the subject expression (may be nil)
    pub out_type: TypeId,
}

/// Go `func(*PipingFlowSubject) bool` predicate.
// PORT: Go predicates close over the type parser; Rust closures cannot all
// hold `&mut TypeParser`, so the flow passes it in (as the main contract does
// with `&mut Checker` for `func(*Type) bool`).
pub type PipingFlowSubjectPredicate<'a> =
    dyn FnMut(&mut TypeParser<'_>, &PipingFlowSubject) -> bool + 'a;

/// Go `func(*Step) bool` predicate.
pub type StepPredicate<'a> =
    dyn FnMut(&mut TypeParser<'_>, Step) -> bool + 'a;

impl Step {
    /// The `Effect` of `Effect.map`.
    #[must_use]
    pub fn module(self) -> Node {
        module_of(self.callee())
    }

    /// The type of the value that goes into the step.
    #[must_use]
    pub fn input_type(self) -> TypeId {
        self.flow().transformation_input_type(self.index() as usize)
    }

    #[must_use]
    pub fn has_type_arguments(self) -> bool {
        !self.type_arguments().nodes().is_empty()
    }
}

/// The `Effect` of the callee `Effect.map`. Nil for another form of callee.
#[must_use]
pub fn module_of(callee: Node) -> Node {
    if callee.kind() == SyntaxKind::PropertyAccessExpression {
        callee.expression()
    } else {
        Node::NIL
    }
}

/// The `map` of the callee `Effect.map`. Nil for another form of callee.
#[must_use]
pub fn method_of(callee: Node) -> Node {
    if callee.kind() == SyntaxKind::PropertyAccessExpression {
        callee.name()
    } else {
        Node::NIL
    }
}

impl PipingFlow {
    /// Go `flow.Subject`.
    #[must_use]
    pub fn subject(self) -> PipingFlowSubject {
        PipingFlowSubject {
            node: self.subject_node(),
            out_type: self.subject_type(),
        }
    }

    /// Gives the flow its steps.
    fn set_steps(self, heap: &Bump, steps: &[Step]) {
        for (index, step) in steps.iter().enumerate() {
            step.set_flow(self);
            step.set_index(index as u32);
        }
        self.set_transformations(List::new(heap, steps));
    }

    /// A flow with this subject and no steps.
    fn of_subject(heap: &Bump, node: Node, subject_type: TypeId) -> Self {
        let flow = Self::alloc(heap);
        flow.set_node(node);
        flow.set_subject_node(node);
        flow.set_subject_type(subject_type);
        flow
    }

    // Go: typeparser/piping_flow.go PipingFlow.MatchesPrefix
    /// MatchesPrefix checks the subject and leading transformations, allowing extra
    /// steps afterward. With no transformation predicates it checks only the subject.
    pub fn matches_prefix(
        self,
        tp: &mut TypeParser<'_>,
        subject: &mut PipingFlowSubjectPredicate<'_>,
        transformations: &mut [&mut StepPredicate<'_>],
    ) -> bool {
        subject(&mut *tp, &self.subject()) && self.steps_match(tp, 0, transformations)
    }

    // Go: typeparser/piping_flow.go PipingFlow.MatchesExactly
    /// MatchesExactly checks the subject and all transformations. The number of
    /// transformations must equal the number of transformation predicates.
    pub fn matches_exactly(
        self,
        tp: &mut TypeParser<'_>,
        subject: &mut PipingFlowSubjectPredicate<'_>,
        transformations: &mut [&mut StepPredicate<'_>],
    ) -> bool {
        self.transformations().len() == transformations.len()
            && self.matches_prefix(tp, subject, transformations)
    }

    /// The steps from `start` on match these predicates.
    fn steps_match(
        self,
        tp: &mut TypeParser<'_>,
        start: usize,
        predicates: &mut [&mut StepPredicate<'_>],
    ) -> bool {
        let steps = self.transformations();
        start + predicates.len() <= steps.len()
            && predicates
                .iter_mut()
                .enumerate()
                .all(|(i, predicate)| predicate(&mut *tp, steps[start + i]))
    }

    // Go: typeparser/piping_flow.go PipingFlow.FindTransformationSequences
    /// FindTransformationSequences returns the start of all consecutive matches in
    /// source order, including overlaps. Predicates must not depend on earlier
    /// predicate calls.
    // PORT: Go gives the matched steps with each start.
    pub fn find_transformation_sequences(
        self,
        tp: &mut TypeParser<'_>,
        predicates: &mut [&mut StepPredicate<'_>],
    ) -> List<u32> {
        let mut starts = List::NIL;
        for start in 0..self.transformations().len() {
            if self.steps_match(tp, start, predicates) {
                starts = starts.push(&tp.checker.heap, start as u32);
            }
        }
        starts
    }

    // Go: typeparser/piping_flow.go PipingFlow.CopyPrefix
    /// CopyPrefix returns a copy containing the first transformationCount
    /// transformations.
    #[must_use]
    pub fn copy_prefix(self, heap: &Bump, transformation_count: usize) -> PipingFlow {
        let flow = Self::of_subject(heap, Node::NIL, self.subject_type());
        flow.set_subject_node(self.subject_node());
        let steps = &self.transformations()[..transformation_count];
        flow.set_transformations(List::new(heap, steps));
        flow
    }

// Go: typeparser/piping_flow.go PipingFlow.TransformationInputType
    /// TransformationInputType returns the type immediately before the indexed step.
    /// Missing types and indices outside the flow return nil.
    #[must_use]
    pub fn transformation_input_type(self, index: usize) -> TypeId {
        if index == 0 {
            return self.subject_type();
        }
        let steps = self.transformations();
        if index >= steps.len() {
            return TypeId::NIL;
        }
        steps[index - 1].out_type()
    }

    // Go: typeparser/piping_flow.go PipingFlow.TransformationInputNode
    /// TransformationInputNode returns the standalone source expression that feeds
    /// the transformation at index, when that expression is represented directly
    /// in the syntax tree.
    #[must_use]
    pub fn transformation_input_node(self, index: usize) -> Node {
        let transformation = self.transformations()[index];
        let mut call = step_call(transformation);
        if transformation.kind() == TransformationKind::Call {
            // Curried factories decompose into a factory call and a trailing
            // application; the input feeds the outermost applied call.
            call = applied_call_of(call);
        }
        if call.is_some() && !call.argument_list().is_nil() {
            let arguments = call.arguments();
            match transformation.kind() {
                TransformationKind::Call => {
                    if arguments.len() == 1 {
                        return arguments.get(0);
                    }
                }
                TransformationKind::DataFirst => {
                    if !arguments.is_empty() {
                        return arguments.get(0);
                    }
                }
                TransformationKind::DataLast => {
                    if !arguments.is_empty() {
                        return arguments.get(arguments.len() - 1);
                    }
                }
                _ => {}
            }
        }
        if index == 0 {
            return self.subject_node();
        }
        Node::NIL
    }
}

// Go: typeparser/piping_flow.go appliedCallOf
/// appliedCallOf walks out of callee positions, returning the outermost call
/// that applies the given call's result to its subject.
pub fn applied_call_of(call: Node) -> Node {
    if call.is_nil() {
        return Node::NIL;
    }
    let mut current = call;
    while current.is_some() && current.parent().is_some() && is_call_expression(current.parent()) {
        let parent = current.parent();
        if parent.is_nil() || parent.expression() != current {
            break;
        }
        current = parent;
    }
    if current.is_nil() {
        return Node::NIL;
    }
    current
}

// Go: typeparser/piping_flow.go pipingFlowTransformationCall
#[must_use]
pub fn step_call(transformation: Step) -> Node {
    let callee = transformation.callee();
    let call = callee.parent();
    if call.is_nil() || !is_call_expression(call) || call.expression() != callee {
        return Node::NIL;
    }
    call
}

/// Go `ParsedPipeCallResult`.
/// ParsedPipeCallResult is the result of parsing a pipe or pipeable call.
#[derive(Clone, Copy, Debug)]
pub struct ParsedPipeCallResult {
    pub node: Node,
    pub subject: Node,
    pub args: List<Node>,
    pub kind: TransformationKind,
    pub subject_type: TypeId,
    pub args_out_type: List<TypeId>,
}

/// Go `parsedSingleArgCallResult`.
/// parsedSingleArgCallResult is the internal result of parsing a single-argument call.
#[derive(Clone, Copy, Debug)]
pub struct ParsedSingleArgCallResult {
    /// the applied call
    pub node: Node,
    /// the applied function, decomposed for curried factories
    pub callee: Node,
    /// curried factory arguments, or nil
    pub args: List<Node>,
    /// the node carrying the transformation type arguments
    pub type_arguments_src: Node,
    pub subject: Node,
}

impl TypeParser<'_> {
    // Go: typeparser/piping_flow.go TypeParser.ParsePipeCall
    /// ParsePipeCall detects pipe() and .pipe() call patterns.
    /// Returns nil when the node is not a recognized pipe call.
    pub fn parse_pipe_call(&mut self, node: Node) -> Option<ParsedPipeCallResult> {
        if node.is_nil() || node.kind() != SyntaxKind::CallExpression {
            return None;
        }

        cached!(self, parse_pipe_call, node, {
            let callee = node.expression();
            let arguments = node.arguments();
            let method = callee.kind() == SyntaxKind::PropertyAccessExpression;
            if !method && callee.kind() != SyntaxKind::Identifier
                || method && callee.name().text() != "pipe"
            {
                None
            } else if self.is_effect_package_export(callee, member!("pipe")) {
                // pipe(subject, f1, f2, ...) or Function.pipe(subject, f1, f2, ...)
                arguments.split_first().map(|(&subject, args)| {
                    self.build_parsed_pipe_call_result(node, subject, args, TransformationKind::Pipe)
                })
            } else if method && callee.expression().is_some() {
                // Any other .pipe() call is treated as a pipeable chain
                let kind = TransformationKind::Pipeable;
                Some(self.build_parsed_pipe_call_result(node, callee.expression(), &arguments, kind))
            } else {
                None
            }
        })
    }

    // Go: typeparser/piping_flow.go TypeParser.buildParsedPipeCallResult
    fn build_parsed_pipe_call_result(
        &mut self,
        call: Node,
        subject: Node,
        args: &[Node],
        kind: TransformationKind,
    ) -> ParsedPipeCallResult {
        let subject_type = self.get_type_at_location(subject);
        let sig = self.checker.get_resolved_signature_exported(call);
        let type_args = get_type_arguments_for_resolved_signature(self.checker, sig);
        let heap = &self.checker.heap;
        ParsedPipeCallResult {
            node: call,
            subject,
            args: List::new(heap, args),
            kind,
            subject_type,
            args_out_type: List::build(heap, args.len(), |i| {
                type_args.get(i + 1).copied().unwrap_or(TypeId::NIL)
            }),
        }
    }

    // Go: typeparser/piping_flow.go TypeParser.parseSingleArgCall
    /// parseSingleArgCall detects single-argument call patterns like f(arg).
    /// Returns nil when the node is not a single-argument call.
    pub fn parse_single_arg_call(&mut self, node: Node) -> Option<ParsedSingleArgCallResult> {
        if node.is_nil() || node.kind() != SyntaxKind::CallExpression {
            return None;
        }

        if node.expression().is_nil() || node.argument_list().is_nil() {
            return None;
        }

        if node.arguments().len() != 1 {
            return None;
        }

        // Spread elements like f(...args) should not be treated as single-arg calls
        if node.arguments().get(0).kind() == SyntaxKind::SpreadElement {
            return None;
        }

        let mut result = ParsedSingleArgCallResult {
            node,
            callee: node.expression(),
            args: List::NIL,
            type_arguments_src: node,
            subject: node.arguments().get(0),
        };
        self.decompose_curried_pipeable(&mut result);
        Some(result)
    }

    // Go: typeparser/piping_flow.go TypeParser.decomposeCurriedPipeable
    /// decomposeCurriedPipeable exposes the factory arguments only when the inner
    /// call is the pipeable counterpart of a data-first overload of the same symbol.
    fn decompose_curried_pipeable(&mut self, result: &mut ParsedSingleArgCallResult) {
        let factory = skip_parentheses(result.node.expression());
        if factory.is_nil() || factory.kind() != SyntaxKind::CallExpression {
            return;
        }
        if factory.expression().is_nil()
            || factory.argument_list().is_nil()
            || factory.arguments().is_empty()
        {
            return;
        }

        let pipeable = self.checker.get_resolved_signature_exported(factory);
        if pipeable.is_nil() {
            return;
        }
        let pipeable_declaration = raw_signature(pipeable).declaration();
        if pipeable_declaration.is_nil() {
            return;
        }
        let pipeable_symbol = self.checker.get_symbol_of_declaration(pipeable_declaration);
        if pipeable_symbol.is_nil() {
            return;
        }

        let callee_type = self.get_type_at_location(factory.expression());
        let subject_type = self.get_type_at_location(result.subject);
        if callee_type.is_nil() || subject_type.is_nil() {
            return;
        }
        let factory_arguments = factory.arguments();
        let mut argument_types: Vec<TypeId> = Vec::with_capacity(factory_arguments.len());
        for argument in factory_arguments {
            argument_types.push(self.get_type_at_location(argument));
        }
        let witness = PipeableSignatureWitness {
            argument_types,
            subject_type,
        };

        let data_firsts = self
            .checker
            .get_signatures_of_type_exported(callee_type, SignatureKind::CALL);
        for data_first in data_firsts {
            if data_first.is_nil() || data_first == pipeable {
                continue;
            }
            let declaration = raw_signature(data_first).declaration();
            if declaration.is_nil() {
                continue;
            }
            let symbol = self.checker.get_symbol_of_declaration(declaration);
            if symbol.is_nil()
                || self
                    .checker
                    .get_symbol_if_same_reference(pipeable_symbol, symbol)
                    .is_nil()
            {
                continue;
            }
            let parameters_len = data_first.parameters().len() as i32;
            for subject_index in [0, parameters_len - 1] {
                if matches_pipeable_signature(
                    self.checker,
                    data_first,
                    pipeable,
                    subject_index,
                    Some(&witness),
                ) {
                    result.callee = factory.expression();
                    result.args = List::new(&self.checker.heap, &factory_arguments);
                    result.type_arguments_src = factory;
                    return;
                }
            }
        }
    }
}

/// What the outermost call of an expression applies, and where the walk of
/// `PipingFlows` goes on. Go: the results of `ParsePipeCall`,
/// `dataFirstOrLastCall` and `parseSingleArgCall`.
struct Application {
    subject: Node,
    steps: Vec<Step>,
    /// The nodes where other flows can be.
    inner: Vec<Node>,
    /// The nodes in `inner` can be flows, not only their children.
    whole: bool,
}

/// Go `workItem`.
/// workItem represents a node to process in the PipingFlows work queue.
struct WorkItem {
    node: Node,
    /// non-nil when traversing subject chain for flattening
    parent_flow: PipingFlow,
}

/// Go `enqueueChild` closure of `PipingFlows`.
fn enqueue(queue: &mut Vec<WorkItem>, node: Node) {
    queue.push(WorkItem {
        node,
        parent_flow: PipingFlow::NIL,
    });
}

fn enqueue_children(queue: &mut Vec<WorkItem>, node: Node) {
    if node.is_some() {
        node.for_each_child(|child| {
            enqueue(queue, child);
            false
        });
    }
}

impl TypeParser<'_> {
    // Go: typeparser/piping_flow.go TypeParser.parseEffectFnCall
    /// parseEffectFnCall detects Effect.fn-family calls with trailing transformation arguments.
    fn parse_effect_fn_call(&mut self, node: Node) -> Option<EffectFnCallResult> {
        self.effect_fn_call(node)
            .filter(|result| !result.pipe_arguments.is_empty())
    }

    // Go: typeparser/piping_flow.go TypeParser.PipingFlows
    /// PipingFlows returns all piping flows found in a source file, sorted by source position.
    /// Each source transformation occurrence belongs to at most one returned flow.
    pub fn piping_flows(&mut self, sf: Node, include_effect_fn: bool) -> List<PipingFlow> {
        cached!(self, piping_flows, (sf, include_effect_fn), {
            self.compute_piping_flows(sf, include_effect_fn)
        })
    }

    /// The steps of all piping flows of `sf`, one flow after the other.
    pub fn steps(&mut self, sf: Node) -> List<Step> {
        if self.steps.0 != sf {
            let mut steps = Vec::new();
            for flow in self.piping_flows(sf, true) {
                steps.extend_from_slice(&flow.transformations());
            }
            self.steps = (sf, List::new(&self.checker.heap, &steps));
        }
        self.steps.1
    }

    /// `step` calls the function `member` of the Effect module with `count` arguments.
    pub fn step_calls(&mut self, step: Step, count: usize, member: &ExportMember) -> bool {
        step.args().len() == count && self.is_effect_api(step.callee(), member)
    }

    /// The first argument when `node` is a call of the function `member` of the
    /// Effect module.
    pub fn argument_of(&mut self, node: Node, member: &ExportMember) -> Node {
        if node.kind() == SyntaxKind::CallExpression
            && !node.arguments().is_empty()
            && self.is_effect_api(node.expression(), member)
        {
            node.arguments().get(0)
        } else {
            Node::NIL
        }
    }

    /// The `Cached` compute function of Go `PipingFlows`.
    fn compute_piping_flows(&mut self, sf: Node, include_effect_fn: bool) -> List<PipingFlow> {
        let mut result: Vec<PipingFlow> = Vec::new();

        // Initialize work queue with all children of the source file
        let mut queue: Vec<WorkItem> = Vec::new();
        enqueue_children(&mut queue, sf);

        // Pop from end (stack behavior for depth-first)
        while let Some(WorkItem { node, parent_flow }) = queue.pop() {
            if node.is_nil() {
                continue;
            }
            let unwrapped = skip_parentheses(node);
            if unwrapped != node {
                queue.push(WorkItem {
                    node: unwrapped,
                    parent_flow,
                });
                continue;
            }

            // Try Effect.fn call first (must be before pipe and singleArg)
            if include_effect_fn && let Some(call) = self.parse_effect_fn_call(node) {
                result.push(self.effect_fn_flow(node, &call));

                // If we were building a parent flow, finalize it with this node as subject
                if parent_flow.is_some() {
                    self.finish_flow(parent_flow, node);
                    result.push(parent_flow);
                }

                // Queue the children of the function body and of the trailing
                // arguments for independent inner flow traversal
                enqueue_children(&mut queue, call.function_node);
                for arg in call.pipe_arguments {
                    enqueue_children(&mut queue, arg);
                }
                continue;
            }

            if let Some(applied) = self.application(node) {
                // Extend the parent flow or start a new one, and go on with the
                // subject for further flattening
                let flow = if parent_flow.is_some() {
                    parent_flow
                } else {
                    PipingFlow::of_subject(&self.checker.heap, node, TypeId::NIL)
                };
                for &step in applied.steps.iter().rev() {
                    self.set_applied_type(node, step);
                    step.set_next(flow.first());
                    flow.set_first(step);
                }
                queue.push(WorkItem {
                    node: applied.subject,
                    parent_flow: flow,
                });
                for node in applied.inner {
                    if applied.whole {
                        enqueue(&mut queue, node);
                    } else {
                        enqueue_children(&mut queue, node);
                    }
                }
                continue;
            }

            // Node is not a parseable pipe/call
            if parent_flow.is_some() {
                // Subject chain terminated: finalize the flow
                self.finish_flow(parent_flow, node);
                result.push(parent_flow);
            }
            // Queue children for further traversal (independent inner flows)
            enqueue_children(&mut queue, node);
        }

        // Sort by source position
        crate::gostd::slices::sort_slice(&mut result, |a, b| a.node().pos() < b.node().pos());
        List::new(&self.checker.heap, &result)
    }

    /// Gives a flow its subject and the list of the steps that it got.
    fn finish_flow(&mut self, flow: PipingFlow, subject: Node) {
        flow.set_subject_node(subject);
        flow.set_subject_type(self.get_type_at_location(subject));
        let mut steps = Vec::new();
        let mut step = flow.first();
        while step.is_some() {
            steps.push(step);
            step = step.next();
        }
        flow.set_steps(&self.checker.heap, &steps);
    }

    /// The flow of an Effect.fn-family call.
    fn effect_fn_flow(&mut self, node: Node, call: &EffectFnCallResult) -> PipingFlow {
        let (steps, subject_type) = self.build_effect_fn_transformations(call);
        let flow = PipingFlow::of_subject(&self.checker.heap, node, subject_type);
        flow.set_steps(&self.checker.heap, &steps);
        flow
    }

    /// The parts of a pipe call, a data-first or data-last call, or a call with
    /// one argument, in the order in which Go tries them.
    fn application(&mut self, node: Node) -> Option<Application> {
        if node.kind() != SyntaxKind::CallExpression {
            return None;
        }
        if let Some(call) = self.parse_pipe_call(node) {
            return Some(Application {
                subject: call.subject,
                steps: self.build_argument_steps(call.kind, call.args, call.args_out_type),
                inner: call.args.to_vec(),
                whole: false,
            });
        }
        if let Some(call) = self.data_first_or_last_call(node) {
            let kind = if call.subject_index == 0 {
                TransformationKind::DataFirst
            } else {
                TransformationKind::DataLast
            };
            return Some(Application {
                subject: call.subject,
                steps: vec![self.new_step(kind, call.callee, call.args, node)],
                inner: std::iter::once(call.callee).chain(call.args).collect(),
                whole: false,
            });
        }
        let call = self.parse_single_arg_call(node)?;
        let source = call.type_arguments_src;
        Some(Application {
            subject: call.subject,
            steps: vec![self.new_step(TransformationKind::Call, call.callee, call.args, source)],
            inner: std::iter::once(call.callee).chain(call.args).collect(),
            // Curried factory: the applied function and the factory arguments
            // belong to this transformation's subtree.
            whole: !call.args.is_empty(),
        })
    }

    fn new_step(
        &self,
        kind: TransformationKind,
        callee: Node,
        args: List<Node>,
        type_arguments_src: Node,
    ) -> Step {
        let step = Step::alloc(&self.checker.heap);
        step.set_kind(kind);
        step.set_callee(callee);
        step.set_args(args);
        step.set_type_arguments(piping_flow_type_arguments(type_arguments_src, callee));
        step
    }

    /// The out type of the step of a call that is not a pipe call. Such a step
    /// has none until this runs, as Go asks for it later than for the step.
    fn set_applied_type(&mut self, call: Node, step: Step) {
        let out_type = match step.kind() {
            TransformationKind::DataFirst | TransformationKind::DataLast => {
                self.get_type_at_location(call)
            }
            TransformationKind::Call => {
                let signature = self.checker.get_resolved_signature_exported(call);
                if signature.is_nil() {
                    return;
                }
                self.checker.get_return_type_of_signature_exported(signature)
            }
            _ => return,
        };
        step.set_out_type(out_type);
    }

    // Go: typeparser/piping_flow.go TypeParser.LongestPipingFlowAt
    /// LongestPipingFlowAt returns the longest normalized piping flow rooted at node.
    /// Unlike PipingFlows, which discovers complete flows across a source file, this
    /// method can start at an expression nested inside another flow without returning
    /// the enclosing flow.
    pub fn longest_piping_flow_at(
        &mut self,
        node: Node,
        include_effect_fn: bool,
    ) -> Option<PipingFlow> {
        (node.is_some() && is_expression(node))
            .then(|| self.piping_flow_at(skip_parentheses(node), include_effect_fn))
    }

    /// Go `LongestPipingFlowAt` for an expression with no parentheses around it.
    fn piping_flow_at(&mut self, node: Node, include_effect_fn: bool) -> PipingFlow {
        if include_effect_fn && let Some(call) = self.parse_effect_fn_call(node) {
            return self.effect_fn_flow(node, &call);
        }
        if let Some(applied) = self.application(node) {
            // Go: typeparser/piping_flow.go TypeParser.pipingFlowSubjectAt
            let subject = applied.subject;
            let flow = match self.longest_piping_flow_at(subject, include_effect_fn) {
                Some(flow) => flow,
                None => self.subject_flow(subject),
            };
            flow.set_node(node);
            for step in applied.steps {
                self.set_applied_type(node, step);
                step.set_flow(flow);
                step.set_index(flow.transformations().len() as u32);
                let steps = flow.transformations().with(&self.checker.heap, step);
                flow.set_transformations(steps);
            }
            return flow;
        }
        self.subject_flow(node)
    }

    fn subject_flow(&mut self, node: Node) -> PipingFlow {
        let subject_type = self.get_type_at_location(node);
        PipingFlow::of_subject(&self.checker.heap, node, subject_type)
    }

    // Go: typeparser/piping_flow.go TypeParser.buildPipeTransformations
    /// The step of each pipe argument, with the type that it gives.
    fn build_argument_steps(
        &self,
        kind: TransformationKind,
        args: List<Node>,
        out_types: List<TypeId>,
    ) -> Vec<Step> {
        let mut steps = Vec::with_capacity(args.len());
        for (i, arg) in args.into_iter().enumerate() {
            if arg.is_nil() {
                continue;
            }
            // A constant (e.g., Effect.asVoid used as a bare reference) has no arguments
            let (callee, args) = if arg.kind() == SyntaxKind::CallExpression {
                let args = List::new(&self.checker.heap, &arg.arguments());
                (arg.expression(), args)
            } else {
                (arg, List::NIL)
            };
            let step = self.new_step(kind, callee, args, arg);
            step.set_out_type(out_types.get(i).copied().unwrap_or(TypeId::NIL));
            steps.push(step);
        }
        steps
    }

    // Go: typeparser/piping_flow.go TypeParser.buildEffectFnTransformations
    /// buildEffectFnTransformations builds Step slices from Effect.fn trailing arguments.
    /// It also returns the subject type (from the first transformation's input parameter type).
    fn build_effect_fn_transformations(
        &mut self,
        call: &EffectFnCallResult,
    ) -> (Vec<Step>, TypeId) {
        let mut subject_type = TypeId::NIL;
        let start = call.call.arguments().len() - call.pipe_arguments.len();
        for (i, arg) in call.pipe_arguments.into_iter().enumerate() {
            if arg.is_nil() {
                continue;
            }
            // Get the contextual type of the argument within the Effect.fn call.
            let contextual_type = self
                .checker
                .get_contextual_type_for_argument_at_index_exported(call.call, (start + i) as i32);
            if contextual_type.is_nil() {
                continue;
            }
            let call_sigs = self
                .checker
                .get_signatures_of_type_exported(contextual_type, SignatureKind::CALL);
            // For the first transformation, extract the subject type from the first parameter
            if i == 0
                && let Some(sig) = call_sigs.first()
                && let Some(&param) = sig.parameters().first()
            {
                subject_type = self.checker.get_type_of_symbol_exported(param);
            }
        }
        let kind = if call.variant == EffectFnVariant::Fn {
            TransformationKind::EffectFn
        } else {
            TransformationKind::EffectFnUntraced
        };
        let steps = self.build_argument_steps(kind, call.pipe_arguments, call.pipe_args_out_type);
        (steps, subject_type)
    }
}

// Go: typeparser/piping_flow.go callTypeArguments
pub fn call_type_arguments(node: Node) -> NodeList {
    // Parenthesized call arguments (e.g. pipe(x, (Effect.as<...>(v)))) keep the
    // type arguments of the wrapped call.
    let node = skip_parentheses(node);
    if node.is_nil() || node.kind() != SyntaxKind::CallExpression {
        return NodeList::NIL;
    }
    node.type_argument_list()
}

// Go: typeparser/piping_flow.go pipingFlowTypeArguments
pub fn piping_flow_type_arguments(node: Node, callee: Node) -> NodeList {
    let type_arguments = call_type_arguments(node);
    if !type_arguments.is_nil() {
        return type_arguments;
    }
    call_type_arguments(callee)
}

/// Effect patch `003-checker-exports` `Checker.GetTypeArgumentsForResolvedSignature`:
/// the instantiated type arguments for a resolved (non-generic) signature.
/// Returns nil if the signature has no mapper.
// PORT: the Rust checker has no port of this patched export, so its body is
// here.
pub(crate) fn get_type_arguments_for_resolved_signature(
    c: &mut Checker,
    sig: SignatureId,
) -> Vec<TypeId> {
    if sig.is_nil() || sig.mapper().is_nil() {
        return Vec::new();
    }
    let mut type_params = sig.type_parameters();
    let target = sig.target();
    if target.is_some() {
        type_params = target.type_parameters();
    }
    if type_params.is_empty() {
        return Vec::new();
    }
    c.instantiate_types(&type_params, sig.mapper())
}
