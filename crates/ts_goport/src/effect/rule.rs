//! Port of Effect-TS/tsgo `internal/rule`: the rule type and the context a
//! rule runs with.

use crate::diagnostics::Message;
use crate::effect::directives::to_category;
use crate::effect::etscore::{ResolvedEffectPluginOptions, Severity};
use crate::effect::typeparser::{EffectMajorVersion, Step, TypeParser, Walk};
use crate::gostd::Context;
use crate::prelude::*;

/// Go `rule.Rule`.
// PORT: no field for Go `Group`, `Description` and `SupportedEffect`: only
// the docs of the Go project read them.
pub struct Rule {
    pub name: &'static str,
    pub default_severity: Severity,
    /// The codes of the messages the rule reports.
    pub codes: &'static [i32],
    /// The version of Effect that the rule is for. None: each version.
    pub only: Option<EffectMajorVersion>,
    pub check: Check,
}

/// What a rule looks at, and the function that runs for each of them.
#[derive(Clone, Copy)]
pub enum Check {
    /// The rule is in Go and not yet here. It finds nothing, so a caller that asks
    /// for this rule by name must fail (`Rule::is_ported`).
    NotPorted,
    File(fn(&mut RuleContext<'_, '_>)),
    /// The nodes of these kinds, in the order of a Go walk with `ForEachChild`.
    Nodes(&'static [SyntaxKind], fn(&mut RuleContext<'_, '_>, Node)),
    /// The same for a Go walk that keeps the nodes to visit on a stack.
    Popped(&'static [SyntaxKind], fn(&mut RuleContext<'_, '_>, Node)),
    /// As `Popped`, but nothing inside a node for which the function gives
    /// true.
    Outermost(
        &'static [SyntaxKind],
        fn(&mut RuleContext<'_, '_>, Node) -> bool,
    ),
    /// The steps of the piping flows, with the ones of `Effect.fn`.
    Steps(fn(&mut RuleContext<'_, '_>, Step)),
    /// All nodes, the last one first and each one after the nodes in it. A node
    /// is not checked when `check` gave true for one in it, up to a node for
    /// which `ends` gives true. Nothing in a node for which `skips` gives true
    /// is checked.
    Innermost {
        skips: fn(Node) -> bool,
        ends: fn(Node) -> bool,
        check: fn(&mut RuleContext<'_, '_>, Node) -> bool,
    },
}

impl Rule {
    #[must_use]
    pub fn is_ported(&self) -> bool {
        !matches!(self.check, Check::NotPorted)
    }
}

pub const UNUSED_DIRECTIVE_NAME: &str = "unusedDirective";
pub const UNKNOWN_RULE_NAME_NAME: &str = "unknownRuleName";

// Go: rule.ByName
#[must_use]
pub fn by_name(rules: &[&'static Rule], name: &str) -> Option<&'static Rule> {
    rules.iter().copied().find(|r| r.name == name)
}

// Go: rule.CodeToRuleName
#[must_use]
pub fn code_to_rule_name(rules: &[&'static Rule], code: i32) -> &'static str {
    rules
        .iter()
        .find(|r| r.codes.contains(&code))
        .map_or("", |r| r.name)
}

/// Go `rule.Context`. Go's `ctx.Checker` is `ctx.tp.checker` (or
/// `ctx.checker()`), and Go's `ctx.TypeParser` is `ctx.tp`.
pub struct RuleContext<'a, 'c> {
    pub context: &'a Context,
    pub program: &'static GoProgram,
    pub tp: &'a mut TypeParser<'c>,
    pub source_file: Node,
    pub options: &'a ResolvedEffectPluginOptions<'a>,
    pub rule: &'static Rule,
    /// What the rules of the file reported.
    pub found: &'a mut Vec<RuleDiagnostic>,
}

/// Go `rulerunner.ruleDiagnostic`.
pub struct RuleDiagnostic {
    pub rule: &'static Rule,
    pub diagnostic: Diagnostic,
}

impl RuleContext<'_, '_> {
    /// Go `rule.Run(ctx)`.
    pub fn run(&mut self) {
        if !self.tp.is_for_version(self.rule.only) {
            return;
        }
        let sf = self.source_file;
        match self.rule.check {
            Check::NotPorted => {}
            Check::File(check) => check(self),
            Check::Nodes(kinds, check) => {
                for node in self.tp.nodes_of(sf, kinds) {
                    check(self, node);
                }
            }
            Check::Popped(kinds, check) => {
                for node in self.tp.nodes_popped(sf, kinds) {
                    check(self, node);
                }
            }
            Check::Outermost(kinds, check) => {
                let mut outer = Node::NIL;
                for node in self.tp.nodes_popped(sf, kinds) {
                    let inside = outer.pos() <= node.pos() && node.end() <= outer.end();
                    if (outer.is_nil() || !inside) && check(self, node) {
                        outer = node;
                    }
                }
            }
            Check::Steps(check) => {
                for step in self.tp.steps(sf) {
                    check(self, step);
                }
            }
            Check::Innermost { skips, ends, check } => {
                let mut nodes = Vec::new();
                self.tp.node_order(sf).walk_preorder(&mut |node| {
                    if skips(node) {
                        return Walk::SkipChildren;
                    }
                    nodes.push(node);
                    Walk::Descend
                });
                // The parents of the finds. Each one is in the one before it, so
                // the last one is the next one that this order comes to.
                let mut holders: Vec<Node> = Vec::new();
                for node in nodes.into_iter().rev() {
                    let found = if holders.last() == Some(&node) {
                        holders.pop();
                        !ends(node)
                    } else {
                        check(self, node)
                    };
                    if found && holders.last() != Some(&node.parent()) {
                        holders.push(node.parent());
                    }
                }
            }
        }
    }

    /// Go `ctx.Checker`.
    pub fn checker(&mut self) -> &mut Checker {
        self.tp.checker
    }

    // Go: rule.Context.GetErrorRange
    #[must_use]
    pub fn get_error_range(&self, node: Node) -> TextRange {
        get_error_range_for_node(self.source_file, node)
    }

    /// Go `append(diags, ctx.NewDiagnostic(ctx.SourceFile, loc, message, nil, args...))`.
    pub fn report(&mut self, loc: TextRange, message: &'static Message, args: &[&str]) {
        self.report_related(loc, message, args, Vec::new());
    }

    /// `report` at the error range of `node`.
    #[inline(never)]
    pub fn report_node(&mut self, node: Node, message: &'static Message, args: &[&str]) {
        self.report(self.get_error_range(node), message, args);
    }

    /// `report` with related information.
    #[inline(never)]
    pub fn report_related(
        &mut self,
        loc: TextRange,
        message: &'static Message,
        args: &[&str],
        related_information: Vec<Diagnostic>,
    ) {
        let args = args.iter().map(ToString::to_string).collect();
        let diagnostic =
            self.new_diagnostic(self.source_file, loc, message, related_information, args);
        self.found.push(RuleDiagnostic {
            rule: self.rule,
            diagnostic,
        });
    }

    /// Related information at `node`.
    #[must_use]
    pub fn related(&self, node: Node, message: &'static Message, args: &[&str]) -> Diagnostic {
        let args = args.iter().map(ToString::to_string).collect();
        let source_file = get_source_file_of_node(node);
        let location = get_error_range_for_node(source_file, node);
        self.new_diagnostic(source_file, location, message, Vec::new(), args)
    }

    /// The same related information at each of the nodes.
    #[must_use]
    pub fn related_nodes(&self, nodes: &[Node], message: &'static Message) -> Vec<Diagnostic> {
        let nodes = nodes.iter().filter(|node| node.is_some());
        nodes
            .map(|&node| self.related(node, message, &[]))
            .collect()
    }

    // Go: rule.Context.NewDiagnostic
    // SIZE: out of line. PGO put a copy in a hot caller; it runs once per diagnostic.
    #[inline(never)]
    #[must_use]
    pub fn new_diagnostic(
        &self,
        sf: Node,
        loc: TextRange,
        message: &'static Message,
        related_information: Vec<Diagnostic>,
        args: Vec<String>,
    ) -> Diagnostic {
        new_diagnostic_from_serialized(
            sf,
            loc,
            i32::try_from(message.code()).unwrap_or(i32::MAX),
            to_category(self.rule.default_severity),
            message.key(),
            args,
            Vec::new(),
            related_information,
            false,
            false,
            false,
        )
    }
}
