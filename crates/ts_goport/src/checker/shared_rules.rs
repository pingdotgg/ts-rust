//! The rules that make an answer of a checker independent of time. Not in Go.
//!
//! A checker of Go gets its files before the check starts, so it always makes
//! the same types in the same order. In fast mode the checkers share out the
//! files while they check (`program/fast_check.rs`), so each run makes other
//! types first, and other values are there already. Go has answers that
//! depend on this: which of two types is newer, whether a value is computed
//! yet, whether a limit is reached, where a cycle starts. Each rule replaces
//! such an answer with one that depends only on the types. Where that is not
//! possible, the checker leaves a sign (`Checker::limit_decides`,
//! `Checker::first_file_decides`, `Checker::cycle_decides`), and `fast_check`
//! lets a new checker check the file.
//!
//! A type store that checkers share needs the same rules.

use crate::diagnostics::Message;
use crate::prelude::*;

macro_rules! rules {
    ($($(#[$meta:meta])* $name:ident,)*) => {
        /// The rules that a checker follows. All are on when the checkers
        /// share out the files (`fast_mode::shares_files`). Else none is on:
        /// then the checker does what Go does, also with ids.
        #[derive(Clone, Copy, Debug, Default)]
        pub struct SharedRules {
            $($(#[$meta])* pub $name: bool,)*
            /// For tests, 0 is off: `place` is random.
            pub scramble: u32,
        }

        impl SharedRules {
            /// The rules in `names`, with commas between them, or `all`.
            fn named(names: &str) -> SharedRules {
                let on = |name: &str| names.split(',').any(|n| n == name || n == "all");
                let seed = names.split(',').find_map(|n| n.strip_prefix("scramble="));
                SharedRules {
                    $($name: on(stringify!($name)),)*
                    scramble: seed.map_or(0, |seed| seed.parse().unwrap_or(0)),
                }
            }
        }
    };
}

rules! {
    /// A limit counts what a known value needed, and a result that a limit
    /// can change is a sign (`Checker::reach_limit`).
    limits,
    /// An object that is found by its content has no attribute that only its
    /// first creator decides. Where such an attribute changes a result, that
    /// is a sign (`Checker::first_decides`).
    creators,
    /// `IsEmptyAnonymousObjectType` does not ask if the members are resolved
    /// (`Checker::has_no_members`).
    empty,
    /// `getConstraintOfDistributiveConditionalType` does not ask if the type
    /// is marked as its own restrictive instantiation
    /// (`Checker::has_restrictive_parameter`).
    distributive,
    /// `checkArrayLiteral` reads the `as` clause of a mapped type, not the
    /// name type that is made from it when somebody asks.
    as_clause,
    /// `getTypeForBindingElementParent` reads the type of a parameter only
    /// when contextual typing gives it.
    binding,
    /// `isDeeplyNestedType` compares heights, not creation numbers
    /// (`Checker::type_height`). `TypeId::number` holds the height.
    heights,
    /// `CompareTypes` ends with the parts that the constructors of the types
    /// got, not with their ids (`Checker::compare_type_structure`).
    type_order,
    /// `compareSymbols` reads no symbol id, also not the id in the name of a
    /// unique symbol (`Checker::compare_symbol_names`).
    symbol_order,
    /// The value of a base constraint does not depend on the chain that first
    /// reached its type (`Checker::base_constraint_in_chain`).
    depth,
}

impl SharedRules {
    /// The rules of a checker that is made now.
    ///
    /// `GOPORT_SHARED_RULES` is for tests: names of rules, or `all`, with
    /// commas between them. With an empty value no rule is on.
    /// `scramble=<seed>` makes each order random that a rule calls arbitrary.
    pub fn of_mode() -> SharedRules {
        let names = crate::switch::var("GOPORT_SHARED_RULES");
        let shares = crate::fast_mode::shares_files();
        let mode = if shares { "all" } else { "" };
        SharedRules::named(names.as_deref().unwrap_or(mode))
    }

    /// The place of an object in an order that nothing else decides. The
    /// output must not depend on it.
    pub fn place(self, handle: u32) -> u32 {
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
    const ANY_SOURCE: ExpandingFlags = ExpandingFlags(1 | 4);
    const ANY_TARGET: ExpandingFlags = ExpandingFlags(2 | 8);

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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// The files that asked for the type of `import()` of one module.
#[derive(Debug, Default)]
pub struct ImportDefault {
    files: Vec<Node>,
    /// A file that gets a synthetic default asked, and one that does not.
    with: bool,
    without: bool,
}

/// True when the word `default` is in the text of `file`, so that its code
/// can read the `default` of a module.
fn names_default(file: Node) -> bool {
    let info = source_file_info(file);
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let text = info.text();
    !info.is_declaration_file
        && text.match_indices("default").any(|(i, name)| {
            !text[..i].ends_with(word) && !text[i + name.len()..].starts_with(word)
        })
}

/// The recursion identity of a type reference that something else than a type
/// node made (relater.go:849 and 856): what it refers to. `None` when each
/// creator gives the same one: a deferred reference has its node (843).
#[inline]
fn origin_of_reference(t: TypeId) -> Option<RecursionId> {
    let flags = t.object_flags();
    let from_type_node = flags.intersects(ObjectFlags::FROM_TYPE_NODE)
        && !flags.intersects(ObjectFlags::NOT_FROM_TYPE_NODE);
    if !flags.intersects(ObjectFlags::REFERENCE)
        || flags.intersects(ObjectFlags::OBJECT_LITERAL | ObjectFlags::ARRAY_LITERAL)
        || from_type_node
        || t.as_type_reference().node().is_some()
    {
        return None;
    }
    let symbol = t.symbol();
    Some(if symbol.is_some() {
        as_recursion_id(symbol)
    } else {
        as_recursion_id(t.target())
    })
}

impl Checker {
    /// The start of an evaluation whose result is kept in `instantiations`.
    /// `end_instantiation` needs what it gives.
    #[inline]
    pub fn begin_instantiation(&mut self) -> usize {
        if !self.shared_rules.limits {
            return 100;
        }
        let start = self.instantiation_stack.len();
        std::mem::replace(&mut self.deepest_instantiation, start)
    }

    /// The instantiation that starts is nested deeper than all others in the
    /// evaluation that runs. False at a limit of Go (checker.go:22608).
    #[cold]
    #[inline(never)]
    pub fn instantiate_deeper(&mut self) -> bool {
        let depth = self.instantiation_stack.len();
        if depth == 100 || self.instantiation_count >= 5_000_000 {
            return false;
        }
        self.deepest_instantiation = depth + 1;
        true
    }

    /// The end of the evaluation: `result` with the depth that it needed.
    #[inline]
    pub fn end_instantiation(&mut self, outer: usize, result: TypeId) -> Instantiation {
        if !self.shared_rules.limits {
            return result.into();
        }
        let depth = self.deepest_instantiation - self.instantiation_stack.len();
        self.deepest_instantiation = self.deepest_instantiation.max(outer);
        Instantiation {
            result,
            depth: depth as u8,
        }
    }

    /// The type of `known`. Go does not evaluate it again, so it adds no
    /// depth (checker.go:22608). But when another file made it, a checker of
    /// Go would evaluate it here. So its depth counts.
    #[inline]
    pub fn known_instantiation(&mut self, known: Instantiation) -> TypeId {
        if known.depth > 0 {
            // A kept answer (`Checker::effects`) would not count it again.
            lazy::touch();
            let depth = self.instantiation_stack.len() + usize::from(known.depth);
            self.deepest_instantiation = self.deepest_instantiation.max(depth).min(100);
            if depth > 100 {
                self.reach_limit();
            }
        }
        known.result
    }

    /// A limit decides a result here. A checker that knows more or less than
    /// this one can miss the limit, or reach it at another place.
    #[cold]
    #[inline(never)]
    pub fn reach_limit(&mut self) {
        self.limit_decides |= self.shared_rules.limits;
        // Each file that reads the result gets the sign.
        lazy::touch();
    }

    /// The first file that asked for a value, or made an object, decides a
    /// result here. In Go that is a file of the same checker.
    #[cold]
    #[inline(never)]
    pub fn first_decides(&mut self) {
        self.first_file_decides |= self.shared_rules.creators;
        // As in `reach_limit`.
        lazy::touch();
    }

    /// A value needs itself. It gets another type or an error where the cycle
    /// started, so the first file that asks for one of its values decides
    /// all of them.
    #[cold]
    #[inline(never)]
    pub fn cycle_decides(&mut self) {
        self.cycle_decides = true;
        // As in `reach_limit`.
        lazy::touch();
    }

    /// The file of `specifier` asks for the type of `import()`. `t` is the
    /// type of the module. Whether it gets a synthetic default depends on the
    /// module kind of the file, but in Go all files get what the first one
    /// gets (checker.go:16057). That can show where a file names `default`.
    pub fn ask_import_default(&mut self, t: TypeId, has_default: bool, specifier: Node) {
        let file = get_source_file_of_node(specifier);
        let asked = self.import_defaults.entry(t).or_default();
        asked.with |= has_default;
        asked.without |= !has_default;
        if asked.files.last() != Some(&file) {
            asked.files.push(file);
        }
        if asked.with && asked.without && asked.files.iter().any(|&file| names_default(file)) {
            self.first_decides();
        }
    }

    /// After `is_deeply_nested_type` says no for the last source in `stack`.
    /// `UNSURE_SOURCE` when it would say yes if no type node had made the
    /// references first. Go keeps only what the first creator was
    /// (`FROM_TYPE_NODE`, relater.go:849 and 856).
    #[inline(always)]
    pub fn unsure_source(
        &mut self,
        flags: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
    ) -> ExpandingFlags {
        if self.shared_rules.creators
            && stack.len() >= max_depth
            && !flags.intersects(ExpandingFlags::ANY_SOURCE)
            && self.is_nested_with_other_creators(stack[stack.len() - 1], stack, max_depth)
        {
            return ExpandingFlags::UNSURE_SOURCE;
        }
        ExpandingFlags::NONE
    }

    /// `unsure_source` for the last target in `stack`.
    #[inline(always)]
    pub fn unsure_target(
        &mut self,
        flags: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
    ) -> ExpandingFlags {
        if self.shared_rules.creators
            && stack.len() >= max_depth
            && !flags.intersects(ExpandingFlags::ANY_TARGET)
            && self.is_nested_with_other_creators(stack[stack.len() - 1], stack, max_depth)
        {
            return ExpandingFlags::UNSURE_TARGET;
        }
        ExpandingFlags::NONE
    }

    /// Go's `isDeeplyNestedType` (relater.go:766) for type references. Another
    /// type has the same recursion identity for each creator.
    #[inline(never)]
    fn is_nested_with_other_creators(
        &mut self,
        t: TypeId,
        stack: &[TypeId],
        max_depth: usize,
    ) -> bool {
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            return target
                .types()
                .into_iter()
                .any(|t| self.is_nested_with_other_creators(t, stack, max_depth));
        }
        let Some(origin) = origin_of_reference(target) else {
            return false;
        };
        let mut count = 0;
        let mut last_type_id = 0;
        for &t in stack {
            if self.has_origin(t, origin) {
                let id = self.type_height(t);
                count += usize::from(id >= last_type_id);
                last_type_id = id;
            }
        }
        count >= max_depth
    }

    fn has_origin(&mut self, t: TypeId, origin: RecursionId) -> bool {
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            return target
                .types()
                .into_iter()
                .any(|t| self.has_origin(t, origin));
        }
        origin_of_reference(target) == Some(origin)
    }

    /// An error at Go's `c.currentNode`: what is checked now, not what is
    /// wrong. The first file that asks for a type gets its errors.
    pub fn error_at_current_node(&mut self, message: &'static Message, args: Vec<String>) {
        self.reach_limit();
        self.error(self.current_node, message, args);
    }
}
