//! The walk over a file: it calls the typed rules.
//!
//! - First the `start` of each rule that has one, in the order of the request.
//! - Then one walk over the tree, each node before its children. At a node, each
//!   rule with this kind in its `kinds` gets a call of its `check`, in the order of
//!   the request. The source file itself gets no call.
//! - An array or object literal that is a pattern (the left side of an `=`, or what
//!   a `for..in` or `for..of` assigns to, at each depth) gets no call: it is no
//!   value. A pair of parentheses ends a pattern. A rule does not have to test it.
//! - In a JavaScript file the walk also has the nodes that the parser makes from
//!   JSDoc. But an `=` gives only its left side, its operator and its right side.
//!
//! The findings are in the order of the calls. Oxlint does not need an order, but a
//! byte compare with `tsgolint` does.

use crate::lint::context::LintContext;
use crate::lint::frames::Finding;
use crate::lint::rules::TypedRule;
use crate::prelude::SyntaxKind as K;
use crate::prelude::*;

/// The typed rules of a file, in the order of the request.
pub struct RuleSet {
    rules: Vec<&'static TypedRule>,
    /// For each kind of a node: a bit for each of `rules` that wants it.
    wanted: [u8; SyntaxKind::COUNT],
}

impl RuleSet {
    /// A rule that comes two times counts once.
    #[must_use]
    pub fn new(requested: &[&'static TypedRule]) -> Self {
        let mut rules: Vec<&'static TypedRule> = Vec::new();
        for &rule in requested {
            if !rules.iter().any(|other| other.name == rule.name) {
                rules.push(rule);
            }
        }
        assert!(rules.len() <= 8, "a bit of `wanted` for each rule");
        let mut wanted = [0; SyntaxKind::COUNT];
        for (i, rule) in rules.iter().enumerate() {
            for &kind in rule.kinds {
                wanted[usize::from(kind.0)] |= 1 << i;
            }
        }
        RuleSet { rules, wanted }
    }

    /// What the rules find in `file`. The caller runs it in a statement
    /// (`Checker::run_statement`).
    pub fn run(&self, checker: &mut Checker, file: Node) -> Vec<Finding> {
        if self.rules.is_empty() {
            return Vec::new();
        }
        let mut ctx = LintContext::new(checker, file);
        for rule in &self.rules {
            if let Some(start) = rule.start {
                ctx.rule = rule.name;
                start(&mut ctx);
            }
        }
        file.for_each_child(|child| {
            self.visit(&mut ctx, child, false);
            false
        });
        ctx.found
    }

    fn visit(&self, ctx: &mut LintContext<'_>, node: Node, is_pattern: bool) {
        let kind = node.kind();
        let is_literal = matches!(kind, K::ArrayLiteralExpression | K::ObjectLiteralExpression);
        if !(is_literal && is_pattern) {
            self.call(ctx, node);
        }
        if is_assignment_expression(node, true) {
            self.visit(ctx, node.left(), true);
            self.visit(ctx, node.operator_token(), false);
            self.visit(ctx, node.right(), false);
            return;
        }
        if is_pattern && kind == K::PropertyAssignment {
            self.visit(ctx, node.name(), false);
            self.visit(ctx, node.initializer(), true);
            return;
        }
        let target = match kind {
            K::ForInStatement | K::ForOfStatement => node.initializer(),
            _ => Node::NIL,
        };
        let has_patterns =
            is_pattern && (is_literal || matches!(kind, K::SpreadElement | K::SpreadAssignment));
        node.for_each_child(|child| {
            self.visit(ctx, child, has_patterns || child == target);
            false
        });
    }

    fn call(&self, ctx: &mut LintContext<'_>, node: Node) {
        let mut wanted = self.wanted[usize::from(node.kind().0)];
        while wanted != 0 {
            let rule = self.rules[wanted.trailing_zeros() as usize];
            wanted &= wanted - 1;
            ctx.rule = rule.name;
            (rule.check)(ctx, node);
        }
    }
}
