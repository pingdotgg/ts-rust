//! Port of Effect-TS/tsgo `internal/fixable` and `internal/refactor`: the
//! types and the context of the code fixes (`effect::ls::fixables`) and of the
//! refactors (`effect::ls::refactors`).

use std::borrow::Cow;
use std::rc::Rc;

use crate::effect::etscore::ResolvedEffectPluginOptions;
pub use crate::effect::ls::rewriter::{Tracker, access, call};
use crate::effect::rules;
use crate::effect::typeparser::{Step, TypeParser};
use crate::frontend::compiler;
use crate::gostd::Context;
use crate::ls::{CodeAction, CodeFixContext, LanguageService, change, lsconv, lsutil};
use crate::lsp::lsproto;
use crate::prelude::*;

/// Go `fixable.Fixable`: a code fix for a set of diagnostic codes, as a `Rule`
/// is a check that reports them.
// PORT: no field for Go `Name` and `Description`: nothing in tsgo reads them.
pub struct Fixable {
    /// The codes that the fix handles. Empty: the codes of all Effect rules.
    pub error_codes: &'static [i32],
    /// The ids for "fix all".
    pub fix_ids: &'static [&'static str],
    pub fix: Fix,
}

/// What a code fix looks at to find the place of the diagnostic, as `Check`
/// says it for a rule.
#[derive(Clone, Copy)]
pub enum Fix {
    File(fn(&mut ActionContext<'_, '_>)),
    Nodes(&'static [SyntaxKind], fn(&mut ActionContext<'_, '_>, Node)),
    Popped(&'static [SyntaxKind], fn(&mut ActionContext<'_, '_>, Node)),
    Steps(fn(&mut ActionContext<'_, '_>, Step)),
    /// A step of a flow gets the name of another function.
    Rename(rules::FindRenamed),
    /// A step of a flow becomes the call of another function.
    Replace(rules::FindReplaced),
}

impl Fixable {
    /// Go `HandlesCode`.
    #[must_use]
    pub fn handles_code(&self, code: i32) -> bool {
        if self.error_codes.is_empty() {
            return rules::ALL.iter().any(|rule| rule.codes.contains(&code));
        }
        self.error_codes.contains(&code)
    }
}

/// Go `refactor.Refactor`.
pub struct Refactor {
    /// The LSP kind of its actions, after `refactor.rewrite.effect.`.
    pub kind: &'static str,
    /// Adds the actions with `ActionContext::action`. None when the refactor
    /// does not fit.
    pub run: fn(&mut ActionContext<'_, '_>),
}

/// Go `fixable.Context` and `refactor.Context`: the data of a code action
/// request and helpers for the fixes and refactors.
pub struct ActionContext<'a, 'c> {
    pub source_file: Node,
    pub span: TextRange,
    /// The code of the diagnostic. 0 for a refactor.
    pub error_code: i32,
    pub options: &'a ResolvedEffectPluginOptions<'a>,
    pub program: &'a compiler::NewProgram,
    pub tp: &'a mut TypeParser<'c>,
    pub context: &'a Context,
    format_options: lsutil::FormatCodeSettings,
    converters: Rc<lsconv::Converters>,
    /// The LSP kind of the next actions, after `refactor.rewrite.effect.`.
    /// Empty for a fix.
    pub kind: &'static str,
    /// What the fixes or refactors gave.
    pub actions: RefCell<Vec<CodeAction>>,
    /// The number of actions before this fix.
    before: usize,
}

impl<'a, 'c> ActionContext<'a, 'c> {
    /// Go `fixable.NewContext`.
    pub fn of_fix(
        context: &'a Context,
        request: &CodeFixContext<'a>,
        options: &'a ResolvedEffectPluginOptions<'a>,
        tp: &'a mut TypeParser<'c>,
    ) -> Self {
        Self {
            error_code: request.error_code,
            ..Self::of_refactor(
                context,
                request.source_file,
                request.span,
                request.program,
                request.ls,
                options,
                tp,
            )
        }
    }

    /// Go `refactor.NewContext`.
    pub fn of_refactor(
        context: &'a Context,
        source_file: Node,
        span: TextRange,
        program: &'a compiler::NewProgram,
        service: &LanguageService,
        options: &'a ResolvedEffectPluginOptions<'a>,
        tp: &'a mut TypeParser<'c>,
    ) -> Self {
        Self {
            source_file,
            span,
            error_code: 0,
            options,
            program,
            tp,
            context,
            format_options: service.format_options(),
            converters: Rc::clone(&service.converters),
            kind: "",
            actions: RefCell::default(),
            before: 0,
        }
    }

    /// Runs a code fix.
    pub fn run_fix(&mut self, fix: Fix) {
        // A rule that is not for this version of Effect has no fix.
        let code = self.error_code;
        let rule = rules::ALL.iter().find(|rule| rule.codes.contains(&code));
        if !self.tp.is_for_version(rule.and_then(|rule| rule.only)) {
            return;
        }
        let sf = self.source_file;
        self.before = self.actions.borrow().len();
        match fix {
            Fix::File(fix) => fix(self),
            Fix::Nodes(kinds, fix) => {
                for node in self.tp.nodes_of(sf, kinds) {
                    fix(self, node);
                }
            }
            Fix::Popped(kinds, fix) => {
                for node in self.tp.nodes_popped(sf, kinds) {
                    fix(self, node);
                }
            }
            _ => {
                for step in self.tp.steps(sf) {
                    self.fix_step(fix, step);
                }
            }
        }
    }

    fn fix_step(&mut self, fix: Fix, step: Step) {
        match fix {
            Fix::Steps(fix) => fix(self, step),
            Fix::Rename(find) => {
                if let Some(new) = find(self.tp, step) {
                    self.change_step(step, new.method, &mut |tracker| {
                        tracker.rename_effect_method(step.callee(), new.method);
                        for (node, part) in new.parts {
                            tracker.replace(node, part);
                        }
                    });
                }
            }
            Fix::Replace(find) => {
                if let Some(new) = find(self.tp, step) {
                    self.change_step(step, new.method, &mut |tracker| {
                        let f = tracker.node_factory();
                        let arguments = new.arguments.into_iter().filter(|node| node.is_some());
                        let arguments = arguments.map(|node| f.deep_clone_node(node));
                        let callee = tracker.effect_method(step.module(), new.method);
                        tracker.replace_step(step, callee, &arguments.collect::<Vec<_>>());
                    });
                }
            }
            _ => {}
        }
    }

    /// The action that lets the function `method` of the Effect module do the
    /// work of `step`.
    pub fn change_step(&self, step: Step, method: &str, edit: &mut dyn FnMut(&mut Tracker)) {
        if self.touches(step.callee()) {
            self.action(&format!("Replace with Effect.{method}"), edit);
        }
    }

    /// Runs a refactor.
    pub fn run_refactor(&mut self, refactor: &Refactor) {
        self.kind = refactor.kind;
        (refactor.run)(self);
    }

    /// The token at the start of the request and all nodes around it, the
    /// inner ones first.
    pub fn enclosing(&self) -> impl Iterator<Item = Node> + use<> {
        let token = crate::astnav::get_token_at_position(self.source_file, self.span.pos());
        std::iter::successors(Some(token), |node| Some(node.parent()))
            .take_while(|node| node.is_some())
    }

    /// The request starts in the text of `name`.
    #[must_use]
    pub fn is_on(&self, name: Node) -> bool {
        let start = crate::astnav::get_start_of_node(name, self.source_file, false);
        (start..name.end()).contains(&self.span.pos())
    }

    /// The request is about the error range of `node`, and this fix has no
    /// action from another place. A fix asks this last: as in Go, it looks at
    /// all places of the file, because that can change what the checker says to
    /// a later request.
    #[must_use]
    pub fn touches(&self, node: Node) -> bool {
        let range = get_error_range_for_node(self.source_file, node);
        self.actions.borrow().len() == self.before
            && (range.intersects(self.span) || self.span.contained_by(range))
    }

    /// Go `NewFixAction` and `NewRefactorAction`: adds an action with the edits
    /// that `edit` makes in the source file. No action and false when it makes
    /// none.
    pub fn action(&self, description: &str, edit: &mut dyn FnMut(&mut Tracker)) -> bool {
        let raw_tracker = change::new_tracker(
            self.context,
            self.program.options(),
            self.format_options.clone(),
            Rc::clone(&self.converters),
        );
        let mut tracker = Tracker::new(self.source_file, raw_tracker);
        edit(&mut tracker);
        let changes = tracker
            .get_changes()
            .shift_remove(source_file_file_name(self.source_file))
            .unwrap_or_default();
        if changes.is_empty() {
            return false;
        }
        let mut action = CodeAction {
            description: description.to_string(),
            changes,
            ..CodeAction::default()
        };
        if !self.kind.is_empty() {
            let kind = format!("refactor.rewrite.effect.{}", self.kind);
            action.kind = lsproto::CodeActionKind(Cow::Owned(kind));
        }
        self.actions.borrow_mut().push(action);
        true
    }

    /// The range of `node` without the trivia before it.
    #[must_use]
    pub fn lsp_range_of(&self, node: Node) -> lsproto::Range {
        let start = crate::astnav::get_start_of_node(node, self.source_file, false);
        lsproto::Range {
            start: self.byte_pos_to_lsp_position(start),
            end: self.byte_pos_to_lsp_position(node.end()),
        }
    }

    /// Go `BytePosToLSPPosition`.
    // PORT: as in Go, a refactor does not use the converters: its character is
    // always UTF-16.
    #[must_use]
    pub fn byte_pos_to_lsp_position(&self, pos: i32) -> lsproto::Position {
        if self.error_code != 0 {
            return self.converters.to_lsp_position(&self.source_file, pos).0;
        }
        let (line, character) =
            get_ecma_line_and_utf16_character_of_position(self.source_file, pos);
        lsproto::Position {
            line: line as u32,
            character: character as u32,
        }
    }
}
