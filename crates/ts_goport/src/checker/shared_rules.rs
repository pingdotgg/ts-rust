//! Rules for one type store that all checker threads share.
//!
//! In such a store the types and symbols are made in another order in each
//! run. So no answer that reaches the output can read the order of creation
//! (type ids, symbol ids). Each rule takes the place of one such read of Go.
//! All rules are off when a checker has its own types: then the order of
//! creation is Go's order.

use std::sync::OnceLock;

/// The rules that a checker follows.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SharedRules {
    /// `TypeId::number` holds a height, not a creation number
    /// (`Checker::type_height`), and `TypeId::id` gives the handle.
    pub(crate) heights: bool,
    /// `compare_types` ends with the structure of the types, not with their
    /// ids (`Checker::compare_type_structure`).
    pub(crate) type_order: bool,
    /// `compare_symbols_worker` reads no symbol id, also not the id in the
    /// name of a unique symbol.
    pub(crate) symbol_order: bool,
    /// For tests, 0 is off: the last step of each order is random
    /// (`SharedRules::place`), and so are the numbers of symbols.
    pub(crate) scramble: u32,
}

impl SharedRules {
    /// The rules of `GOPORT_SHARED_RULES`: names with commas, or `all`.
    /// The only reader of the variable.
    pub(crate) fn from_env() -> Self {
        static RULES: OnceLock<SharedRules> = OnceLock::new();
        *RULES.get_or_init(|| {
            let names = std::env::var("GOPORT_SHARED_RULES").unwrap_or_default();
            let on = |rule| names.split(',').any(|name| name == rule || name == "all");
            let seed = std::env::var("GOPORT_SCRAMBLE");
            Self {
                heights: on("heights"),
                type_order: on("type-order"),
                symbol_order: on("symbol-order"),
                scramble: seed.map_or(0, |seed| seed.parse().unwrap_or(0)),
            }
        })
    }

    /// The place of an object in an order that nothing else decides. The
    /// output must not depend on it: `scramble` makes it random.
    pub(crate) fn place(self, handle: u32) -> u32 {
        if self.scramble == 0 {
            return handle;
        }
        // One to one, so two objects never have one place.
        let mut x = handle ^ self.scramble.wrapping_mul(0x9E37_79B9);
        for _ in 0..2 {
            x = (x ^ (x >> 15)).wrapping_mul(0x2C1B_3C6D);
        }
        x ^ (x >> 16)
    }
}
