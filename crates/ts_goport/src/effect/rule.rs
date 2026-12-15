//! Port of Effect-TS/tsgo `internal/rule`: the rule type and the context a
//! rule runs with.

use crate::diagnostics::Message;
use crate::effect::directives::to_category;
use crate::effect::etscore::{ResolvedEffectPluginOptions, Severity};
use crate::effect::typeparser::TypeParser;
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
    pub run: fn(&mut RuleContext<'_, '_>),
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
    pub options: &'a ResolvedEffectPluginOptions,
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
        nodes.map(|&node| self.related(node, message, &[])).collect()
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
