//! The rules that make the answer for a file independent of the files that
//! its checker had before. Not in Go.
//!
//! A checker of Go gets its files before the check starts, so it always makes
//! the same types in the same order. In fast mode the checkers share out the
//! files while they check (`program/fast_check.rs`), so each run makes other
//! types first, and other values are there already. Go has answers that
//! depend on this: which of two types is newer, whether a value is computed
//! yet, whether a limit is reached, where a cycle starts.
//!
//! A rule gives no other answer than Go. It gives the answer of a check of
//! only this file, or of this file after its imports:
//! - What the check of this file made or asked for is as in that check
//!   (`Checker::is_of_this_file`), when no import can have made it before. In
//!   Go a checker checks an import before its importer, when it has both
//!   (`Checker::import_with`).
//! - Where something of another file decides, that is a sign
//!   (`Checker::first_decides`, `Checker::reach_limit`). A new checker checks
//!   the imports that decide, and then the file again.
//! - Inside the evaluation of a variable or a function of an import, that is
//!   a doubt (`Checker::note_doubt`). The file sees only the type of that
//!   declaration. At the end it is compared with the type from the check of
//!   the import, and only another type needs a new check (`Pass::settle`).
//! - A result that needed the order of this file is only for this file
//!   (`RelationComparisonResult::READS_ORDER`, `Checker::start_file`,
//!   `Checker::leaves_order`). So is a cycle that started in it
//!   (`Checker::cycle_decides`).
//!
//! `CompareTypes` must be one order for all types, so there the rule
//! `type_order` gives an order that depends only on the types.

use goport_cell::small::SmallVec;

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
    /// Go asks if a value is computed yet: the name type of a mapped type
    /// (checker.go:8228), the restrictive form of a conditional type (17707),
    /// the type of a parameter (18130), the type of a member (21205, see
    /// `Checker::read_alias`), the members of a type (27078). Where an answer
    /// that another file can have made changes the result, that is a sign.
    known,
    /// `isDeeplyNestedType` reads the order of two types only when the check
    /// of the current file made both, and no import can have made them. Where
    /// another order decides a result, that is a sign (`Checker::nesting`).
    nesting,
    /// `CompareTypes` ends with the parts that the constructors of the types
    /// got, not with their ids (`Checker::compare_type_structure`).
    type_order,
    /// `compareSymbols` reads no symbol id. Where the id in the name of a
    /// unique symbol of another file decides, that is a sign
    /// (`Checker::compare_symbol_names`).
    symbol_order,
    /// A file does not use a base constraint of another file where a cut could
    /// decide it (`Checker::base_constraint_in_chain`).
    depth,
    /// The value of a declaration of another file does not have the order of
    /// this file (`Checker::nesting_for_other_file`). A part of `nesting`.
    values,
    /// The types of an import can have the order of its own check
    /// (`Checker::import_with`). A part of `nesting` and `depth`.
    imports,
    /// The text of an error names the first part of a comparison that fails. A
    /// part that is still compared counts as related when nobody knows that it
    /// failed (relater.go:3105 to 3131). Where a failed result of another file
    /// can decide that, it is a sign (`Checker::known_failure`).
    failures,
    /// The variances of a type can depend on those that were asked for before
    /// (`OrderedVariances`). Each file has those that it finds alone.
    variances,
    /// A private member is unused when no file before its own uses it
    /// (`Checker::use_in_other_file`). A global alias has no use in another
    /// file (`Checker::is_alias_of_other_file`).
    uses,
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

    /// Not in Go. Of a union or an intersection, which has no
    /// `NOT_FROM_TYPE_NODE`: an instantiation made it from a type that differs
    /// only in the alias (`Checker::read_alias`).
    pub const ONLY_OTHER_ALIAS: ObjectFlags = ObjectFlags(1 << 30);
}

impl ExpandingFlags {
    /// Not in Go. `SOURCE` or `TARGET` is not set, but would be if the types
    /// had another order (`SharedRules::nesting`) or if the type references
    /// had other first creators (`SharedRules::creators`).
    fn unsure(self) -> ExpandingFlags {
        ExpandingFlags(self.0 << 2)
    }

    fn has_unsure(self) -> bool {
        self.0 & (3 << 2) != 0
    }

    /// Not in Go. `SOURCE` or `TARGET` is set only because it was unsure for
    /// too many levels (`Checker::nesting`).
    pub const CUT: ExpandingFlags = ExpandingFlags(16);

    /// Not in Go. Another order of the types can give other flags
    /// (`RelationComparisonResult::READS_ORDER`).
    const READS_ORDER: ExpandingFlags = ExpandingFlags(32);

    /// `RelationComparisonResult::READS_ORDER` when it is set here.
    #[inline]
    #[must_use]
    pub fn reads_order(self) -> RelationComparisonResult {
        RelationComparisonResult(u32::from(self.0 & Self::READS_ORDER.0) >> 3)
    }

    /// True when only the files that were checked before decide if this is
    /// `BOTH`. The caller goes on, and a result that Go does not have with
    /// `BOTH` is a sign.
    #[inline]
    #[must_use]
    pub fn is_unsure(self) -> bool {
        self.0 > 3 && self.0 & 3 != 3 && (self.0 | self.0 >> 2) & 3 == 3
    }
}

impl RelationComparisonResult {
    /// Not in Go. The result needed the order of types that another file can
    /// make first, or a value that only this file asked for. It goes up to the
    /// outer comparisons as `REPORTS_UNRELIABLE` does. Such a result is only
    /// for the check of this file (`Checker::set_relation`): the check of only
    /// the next file would find it with its own order.
    pub const READS_ORDER: RelationComparisonResult = RelationComparisonResult(4);
}

impl InferencePriority {
    /// Not in Go. `CIRCULARITY` or a greater priority: only the files that
    /// were checked before decide (`ExpandingFlags::is_unsure`). A circularity
    /// that is sure is less, so it wins.
    pub const UNSURE: InferencePriority = InferencePriority(-1);
}

/// How deep the types of a stack are nested (`Checker::nesting`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Nesting {
    No,
    /// The files that were checked before decide.
    Unsure,
    /// `Unsure` for so many levels that this ends here.
    Cut,
    Yes,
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

/// A variable or a function of an import whose type is not sure
/// (`Checker::note_doubt`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Doubt {
    pub declaration: Node,
    /// Its return type.
    pub is_function: bool,
}

/// Rule `failures`: the failed comparisons that this file made or used.
#[derive(Debug, Default)]
pub struct Failures {
    /// This checker has checked other files, and the check is the first one.
    is_on: bool,
    /// Made in this file. `known` has the older ones.
    made: Vec<(RelationKind, RelationKey)>,
    known: FxHashSet<(RelationKind, RelationKey)>,
    /// Used in this file, until one of them is of another file.
    used: Vec<(RelationKind, RelationKey)>,
    uses_other: bool,
    /// The error that is made now can name another part with other files.
    is_unsure: bool,
}

impl Failures {
    fn note_use(&mut self, key: (RelationKind, RelationKey)) {
        if self.is_on && !self.uses_other {
            self.used.push(key);
            if self.used.len() == 1 << 10 {
                self.uses_other();
            }
        }
    }

    /// Has this file used a failed comparison of another file?
    fn uses_other(&mut self) -> bool {
        if !self.used.is_empty() {
            self.known.extend(self.made.drain(..));
            self.uses_other = self.used.drain(..).any(|key| !self.known.contains(&key));
        }
        self.uses_other
    }

    fn is_of_this_file(&mut self, key: (RelationKind, RelationKey)) -> bool {
        self.known.extend(self.made.drain(..));
        self.known.contains(&key)
    }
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

/// The generic type of `t` and the arguments that `t` has for it.
fn instantiation_of(t: TypeId) -> Option<(u32, Vec<TypeId>)> {
    let alias = t.alias();
    if alias.is_some() && !alias.type_arguments().is_empty() {
        return Some((alias.symbol().bits(), alias.type_arguments().to_vec()));
    }
    let mut arguments = Vec::new();
    if t.object_flags().intersects(ObjectFlags::REFERENCE) {
        // The arguments of a deferred reference are lazy.
        return t.as_type_reference().node().is_nil().then(|| {
            arguments.extend(t.resolved_type_arguments());
            (t.target().bits(), arguments)
        });
    }
    let generic = if t.flags().intersects(TypeFlags::CONDITIONAL) {
        t.as_conditional_type().root().bits()
    } else if t.flags().intersects(TypeFlags::OBJECT) && t.target().is_some() {
        t.target().bits()
    } else {
        return None;
    };
    t.mapper().append_targets(&mut arguments);
    Some((generic, arguments))
}

/// Is `t` the type of a conditional type node? Its instantiations are made
/// from it, so it is older than all of them.
fn is_declared_conditional(t: TypeId) -> bool {
    t.flags().intersects(TypeFlags::CONDITIONAL) && t.mapper().is_nil()
}

/// Has the tuple `t` all elements of the tuple `old`, and more?
fn has_more_elements(t: TypeId, old: TypeId) -> bool {
    let (Some((_, new)), Some((_, old))) = (instantiation_of(t), instantiation_of(old)) else {
        return false;
    };
    new.len() > old.len() && (new.starts_with(&old) || new.ends_with(&old))
}

/// From this count on, fast mode looks if all instantiations of a statement
/// are more than the limit of Go, 5 million (checker.go:22608).
pub const MANY_INSTANTIATIONS: u32 = 500_000;

impl Checker {
    /// Go sets `instantiationCount` to 0 before each statement and expression.
    #[inline(always)]
    pub fn start_instantiation_count(&mut self) {
        if self.instantiation_count >= MANY_INSTANTIATIONS {
            self.end_costly_statement();
        }
        self.instantiation_count = 0;
    }

    /// The end of a statement or expression with many instantiations. The
    /// checks that this checker left out in it count in Go too. So do the types
    /// of other files that it needed: a new checker would make them here.
    #[cold]
    #[inline(never)]
    fn end_costly_statement(&mut self) {
        let start = self.total_instantiation_count - self.instantiation_count;
        while let Some((node, _)) = self.left_out.pop_if(|(_, before)| *before == start) {
            let parameters = self.get_type_parameters_for_type_reference_or_import(node);
            self.check_type_argument_constraints(node, &parameters);
        }
        let (all, others) = self.costly_statements;
        self.costly_statements.0 = all.saturating_add(self.instantiation_count);
        if self.instantiation_count + others >= 5_000_000 {
            self.give_sign();
        }
    }

    /// Can a statement of the next file get to a limit in a new checker, but
    /// not in this one, which knows the types of its costly statements?
    pub fn hides_a_limit(&self) -> bool {
        self.costly_statements.0 > 5_000_000 - MANY_INSTANTIATIONS
    }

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

    /// The check of a new file begins. A new checker would have no types of
    /// other files, and no answer that depends on what they asked for.
    pub fn start_file(&mut self, file: Node) {
        self.file_in_check = file;
        self.deciding_imports.borrow_mut().clear();
        self.failures = Failures::default();
        self.noted_results = RelationComparisonResult::READS_ORDER;
        if self.shared_rules.failures && self.has_checked_file && !self.checks_again {
            self.failures.is_on = true;
            self.noted_results |= RelationComparisonResult::FAILED;
        }
        if self.checks_again {
            // As Go: all files of this checker come in the order of Go.
            self.has_checked_file = true;
            return;
        }
        if (self.shared_rules.nesting || self.shared_rules.known || self.shared_rules.depth)
            && self.has_checked_file
        {
            self.file_start = self.type_count;
            self.file_start_symbol = self.take_symbol_id();
        }
        self.has_checked_file = true;
        self.unsure_levels = 0;
        self.restrictive_in_file.clear();
        for t in std::mem::take(&mut self.unconstrained_in_file) {
            t.as_conditional_type()
                .set_resolved_constraint_of_distributive(TypeId::NIL);
        }
        for (t, (constraint, depth)) in std::mem::take(&mut self.constraints_of_file) {
            t.set_resolved_base_constraint(constraint);
            t.set_base_constraint_depth(depth);
        }
        self.forget_ordered_variances();
        self.forget_relations_of_file();
    }

    /// Drops the results that needed the order of this file.
    fn forget_relations_of_file(&mut self) {
        for (kind, key) in std::mem::take(&mut self.relations_of_file) {
            let mut relation = self.relation_of(kind).borrow_mut();
            relation.set(key, RelationComparisonResult::NONE);
        }
        self.infer_memo.start_file();
    }

    /// The first check of this file evaluates a variable or a function of an
    /// import, and another order can give it another type. This file sees only
    /// that type, and in Go it comes from the check of the import. So this is no
    /// sign: it notes the declaration, and at the end `Pass::settle` compares
    /// the type with the one that the check of its own file gave.
    pub fn note_doubt(&self) -> bool {
        if !self.stops_at_sign || !self.shared_rules.creators {
            return false;
        }
        let Some(resolution) = self.type_resolutions.last() else {
            return false;
        };
        let (declaration, is_function) = match (resolution.target, resolution.property_name) {
            (TypeSystemEntity::Symbol(symbol), TypeSystemPropertyName::TYPE) => {
                let declaration = symbol.value_declaration();
                let is_declared =
                    declaration.is_some() && self.get_merged_symbol(declaration.symbol()) == symbol;
                (if is_declared { declaration } else { Node::NIL }, false)
            }
            (
                TypeSystemEntity::Signature(signature),
                TypeSystemPropertyName::RESOLVED_RETURN_TYPE,
            ) => (signature.declaration(), true),
            _ => return false,
        };
        if declaration.is_nil() {
            return false;
        }
        let file = get_source_file_of_node(declaration);
        if file == self.file_in_check
            || self.compare_nodes(file, self.file_in_check) > 0
            || skip_type_checking(file, false)
        {
            return false;
        }
        let doubt = Doubt {
            declaration,
            is_function,
        };
        let mut doubts = self.doubts.borrow_mut();
        if !doubts.contains(&doubt) {
            doubts.push(doubt);
        }
        self.doubt_level.set(self.type_resolutions.len());
        true
    }

    /// The value of `note_doubt` is there. What its evaluation compared was not
    /// in the order of this file.
    #[cold]
    #[inline(never)]
    pub fn end_doubt(&mut self) {
        self.doubt_level.set(0);
        self.forget_relations_of_file();
    }

    /// The type of `doubt` as a number that is the same in each checker.
    pub fn type_in_doubt(&mut self, doubt: &Doubt) -> u64 {
        let t = if doubt.is_function {
            let signature = self.get_signature_from_declaration(doubt.declaration);
            self.get_return_type_of_signature(signature)
        } else {
            let symbol = self.get_symbol_of_declaration(doubt.declaration);
            self.get_type_of_symbol(symbol)
        };
        self.fingerprint(t, &mut FxHashMap::default())
    }

    /// A number for what the constructors of `t` and its parts got
    /// (`for_each_part`).
    fn fingerprint(&self, t: TypeId, known: &mut FxHashMap<TypeId, u64>) -> u64 {
        use std::hash::{Hash, Hasher};
        if let Some(&number) = known.get(&t) {
            return number;
        }
        let mut hasher = rustc_hash::FxHasher::default();
        if t.number() <= self.start_type_count {
            t.number().hash(&mut hasher);
        } else {
            (t.kind() as u8, t.flags().0).hash(&mut hasher);
            let symbol = t.symbol();
            if symbol.is_some() {
                symbol.name().hash(&mut hasher);
                if let Some(&declaration) = symbol.declarations().first() {
                    let file = get_source_file_of_node(declaration);
                    (file.file_index(), declaration.pos()).hash(&mut hasher);
                }
            }
            if t.kind() == TypeKind::Literal {
                let value = t.literal_value();
                value.map(|value| value_to_string(&value)).hash(&mut hasher);
            }
            // The order of the parts of a union is not a part of its content.
            let is_set = t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION);
            let mut parts = Vec::new();
            self.for_each_part(t, &mut |part| parts.push(part));
            let mut numbers: Vec<u64> = parts
                .into_iter()
                .map(|part| self.fingerprint(part, known))
                .collect();
            if is_set {
                numbers.sort_unstable();
            }
            let alias = t.alias();
            if alias.is_some() {
                alias.symbol().name().hash(&mut hasher);
                for argument in alias.type_arguments().to_vec() {
                    numbers.push(self.fingerprint(argument, known));
                }
            }
            numbers.hash(&mut hasher);
        }
        let number = hasher.finish();
        known.insert(t, number);
        number
    }

    /// Stores the result of a comparison (relater.go:3183 and 3206).
    #[inline]
    pub fn set_relation(
        &mut self,
        kind: RelationKind,
        key: RelationKey,
        result: RelationComparisonResult,
    ) {
        self.relation_of(kind).borrow_mut().set(key, result);
        if result.intersects(self.noted_results) {
            if result.intersects(RelationComparisonResult::READS_ORDER) {
                self.relations_of_file.push((kind, key));
            }
            if self.shared_rules.variances && !self.variance_stack.is_empty() {
                self.ordered_variances.results.push((kind, key));
            }
            if self.failures.is_on && result.intersects(RelationComparisonResult::FAILED) {
                self.failures.made.push((kind, key));
            }
        }
    }

    /// This file uses the known `result` of a comparison, outside of the report
    /// of an error.
    #[inline(never)]
    pub fn note_use(
        &mut self,
        kind: RelationKind,
        key: RelationKey,
        result: RelationComparisonResult,
    ) {
        self.reliability_flags |= result & RelationComparisonResult::READS_ORDER;
        if (result & self.noted_results).intersects(RelationComparisonResult::FAILED) {
            self.failures.note_use((kind, key));
        }
    }

    /// The comparison `key` failed, `result` says. In the report of an error
    /// the check of only this file can take it as related (`Maybe`) when this
    /// file did not make it before: it is compared now, or it needs a
    /// comparison that is. In the first case the error is a sign. In the other
    /// case this makes the comparison again.
    #[inline(never)]
    pub fn known_failure(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        key: RelationKey,
        result: RelationComparisonResult,
        report_errors: bool,
    ) -> RelationComparisonResult {
        let rb = r.borrow();
        if rb.error_node.is_nil() {
            self.failures.note_use((rb.kind, key));
            return result;
        }
        self.failures.uses_other();
        if !self.failures.is_on || self.failures.is_of_this_file((rb.kind, key)) {
            return result;
        }
        if rb.maybe_keys_contain(&key) {
            self.failures.is_unsure = true;
        } else if !report_errors {
            return RelationComparisonResult::NONE;
        }
        result
    }

    /// The report of an error takes a comparison as related that is not done
    /// yet. When a failed result of another file has ended an earlier comparison
    /// of this file, the check of only this file can know that this one failed.
    #[cold]
    #[inline(never)]
    pub fn assume_in_report(&mut self) {
        self.failures.is_unsure |= self.failures.uses_other();
    }

    /// The comparison that starts now can end with an error.
    #[inline]
    pub fn start_report(&mut self) {
        self.failures.is_unsure = false;
    }

    /// The comparison has given an error.
    #[inline]
    pub fn end_report(&mut self) {
        if self.failures.is_unsure {
            self.give_sign();
        }
    }

    /// This file asked for the restrictive form of `t`, which is `result`
    /// (checker.go:25064). When `t` has no other form, this takes its
    /// distributive constraint away. What another file compared before still
    /// has it.
    #[cold]
    #[inline(never)]
    pub fn ask_restrictive_form(&mut self, t: TypeId, result: TypeId) {
        if self.restrictive_in_file.insert(result)
            && result == t
            && t.flags().intersects(TypeFlags::CONDITIONAL)
            && !self.is_of_this_file(t)
        {
            let constraint = t
                .as_conditional_type()
                .resolved_constraint_of_distributive();
            if constraint.is_some() && constraint != self.no_constraint_type {
                self.first_decides();
            }
        }
    }

    /// Is `location` in another file than the alias `symbol`? The emit asks
    /// for the uses of a global `import x = N`. The checker of its file does not
    /// see this one.
    pub fn is_alias_of_other_file(&mut self, symbol: SymbolId, location: Node) -> bool {
        self.shared_rules.uses
            && get_source_file_of_node(self.get_declaration_of_alias_symbol(symbol))
                != get_source_file_of_node(location)
    }

    /// The text of `t` or an inference reads its alias. Go instantiates the type
    /// of a symbol when it has a type variable or is not known yet
    /// (checker.go:21205). So for `a: A<T>` with `type A<T> = 1 | 2`, the first
    /// file that asks decides if the alias is `A<T>` or `A<string>`.
    // PERF: an inference that reads `A<string>` is no sign. It would be one in
    // 37 files of Sentry.
    #[inline]
    pub fn read_alias(&mut self, t: TypeId, for_text: bool) {
        if self.shared_rules.known
            && t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION)
            && self.is_of_other_file(t)
            && (for_text && t.object_flags().intersects(ObjectFlags::ONLY_OTHER_ALIAS)
                || self.has_alias_of_symbol(t))
        {
            self.first_decides();
        }
    }

    /// Has only the alias of `t` a type variable?
    fn has_alias_of_symbol(&mut self, t: TypeId) -> bool {
        !self.could_contain_type_variables(t) && {
            let mut arguments = t.alias().type_arguments().into_iter();
            arguments.any(|argument| self.could_contain_type_variables(argument))
        }
    }

    /// This file asks for the type `t` of a symbol that another file
    /// instantiated. As in `read_alias`: this file can have asked for the type
    /// before the instantiation.
    #[inline(never)]
    pub fn instantiate_for_other_file(&self, t: TypeId) {
        if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION)
            && t.object_flags().intersects(ObjectFlags::ONLY_OTHER_ALIAS)
        {
            self.first_decides();
        }
    }

    /// Did the check of the current file make `t`? A check of only this file
    /// makes the same type at the same step. So what is newer than `t`, or
    /// computed for `t`, is so in each order of the files.
    #[inline(always)]
    pub fn is_of_this_file(&self, t: TypeId) -> bool {
        t.number() > self.file_start
    }

    /// Can another file have made `t`?
    #[inline(always)]
    pub fn is_of_other_file(&self, t: TypeId) -> bool {
        !self.is_of_this_file(t) && t.number() > self.start_type_count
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
    pub fn first_decides(&self) {
        if !self.note_doubt() {
            self.give_sign();
        }
    }

    /// `first_decides` when the type of a declaration does not tell the answer.
    #[cold]
    #[inline(never)]
    pub fn give_sign(&self) {
        if self.shared_rules.creators && !self.first_file_decides.replace(true) {
            // The value of a declaration has the order of its own file.
            let mut imports = self.deciding_imports.borrow_mut();
            imports.extend(self.files_in_evaluation());
        }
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

    /// Has another merged symbol the late bound members of `symbol` too? That is
    /// so when two modules add to one interface under two names. A member goes
    /// to the symbol that is asked first (checker.go:16413), and the check of
    /// the declaration asks another one than a use of the name.
    pub fn shares_late_members(&self, symbol: SymbolId) -> bool {
        let is_checked = |node| !skip_type_checking(get_source_file_of_node(node), false);
        self.merged_twice.contains(&symbol) && symbol.declarations().into_iter().any(is_checked)
    }

    /// `user` uses the private member `prop`, which `mark_property_as_referenced`
    /// notes. At the end of the check of its file, Go reports a member without
    /// a use (checker.go:7313). So a use in another file only counts when Go has
    /// it before that: the check of the file of the member asked for it, or the
    /// same checker checks the other file first (`Pass::wait`). True when the
    /// use does not count here.
    #[cold]
    #[inline(never)]
    pub fn use_in_other_file(&mut self, prop: SymbolId, user: Node) -> bool {
        let user = get_source_file_of_node(user);
        let file = get_source_file_of_node(prop.value_declaration());
        if user == file {
            return false;
        }
        let members = prop.declarations();
        self.uses
            .extend(members.iter().map(|&member| (member, user)));
        !self.checks_again && self.file_in_check != file
    }

    /// The check of the file of `member` found no use. When this checker knows
    /// one from the check of another file, a new checker decides if this file
    /// asks for it too.
    #[inline]
    pub fn has_no_use(&self, member: Node) {
        if self.uses.iter().any(|&(used, _)| used == member) {
            self.first_decides();
        }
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

    /// What the last type of `stack` adds to `flags`, for `side`: `SOURCE` or
    /// `TARGET`. `is_nested` is what Go `isDeeplyNestedType` says. With the
    /// rule `nesting` it is what Go says when each type is newer than the one
    /// before it (`counted_number`).
    #[inline(always)]
    pub fn nested(
        &mut self,
        flags: ExpandingFlags,
        side: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
        is_nested: bool,
    ) -> ExpandingFlags {
        if is_nested || self.shared_rules.creators {
            return self.nested_in_each_order(flags, side, stack, max_depth, is_nested);
        }
        ExpandingFlags::NONE
    }

    #[inline(never)]
    fn nested_in_each_order(
        &mut self,
        flags: ExpandingFlags,
        side: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
        is_nested: bool,
    ) -> ExpandingFlags {
        if stack.len() < max_depth || flags.intersects(side) {
            return ExpandingFlags::NONE;
        }
        let t = stack[stack.len() - 1];
        let nesting = match is_nested {
            true if !self.shared_rules.nesting => Nesting::Yes,
            true if self.shared_rules.values && self.files_in_evaluation().next().is_some() => {
                self.nesting_for_other_file(t, stack, max_depth)
            }
            true => self.nesting(t, stack, max_depth),
            false => Nesting::No,
        };
        let nested = match nesting {
            Nesting::Yes => side,
            Nesting::Cut => side | ExpandingFlags::CUT,
            Nesting::Unsure => side.unsure(),
            // Go keeps only what the first creator of a type reference was
            // (`FROM_TYPE_NODE`, relater.go:849 and 856).
            Nesting::No
                if self.shared_rules.creators
                    && !flags.intersects(side.unsure())
                    && self.is_nested_with_other_creators(t, stack, max_depth) =>
            {
                side.unsure()
            }
            Nesting::No => ExpandingFlags::NONE,
        };
        if is_nested && self.shared_rules.nesting || nested.has_unsure() {
            self.reliability_flags |= RelationComparisonResult::READS_ORDER;
            return nested | ExpandingFlags::READS_ORDER;
        }
        nested
    }

    /// The other files with a declaration that is in evaluation, such as the
    /// initializer of a variable without a type.
    fn files_in_evaluation(&self) -> impl Iterator<Item = Node> {
        self.type_resolutions.iter().filter_map(|resolution| {
            let declaration = match resolution.target {
                TypeSystemEntity::Node(node) => node,
                TypeSystemEntity::Symbol(symbol) => symbol.value_declaration(),
                TypeSystemEntity::Signature(signature) => signature.declaration(),
                TypeSystemEntity::Type(_) => return None,
            };
            if declaration.is_nil() {
                return None;
            }
            let file = get_source_file_of_node(declaration);
            (file != self.file_in_check).then_some(file)
        })
    }

    /// `nesting` in the evaluation of a declaration of another file. The value
    /// stays for all files, and each of them would evaluate it with its own
    /// order. So the order of this file does not count. Where it decides, that
    /// is a sign, and the second check of this file uses its order. The next
    /// file does not get that value (`leaves_order`).
    fn nesting_for_other_file(&mut self, t: TypeId, stack: &[TypeId], max_depth: usize) -> Nesting {
        if self.checks_again {
            self.leaves_order.set(true);
            return self.nesting(t, stack, max_depth);
        }
        let file_start = std::mem::replace(&mut self.file_start, u32::MAX);
        let nesting = self.nesting(t, stack, max_depth);
        self.file_start = file_start;
        nesting
    }

    /// The end of the test for 10 levels of one conditional type
    /// (relater.go:3576 and 3757). It is rare, so a level that depends on the
    /// files that were checked before is a sign at once.
    #[cold]
    #[inline(never)]
    pub fn is_nested_conditional(&mut self, stack: &[TypeId]) -> bool {
        if !self.shared_rules.nesting {
            return true;
        }
        self.reliability_flags |= RelationComparisonResult::READS_ORDER;
        let nesting = self.nesting(stack[stack.len() - 1], stack, 10);
        if matches!(nesting, Nesting::Unsure | Nesting::Cut) {
            self.first_decides();
        }
        nesting != Nesting::No
    }

    /// Go `isDeeplyNestedType` (relater.go:766) for all orders of the types
    /// that other files can have made first.
    ///
    /// Go counts a type of `stack` with the recursion identity of `t` when it
    /// is not older than the one before it. `lowest` is that count in the
    /// order with the fewest, `highest` in the order with the most.
    #[inline(never)]
    fn nesting(&mut self, t: TypeId, stack: &[TypeId], max_depth: usize) -> Nesting {
        // How many levels to go on when it is not known. No types of the 11
        // benchmark projects need more.
        const MORE: usize = 6;
        // How many times a file can go on. Each level can have many
        // comparisons. No file of these projects has 5,000.
        const MANY: u32 = 8_000;
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            let parts = target.types().into_iter();
            let nestings = parts.map(|t| self.nesting(t, stack, max_depth));
            return nestings.max().unwrap_or(Nesting::No);
        }
        let identity = self.get_recursion_identity_from_target(target);
        let mut same: SmallVec<[TypeId; 16]> = SmallVec::new();
        for &t in stack {
            if self.has_matching_recursion_identity(t, identity) {
                same.push(t);
            }
        }
        if same.len() < max_depth {
            return Nesting::No;
        }
        let (mut lowest, mut highest) = (1, 1);
        // A type that is newer than one some steps before it: one of the steps
        // between them goes up.
        let mut counted = 0;
        for i in 1..same.len() {
            highest += usize::from(self.is_newer(same[i], same[i - 1]) != Some(false));
            if (counted..i).any(|j| self.is_newer(same[i], same[j]) == Some(true)) {
                lowest += 1;
                counted = i;
            }
        }
        if highest < max_depth {
            return Nesting::No;
        }
        if lowest >= max_depth {
            return Nesting::Yes;
        }
        self.unsure_levels += 1;
        if self.unsure_levels > MANY {
            Nesting::Cut
        } else if highest < max_depth + MORE {
            Nesting::Unsure
        } else if same
            .windows(2)
            .rev()
            .take(MORE)
            .all(|pair| self.grows_from(pair[1], pair[0]))
        {
            // Each order cuts this at some level, and nothing until here
            // depends on the level.
            Nesting::Yes
        } else {
            Nesting::Cut
        }
    }

    /// The import that can have made `t` first, or nil. When one checker of Go
    /// has both files, it checks the import before the importer, so `t` has
    /// the order of the import.
    fn import_with(&self, t: TypeId) -> Node {
        let import = self.last_import_of(t);
        if import.is_some() && same_checker_in_go(import, self.file_in_check) {
            import
        } else {
            Node::NIL
        }
    }

    /// The last import with a declaration of a name in `t`, or nil. Only a file
    /// that comes after the declarations of all names in `t` can make `t`. So
    /// there is none when this file has one of them.
    fn last_import_of(&self, t: TypeId) -> Node {
        if !self.shared_rules.imports || self.checks_again || t.number() <= self.start_type_count {
            return Node::NIL;
        }
        let known = self.last_files.borrow().get(&t).copied();
        let last = known.unwrap_or_else(|| {
            let mut last = Node::NIL;
            self.last_file_of(t, &mut last, &mut 200);
            self.last_files.borrow_mut().insert(t, last);
            last
        });
        let is_before = last.is_some()
            && self.file_in_check.is_some()
            && self.compare_nodes(last, self.file_in_check) < 0;
        if is_before { last } else { Node::NIL }
    }

    /// Sets `last` to the last checked file with a declaration of a name in `t`.
    fn last_file_of(&self, t: TypeId, last: &mut Node, budget: &mut u32) {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let symbol = t.symbol();
        if symbol.is_some()
            && let Some(&declaration) = symbol.declarations().first()
        {
            let file = get_source_file_of_node(declaration);
            if file != *last
                && (last.is_nil() || self.compare_nodes(*last, file) < 0)
                && !skip_type_checking(file, false)
            {
                *last = file;
            }
        }
        self.for_each_part(t, &mut |part| self.last_file_of(part, last, budget));
    }

    /// `first_decides` when an import can have given `t` another value or
    /// another place.
    pub fn import_decides(&self, t: TypeId) {
        if self.import_with(t).is_some() {
            self.order_decides(&[&[t]]);
        }
    }

    /// `first_decides` when an import can have asked for one of these unique
    /// symbols. Go counts the symbols of all checkers together
    /// (`GetSymbolId`), so another checker can have the import.
    pub fn symbol_order_decides(&self, types: [TypeId; 2]) {
        let imports = types.map(|t| self.last_import_of(t));
        let mut imports = imports.into_iter().filter(|import| import.is_some());
        if !self.first_file_decides.get() {
            self.deciding_imports.borrow_mut().extend(imports.clone());
        }
        if imports.next().is_some() {
            self.give_sign();
        }
    }

    /// `first_decides` where the order of the types in these stacks decides.
    /// The imports that can have made them are checked before the second check
    /// of this file.
    pub fn order_decides(&self, stacks: &[&[TypeId]]) {
        if self.note_doubt() {
            return;
        }
        if !self.first_file_decides.get() {
            let types = stacks.iter().copied().flatten();
            let imports = types.map(|&t| self.import_with(t));
            self.deciding_imports
                .borrow_mut()
                .extend(imports.filter(|import| import.is_some()));
        }
        self.first_decides();
    }

    /// Is `t` newer than `last` or the same (relater.go:783), also when other
    /// files were checked before? `None` when that depends on those files.
    fn is_newer(&self, t: TypeId, last: TypeId) -> Option<bool> {
        let (number, last_number) = (t.number(), last.number());
        let (oldest, newest) = match number < last_number {
            true => (t, last),
            false => (last, t),
        };
        if t == last || !self.is_of_other_file(oldest) && self.import_with(newest).is_nil() {
            Some(number >= last_number)
        } else if self.is_made_from(t, last, &mut 200) || is_declared_conditional(last) {
            Some(true)
        } else if self.is_made_from(last, t, &mut 200) {
            Some(false)
        } else {
            None
        }
    }

    /// Is `part` in `t` (`for_each_part`)? Then it is older in each order.
    /// `budget` is how many types this looks at.
    fn is_made_from(&self, t: TypeId, part: TypeId, budget: &mut u32) -> bool {
        // The types of one checker: an older one cannot have a newer part.
        if t.number() <= part.number() || *budget == 0 {
            return false;
        }
        *budget -= 1;
        let mut found = false;
        self.for_each_part(t, &mut |p| {
            found = found || p == part || self.is_made_from(p, part, budget);
        });
        found
    }

    /// Are `t` and `last` instantiations of one generic type, `t` with
    /// arguments that are made from those of `last`? That is a recursion that
    /// does not end: `F<T>` that has an `F<G<T>>`, or an `F<[...T, K]>`.
    fn grows_from(&self, t: TypeId, last: TypeId) -> bool {
        let (Some((generic, new)), Some((last_generic, old))) =
            (instantiation_of(t), instantiation_of(last))
        else {
            return false;
        };
        generic == last_generic
            && new.len() == old.len()
            && new != old
            && new.iter().zip(&old).all(|(&new, &old)| {
                new == old
                    || self.is_made_from(new, old, &mut 200)
                    || self.is_tuple_type(new)
                        && self.is_tuple_type(old)
                        && has_more_elements(new, old)
            })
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
        let mut last = None;
        for &t in stack {
            if self.has_origin(t, origin) {
                let is_newer = last.is_none_or(|last| self.is_newer(t, last) != Some(false));
                count += usize::from(is_newer);
                last = Some(t);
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
