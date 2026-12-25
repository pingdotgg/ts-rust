//! What a typed rule gets (`LintContext`), and how it reports.
//!
//! A rule is a `TypedRule` in a file of its own in `rules`. Its `check` gets each
//! node of its `kinds` (see `walk`) with a `LintContext`:
//!
//! - `ctx.checker` answers the questions about types. The program is the current
//!   one, so the functions of `program.rs` work: `options()`.
//! - `ctx.file` is the source file. Its text: `source_file_text(ctx.file)`.
//! - `ctx.report(range, id, text)` reports. `help` and `label` add to it:
//!
//!   ```ignore
//!   let range = ctx.token(node.pos());
//!   let array = ctx.trim(expression);
//!   ctx.report(range, "noArrayDelete", "Using the `delete` operator ...")
//!       .label(array, "This expression evaluates to an array.");
//!   ```
//!
//! - `trim`, `token`, `type_at`, `constraint` and `parts` are the shared helpers.
//!
//! Three rules for the code of a rule:
//!
//! - A type is nil (`TypeId::NIL`) where `tsgolint` has nil. A read of nil gives
//!   zeros and no panic, so test for it.
//! - Keep state only in the context. It is new for each file and for each run of
//!   the rules: in a store they can run again (`Checker::run_statement`), and a
//!   type can end with the job of its file.
//! - An error that the checker finds while a rule asks it is not reported.

use crate::lint::enums::EnumFile;
use crate::lint::frames::{Finding, Label, Source};
use crate::prelude::*;
use std::borrow::Cow;

pub struct LintContext<'a> {
    pub checker: &'a mut Checker,
    pub file: Node,
    /// The state of `no-unsafe-enum-assignment`.
    pub enums: EnumFile,
    /// The rule that runs (`walk`).
    pub(super) rule: &'static str,
    pub(super) found: Vec<Finding>,
}

impl<'a> LintContext<'a> {
    pub fn new(checker: &'a mut Checker, file: Node) -> Self {
        LintContext {
            checker,
            file,
            enums: EnumFile::default(),
            rule: "",
            found: Vec::new(),
        }
    }

    /// Reports `text` at `range`. `id` is the name of the message. The start of
    /// the range decides if an `oxlint-disable` comment hides it.
    pub fn report(
        &mut self,
        range: TextRange,
        id: &'static str,
        text: impl Into<Cow<'static, str>>,
    ) -> Report<'_> {
        let index = self.found.len();
        self.found.push(Finding {
            source: Source::Rule(self.rule),
            id: id.into(),
            text: text.into(),
            help: "".into(),
            range: Some(range),
            labels: Vec::new(),
        });
        Report(&mut self.found[index])
    }

    /// The range of `node` without the space and the comments before it. Not the
    /// range of an error of the compiler (`get_error_range_for_node`).
    #[must_use]
    pub fn trim(&self, node: Node) -> TextRange {
        TextRange::new(self.token(node.pos()).pos(), node.end())
    }

    /// The range of the first token at `pos` or after it.
    #[must_use]
    pub fn token(&self, pos: i32) -> TextRange {
        get_range_of_token_at_position(self.file, pos)
    }

    pub fn type_at(&mut self, node: Node) -> TypeId {
        let t = self.checker.checked_type(node);
        if t.is_some() {
            return t;
        }
        self.checker.get_type_at_location(node)
    }

    /// The base constraint of `t`, or `t` when it has none.
    pub fn constraint(&mut self, t: TypeId) -> TypeId {
        let constraint = self.checker.get_base_constraint_of_type(t);
        if constraint.is_nil() { t } else { constraint }
    }

    pub fn constrained_type_at(&mut self, node: Node) -> TypeId {
        let t = self.type_at(node);
        self.constraint(t)
    }

    /// Is `test` true for `t` or, when it is a union or an intersection, for a
    /// part of it at any depth?
    pub fn any_part(
        &mut self,
        t: TypeId,
        test: &mut dyn FnMut(&mut Checker, TypeId) -> bool,
    ) -> bool {
        let whole = TypeFlags::UNION | TypeFlags::INTERSECTION;
        if t.flags().intersects(whole) {
            return parts(t, whole).any(|part| self.any_part(part, test));
        }
        test(self.checker, t)
    }
}

/// The types of `t` when it has a flag of `whole` (`UNION`, `INTERSECTION`), else
/// `t` alone. `boolean` is the union of `false` and `true`.
pub fn parts(t: TypeId, whole: TypeFlags) -> impl Iterator<Item = TypeId> + Clone {
    let types = if t.flags().intersects(whole) {
        t.types()
    } else {
        List::NIL
    };
    let alone = types.is_nil().then_some(t);
    (0..types.len()).map(move |i| types[i]).chain(alone)
}

/// A finding that `LintContext::report` has made.
pub struct Report<'a>(&'a mut Finding);

impl Report<'_> {
    pub fn help(self, text: impl Into<Cow<'static, str>>) -> Self {
        self.0.help = text.into();
        self
    }

    /// A text at another place of the file. The labels keep their order.
    pub fn label(self, range: TextRange, text: impl Into<String>) -> Self {
        let text = text.into();
        self.0.labels.push(Label { text, range });
        self
    }

    /// The fixes of the finding. No answer has them (`lint::check_arguments`), so
    /// `make` does not run, and a rule does not need this call.
    pub fn fixes(self, _make: impl FnOnce() -> Vec<Fix>) -> Self {
        self
    }

    /// As `fixes`, for a change that a person must look at.
    pub fn suggestions(self, _make: impl FnOnce() -> Vec<Suggestion>) -> Self {
        self
    }
}

/// `text` in place of `range`.
pub struct Fix {
    pub range: TextRange,
    pub text: String,
}

pub struct Suggestion {
    pub id: &'static str,
    pub text: Cow<'static, str>,
    pub fixes: Vec<Fix>,
}
