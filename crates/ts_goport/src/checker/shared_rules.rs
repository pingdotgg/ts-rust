//! The rules that a type store for all checkers needs. Not in Go.
//!
//! A checker of Go knows only what its own files asked for, in the order of
//! the files. When a value can be there because another file asked for it,
//! the checker must give the same answer as without it.

use crate::diagnostics::Message;
use crate::prelude::*;

/// The rules that are on. Without them the checker does what Go does.
#[derive(Clone, Copy, Debug, Default)]
pub struct SharedRules {
    /// A limit counts what a known value needed, and a result that a limit
    /// can change is a sign for `fast_check` (`OrderSigns::limit`).
    pub limits: bool,
}

impl SharedRules {
    /// The rules in `GOPORT_SHARED_RULES`: names with commas, or `all`.
    pub fn from_env() -> SharedRules {
        let names = std::env::var("GOPORT_SHARED_RULES").unwrap_or_default();
        let on = |name| names.split(',').any(|n| n == name || n == "all");
        SharedRules {
            limits: on("limits"),
        }
    }
}

/// An entry of `Checker::instantiations`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Instantiation {
    pub result: TypeId,
    /// How many instantiations were nested in its evaluation, counted as if
    /// none of them was known. 0 without `SharedRules::limits`.
    pub depth: u8,
}

impl From<TypeId> for Instantiation {
    fn from(result: TypeId) -> Self {
        Instantiation { result, depth: 0 }
    }
}

impl Checker {
    /// The start of an evaluation whose result is kept in `instantiations`.
    /// `end_instantiation` needs what it gives.
    #[inline]
    pub fn begin_instantiation(&mut self) -> usize {
        let start = self.instantiation_stack.len();
        std::mem::replace(&mut self.deepest_instantiation, start)
    }

    /// The end of the evaluation: `result` with the depth that it needed.
    #[inline]
    pub fn end_instantiation(&mut self, outer: usize, result: TypeId) -> Instantiation {
        let depth = self.deepest_instantiation - self.instantiation_stack.len();
        self.deepest_instantiation = self.deepest_instantiation.max(outer);
        Instantiation {
            result,
            depth: depth.min(100) as u8,
        }
    }

    /// The type of `known`. Go does not evaluate it again, so it adds no
    /// depth (checker.go:22608). But when another file made it, a checker of
    /// Go would evaluate it here. So its depth counts.
    #[inline]
    pub fn known_instantiation(&mut self, known: Instantiation) -> TypeId {
        if known.depth > 0 {
            self.nest_instantiations(known.depth.into());
        }
        known.result
    }

    /// `SharedRules::limits`: `levels` more instantiations are nested here.
    #[cold]
    #[inline(never)]
    fn nest_instantiations(&mut self, levels: usize) {
        let depth = self.instantiation_stack.len() + levels;
        self.deepest_instantiation = self.deepest_instantiation.max(depth);
        if depth > 100 {
            self.reach_limit();
        }
    }

    /// A limit decides a result here. A checker that knows more or less than
    /// this one can miss the limit, or reach it at another place.
    #[cold]
    #[inline(never)]
    pub fn reach_limit(&mut self) {
        self.order_signs.limit |= self.shared_rules.limits;
    }

    /// An error at Go's `c.currentNode`: what is checked now, not what is
    /// wrong. The first file that asks for a type gets its errors.
    pub fn error_at_current_node(&mut self, message: &'static Message, args: Vec<String>) {
        self.reach_limit();
        self.error(self.current_node, message, args);
    }
}
