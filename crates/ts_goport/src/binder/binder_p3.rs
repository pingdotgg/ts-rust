//! Go `binder/binder.go` lines 1817-2795: the control flow of statements and
//! expressions, the narrowing predicates, declaration helpers and diagnostics.

use super::binder_p1::note_parse_error;
use crate::prelude::*;

// Go: binder/binder.go:1818 isLogicalAssignmentExpression
pub(super) fn is_logical_assignment_expression(node: Node) -> bool {
    is_logical_or_coalescing_assignment_expression(skip_parentheses(node))
}

impl Binder<'_> {
    // Go: binder/binder.go:1822 bindAssignmentTargetFlow
    pub(super) fn bind_assignment_target_flow(&mut self, node: Node) {
        match node.kind() {
            SyntaxKind::ArrayLiteralExpression => {
                for e in node.elements() {
                    if e.kind() == SyntaxKind::SpreadElement {
                        self.bind_assignment_target_flow(e.expression());
                    } else {
                        self.bind_destructuring_target_flow(e);
                    }
                }
            }
            SyntaxKind::ObjectLiteralExpression => {
                for p in node.properties() {
                    match p.kind() {
                        SyntaxKind::PropertyAssignment => {
                            self.bind_destructuring_target_flow(p.initializer());
                        }
                        SyntaxKind::ShorthandPropertyAssignment => {
                            self.bind_assignment_target_flow(p.name());
                        }
                        SyntaxKind::SpreadAssignment => {
                            self.bind_assignment_target_flow(p.expression());
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                if is_narrowable_reference(node) {
                    self.current_flow =
                        self.create_flow_mutation(FlowFlags::ASSIGNMENT, self.current_flow, node);
                }
            }
        }
    }

    // Go: binder/binder.go:1850 bindDestructuringTargetFlow
    pub(super) fn bind_destructuring_target_flow(&mut self, node: Node) {
        if is_binary_expression(node) && node.operator_token().kind() == SyntaxKind::EqualsToken {
            self.bind_assignment_target_flow(node.left());
        } else {
            self.bind_assignment_target_flow(node);
        }
    }

    // Go: binder/binder.go:1858 bindWhileStatement
    pub(super) fn bind_while_statement(&mut self, node: Node) {
        let pre_while_label = self.set_continue_target(node, self.create_loop_label());
        let pre_body_label = self.create_branch_label();
        let post_while_label = self.create_branch_label();
        self.add_antecedent(pre_while_label, self.current_flow);
        self.current_flow = pre_while_label;
        self.bind_condition(node.expression(), pre_body_label, post_while_label);
        self.current_flow = self.finish_flow_label(pre_body_label);
        self.bind_iterative_statement(node.statement(), post_while_label, pre_while_label);
        self.add_antecedent(pre_while_label, self.current_flow);
        self.current_flow = self.finish_flow_label(post_while_label);
    }

    // Go: binder/binder.go:1872 bindDoStatement
    pub(super) fn bind_do_statement(&mut self, node: Node) {
        let pre_do_label = self.create_loop_label();
        let pre_condition_label = self.create_branch_label();
        self.set_continue_target(node, pre_condition_label);
        let post_do_label = self.create_branch_label();
        self.add_antecedent(pre_do_label, self.current_flow);
        self.current_flow = pre_do_label;
        self.bind_iterative_statement(node.statement(), post_do_label, pre_condition_label);
        self.add_antecedent(pre_condition_label, self.current_flow);
        self.current_flow = self.finish_flow_label(pre_condition_label);
        self.bind_condition(node.expression(), pre_do_label, post_do_label);
        self.current_flow = self.finish_flow_label(post_do_label);
    }

    // Go: binder/binder.go:1886 bindForStatement
    pub(super) fn bind_for_statement(&mut self, node: Node) {
        self.bind(node.initializer());
        if self.current_flow == self.unreachable_flow {
            // Unlike while/do, the for-loop initializer is bound inside this function before the loop's
            // flow graph is constructed. If it makes flow unreachable (e.g. a throwing IIFE), addAntecedent
            // will filter out the unreachable entry to preLoopLabel, leaving only the back-edge from the
            // incrementor. This creates a cycle with no exit that crashes isReachableFlowNodeWorker.
            // Bail out early and just bind the remaining children with unreachable flow.
            self.bind(node.condition());
            self.bind(node.statement());
            self.bind(node.incrementor());
            return;
        }
        let pre_loop_label = self.set_continue_target(node, self.create_loop_label());
        let pre_body_label = self.create_branch_label();
        let pre_incrementor_label = self.create_branch_label();
        let post_loop_label = self.create_branch_label();
        self.add_antecedent(pre_loop_label, self.current_flow);
        self.current_flow = pre_loop_label;
        self.bind_condition(node.condition(), pre_body_label, post_loop_label);
        self.current_flow = self.finish_flow_label(pre_body_label);
        self.bind_iterative_statement(node.statement(), post_loop_label, pre_incrementor_label);
        self.add_antecedent(pre_incrementor_label, self.current_flow);
        self.current_flow = self.finish_flow_label(pre_incrementor_label);
        self.bind(node.incrementor());
        self.add_antecedent(pre_loop_label, self.current_flow);
        self.current_flow = self.finish_flow_label(post_loop_label);
    }

    // Go: binder/binder.go:1916 bindForInOrForOfStatement
    pub(super) fn bind_for_in_or_for_of_statement(&mut self, node: Node) {
        self.bind(node.expression());
        if self.current_flow == self.unreachable_flow {
            // Like the for-loop initializer, the for-in/for-of expression is bound before the loop's
            // flow graph is constructed. If it makes flow unreachable (e.g. a throwing IIFE), addAntecedent
            // will filter out the unreachable entry to preLoopLabel, leaving only the back-edge from the
            // loop body. This creates a cycle with no exit that crashes isReachableFlowNodeWorker.
            // Bail out early and just bind the remaining children with unreachable flow.
            self.bind(node.initializer());
            self.bind(node.statement());
            return;
        }
        let pre_loop_label = self.set_continue_target(node, self.create_loop_label());
        let post_loop_label = self.create_branch_label();
        self.add_antecedent(pre_loop_label, self.current_flow);
        self.current_flow = pre_loop_label;
        if node.kind() == SyntaxKind::ForOfStatement {
            self.bind(node.await_modifier());
        }
        self.add_antecedent(post_loop_label, self.current_flow);
        self.bind(node.initializer());
        if node.initializer().kind() != SyntaxKind::VariableDeclarationList {
            self.bind_assignment_target_flow(node.initializer());
        }
        self.bind_iterative_statement(node.statement(), post_loop_label, pre_loop_label);
        self.add_antecedent(pre_loop_label, self.current_flow);
        self.current_flow = self.finish_flow_label(post_loop_label);
    }

    // Go: binder/binder.go:1946 bindIfStatement
    pub(super) fn bind_if_statement(&mut self, node: Node) {
        let then_label = self.create_branch_label();
        let else_label = self.create_branch_label();
        let post_if_label = self.create_branch_label();
        self.bind_condition(node.expression(), then_label, else_label);
        self.current_flow = self.finish_flow_label(then_label);
        self.bind(node.then_statement());
        self.add_antecedent(post_if_label, self.current_flow);
        self.current_flow = self.finish_flow_label(else_label);
        self.bind(node.else_statement());
        self.add_antecedent(post_if_label, self.current_flow);
        self.current_flow = self.finish_flow_label(post_if_label);
    }

    // Go: binder/binder.go:1961 bindReturnStatement
    pub(super) fn bind_return_statement(&mut self, node: Node) {
        self.bind(node.expression());
        if self.current_return_target.is_some() {
            self.add_antecedent(self.current_return_target, self.current_flow);
        }
        self.current_flow = self.unreachable_flow;
        self.has_explicit_return = true;
        self.has_flow_effects = true;
    }

    // Go: binder/binder.go:1971 bindThrowStatement
    pub(super) fn bind_throw_statement(&mut self, node: Node) {
        self.bind(node.expression());
        self.current_flow = self.unreachable_flow;
        self.has_flow_effects = true;
    }

    // Go: binder/binder.go:1977 bindBreakStatement
    pub(super) fn bind_break_statement(&mut self, node: Node) {
        self.bind_break_or_continue_statement(node.label(), self.current_break_target, |label| {
            label.break_target
        });
    }

    // Go: binder/binder.go:1981 bindContinueStatement
    pub(super) fn bind_continue_statement(&mut self, node: Node) {
        self.bind_break_or_continue_statement(
            node.label(),
            self.current_continue_target,
            |label| label.continue_target,
        );
    }

    // Go: binder/binder.go:1985 bindBreakOrContinueStatement
    fn bind_break_or_continue_statement(
        &mut self,
        label: Node,
        current_target: FlowNodeId,
        get_target: fn(&ActiveLabel) -> FlowNodeId,
    ) {
        self.bind(label);
        if label.is_nil() {
            self.bind_break_or_continue_flow(current_target);
        } else if let Some(active_label) = self.find_active_label(label.text_name()) {
            active_label.referenced = true;
            let target = get_target(active_label);
            self.bind_break_or_continue_flow(target);
        }
    }

    // Go: binder/binder.go:1998 findActiveLabel
    fn find_active_label(&mut self, name: Name) -> Option<&mut ActiveLabel> {
        self.active_labels
            .iter_mut()
            .rev()
            .find(|label| label.name == name)
    }

    // Go: binder/binder.go:2007 bindBreakOrContinueFlow
    pub(super) fn bind_break_or_continue_flow(&mut self, flow_label: FlowNodeId) {
        if flow_label.is_some() {
            self.add_antecedent(flow_label, self.current_flow);
            self.current_flow = self.unreachable_flow;
            self.has_flow_effects = true;
        }
    }

    // Go: binder/binder.go:2015 bindTryStatement
    pub(super) fn bind_try_statement(&mut self, node: Node) {
        // We conservatively assume that *any* code in the try block can cause an exception, but we only need
        // to track code that causes mutations (because only mutations widen the possible control flow type of
        // a variable). The exceptionLabel is the target label for control flows that result from exceptions.
        // We add all mutation flow nodes as antecedents of this label such that we can analyze them as possible
        // antecedents of the start of catch or finally blocks. Furthermore, we add the current control flow to
        // represent exceptions that occur before any mutations.
        let finally_block = node.finally_block();
        let catch_clause = node.catch_clause();
        let save_return_target = self.current_return_target;
        let save_exception_target = self.current_exception_target;
        let normal_exit_label = self.create_branch_label();
        let return_label = self.create_branch_label();
        let mut exception_label = self.create_branch_label();
        if finally_block.is_some() {
            self.current_return_target = return_label;
        }
        self.add_antecedent(exception_label, self.current_flow);
        self.current_exception_target = exception_label;
        self.bind(node.try_block());
        self.add_antecedent(normal_exit_label, self.current_flow);
        if catch_clause.is_some() {
            // Start of catch clause is the target of exceptions from try block.
            self.current_flow = self.finish_flow_label(exception_label);
            // The currentExceptionTarget now represents control flows from exceptions in the catch clause.
            // Effectively, in a try-catch-finally, if an exception occurs in the try block, the catch block
            // acts like a second try block.
            exception_label = self.create_branch_label();
            self.add_antecedent(exception_label, self.current_flow);
            self.current_exception_target = exception_label;
            self.bind(catch_clause);
            self.add_antecedent(normal_exit_label, self.current_flow);
        }
        self.current_return_target = save_return_target;
        self.current_exception_target = save_exception_target;
        if finally_block.is_some() {
            // Possible ways control can reach the finally block:
            // 1) Normal completion of try block of a try-finally or try-catch-finally
            // 2) Normal completion of catch block (following exception in try block) of a try-catch-finally
            // 3) Return in try or catch block of a try-finally or try-catch-finally
            // 4) Exception in try block of a try-finally
            // 5) Exception in catch block of a try-catch-finally
            // When analyzing a control flow graph that starts inside a finally block we want to consider all
            // five possibilities above. However, when analyzing a control flow graph that starts outside (past)
            // the finally block, we only want to consider the first two (if we're past a finally block then it
            // must have completed normally). Likewise, when analyzing a control flow graph from return statements
            // in try or catch blocks in an IIFE, we only want to consider the third. To make this possible, we
            // inject a ReduceLabel node into the control flow graph. This node contains an alternate reduced
            // set of antecedents for the pre-finally label. As control flow analysis passes by a ReduceLabel
            // node, the pre-finally label is temporarily switched to the reduced antecedent set.
            let finally_label = self.create_branch_label();
            // PORT: not in Go. A reduce label can change this one (`MetLoops::meets_finally`).
            finally_label.set_flags(finally_label.flags() | FlowFlags::REDUCE_LABEL);
            let normal_exit_antecedents = normal_exit_label.antecedents();
            let exception_antecedents = exception_label.antecedents();
            let return_antecedents = return_label.antecedents();
            // Go: binder/binder.go:527 combineFlowLists
            let all = [
                normal_exit_antecedents,
                exception_antecedents,
                return_antecedents,
            ];
            let all = all.into_iter().flatten();
            finally_label
                .set_antecedents(all.fold(List::NIL, |list, flow| list.push(&self.heap, flow)));
            self.current_flow = finally_label;
            self.bind(finally_block);
            if self.current_flow.flags().intersects(FlowFlags::UNREACHABLE) {
                // If the end of the finally block is unreachable, the end of the entire try statement is unreachable.
                self.current_flow = self.unreachable_flow;
            } else {
                // If we have an IIFE return target and return statements in the try or catch blocks, add a control
                // flow that goes back through the finally block and back through only the return statements.
                if self.current_return_target.is_some() && !return_antecedents.is_empty() {
                    self.add_antecedent(
                        self.current_return_target,
                        self.create_reduce_label(
                            finally_label,
                            return_antecedents,
                            self.current_flow,
                        ),
                    );
                }
                // If we have an outer exception target (i.e. a containing try-finally or try-catch-finally), add a
                // control flow that goes back through the finally block and back through each possible exception source.
                if self.current_exception_target.is_some() && !exception_antecedents.is_empty() {
                    self.add_antecedent(
                        self.current_exception_target,
                        self.create_reduce_label(
                            finally_label,
                            exception_antecedents,
                            self.current_flow,
                        ),
                    );
                }
                // If the end of the finally block is reachable, but the end of the try and catch blocks are not,
                // convert the current flow to unreachable. For example, 'try { return 1; } finally { ... }' should
                // result in an unreachable current control flow.
                if !normal_exit_antecedents.is_empty() {
                    self.current_flow = self.create_reduce_label(
                        finally_label,
                        normal_exit_antecedents,
                        self.current_flow,
                    );
                } else {
                    self.current_flow = self.unreachable_flow;
                }
            }
        } else {
            self.current_flow = self.finish_flow_label(normal_exit_label);
        }
    }

    // Go: binder/binder.go:2096 bindSwitchStatement
    pub(super) fn bind_switch_statement(&mut self, node: Node) {
        let post_switch_label = self.create_branch_label();
        self.bind(node.expression());
        let save_break_target = self.current_break_target;
        let save_pre_switch_case_flow = self.pre_switch_case_flow;
        self.current_break_target = post_switch_label;
        self.pre_switch_case_flow = self.current_flow;
        let case_block = node.case_block();
        self.bind(case_block);
        self.add_antecedent(post_switch_label, self.current_flow);
        let clauses = case_block.clauses().nodes();
        if !clauses
            .iter()
            .any(|c| c.kind() == SyntaxKind::DefaultClause)
        {
            self.add_antecedent(
                post_switch_label,
                self.create_flow_switch_clause(self.pre_switch_case_flow, node, 0, 0),
            );
        }
        self.current_break_target = save_break_target;
        self.pre_switch_case_flow = save_pre_switch_case_flow;
        self.current_flow = self.finish_flow_label(post_switch_label);
    }

    // Go: binder/binder.go:2117 bindCaseBlock
    pub(super) fn bind_case_block(&mut self, node: Node) {
        let switch_statement = node.parent();
        let clauses = node.clauses().nodes();
        let is_narrowing_switch = switch_statement.expression().kind() == SyntaxKind::TrueKeyword
            || is_narrowing_expression(switch_statement.expression());
        let mut fallthrough_flow = self.unreachable_flow;
        let mut i = 0;
        while i < clauses.len() {
            let clause_start = i;
            while clauses.get(i).statements().is_empty() && i + 1 < clauses.len() {
                if fallthrough_flow == self.unreachable_flow {
                    self.current_flow = self.pre_switch_case_flow;
                }
                self.bind(clauses.get(i));
                i += 1;
            }
            let pre_case_label = self.create_branch_label();
            let mut pre_case_flow = self.pre_switch_case_flow;
            if is_narrowing_switch {
                pre_case_flow = self.create_flow_switch_clause(
                    self.pre_switch_case_flow,
                    switch_statement,
                    clause_start as i32,
                    (i + 1) as i32,
                );
            }
            self.add_antecedent(pre_case_label, pre_case_flow);
            self.add_antecedent(pre_case_label, fallthrough_flow);
            self.current_flow = self.finish_flow_label(pre_case_label);
            let clause = clauses.get(i);
            self.bind(clause);
            fallthrough_flow = self.current_flow;
            if !self.current_flow.flags().intersects(FlowFlags::UNREACHABLE)
                && i != clauses.len() - 1
            {
                clause.set_fallthrough_flow_node(self.current_flow);
            }
            i += 1;
        }
    }

    // Go: binder/binder.go:2148 bindCaseOrDefaultClause
    pub(super) fn bind_case_or_default_clause(&mut self, node: Node) {
        if node.expression().is_some() {
            let save_current_flow = self.current_flow;
            self.current_flow = self.pre_switch_case_flow;
            self.bind(node.expression());
            self.current_flow = save_current_flow;
        }
        self.bind_each(node.statements());
    }

    // Go: binder/binder.go:2159 bindExpressionStatement
    pub(super) fn bind_expression_statement(&mut self, node: Node) {
        self.bind(node.expression());
        self.maybe_bind_expression_flow_if_call(node.expression());
    }

    // Go: binder/binder.go:2165 maybeBindExpressionFlowIfCall
    pub(super) fn maybe_bind_expression_flow_if_call(&mut self, node: Node) {
        // A top level or comma expression call expression with a dotted function name and at least one argument
        // is potentially an assertion and is therefore included in the control flow.
        if is_call_expression(node) {
            let expression = node.expression();
            if expression.kind() != SyntaxKind::SuperKeyword && is_dotted_name(expression) {
                self.current_flow = self.create_flow_call(self.current_flow, node);
            }
        }
    }

    // Go: binder/binder.go:2175 bindLabeledStatement
    pub(super) fn bind_labeled_statement(&mut self, node: Node) {
        let label = node.label();
        let post_statement_label = self.create_branch_label();
        self.active_labels.push(ActiveLabel {
            name: label.text_name(),
            break_target: post_statement_label,
            continue_target: FlowNodeId::NIL,
            referenced: false,
        });
        self.bind(label);
        self.bind(node.statement());
        if !self
            .active_labels
            .pop()
            .is_some_and(|label| label.referenced)
        {
            // Mark the label as unused; the checker will decide whether to report it
            add_node_flags(label, NodeFlags::UNREACHABLE);
        }
        self.add_antecedent(post_statement_label, self.current_flow);
        self.current_flow = self.finish_flow_label(post_statement_label);
    }

    // Go: binder/binder.go:2196 bindPrefixUnaryExpressionFlow
    pub(super) fn bind_prefix_unary_expression_flow(&mut self, node: Node) {
        let operator = node.operator();
        if operator == SyntaxKind::ExclamationToken {
            let save_true_target = self.current_true_target;
            self.current_true_target = self.current_false_target;
            self.current_false_target = save_true_target;
            self.bind_each_child(node);
            self.current_false_target = self.current_true_target;
            self.current_true_target = save_true_target;
        } else {
            self.bind_each_child(node);
            if operator == SyntaxKind::PlusPlusToken || operator == SyntaxKind::MinusMinusToken {
                self.bind_assignment_target_flow(node.operand());
            }
        }
    }

    // Go: binder/binder.go:2213 bindPostfixUnaryExpressionFlow
    pub(super) fn bind_postfix_unary_expression_flow(&mut self, node: Node) {
        let operator = node.operator();
        self.bind_each_child(node);
        if operator == SyntaxKind::PlusPlusToken || operator == SyntaxKind::MinusMinusToken {
            self.bind_assignment_target_flow(node.operand());
        }
    }

    // Go: binder/binder.go:2221 bindDestructuringAssignmentFlow
    pub(super) fn bind_destructuring_assignment_flow(&mut self, node: Node) {
        if self.in_assignment_pattern {
            self.in_assignment_pattern = false;
            self.bind(node.operator_token());
            self.bind(node.right());
            self.in_assignment_pattern = true;
            self.bind(node.left());
            self.bind(node.type_());
        } else {
            self.in_assignment_pattern = true;
            self.bind(node.left());
            self.bind(node.type_());
            self.in_assignment_pattern = false;
            self.bind(node.operator_token());
            self.bind(node.right());
        }
        self.bind_assignment_target_flow(node.left());
    }

    // Go: binder/binder.go:2241 bindBinaryExpressionFlow
    // PORT: Go binds the left operand by recursion, 3 to 5 calls for each level
    // of a chain, and a long chain of BinaryExpressions overflows a small stack
    // (wasm, issue #99). Here a BinaryExpression whose left operand is another
    // one waits in `binary_frames`. The steps and their order are those of Go.
    pub(super) fn bind_binary_expression_flow(&mut self, node: Node) {
        let base = self.binary_frames.len();
        let mut frame = self.start_binary_expression(node);
        loop {
            let left = frame.node.left();
            if left.kind() == SyntaxKind::BinaryExpression {
                // Go `bind(left)`. A BinaryExpression is no container.
                note_parse_error(left);
                self.bind_binary_expression(left);
                if self.current_flow != self.unreachable_flow && !is_destructuring_assignment(left)
                {
                    self.binary_frames.push(frame);
                    self.check_depth(self.binary_frames.len());
                    frame = self.start_binary_expression(left);
                    continue;
                }
                self.bind_children(left);
            } else {
                self.bind(left);
            }
            break;
        }
        self.end_binary_expression(&frame);
        while self.binary_frames.len() > base {
            let frame = self.binary_frames.pop().expect("a frame of this call");
            self.end_binary_expression(&frame);
        }
    }

    /// `bind_binary_expression_flow` up to the bind of `left`.
    fn start_binary_expression(&mut self, node: Node) -> BinaryFrame {
        let operator = node.operator_token().kind();
        let mut frame = BinaryFrame {
            node,
            operator,
            logical: None,
        };
        if !is_logical_or_coalescing_binary_operator(operator)
            && !is_logical_or_coalescing_assignment_operator(operator)
        {
            return frame;
        }
        let mut logical = LogicalFrame {
            save_true_target: self.current_true_target,
            save_false_target: self.current_false_target,
            true_target: self.current_true_target,
            false_target: self.current_false_target,
            pre_right_label: FlowNodeId::NIL,
            nullish: None,
            top_level: None,
        };
        if is_top_level_logical_expression(node) {
            let post_expression_label = self.create_branch_label();
            logical.true_target = post_expression_label;
            logical.false_target = post_expression_label;
            logical.top_level = Some((self.current_flow, self.has_flow_effects));
            self.has_flow_effects = false;
        }
        logical.pre_right_label = self.create_branch_label();
        if matches!(
            operator,
            SyntaxKind::QuestionQuestionToken | SyntaxKind::QuestionQuestionEqualsToken
        ) {
            self.start_nullish_coalescing_left(node, &mut logical);
        }
        (self.current_true_target, self.current_false_target) = logical.left_targets(operator);
        frame.logical = Some(logical);
        frame
    }

    // Go: binder/binder.go:2335 bindNullishCoalescingLeft
    // A left operand of ?? or ??= that is falsy but not nullish makes the whole expression falsy without
    // evaluating the right operand, so we add a path from such a left operand to the false target.
    /// The part before the bind of `left`. `end_logical_like_expression` has
    /// the other one.
    fn start_nullish_coalescing_left(&mut self, node: Node, logical: &mut LogicalFrame) {
        let parent = walk_up_parenthesized_expressions(node.parent());
        let falsy_target =
            if is_optional_chain_root(parent) && skip_parentheses(parent.expression()) == node {
                // In (a ?? b)?.c, a falsy, non-nullish a continues the chain
                logical.true_target
            } else if logical.false_target == self.current_nullish_target {
                // In (a ?? b) ?? c, a falsy, non-nullish a makes the left operand of the outer ?? falsy and non-nullish
                self.current_falsy_target
            } else {
                logical.false_target
            };
        logical.nullish = Some(NullishFrame {
            save_nullish_target: self.current_nullish_target,
            save_falsy_target: self.current_falsy_target,
            falsy_target,
        });
        self.current_nullish_target = logical.pre_right_label;
        self.current_falsy_target = falsy_target;
    }

    /// `bind_binary_expression_flow` from the end of the bind of `left` on.
    fn end_binary_expression(&mut self, frame: &BinaryFrame) {
        let BinaryFrame { node, operator, .. } = *frame;
        let (left, right) = (node.left(), node.right());
        if let Some(logical) = &frame.logical {
            self.end_logical_like_expression(node, operator, logical);
            return;
        }
        self.bind(node.type_());
        if operator == SyntaxKind::CommaToken {
            self.maybe_bind_expression_flow_if_call(left);
        }
        self.bind(node.operator_token());
        self.bind(right);
        if operator == SyntaxKind::CommaToken {
            self.maybe_bind_expression_flow_if_call(right);
        }
        if is_assignment_operator(operator) && !is_assignment_target(node) {
            self.bind_assignment_target_flow(left);
            if operator == SyntaxKind::EqualsToken
                && left.kind() == SyntaxKind::ElementAccessExpression
                && is_narrowable_operand(left.expression())
            {
                self.current_flow =
                    self.create_flow_mutation(FlowFlags::ARRAY_MUTATION, self.current_flow, node);
            }
        }
    }

    // Go: binder/binder.go:2311 bindLogicalLikeExpression
    /// The part after the bind of `left`, and the end of Go
    /// `bindBinaryExpressionFlow` for a top-level logical expression.
    fn end_logical_like_expression(
        &mut self,
        node: Node,
        operator: SyntaxKind,
        logical: &LogicalFrame,
    ) {
        let LogicalFrame {
            true_target,
            false_target,
            ..
        } = *logical;
        self.current_true_target = logical.save_true_target;
        self.current_false_target = logical.save_false_target;
        let (left_true_target, left_false_target) = logical.left_targets(operator);
        let left = node.left();
        self.bind_condition_flows(left, left_true_target, left_false_target);
        // PORT: Go calls `finishFlowLabel` a second time for a logical left
        // operand of ??. Here a call can give the label back.
        let pre_right_flow = self.finish_flow_label(logical.pre_right_label);
        if let Some(nullish) = &logical.nullish {
            self.current_nullish_target = nullish.save_nullish_target;
            self.current_falsy_target = nullish.save_falsy_target;
            let falsy_target = nullish.falsy_target;
            if is_logical_assignment_expression(left) || is_logical_expression(left) {
                // Conservatively assume that any falsy outcome of a logical left operand may be non-nullish
                self.add_antecedent(falsy_target, pre_right_flow);
            } else if falsy_target != true_target {
                // When the targets are the same, the true condition of a non-nullish left operand already applies
                self.add_antecedent(
                    falsy_target,
                    self.create_flow_condition(
                        FlowFlags::FALSE_CONDITION | FlowFlags::NON_NULLISH,
                        self.current_flow,
                        left,
                    ),
                );
            }
        }
        self.current_flow = pre_right_flow;
        self.bind(node.operator_token());
        if is_logical_or_coalescing_assignment_operator(operator) {
            self.do_with_conditional_branches(Self::bind, node.right(), true_target, false_target);
            self.bind_assignment_target_flow(left);
            self.add_condition_antecedents(node, true_target, false_target);
        } else {
            self.bind_condition(node.right(), true_target, false_target);
        }
        if let Some((save_current_flow, save_has_flow_effects)) = logical.top_level {
            self.current_flow = if self.has_flow_effects {
                self.finish_flow_label(true_target)
            } else {
                save_current_flow
            };
            self.has_flow_effects |= save_has_flow_effects;
        }
    }

    /// The two calls after the bind of a condition: `node` is true, `node` is
    /// false.
    pub(super) fn add_condition_antecedents(
        &self,
        node: Node,
        true_target: FlowNodeId,
        false_target: FlowNodeId,
    ) {
        self.add_antecedent(
            true_target,
            self.create_flow_condition(FlowFlags::TRUE_CONDITION, self.current_flow, node),
        );
        self.add_antecedent(
            false_target,
            self.create_flow_condition(FlowFlags::FALSE_CONDITION, self.current_flow, node),
        );
    }

    // Go: binder/binder.go:2303 bindDeleteExpressionFlow
    pub(super) fn bind_delete_expression_flow(&mut self, node: Node) {
        self.bind_each_child(node);
        if node.expression().kind() == SyntaxKind::PropertyAccessExpression {
            self.bind_assignment_target_flow(node.expression());
        }
    }

    // Go: binder/binder.go:2311 bindConditionalExpressionFlow
    pub(super) fn bind_conditional_expression_flow(&mut self, node: Node) {
        let true_label = self.create_branch_label();
        let false_label = self.create_branch_label();
        let post_expression_label = self.create_branch_label();
        let save_current_flow = self.current_flow;
        let save_has_flow_effects = self.has_flow_effects;
        self.has_flow_effects = false;
        self.bind_condition(node.condition(), true_label, false_label);
        self.current_flow = self.finish_flow_label(true_label);
        self.bind(node.question_token());
        self.bind(node.when_true());
        self.add_antecedent(post_expression_label, self.current_flow);
        self.current_flow = self.finish_flow_label(false_label);
        self.bind(node.colon_token());
        self.bind(node.when_false());
        self.add_antecedent(post_expression_label, self.current_flow);
        if self.has_flow_effects {
            self.current_flow = self.finish_flow_label(post_expression_label);
        } else {
            self.current_flow = save_current_flow;
        }
        self.has_flow_effects |= save_has_flow_effects;
    }

    // Go: binder/binder.go:2336 bindVariableDeclarationFlow
    pub(super) fn bind_variable_declaration_flow(&mut self, node: Node) {
        self.bind_each_child(node);
        if node.initializer().is_some() || is_for_in_or_of_statement(node.parent().parent()) {
            self.bind_initialized_variable_flow(node);
        }
    }

    // Go: binder/binder.go:2343 bindInitializedVariableFlow
    pub(super) fn bind_initialized_variable_flow(&mut self, node: Node) {
        let name = node.name();
        if name.is_some() && is_binding_pattern(name) {
            for child in name.elements() {
                self.bind_initialized_variable_flow(child);
            }
        } else {
            self.current_flow =
                self.create_flow_mutation(FlowFlags::ASSIGNMENT, self.current_flow, node);
        }
    }

    // Go: binder/binder.go:2360 bindAccessExpressionFlow
    pub(super) fn bind_access_expression_flow(&mut self, node: Node) {
        if is_optional_chain(node) {
            self.bind_optional_chain_flow(node);
        } else {
            self.bind_each_child(node);
        }
    }

    // Go: binder/binder.go:2368 bindOptionalChainFlow
    pub(super) fn bind_optional_chain_flow(&mut self, node: Node) {
        if is_top_level_logical_expression(node) {
            let post_expression_label = self.create_branch_label();
            let save_current_flow = self.current_flow;
            let save_has_flow_effects = self.has_flow_effects;
            self.bind_optional_chain(node, post_expression_label, post_expression_label);
            if self.has_flow_effects {
                self.current_flow = self.finish_flow_label(post_expression_label);
            } else {
                self.current_flow = save_current_flow;
            }
            self.has_flow_effects |= save_has_flow_effects;
        } else {
            self.bind_optional_chain(node, self.current_true_target, self.current_false_target);
        }
    }

    // Go: binder/binder.go:2385 bindOptionalChain
    pub(super) fn bind_optional_chain(
        &mut self,
        node: Node,
        true_target: FlowNodeId,
        false_target: FlowNodeId,
    ) {
        // For an optional chain, we emulate the behavior of a logical expression:
        //
        // a?.b         -> a && a.b
        // a?.b.c       -> a && a.b.c
        // a?.b?.c      -> a && a.b && a.b.c
        // a?.[x = 1]   -> a && a[x = 1]
        //
        // To do this we descend through the chain until we reach the root of a chain (the expression with a `?.`)
        // and build it's CFA graph as if it were the first condition (`a && ...`). Then we bind the rest
        // of the node as part of the "true" branch, and continue to do so as we ascend back up to the outermost
        // chain node. We then treat the entire node as the right side of the expression.
        if is_optional_chain_root(node) {
            let pre_chain_label = self.create_branch_label();
            self.bind_optional_expression(node.expression(), pre_chain_label, false_target);
            self.current_flow = self.finish_flow_label(pre_chain_label);
        } else {
            self.bind_optional_expression(node.expression(), true_target, false_target);
        }
        self.do_with_conditional_branches(
            Self::bind_optional_chain_rest,
            node,
            true_target,
            false_target,
        );
        if is_outermost_optional_chain(node) {
            self.add_condition_antecedents(node, true_target, false_target);
        }
    }

    // Go: binder/binder.go:2412 bindOptionalExpression
    pub(super) fn bind_optional_expression(
        &mut self,
        node: Node,
        true_target: FlowNodeId,
        false_target: FlowNodeId,
    ) {
        self.do_with_conditional_branches(Self::bind, node, true_target, false_target);
        if !is_optional_chain(node) || is_outermost_optional_chain(node) {
            self.add_condition_antecedents(node, true_target, false_target);
        }
    }

    // Go: binder/binder.go:2420 bindOptionalChainRest
    pub(super) fn bind_optional_chain_rest(&mut self, node: Node) {
        match node.kind() {
            SyntaxKind::PropertyAccessExpression => {
                self.bind(node.question_dot_token());
                self.bind(node.name());
            }
            SyntaxKind::ElementAccessExpression => {
                self.bind(node.question_dot_token());
                self.bind(node.argument_expression());
            }
            SyntaxKind::CallExpression => {
                self.bind(node.question_dot_token());
                self.bind_node_list(node.type_argument_list());
                self.bind_each(node.arguments());
            }
            _ => {}
        }
    }

    // Go: binder/binder.go:2436 bindCallExpressionFlow
    pub(super) fn bind_call_expression_flow(&mut self, node: Node) {
        let call_expression = node.expression();
        if is_optional_chain(node) {
            self.bind_optional_chain_flow(node);
        } else {
            // If the target of the call expression is a function expression or arrow function we have
            // an immediately invoked function expression (IIFE). Initialize the flowNode property to
            // the current control flow (which includes evaluation of the IIFE arguments).
            let expr = skip_parentheses(call_expression);
            if expr.kind() == SyntaxKind::FunctionExpression
                || expr.kind() == SyntaxKind::ArrowFunction
            {
                self.bind_node_list(node.type_argument_list());
                self.bind_each(node.arguments());
                self.bind(call_expression);
            } else {
                self.bind_each_child(node);
                if call_expression.kind() == SyntaxKind::SuperKeyword {
                    self.current_flow = self.create_flow_call(self.current_flow, node);
                }
            }
        }
        if is_property_access_expression(call_expression) {
            let name = call_expression.name();
            // The name is the cheap test, so it is first.
            if is_identifier(name)
                && is_push_or_unshift_identifier(name)
                && is_narrowable_operand(call_expression.expression())
            {
                self.current_flow =
                    self.create_flow_mutation(FlowFlags::ARRAY_MUTATION, self.current_flow, node);
            }
        }
    }

    // Go: binder/binder.go:2464 bindNonNullExpressionFlow
    pub(super) fn bind_non_null_expression_flow(&mut self, node: Node) {
        if is_optional_chain(node) {
            self.bind_optional_chain_flow(node);
        } else {
            self.bind_each_child(node);
        }
    }

    // Go: binder/binder.go:2472 bindBindingElementFlow
    pub(super) fn bind_binding_element_flow(&mut self, node: Node) {
        // When evaluating a binding pattern, the initializer is evaluated before the binding pattern, per:
        // - https://tc39.es/ecma262/#sec-destructuring-binding-patterns-runtime-semantics-iteratorbindinginitialization
        //   - `BindingElement: BindingPattern Initializer?`
        // - https://tc39.es/ecma262/#sec-runtime-semantics-keyedbindinginitialization
        //   - `BindingElement: BindingPattern Initializer?`
        self.bind(node.dot_dot_dot_token());
        self.bind(node.property_name());
        self.bind_initializer(node.initializer());
        self.bind(node.name());
    }

    // Go: binder/binder.go:2485 bindParameterFlow
    pub(super) fn bind_parameter_flow(&mut self, node: Node) {
        self.bind_modifiers(node.modifiers());
        self.bind(node.dot_dot_dot_token());
        self.bind(node.question_token());
        self.bind(node.type_());
        self.bind_initializer(node.initializer());
        self.bind(node.name());
    }

    // Go: binder/binder.go:2496 bindInitializer
    // a BindingElement/Parameter does not have side effects if initializers are not evaluated and used. (see GH#49759)
    pub(super) fn bind_initializer(&mut self, node: Node) {
        if node.is_nil() {
            return;
        }
        let entry_flow = self.current_flow;
        self.bind(node);
        if entry_flow == self.unreachable_flow || entry_flow == self.current_flow {
            return;
        }
        let exit_flow = self.create_branch_label();
        self.add_antecedent(exit_flow, entry_flow);
        self.add_antecedent(exit_flow, self.current_flow);
        self.current_flow = self.finish_flow_label(exit_flow);
    }
}

/// A BinaryExpression while the binder binds its left operand
/// (`bind_binary_expression_flow`).
pub(super) struct BinaryFrame {
    node: Node,
    operator: SyntaxKind,
    logical: Option<LogicalFrame>,
}

/// The state of Go `bindLogicalLikeExpression`.
struct LogicalFrame {
    save_true_target: FlowNodeId,
    save_false_target: FlowNodeId,
    /// The current targets, or two times the `postExpressionLabel` of a
    /// top-level logical expression.
    true_target: FlowNodeId,
    false_target: FlowNodeId,
    pre_right_label: FlowNodeId,
    /// Of a ?? or ??=.
    nullish: Option<NullishFrame>,
    /// `saveCurrentFlow` and `saveHasFlowEffects` of a top-level logical
    /// expression.
    top_level: Option<(FlowNodeId, bool)>,
}

/// The state of Go `bindNullishCoalescingLeft`.
struct NullishFrame {
    save_nullish_target: FlowNodeId,
    save_falsy_target: FlowNodeId,
    falsy_target: FlowNodeId,
}

impl LogicalFrame {
    /// The targets of the bind of the left operand.
    fn left_targets(&self, operator: SyntaxKind) -> (FlowNodeId, FlowNodeId) {
        match operator {
            SyntaxKind::AmpersandAmpersandToken | SyntaxKind::AmpersandAmpersandEqualsToken => {
                (self.pre_right_label, self.false_target)
            }
            _ => (self.true_target, self.pre_right_label),
        }
    }
}

// Go: binder/binder.go:2531 isGeneratorFunctionExpression
pub(super) fn is_generator_function_expression(node: Node) -> bool {
    is_function_expression(node) && node.asterisk_token().is_some()
}

impl Binder<'_> {
    // Go: binder/binder.go:2535 addToContainerChain
    pub(super) fn add_to_container_chain(&mut self, next: Node) {
        if self.last_container.is_some() {
            self.last_container.set_next_container(next);
        }
        self.last_container = next;
    }

    // Go: binder/binder.go:2542 addDeclarationToSymbol
    pub(super) fn add_declaration_to_symbol(
        &mut self,
        symbol: SymbolId,
        node: Node,
        symbol_flags: SymbolFlags,
    ) {
        symbol.add_flags(symbol_flags);
        node.set_symbol(symbol);
        let declarations = symbol.declarations();
        if !declarations.contains(&node) {
            // PERF: the checker asks for the modifiers and the deprecation of each property that is
            // used. These bits answer it without a read of the declarations.
            // The `prototype` of a class has no declaration, so another one cannot speak for it.
            let mut plain =
                if declarations.is_empty() && !symbol.flags().intersects(SymbolFlags::PROTOTYPE) {
                    CheckFlags::PLAIN_DECLARATIONS
                } else {
                    symbol.check_flags()
                };
            // Only a variable has combined flags of other nodes.
            let (modifiers, flags) = if matches!(
                node.kind(),
                SyntaxKind::VariableDeclaration | SyntaxKind::BindingElement
            ) {
                (
                    get_combined_modifier_flags(node),
                    get_combined_node_flags(node),
                )
            } else {
                (node.modifier_flags(), node.flags())
            };
            if !modifiers.is_empty()
                || symbol_flags.intersects(SymbolFlags::CLASS_MEMBER)
                    && is_private_identifier(node.name())
            {
                plain = plain.without(CheckFlags::NO_MODIFIERS);
            }
            if flags.intersects(NodeFlags::POSSIBLY_CONTAINS_DEPRECATED_TAG) {
                plain = plain.without(CheckFlags::NO_DEPRECATION);
            }
            symbol.set_check_flags(plain);
            symbol.set_declarations(declarations.push(&self.heap, node));
        }
        // On merge of const enum module with class or function, reset const enum only flag (namespaces will already recalculate)
        let flags = symbol.flags();
        if flags.intersects(SymbolFlags::CONST_ENUM_ONLY_MODULE)
            && flags
                .intersects(SymbolFlags::FUNCTION | SymbolFlags::CLASS | SymbolFlags::REGULAR_ENUM)
        {
            symbol.set_flags(flags.without(SymbolFlags::CONST_ENUM_ONLY_MODULE));
            self.not_const_enum_only_modules.insert(symbol);
        }
        if symbol_flags.intersects(SymbolFlags::VALUE) {
            set_value_declaration(&self.heap, symbol, node);
        }
    }
}

// Go: binder/binder.go:2560 SetValueDeclaration
pub fn set_value_declaration(heap: &Bump, symbol: SymbolId, node: Node) {
    let value_declaration = symbol.value_declaration();
    if value_declaration.is_nil()
        || is_assignment_declaration(value_declaration) && !is_assignment_declaration(node)
        || value_declaration.kind() != node.kind()
            && is_effective_module_declaration(value_declaration)
    {
        // Non-assignment declarations take precedence over assignment declarations and
        // non-namespace declarations take precedence over namespace declarations.
        symbol.set_value_declaration(heap, node);
    }
}

// Go: binder/binder.go:2580 GetContainerFlags
// PERF: the binder asks for each inner node, so the kinds have a table.
pub fn get_container_flags(node: Node) -> ContainerFlags {
    static FLAGS: [u16; 512] = {
        let mut flags = [0; 512];
        let mut kind = 0;
        while kind < flags.len() {
            flags[kind] = container_flags_of_kind(SyntaxKind(kind as u16)).0 as u16;
            kind += 1;
        }
        flags
    };
    let kind = node.kind();
    let flags = ContainerFlags(i32::from(FLAGS[usize::from(kind.0) % FLAGS.len()]));
    if !flags.intersects(
        ContainerFlags::IS_CONTROL_FLOW_CONTAINER | ContainerFlags::IS_BLOCK_SCOPED_CONTAINER,
    ) {
        return flags;
    }
    match kind {
        SyntaxKind::GetAccessor | SyntaxKind::SetAccessor | SyntaxKind::MethodDeclaration
            if is_object_literal_or_class_expression_method_or_accessor(node) =>
        {
            flags | ContainerFlags::IS_OBJECT_LITERAL_OR_CLASS_EXPRESSION_METHOD_OR_ACCESSOR
        }
        SyntaxKind::PropertyDeclaration if node.initializer().is_nil() => ContainerFlags::NONE,
        SyntaxKind::Block
            if is_function_like(node.parent())
                || is_class_static_block_declaration(node.parent()) =>
        {
            ContainerFlags::NONE
        }
        _ => flags,
    }
}

/// `get_container_flags` without the tests of the node.
const fn container_flags_of_kind(kind: SyntaxKind) -> ContainerFlags {
    use ContainerFlags as C;
    match kind {
        SyntaxKind::ClassExpression
        | SyntaxKind::ClassDeclaration
        | SyntaxKind::EnumDeclaration
        | SyntaxKind::ObjectLiteralExpression
        | SyntaxKind::TypeLiteral
        | SyntaxKind::JsxAttributes => C::IS_CONTAINER,
        SyntaxKind::InterfaceDeclaration => C::IS_CONTAINER.union(C::IS_INTERFACE),
        SyntaxKind::ModuleDeclaration
        | SyntaxKind::TypeAliasDeclaration
        | SyntaxKind::JsTypeAliasDeclaration
        | SyntaxKind::MappedType
        | SyntaxKind::IndexSignature => C::IS_CONTAINER.union(C::HAS_LOCALS),
        SyntaxKind::SourceFile => C::IS_CONTAINER
            .union(C::IS_CONTROL_FLOW_CONTAINER)
            .union(C::HAS_LOCALS),
        SyntaxKind::GetAccessor
        | SyntaxKind::SetAccessor
        | SyntaxKind::MethodDeclaration
        | SyntaxKind::Constructor
        | SyntaxKind::FunctionDeclaration
        | SyntaxKind::ClassStaticBlockDeclaration => C::IS_CONTAINER
            .union(C::IS_CONTROL_FLOW_CONTAINER)
            .union(C::HAS_LOCALS)
            .union(C::IS_FUNCTION_LIKE)
            .union(C::IS_THIS_CONTAINER),
        SyntaxKind::MethodSignature
        | SyntaxKind::CallSignature
        | SyntaxKind::FunctionType
        | SyntaxKind::ConstructSignature
        | SyntaxKind::ConstructorType => C::IS_CONTAINER
            .union(C::IS_CONTROL_FLOW_CONTAINER)
            .union(C::HAS_LOCALS)
            .union(C::IS_FUNCTION_LIKE)
            .union(C::PROPAGATES_THIS_KEYWORD),
        SyntaxKind::FunctionExpression => C::IS_CONTAINER
            .union(C::IS_CONTROL_FLOW_CONTAINER)
            .union(C::HAS_LOCALS)
            .union(C::IS_FUNCTION_LIKE)
            .union(C::IS_FUNCTION_EXPRESSION)
            .union(C::IS_THIS_CONTAINER),
        SyntaxKind::ArrowFunction => C::IS_CONTAINER
            .union(C::IS_CONTROL_FLOW_CONTAINER)
            .union(C::HAS_LOCALS)
            .union(C::IS_FUNCTION_LIKE)
            .union(C::IS_FUNCTION_EXPRESSION)
            .union(C::PROPAGATES_THIS_KEYWORD),
        SyntaxKind::ModuleBlock => C::IS_CONTROL_FLOW_CONTAINER,
        SyntaxKind::PropertyDeclaration => C::IS_CONTROL_FLOW_CONTAINER.union(C::IS_THIS_CONTAINER),
        SyntaxKind::CatchClause
        | SyntaxKind::ForStatement
        | SyntaxKind::ForInStatement
        | SyntaxKind::ForOfStatement
        | SyntaxKind::CaseBlock
        | SyntaxKind::Block => C::IS_BLOCK_SCOPED_CONTAINER.union(C::HAS_LOCALS),
        _ => C::NONE,
    }
}

// Go: binder/binder.go:2624 isNarrowingExpression
pub(super) fn is_narrowing_expression(expr: Node) -> bool {
    match expr.kind() {
        SyntaxKind::Identifier | SyntaxKind::ThisKeyword => true,
        SyntaxKind::PropertyAccessExpression | SyntaxKind::ElementAccessExpression => {
            contains_narrowable_reference(expr)
        }
        SyntaxKind::CallExpression => has_narrowable_argument(expr),
        SyntaxKind::ParenthesizedExpression
        | SyntaxKind::NonNullExpression
        | SyntaxKind::TypeOfExpression => is_narrowing_expression(expr.expression()),
        SyntaxKind::BinaryExpression => is_narrowing_binary_expression(expr),
        SyntaxKind::PrefixUnaryExpression => {
            expr.operator() == SyntaxKind::ExclamationToken
                && is_narrowing_expression(expr.operand())
        }
        _ => false,
    }
}

// Go: binder/binder.go:2642 containsNarrowableReference
fn contains_narrowable_reference(expr: Node) -> bool {
    if is_narrowable_reference(expr) {
        return true;
    }
    if expr.flags().intersects(NodeFlags::OPTIONAL_CHAIN) {
        match expr.kind() {
            SyntaxKind::PropertyAccessExpression
            | SyntaxKind::ElementAccessExpression
            | SyntaxKind::CallExpression
            | SyntaxKind::NonNullExpression => {
                return contains_narrowable_reference(expr.expression());
            }
            _ => {}
        }
    }
    false
}

/// `is_narrowable_reference` of an access expression whose parent is bound.
// PERF: `a.b` has the answer of `a.b.c`, which has a flow node when it is one.
pub(super) fn is_narrowable_access(node: Node) -> bool {
    let parent = node.parent();
    if is_property_access_expression(parent) && parent.expression() == node {
        parent.flow_node().is_some()
    } else {
        is_narrowable_reference(node)
    }
}

// Go: binder/binder.go:2655 isNarrowableReference
pub(super) fn is_narrowable_reference(node: Node) -> bool {
    match node.kind() {
        SyntaxKind::Identifier
        | SyntaxKind::ThisKeyword
        | SyntaxKind::SuperKeyword
        | SyntaxKind::MetaProperty => true,
        SyntaxKind::PropertyAccessExpression
        | SyntaxKind::ParenthesizedExpression
        | SyntaxKind::NonNullExpression => is_narrowable_reference(node.expression()),
        SyntaxKind::ElementAccessExpression => {
            is_string_or_numeric_literal_like(node.argument_expression())
                || is_entity_name_expression(node.argument_expression())
                    && is_narrowable_reference(node.expression())
        }
        SyntaxKind::BinaryExpression => {
            let operator = node.operator_token().kind();
            operator == SyntaxKind::CommaToken && is_narrowable_reference(node.right())
                || is_assignment_operator(operator) && is_left_hand_side_expression(node.left())
        }
        _ => false,
    }
}

// Go: binder/binder.go:2673 hasNarrowableArgument
fn has_narrowable_argument(expr: Node) -> bool {
    expr.arguments().iter().any(contains_narrowable_reference)
        || is_property_access_expression(expr.expression())
            && contains_narrowable_reference(expr.expression().expression())
}

// Go: binder/binder.go:2688 isNarrowingBinaryExpression
fn is_narrowing_binary_expression(expr: Node) -> bool {
    match expr.operator_token().kind() {
        SyntaxKind::EqualsToken
        | SyntaxKind::BarBarEqualsToken
        | SyntaxKind::AmpersandAmpersandEqualsToken
        | SyntaxKind::QuestionQuestionEqualsToken => contains_narrowable_reference(expr.left()),
        SyntaxKind::EqualsEqualsToken
        | SyntaxKind::ExclamationEqualsToken
        | SyntaxKind::EqualsEqualsEqualsToken
        | SyntaxKind::ExclamationEqualsEqualsToken => {
            let left = skip_parentheses(expr.left());
            let right = skip_parentheses(expr.right());
            is_narrowable_operand(left)
                || is_narrowable_operand(right)
                || is_narrowing_type_of_operands(right, left)
                || is_narrowing_type_of_operands(left, right)
                || (is_boolean_literal(right) && is_narrowing_expression(left)
                    || is_boolean_literal(left) && is_narrowing_expression(right))
        }
        SyntaxKind::InstanceOfKeyword => is_narrowable_operand(expr.left()),
        SyntaxKind::InKeyword | SyntaxKind::CommaToken => is_narrowing_expression(expr.right()),
        _ => false,
    }
}

// Go: binder/binder.go:2708 isNarrowableOperand
fn is_narrowable_operand(expr: Node) -> bool {
    match expr.kind() {
        SyntaxKind::ParenthesizedExpression => return is_narrowable_operand(expr.expression()),
        SyntaxKind::BinaryExpression => match expr.operator_token().kind() {
            SyntaxKind::EqualsToken => return is_narrowable_operand(expr.left()),
            SyntaxKind::CommaToken => return is_narrowable_operand(expr.right()),
            _ => {}
        },
        _ => {}
    }
    contains_narrowable_reference(expr)
}

// Go: binder/binder.go:2724 isNarrowingTypeOfOperands
fn is_narrowing_type_of_operands(expr1: Node, expr2: Node) -> bool {
    is_type_of_expression(expr1)
        && is_narrowable_operand(expr1.expression())
        && is_string_literal_like(expr2)
}

impl Binder<'_> {
    // Go: binder/binder.go:2728 errorOnNode
    pub(super) fn error_on_node(
        &mut self,
        node: Node,
        message: &'static crate::diagnostics::Message,
        args: Vec<String>,
    ) {
        self.add_diagnostic(self.create_diagnostic_for_node(node, message, args));
    }

    // Go: binder/binder.go:2732 errorOnFirstToken
    pub(super) fn error_on_first_token(
        &mut self,
        node: Node,
        message: &'static crate::diagnostics::Message,
        args: Vec<String>,
    ) {
        let span = get_range_of_token_at_position(self.file, node.pos());
        self.add_diagnostic(new_diagnostic(self.file, span, message, args));
    }

    // Go: binder/binder.go:2740 createDiagnosticForNode
    // Inside the binder, we may create a diagnostic for an as-yet unbound node (with potentially no parent pointers, implying no accessible source file)
    // If so, the node _must_ be in the current file (as that's the only way anything could have traversed to it to yield it as the error node)
    // This version of `createDiagnosticForNode` uses the binder's context to account for this, and always yields correct diagnostics even in these situations.
    pub(super) fn create_diagnostic_for_node(
        &self,
        node: Node,
        message: &'static crate::diagnostics::Message,
        args: Vec<String>,
    ) -> Diagnostic {
        new_diagnostic(
            self.file,
            get_error_range_for_node(self.file, node),
            message,
            args,
        )
    }

    // Go: binder/binder.go:2744 addDiagnostic
    pub(super) fn add_diagnostic(&mut self, diagnostic: Diagnostic) {
        self.file_bind.bind_diagnostics.push(diagnostic);
    }
}

// Go: binder/binder.go:2756 getOptionalSymbolFlagForNode
pub(super) fn get_optional_symbol_flag_for_node(node: Node) -> SymbolFlags {
    if node.postfix_token().kind() == SyntaxKind::QuestionToken {
        SymbolFlags::OPTIONAL
    } else {
        SymbolFlags::NONE
    }
}

// Go: binder/binder.go:2777 isStatementCondition
fn is_statement_condition(node: Node) -> bool {
    let parent = node.parent();
    match parent.kind() {
        SyntaxKind::IfStatement | SyntaxKind::WhileStatement | SyntaxKind::DoStatement => {
            parent.expression() == node
        }
        SyntaxKind::ForStatement | SyntaxKind::ConditionalExpression => parent.condition() == node,
        _ => false,
    }
}

// Go: binder/binder.go:2789 isTopLevelLogicalExpression
fn is_top_level_logical_expression(mut node: Node) -> bool {
    while is_parenthesized_expression(node.parent())
        || is_prefix_unary_expression(node.parent())
            && node.parent().operator() == SyntaxKind::ExclamationToken
    {
        node = node.parent();
    }
    !is_statement_condition(node)
        && !is_logical_expression(node.parent())
        && !(is_optional_chain(node.parent()) && node.parent().expression() == node)
}

// Go: binder/binder.go:2796 isAssignmentDeclaration
pub fn is_assignment_declaration(decl: Node) -> bool {
    is_binary_expression(decl)
        || is_access_expression(decl)
        || is_identifier(decl)
        || is_call_expression(decl)
}

// Go: binder/binder.go:2800 isEffectiveModuleDeclaration
fn is_effective_module_declaration(node: Node) -> bool {
    is_module_declaration(node) || is_identifier(node)
}
