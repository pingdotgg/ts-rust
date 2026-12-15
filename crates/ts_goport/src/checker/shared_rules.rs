//! The rules of a type store that several checker threads share. Not in Go.
//!
//! With one store, types are made in another order in each run, and any
//! thread can compute a lazy value at any time. Each rule gives one question
//! of the checker an answer that depends only on the types. A rule that is
//! off costs one test where the code asks for it, and the checker then does
//! what Go does.

macro_rules! rules {
    ($($(#[$meta:meta])* $name:ident,)*) => {
        /// `Checker::shared_rules`.
        #[derive(Clone, Copy, Debug, Default)]
        pub struct SharedRules {
            $($(#[$meta])* pub $name: bool,)*
        }

        impl SharedRules {
            /// The rules in `names`, with commas between them, or `all`.
            #[must_use]
            pub fn named(names: &str) -> Self {
                let on = |name: &str| names.split(',').any(|n| n == name || n == "all");
                Self { $($name: on(stringify!($name)),)* }
            }
        }
    };
}

rules! {
    /// The value of a base constraint does not depend on the chain that
    /// first reached its type (`Checker::get_resolved_base_constraint`).
    depth,
}

impl SharedRules {
    /// The rules that `GOPORT_SHARED_RULES` names. For tests: the mode of the
    /// checker sets the rules later.
    #[must_use]
    pub fn from_env() -> Self {
        static RULES: std::sync::OnceLock<SharedRules> = std::sync::OnceLock::new();
        *RULES.get_or_init(|| {
            std::env::var("GOPORT_SHARED_RULES")
                .map_or(Self::default(), |names| Self::named(&names))
        })
    }
}
