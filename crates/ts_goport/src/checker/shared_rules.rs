//! Rules for one type store that all checker threads share.
//!
//! In such a store a lazy value can be there at any time, because another
//! thread can make it. So code that acts on "this is not computed yet" can
//! give another answer in each run. Each rule takes the place of one such
//! test with an answer that depends only on the types. All rules are off when
//! a checker has its own types: then the tests read the lazy fields as Go
//! does.

use std::sync::OnceLock;

/// The rules that a checker follows.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SharedRules {
    /// `IsEmptyAnonymousObjectType` does not ask if the members are resolved
    /// (`Checker::has_no_members`).
    pub(crate) empty: bool,
    /// `getConstraintOfDistributiveConditionalType` does not ask if the type
    /// is marked as its own restrictive instantiation
    /// (`Checker::has_restrictive_parameter`).
    pub(crate) distributive: bool,
    /// `checkArrayLiteral` reads the `as` clause of a mapped type, not the
    /// name type that is made from it.
    pub(crate) as_clause: bool,
    /// `getTypeForBindingElementParent` reads the type of a parameter only
    /// when contextual typing gives it.
    pub(crate) binding: bool,
}

impl SharedRules {
    /// The rules of `GOPORT_SHARED_RULES`: names with commas, or `all`.
    /// The only reader of the variable.
    pub(crate) fn from_env() -> Self {
        static RULES: OnceLock<SharedRules> = OnceLock::new();
        *RULES.get_or_init(|| {
            let names = std::env::var("GOPORT_SHARED_RULES").unwrap_or_default();
            let on = |rule| names.split(',').any(|name| name == rule || name == "all");
            Self {
                empty: on("empty"),
                distributive: on("distributive"),
                as_clause: on("as-clause"),
                binding: on("binding"),
            }
        })
    }
}
