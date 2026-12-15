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
    /// can change is a sign for `fast_check` (`OrderSigns::decided`).
    pub limits: bool,
    /// An object that is found by its content has no attribute that only its
    /// first creator decides. Where such an attribute changes a result, that
    /// is a sign too.
    pub creators: bool,
}

impl SharedRules {
    /// The rules in `GOPORT_SHARED_RULES`: names with commas, or `all`.
    pub fn from_env() -> SharedRules {
        let names = std::env::var("GOPORT_SHARED_RULES").unwrap_or_default();
        let on = |name| names.split(',').any(|n| n == name || n == "all");
        SharedRules {
            limits: on("limits"),
            creators: on("creators"),
        }
    }
}

impl ObjectFlags {
    /// Not in Go. Something else than a type node asked for this type
    /// reference (`SharedRules::creators`). `FROM_TYPE_NODE` can be set too.
    pub const NOT_FROM_TYPE_NODE: ObjectFlags = ObjectFlags(1 << 30);
}

impl ExpandingFlags {
    /// Not in Go. `SOURCE` or `TARGET` is not set, but would be if the type
    /// references had other first creators (`SharedRules::creators`).
    pub const UNSURE_SOURCE: ExpandingFlags = ExpandingFlags(4);
    pub const UNSURE_TARGET: ExpandingFlags = ExpandingFlags(8);

    /// True when only the first creators decide if this is `BOTH`.
    #[inline]
    #[must_use]
    pub fn is_unsure(self) -> bool {
        self.0 > 3 && self.0 & 3 != 3 && (self.0 | self.0 >> 2) & 3 == 3
    }
}

impl InferencePriority {
    /// Not in Go. `CIRCULARITY` or a greater priority: only the first
    /// creators decide (`ExpandingFlags::is_unsure`).
    pub const UNSURE: InferencePriority = InferencePriority(-2);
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
        self.order_signs.decided |= self.shared_rules.limits;
    }

    /// The first file that asked for a value, or made an object, decides a
    /// result here. In Go that is a file of the same checker.
    #[cold]
    #[inline(never)]
    pub fn first_decides(&mut self) {
        self.order_signs.decided |= self.shared_rules.creators;
    }

    /// True when `is_deeply_nested_type` says no, but would say yes if no
    /// type node had made the references in `stack` first. Go keeps only
    /// what the first creator was (`FROM_TYPE_NODE`, relater.go:849 and 856).
    #[inline(always)]
    pub fn creators_decide(&mut self, t: TypeId, stack: &[TypeId], max_depth: i32) -> bool {
        self.shared_rules.creators
            && stack.len() as i32 >= max_depth
            && self.is_deeply_nested_type::<true>(t, stack, max_depth)
    }

    /// An error at Go's `c.currentNode`: what is checked now, not what is
    /// wrong. The first file that asks for a type gets its errors.
    pub fn error_at_current_node(&mut self, message: &'static Message, args: Vec<String>) {
        self.reach_limit();
        self.error(self.current_node, message, args);
    }
}
