//! Debug builds: computes final facts a second time. Not in Go.
//!
//! A final fact must not depend on what its checker was doing when it
//! computed it (`frames.rs`). `GOPORT_RECHECK=<part>:<seed>[:<file>]` tests
//! that for one of `part` facts, in a store. When the last file is checked,
//! nothing is unfinished. Then the slot of the fact is made empty, the fact is
//! computed again, and the two values must have the same content.
//! Each difference is a line. Direct ones go to the error output, or all go to
//! `file`, with counts:
//!
//! - `direct`: the value was final at once. A read of unfinished state has no
//!   `depends_on`, or the code asks what is known already;
//! - `group`: the value was a part of a computation that its caller had
//!   begun. Go has such values too: they depend on where the checker enters
//!   the cycle.
//!
//! `twice` lines compare the value of a slot with one that came later and was
//! dropped: of another thread, or of a computation that has asked for its own
//! fact again. `insert` lines do that for the types of `Table::insert`, also
//! what the key does not decide: the order and the origin of a union, an alias.
//! They need more than one thread.
//!
//! A program that reaches a limit is not tested: its store is dropped, because
//! values of a limit are in it (`shared_rules.rs`).

use crate::checker::checker_p01::{SIGNATURE_KEY_BASE, SIGNATURE_KEY_ERASED};
use crate::checker::frames::*;
use crate::checker::relater_p1::RelationKind;
use crate::checker::tables::{DROPPED, Dropped};
use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::list::{List, Scalar, Word};
use std::fmt::Write as _;
use std::panic::Location;
use std::sync::{Mutex, OnceLock, PoisonError};

/// The arguments of a computation whose slot has only a hash of them.
#[derive(Clone)]
pub(crate) enum Call {
    ObjectType(TypeId, MapperId, TypeAliasId),
    ConditionalType(TypeId, MapperId, bool, TypeAliasId),
    TypeAlias(SymbolId, Vec<TypeId>, TypeAliasId),
    Union(Vec<TypeId>, UnionReduction, TypeAliasId),
    Intersection(Vec<TypeId>, IntersectionFlags, TypeAliasId),
    Subtypes(Vec<TypeId>, bool),
    Related(TypeId, TypeId, RelationKind),
}

/// What a fact is about, for the report.
#[derive(Clone, Copy)]
enum Subject {
    None,
    Type(TypeId),
    Symbol(SymbolId),
    Signature(SignatureId),
    Node(Node),
}

/// The part, the seed and the file.
pub(crate) fn settings() -> Option<&'static (u64, u64, Option<String>)> {
    static SETTINGS: OnceLock<Option<(u64, u64, Option<String>)>> = OnceLock::new();
    let read = || {
        let text = std::env::var("GOPORT_RECHECK").ok()?;
        let mut words = text.splitn(3, ':');
        let part = words.next()?.parse().ok().filter(|&part| part > 0)?;
        let seed = words.next().and_then(|seed| seed.parse().ok());
        Some((part, seed.unwrap_or(0), words.next().map(str::to_string)))
    };
    SETTINGS.get_or_init(read).as_ref()
}

/// What the test needs to know of a checker, for one file.
#[derive(Default)]
pub(crate) struct Recheck {
    /// The chosen facts, and whether each came out of a group.
    places: Vec<(Place, bool)>,
    /// The same for fields, by `Slot::code`.
    fields: FxHashMap<u64, bool>,
    calls: FxHashMap<u64, Call>,
    /// The value of a slot, a later one, and whether that one was in a group.
    twice: FxHashMap<u64, (u32, u32, bool)>,
    types: Vec<TypeId>,
    signatures: Vec<SignatureId>,
    symbols: Vec<SymbolId>,
    dropped: Vec<Dropped>,
    /// The program is checked again without this store.
    is_dropped: bool,
    report: Report,
}

/// The notes of the files that are checked.
static NOTES: Mutex<Vec<Box<Recheck>>> = Mutex::new(Vec::new());

impl Recheck {
    pub(crate) fn new() -> Option<Box<Self>> {
        settings().map(|_| Box::default())
    }

    fn chooses(code: u64) -> bool {
        settings().is_some_and(|(part, seed, _)| {
            (code ^ seed).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32 <= u64::from(u32::MAX) / part
        })
    }

    /// A slot has its final value.
    pub(crate) fn note_final(&mut self, place: Place, code: u64, in_group: bool) {
        if !Self::chooses(code) || matches!(place, Place::Report(_)) {
        } else if let Place::Field(_) = place {
            self.fields.insert(code, in_group);
        } else {
            self.places.push((place, in_group));
        }
    }

    /// The slot has the value `first`, so `second` is dropped.
    pub(crate) fn note_twice(&mut self, code: u64, first: u32, second: u32, in_group: bool) {
        if first != second && Self::chooses(code) {
            let _ = self.twice.entry(code).or_insert((first, second, in_group));
        }
    }

    pub(crate) fn note_call(&mut self, code: u64, call: Call) {
        if Self::chooses(code) {
            self.calls.insert(code, call);
        }
    }

    pub(crate) fn note_type(&mut self, t: TypeId) {
        self.types.push(t);
    }

    pub(crate) fn note_signature(&mut self, signature: SignatureId) {
        self.signatures.push(signature);
    }

    fn add(&mut self, other: Self) {
        self.places.extend(other.places);
        self.fields.extend(other.fields);
        self.calls.extend(other.calls);
        self.twice.extend(other.twice);
        self.types.extend(other.types);
        self.signatures.extend(other.signatures);
        self.symbols.extend(other.symbols);
        self.dropped.extend(other.dropped);
        self.is_dropped |= other.is_dropped;
    }
}

/// A copy of the members of a type.
#[derive(Default)]
struct Parts {
    members: Vec<(Name, SymbolId)>,
    signatures: List<SignatureId>,
    call_signature_count: i32,
    index_infos: List<IndexInfoId>,
}

/// All words of an object.
fn words_of(t: TypeId) -> impl Iterator<Item = Fact<u32>> {
    (0..t.kind().bytes() / 4).map(move |i| Fact::at(t.bits(), i * 4))
}

impl Checker {
    /// The check of a file has ended. `is_last`: no other checker runs, and
    /// the chosen facts of all files are computed again.
    pub(crate) fn recheck_facts(&mut self, is_last: bool) {
        let Some(mut recheck) = self.recheck.take() else {
            return;
        };
        recheck.symbols = self.links.symbols.take();
        recheck.dropped = DROPPED.take();
        recheck.is_dropped = self.limit_decides.get() || self.first_file_decides.get();
        let mut notes = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_last {
            notes.push(recheck);
            return;
        }
        let r = &mut *recheck;
        for other in notes.drain(..) {
            r.add(*other);
        }
        drop(notes);
        if r.is_dropped {
            return;
        }
        // It makes slots empty that other threads have filled.
        goport_cell::writers::stop();
        // A second computation that meets a sign of `shared_rules.rs` stops
        // nothing: the types of all later ones would be errors.
        let is_stopped = self.is_stopped.take();
        self.end_file();
        for (first, second, place) in std::mem::take(&mut r.dropped) {
            self.compare_dropped(r, first, second, place);
        }
        // First the variances: a relation of their marker types that is
        // computed alone does not know that it is unreliable.
        for symbol in std::mem::take(&mut r.symbols) {
            self.recheck_symbol(r, symbol);
        }
        for (place, in_group) in std::mem::take(&mut r.places) {
            self.recheck_place(r, place, in_group);
        }
        for t in std::mem::take(&mut r.types) {
            self.recheck_type(r, t);
        }
        for sig in std::mem::take(&mut r.signatures) {
            self.recheck_signature(r, sig);
        }
        self.is_stopped = is_stopped;
        r.report.print();
    }

    fn compare_dropped(&mut self, r: &mut Recheck, a: TypeId, b: TypeId, place: &Location) {
        if a.kind() == TypeKind::Union && a.flags().intersects(TypeFlags::ENUM_LITERAL) {
            // Each thread that asks for an enum sets this after the insert.
            return;
        }
        let mut same = Same::new(&r.fields);
        same.is_exact = true;
        let is_same = self.alone(|c| c.same_type(&mut same, a, b));
        let why = same.why;
        r.report.count("insert", false, true, is_same);
        if !is_same {
            let subject = self.alone(|c| c.text_of(Subject::Type(a)));
            let line = format!("RECHECK insert {place} | {subject} | {why}");
            r.report.line(&line);
        }
    }

    fn recheck_type(&mut self, r: &mut Recheck, t: TypeId) {
        let mut test = |what, slot: Fact<TypeId>, get: fn(&mut Self, TypeId) -> TypeId| {
            self.recheck_field(r, what, slot, Subject::Type(t), |c| {
                get(c, t);
            });
        };
        let kind = t.kind();
        if kind as u8 > TypeKind::UniqueESSymbol as u8 {
            test("base constraint", t.resolved_base_constraint(), |c, t| {
                c.get_resolved_base_constraint(t)
            });
        }
        match kind {
            TypeKind::TypeParameter => {
                // `report_relation_error` gives a clone another constraint.
                if t.as_type_parameter().target().is_nil()
                    || t.as_type_parameter().mapper().is_some()
                {
                    test(
                        "constraint",
                        t.type_parameter_constraint(),
                        Self::get_constraint_from_type_parameter,
                    );
                }
                test(
                    "default type",
                    t.resolved_default_type(),
                    Self::get_resolved_type_parameter_default,
                );
            }
            TypeKind::Conditional => {
                test(
                    "true type",
                    t.resolved_true_type(),
                    Self::get_true_type_from_conditional_type,
                );
                test(
                    "false type",
                    t.resolved_false_type(),
                    Self::get_false_type_from_conditional_type,
                );
                test(
                    "inferred true type",
                    t.resolved_inferred_true_type(),
                    Self::get_inferred_true_type_from_conditional_type,
                );
                test(
                    "default constraint",
                    t.resolved_default_constraint(),
                    Self::get_default_constraint_of_conditional_type,
                );
                test(
                    "distributive constraint",
                    t.resolved_constraint_of_distributive(),
                    Self::get_constraint_of_distributive_conditional_type,
                );
            }
            TypeKind::Mapped => {
                test(
                    "constraint type",
                    t.mapped_constraint_type(),
                    Self::get_constraint_type_from_mapped_type,
                );
                test(
                    "name type",
                    t.mapped_name_type(),
                    Self::get_name_type_from_mapped_type,
                );
                test(
                    "template type",
                    t.template_type(),
                    Self::get_template_type_from_mapped_type,
                );
                test(
                    "modifiers type",
                    t.modifiers_type(),
                    Self::get_modifiers_type_from_mapped_type,
                );
                test(
                    "apparent type",
                    t.resolved_apparent_type(),
                    Self::get_apparent_type_of_mapped_type,
                );
            }
            TypeKind::EvolvingArray => test(
                "final array type",
                t.final_array_type(),
                Self::get_final_array_type,
            ),
            TypeKind::Interface => {
                test(
                    "base constructor type",
                    t.resolved_base_constructor_type(),
                    Self::get_base_constructor_type_of_class,
                );
                let slot = t.resolved_base_types();
                self.recheck_field(r, "base types", slot, Subject::Type(t), |c| {
                    c.get_base_types(t);
                });
                let slot = t.resolved_declared_members();
                self.recheck_field(r, "declared members", slot, Subject::Type(t), |c| {
                    c.resolve_declared_members(t);
                });
            }
            TypeKind::Union => {
                test(
                    "reduced type",
                    t.resolved_reduced_type(),
                    Self::get_reduced_type,
                );
                self.recheck_field(r, "key property", t.key_property(), Subject::Type(t), |c| {
                    c.get_key_property_name(t);
                });
            }
            TypeKind::Intersection => {
                test("apparent type", t.resolved_apparent_type(), |c, t| {
                    c.get_apparent_type_of_intersection_type(t, t)
                });
            }
            TypeKind::TypeReference => {
                let slot = t.resolved_type_arguments();
                self.recheck_field(r, "type arguments", slot, Subject::Type(t), |c| {
                    c.get_type_arguments(t);
                });
            }
            _ => {}
        }
        if matches!(kind, TypeKind::Union | TypeKind::Intersection) {
            let slot = t.resolved_properties();
            self.recheck_field(r, "properties", slot, Subject::Type(t), |c| {
                c.get_properties_of_union_or_intersection_type(t);
            });
        }
    }

    fn recheck_signature(&mut self, r: &mut Recheck, sig: SignatureId) {
        let subject = Subject::Signature(sig);
        self.recheck_field(r, "return type", sig.resolved_return_type(), subject, |c| {
            c.get_return_type_of_signature(sig);
        });
        self.recheck_field(
            r,
            "type predicate",
            sig.resolved_type_predicate(),
            subject,
            |c| {
                c.get_type_predicate_of_signature(sig);
            },
        );
        let count = sig.resolved_min_argument_count();
        self.recheck_field(r, "min argument count", count, subject, |c| {
            c.get_min_argument_count_ex(sig, MinArgumentCountFlags::NONE);
        });
        let isolated = sig.isolated_signature_type();
        self.recheck_field(r, "isolated signature type", isolated, subject, |c| {
            c.get_or_create_type_from_signature(sig);
        });
    }

    fn recheck_symbol(&mut self, r: &mut Recheck, symbol: SymbolId) {
        // Who makes such a symbol gives it its type.
        let is_given = symbol.flags().intersects(SymbolFlags::TRANSIENT)
            && !symbol.check_flags().intersects(
                CheckFlags::INSTANTIATED
                    | CheckFlags::SYNTHETIC
                    | CheckFlags::REVERSE_MAPPED
                    | CheckFlags::DEFERRED_TYPE
                    | CheckFlags::MAPPED,
            );
        if is_given {
            return;
        }
        let subject = Subject::Symbol(symbol);
        let links = self.value_symbol_links_without_id(symbol);
        self.recheck_field(r, "type of a symbol", links.resolved_type(), subject, |c| {
            c.get_type_of_symbol(symbol);
        });
        self.recheck_field(r, "write type", links.write_type(), subject, |c| {
            c.get_write_type_of_symbol(symbol);
        });
        let alias = self.find_type_alias_links(symbol);
        self.recheck_field(r, "type of an alias", alias.declared_type(), subject, |c| {
            c.get_declared_type_of_type_alias(symbol);
        });
        let alias = self.find_alias_symbol_links(symbol);
        self.recheck_field(
            r,
            "immediate target",
            alias.immediate_target(),
            subject,
            |c| {
                c.get_immediate_aliased_symbol(symbol);
            },
        );
        self.recheck_field(r, "alias target", alias.alias_target(), subject, |c| {
            c.resolve_alias(symbol);
        });
        let variances = self.find_variance_links(symbol).variances();
        self.recheck_field(r, "variances", variances, subject, |c| {
            if symbol.flags().intersects(SymbolFlags::TYPE_ALIAS) {
                c.get_alias_variances(symbol);
            } else {
                let t = c.get_declared_type_of_symbol(symbol);
                c.get_variances(t);
            }
        });
    }

    /// Computes the fact in a field again, when it is chosen.
    fn recheck_field<T: SameValue>(
        &mut self,
        r: &mut Recheck,
        what: &'static str,
        slot: Fact<T>,
        subject: Subject,
        compute: impl FnOnce(&mut Self),
    ) {
        // An object without the record of the field has a nil slot.
        if let Some(&in_group) = r.fields.get(&slot.key()) {
            self.recheck_slot(r, what, slot, in_group, subject, compute);
        }
    }

    /// Makes the slot empty, computes its fact again and compares.
    fn recheck_slot<S: Slot>(
        &mut self,
        r: &mut Recheck,
        what: &'static str,
        slot: S,
        in_group: bool,
        subject: Subject,
        compute: impl FnOnce(&mut Self),
    ) where
        S::Value: SameValue,
    {
        let old = self.get_final(slot);
        if old.to_bits() == 0 {
            return;
        }
        if let Some((first, second, in_group)) = r.twice.remove(&slot.code()) {
            let [first, second] = [first, second].map(S::Value::from_bits);
            let mut same = Same::new(&r.fields);
            let is_same =
                in_group && second.is_mark() || self.alone(|c| first.same(second, c, &mut same));
            let why = same.why;
            if !is_same {
                let subject = self.alone(|c| c.text_of(subject));
                let group = if in_group { " (group)" } else { "" };
                let line = format!("RECHECK twice{group} {what} | {subject} | {why}");
                r.report.line(&line);
            }
        }
        self.erase(slot.place());
        self.first_file_decides.set(false);
        self.alone(compute);
        // A program that does this is checked again without the store.
        let new = if self.first_file_decides.get() {
            S::Value::from_bits(0)
        } else {
            self.get_final(slot)
        };
        self.erase(slot.place());
        slot.store(self, old);
        if let Place::Related(Related(kind, _)) = slot.place() {
            self.relation_of(kind).borrow_mut().again = None;
        }
        let mut same = Same::new(&r.fields);
        let is_same = new.to_bits() == 0 || self.alone(|c| old.same(new, c, &mut same));
        let mut why = same.why;
        r.report.count(what, in_group, new.to_bits() != 0, is_same);
        if !is_same {
            if why.is_empty() {
                why = format!("{:#x} / {:#x}", old.to_bits(), new.to_bits());
            }
            let subject = self.alone(|c| c.text_of(subject));
            r.report.add(what, in_group, &subject, &why);
        }
    }

    /// The same for the members of a type: they are several of its words.
    fn recheck_members(&mut self, r: &mut Recheck, t: TypeId, in_group: bool) {
        let words: Vec<u32> = words_of(t).map(|word| word.ready().unwrap_or(0)).collect();
        let old = self.alone(|c| c.parts_of(t));
        self.erase(Members(t).place());
        self.alone(|c| {
            c.resolve_structured_type_members(t);
        });
        let is_final = t.known_members().is_some();
        let new = self.alone(|c| c.parts_of(t));
        for (word, old) in words_of(t).zip(words) {
            if word.ready().unwrap_or(0) != old {
                word.init(old);
            }
        }
        let mut same = Same::new(&r.fields);
        let is_same = !is_final || self.alone(|c| c.same_parts(&mut same, &old, &new));
        r.report.count("Members", in_group, is_final, is_same);
        if !is_same {
            let subject = self.alone(|c| c.type_to_string(t));
            r.report.add("Members", in_group, &subject, &same.why);
        }
    }

    fn parts_of(&mut self, t: TypeId) -> Parts {
        let members = self.resolve_structured_type_members(t);
        Parts {
            members: self.get_members(members).iter().collect(),
            signatures: members.signatures(),
            call_signature_count: members.call_signature_count(),
            index_infos: members.index_infos(),
        }
    }

    /// Computes the fact in a slot that is no field again.
    fn recheck_place(&mut self, r: &mut Recheck, place: Place, in_group: bool) {
        let what = place.kind_name();
        let call = match place {
            Place::Instantiation(slot) => r.calls.get(&slot.code()),
            Place::Intersection(slot) => r.calls.get(&slot.code()),
            Place::UnionOfUnion(slot) => r.calls.get(&slot.code()),
            Place::SubtypeReduction(slot) => r.calls.get(&slot.code()),
            Place::Related(slot) => r.calls.get(&slot.code()),
            _ => None,
        };
        let call = call.cloned();
        let of = Subject::Type;
        macro_rules! test {
            ($slot:expr, $subject:expr, |$c:ident| $compute:expr) => {
                self.recheck_slot(r, what, $slot, in_group, $subject, |$c| {
                    $compute;
                })
            };
        }
        match place {
            Place::Instantiation(slot) => {
                let subject = match call {
                    Some(Call::ObjectType(t, ..) | Call::ConditionalType(t, ..)) => of(t),
                    Some(Call::TypeAlias(symbol, ..)) => Subject::Symbol(symbol),
                    _ => return,
                };
                test!(slot, subject, |c| c.call(call));
            }
            Place::Intersection(slot) => test!(slot, Subject::None, |c| c.call(call)),
            Place::UnionOfUnion(slot) => test!(slot, of(slot.0.id1), |c| c.call(call)),
            Place::SubtypeReduction(slot) => test!(slot, Subject::None, |c| c.call(call)),
            Place::Related(slot) => {
                if let Some(Call::Related(source, ..)) = call {
                    test!(slot, of(source), |c| c.call(call));
                }
            }
            Place::CachedType(slot) => {
                // One name for each kind.
                static NAMES: OnceLock<Vec<String>> = OnceLock::new();
                let names = || (0..64).map(|i| format!("CachedType {i}")).collect();
                let what = &NAMES.get_or_init(names)[slot.0.kind.0 as usize];
                let (kind, t) = (slot.0.kind, slot.0.type_id);
                self.recheck_slot(r, what, slot, in_group, of(t), |c| {
                    c.cached_type_again(kind, t);
                });
            }
            Place::CachedSignature(slot) => {
                let (sig, key) = (slot.0.sig, slot.0.key);
                let get = if key == SIGNATURE_KEY_ERASED {
                    Self::get_erased_signature
                } else if key == SIGNATURE_KEY_BASE {
                    Self::get_base_signature
                } else {
                    // It depends only on its key.
                    return;
                };
                test!(slot, Subject::Signature(sig), |c| get(c, sig));
            }
            Place::NarrowedType(slot) => {
                let key = slot.0;
                test!(slot, of(key.t), |c| c.get_narrowed_type(
                    key.t,
                    key.candidate,
                    key.assume_true,
                    key.check_derived
                ));
            }
            Place::AssignmentReduced(slot) => {
                let key = slot.0;
                test!(slot, of(key.id1), |c| c
                    .get_assignment_reduced_type(key.id1, key.id2));
            }
            Place::ReverseMapped(slot) => {
                let key = slot.0;
                test!(slot, of(key.source_id), |c| c.infer_reverse_mapped_type(
                    key.source_id,
                    key.target_id,
                    key.constraint_id
                ));
            }
            Place::ReverseHomomorphicMapped(slot) => {
                let key = slot.0;
                test!(slot, of(key.source_id), |c| c
                    .infer_type_for_homomorphic_mapped_type(
                        key.source_id,
                        key.target_id,
                        key.constraint_id
                    ));
            }
            Place::PropertiesType(slot) => {
                let key = slot.0;
                test!(slot, of(key.type_id), |c| c
                    .get_literal_type_from_properties(
                        key.type_id,
                        key.include,
                        key.include_origin
                    ));
            }
            Place::IterationTypesOf(slot) => {
                let key = slot.0;
                test!(slot, of(key.type_id), |c| c
                    .get_iteration_types_of_iterable(
                        key.type_id,
                        key.use_,
                        Node::NIL
                    ));
            }
            // For a function the value has a context that the slot does not
            // name (`check_function_expression_or_object_literal_method`).
            Place::ContextFreeType(slot) if is_function_like(slot.0) => {}
            // The same for the operand of an assertion.
            Place::AssertedType(_) => {}
            Place::ContextFreeType(slot) => {
                test!(slot, Subject::Node(slot.0), |c| c
                    .get_context_free_type_of_expression(slot.0));
            }
            Place::DiscriminatedContextualType(slot) => {
                let (node, t) = (slot.0.node_id, slot.0.type_id);
                let discriminate = if is_jsx_attributes(node) {
                    Self::discriminate_contextual_type_by_jsx_attributes
                } else {
                    Self::discriminate_contextual_type_by_object_members
                };
                test!(slot, of(t), |c| discriminate(c, node, t));
            }
            Place::InstantiationExpressionType(slot) => {
                let (node, t) = (slot.0.node_id, slot.0.type_id);
                test!(slot, of(t), |c| c
                    .get_instantiation_expression_type(t, node));
            }
            Place::ModuleImportAttributes(slot) => {
                test!(slot, Subject::Symbol(slot.0), |c| c
                    .get_type_of_module_import_attributes(slot.0));
            }
            Place::EnumRelation(slot) => {
                let key = slot.0;
                test!(slot, Subject::Symbol(key.source_id), |c| c
                    .is_enum_type_related_to(key.source_id, key.target_id, None));
            }
            Place::UnionProperty(slot) => {
                test!(slot, of(slot.t), |c| c
                    .get_union_or_intersection_property_key(
                        slot.t,
                        slot.name.into(),
                        slot.without_augment
                    ));
            }
            Place::GenericKind(slot) => {
                test!(slot, of(slot.0), |c| c.get_generic_object_flags(slot.0));
            }
            Place::UnknownLikeUnion(slot) => {
                test!(slot, of(slot.0), |c| c.is_unknown_like_union_type(slot.0));
            }
            Place::ReducedIntersection(slot) => {
                test!(slot, of(slot.0), |c| c.get_reduced_type(slot.0));
            }
            Place::Discriminant(slot) => {
                let links = self.value_symbol_links_without_id(slot.0);
                let t = links.containing_type();
                if t.is_some() {
                    let name = slot.0.name();
                    test!(slot, of(t), |c| c
                        .is_discriminant_property_key(t, name.into()));
                }
            }
            Place::NodeType(slot) => {
                let node = slot.0;
                test!(slot, Subject::Node(node), |c| {
                    if is_computed_property_name(node) {
                        c.check_computed_property_name(node);
                    } else if is_type_node(node)
                        && (!is_expression_with_type_arguments(node)
                            || is_heritage_clause(node.parent())
                            || is_js_doc_node(node.parent()))
                    {
                        c.get_type_from_type_node(node);
                    } else if is_expression(node) {
                        c.check_expression_cached(node);
                    }
                });
            }
            Place::NodeSignature(slot) => {
                let node = slot.0;
                test!(slot, Subject::Node(node), |c| {
                    if is_call_like_expression(node) {
                        c.get_resolved_signature(node, None, CheckMode::NORMAL);
                    } else {
                        c.get_signature_from_declaration(node);
                    }
                });
            }
            Place::NodeSymbol(slot) => {
                let node = slot.0;
                if is_identifier(node) && is_expression_node(node) {
                    test!(slot, Subject::Node(node), |c| c.get_resolved_symbol(node));
                }
            }
            Place::InitializerIsUndefined(slot) => {
                test!(slot, Subject::Node(slot.0), |c| c
                    .parameter_initializer_contains_undefined(slot.0));
            }
            Place::Members(slot) => self.recheck_members(r, slot.0, in_group),
            // The walk of a loop ends with its statement. Contextual types of
            // parameters, values of enums, assignments and merged symbols are
            // effects of a larger step. An error is no fact (`note_final`).
            Place::Field(_)
            | Place::Report(_)
            | Place::FlowLoopType(_)
            | Place::FlowLoopTrail(_)
            | Place::ContextChecked(_)
            | Place::EnumValues(_)
            | Place::AssignmentsMarked(_)
            | Place::Reported(_)
            | Place::Merged(_) => {}
        }
    }

    fn cached_type_again(&mut self, kind: CachedTypeKind, t: TypeId) {
        type K = CachedTypeKind;
        match kind {
            K::LITERAL_UNION_BASE_TYPE => self.get_base_type_of_literal_type_union(t),
            K::WIDENED => self.get_widened_type(t),
            K::PERMISSIVE_INSTANTIATION => self.get_permissive_instantiation(t),
            K::RESTRICTIVE_INSTANTIATION => self.get_restrictive_instantiation(t),
            K::SIMPLIFIED_CONDITIONAL_TYPE_FOR_WRITING => {
                self.get_simplified_conditional_type(t, true)
            }
            K::SIMPLIFIED_CONDITIONAL_TYPE_FOR_READING => {
                self.get_simplified_conditional_type(t, false)
            }
            K::INDEXED_ACCESS_FOR_WRITING => self.get_simplified_indexed_access_type(t, true),
            K::INDEXED_ACCESS_FOR_READING => self.get_simplified_indexed_access_type(t, false),
            K::EQUIVALENT_BASE_TYPE => self.get_single_base_for_non_augmenting_subtype(t),
            K::REGULAR_OBJECT_LITERAL => self.get_regular_type_of_object_literal(t),
            K::PROMISED_TYPE_OF_PROMISE => self.get_promised_type_of_promise(t),
            K::AWAITED_TYPE => self.get_awaited_type_no_alias(t),
            K::NON_DISTRIBUTED_CONDITIONAL_TYPE => self.get_non_distributed_conditional_type(t),
            // The others depend only on their key.
            _ => t,
        };
    }

    fn call(&mut self, call: Option<Call>) {
        match call {
            None => {}
            Some(Call::ObjectType(t, mapper, alias)) => {
                self.get_object_type_instantiation(t, mapper, alias);
            }
            Some(Call::ConditionalType(t, mapper, for_constraint, alias)) => {
                self.get_conditional_type_instantiation(t, mapper, for_constraint, alias);
            }
            Some(Call::TypeAlias(symbol, type_arguments, alias)) => {
                self.get_type_alias_instantiation(symbol, &type_arguments, alias);
            }
            Some(Call::Union(types, reduction, alias)) => {
                self.get_union_type_ex(&types, reduction, alias, TypeId::NIL);
            }
            Some(Call::Intersection(types, flags, alias)) => {
                self.get_intersection_type_ex(&types, flags, alias);
            }
            Some(Call::Subtypes(types, has_object_types)) => {
                self.remove_subtypes(&mut types.into_iter().collect(), has_object_types);
            }
            Some(Call::Related(source, target, kind)) => {
                self.is_type_related_to_kind(source, target, kind);
            }
        }
    }

    /// The slot has no value again.
    fn erase(&mut self, place: Place) {
        let without = |t: TypeId, flags| t.set_object_flags(t.object_flags().without(flags));
        match place {
            Place::GenericKind(GenericKind(t)) => {
                without(
                    t,
                    ObjectFlags::IS_GENERIC_TYPE_COMPUTED | ObjectFlags::IS_GENERIC_TYPE,
                );
            }
            Place::UnknownLikeUnion(UnknownLikeUnion(t)) => {
                without(
                    t,
                    ObjectFlags::IS_UNKNOWN_LIKE_UNION_COMPUTED
                        | ObjectFlags::IS_UNKNOWN_LIKE_UNION,
                );
            }
            Place::ReducedIntersection(ReducedIntersection(t)) => {
                without(
                    t,
                    ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED
                        | ObjectFlags::IS_NEVER_INTERSECTION,
                );
            }
            Place::Discriminant(Discriminant(symbol)) => {
                let flags = CheckFlags::IS_DISCRIMINANT_COMPUTED | CheckFlags::IS_DISCRIMINANT;
                symbol.set_check_flags(symbol.check_flags().without(flags));
            }
            Place::InitializerIsUndefined(InitializerIsUndefined(node)) => {
                let links = self.node_links(node);
                let flags = NodeCheckFlags::INITIALIZER_IS_UNDEFINED_COMPUTED
                    | NodeCheckFlags::INITIALIZER_IS_UNDEFINED;
                links.flag_bits().init(links.flags().without(flags));
            }
            // A relation of a store keeps its first result.
            Place::Related(Related(kind, key)) => {
                let again = Some((key, RelationComparisonResult::NONE));
                self.relation_of(kind).borrow_mut().again = again;
            }
            // A symbol table has no nil values.
            Place::UnionProperty(slot) => {
                let cache = self.property_cache_table(slot.t, slot.without_augment);
                cache.delete(slot.name);
            }
            Place::Members(Members(t)) => {
                place.store(self, 0);
                // Who gives this word its value gives all others too.
                ResolvedMembers::of(t.bits()).set_signatures_list(List::NIL);
            }
            _ => place.store(self, 0),
        }
    }

    fn text_of(&mut self, subject: Subject) -> String {
        match subject {
            Subject::None => String::new(),
            Subject::Type(t) if t.is_nil() => "nil".to_string(),
            Subject::Type(t) => {
                let text: String = self.type_to_string(t).chars().take(200).collect();
                if t.symbol().is_nil() {
                    return text;
                }
                format!("{text} {}", place_of_symbol(t.symbol()))
            }
            Subject::Symbol(symbol) if symbol.is_nil() => "nil".to_string(),
            Subject::Symbol(symbol) => {
                format!("{} {}", symbol.name().as_str(), place_of_symbol(symbol))
            }
            Subject::Signature(sig) if sig.is_nil() => "nil".to_string(),
            Subject::Signature(sig) => {
                let text: String = self.signature_to_string(sig).chars().take(200).collect();
                format!("{text} {}", place_of_node(sig.declaration()))
            }
            Subject::Node(node) => place_of_node(node),
        }
    }
}

fn place_of_symbol(symbol: SymbolId) -> String {
    let declaration = symbol.declarations().first().copied();
    place_of_node(declaration.unwrap_or(Node::NIL))
}

fn place_of_node(node: Node) -> String {
    if node.is_nil() {
        return "(no node)".to_string();
    }
    let file = get_source_file_of_node(node);
    let name = if file.is_some() {
        source_file_info(file).file_name().to_string()
    } else {
        String::new()
    };
    // The end of the path.
    let from = name.rmatch_indices('/').nth(2).map_or(0, |(i, _)| i + 1);
    format!("{}:{} {:?}", &name[from..], node.pos(), node.kind())
}

// ── The report ────────────────────────────────────────────────────────

#[derive(Default)]
struct Report {
    /// Of each kind, direct and group: how many facts were computed again,
    /// have no final value the second time, and are different.
    counts: FxHashMap<(&'static str, bool), [usize; 3]>,
    lines: String,
}

impl Report {
    fn count(&mut self, what: &'static str, in_group: bool, is_final: bool, is_same: bool) {
        let counts = self.counts.entry((what, in_group)).or_default();
        counts[usize::from(!is_final)] += 1;
        counts[2] += usize::from(!is_same);
    }

    fn add(&mut self, what: &str, in_group: bool, subject: &str, why: &str) {
        let (group, subject) = (group_name(in_group), subject.chars().take(300));
        let subject: String = subject.collect();
        self.line(&format!("RECHECK {group} {what} | {subject} | {why}"));
    }

    fn line(&mut self, text: &str) {
        let text = text.replace('\n', " ");
        let _ = writeln!(self.lines, "{}", text.chars().take(900).collect::<String>());
    }

    fn print(&mut self) {
        let Some((_, _, Some(file))) = settings() else {
            let lines = self.lines.lines();
            for line in lines.filter(|line| !line.starts_with("RECHECK group")) {
                eprintln!("{line}");
            }
            return;
        };
        let mut counts: Vec<_> = self.counts.iter().collect();
        counts.sort();
        let mut all = [0; 3];
        for ((what, in_group), counts) in counts {
            all = std::array::from_fn(|i| all[i] + counts[i]);
            if !self.lines.is_empty() {
                let (group, [again, not, different]) = (group_name(*in_group), counts);
                let _ = writeln!(
                    self.lines,
                    "RECHECKED {group} {what}: {again} again, {not} not, {different} different"
                );
            }
        }
        let args: Vec<_> = std::env::args().skip(1).collect();
        let _ = writeln!(self.lines, "RECHECKED {all:?} in {}", args.join(" "));
        let mut options = std::fs::OpenOptions::new();
        let out = options.create(true).append(true).open(file);
        out.and_then(|mut out| std::io::Write::write_all(&mut out, self.lines.as_bytes()))
            .expect("the report is written");
    }
}

fn group_name(in_group: bool) -> &'static str {
    if in_group { "group" } else { "direct" }
}

// ── The same content ──────────────────────────────────────────────────

/// A comparison of two values of one checker. Two handles that are equal have
/// the same content. Types that are found by their content have one handle,
/// so only new copies are compared by their parts.
struct Same<'a> {
    /// The noted fields, and whether each came out of a group. Such a value
    /// can be another one in a new copy, so it is compared only alone.
    fields: &'a FxHashMap<u64, bool>,
    /// The pairs that are compared or were the same.
    pairs: FxHashSet<(u8, u32, u32)>,
    depth: usize,
    /// The first pair must be equal in all parts, also in those that can
    /// change only a text.
    is_exact: bool,
    /// The first difference.
    why: String,
}

impl<'a> Same<'a> {
    fn new(fields: &'a FxHashMap<u64, bool>) -> Self {
        Self {
            fields,
            pairs: FxHashSet::default(),
            depth: 0,
            is_exact: false,
            why: String::new(),
        }
    }

    fn is_from_group<T: Word>(&self, slot: Fact<T>) -> bool {
        self.fields.get(&slot.key()) == Some(&true)
    }
}

/// A type can have parts without an end. Deeper parts count as the same.
const MAX_DEPTH: usize = 12;
const MAX_PAIRS: usize = 3000;

trait SameValue: Word {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool;

    /// Does it say only that a cycle was there? It stays in a lost group,
    /// because the computation took the value of the other thread.
    fn is_mark(self) -> bool {
        false
    }
}

impl SameValue for TypeId {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool {
        c.same_type(same, self, other)
    }
}

impl SameValue for SymbolId {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool {
        c.same_symbol(same, self, other)
    }
}

impl SameValue for SignatureId {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool {
        c.same_signature(same, self, other)
    }
}

impl SameValue for List<TypeId> {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool {
        c.same_types(same, &self, &other)
    }
}

impl SameValue for List<SymbolId> {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool {
        c.same_symbols(same, &self, &other)
    }
}

impl SameValue for DeclaredMembers {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool {
        let [a, b] = [self, other].map(|declared| Parts {
            members: declared.members().iter().collect(),
            signatures: declared.construct_signatures(),
            index_infos: declared.index_infos(),
            ..Parts::default()
        });
        c.same_parts(same, &a, &b)
            && c.same_signatures(same, &self.call_signatures(), &other.call_signatures())
    }
}

impl SameValue for KeyProperty {
    fn same(self, other: Self, _: &mut Checker, _: &mut Same) -> bool {
        self.name() == other.name() && self.constituents().len() == other.constituents().len()
    }
}

impl SameValue for List<VarianceFlags> {
    fn same(self, other: Self, _: &mut Checker, same: &mut Same) -> bool {
        let (a, b) = (self.to_vec(), other.to_vec());
        let _ = write!(same.why, "{a:?} / {b:?}");
        a == b
    }

    fn is_mark(self) -> bool {
        self.is_empty()
    }
}

impl SameValue for TypePredicateId {
    fn same(self, other: Self, c: &mut Checker, same: &mut Same) -> bool {
        self == other
            || self.kind() == other.kind()
                && self.parameter_index() == other.parameter_index()
                && c.same_type(same, self.type_(), other.type_())
    }
}

macro_rules! same_bits {
    ($($flags:ty)*) => {$(
        impl SameValue for $flags {
            fn same(self, other: Self, _: &mut Checker, _: &mut Same) -> bool {
                self == other
            }
        }
    )*};
}

same_bits! { ObjectFlags CheckFlags NodeCheckFlags u32 }

impl SameValue for RelationComparisonResult {
    fn same(self, other: Self, _: &mut Checker, same: &mut Same) -> bool {
        let answer = Self::SUCCEEDED | Self::FAILED;
        let _ = write!(same.why, "{:#x} / {:#x}", self.0, other.0);
        self & answer == other & answer
    }
}

/// Bits that say what is known of a type.
const LAZY_FLAGS: ObjectFlags = ObjectFlags(
    ObjectFlags::MEMBERS_RESOLVED.0
        | ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES.0
        | ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED.0
        | ObjectFlags::OF_GENERIC_MAPPED.0
        | ObjectFlags::IS_GENERIC_TYPE.0
        | ObjectFlags::IS_GENERIC_TYPE_COMPUTED.0
        | ObjectFlags::IS_UNKNOWN_LIKE_UNION.0
        | ObjectFlags::IS_UNKNOWN_LIKE_UNION_COMPUTED.0
        | ObjectFlags::IS_NEVER_INTERSECTION.0
        | ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED.0
        | ObjectFlags::IS_UNIFORM_ENUM.0
        | ObjectFlags::IS_UNIFORM_ENUM_COMPUTED.0,
);

impl Checker {
    /// Compares the parts of a pair that is new.
    fn same_pair(
        &mut self,
        same: &mut Same,
        pair: (u8, u32, u32),
        compare: impl FnOnce(&mut Self, &mut Same) -> bool,
    ) -> bool {
        if same.depth >= MAX_DEPTH || same.pairs.len() >= MAX_PAIRS || !same.pairs.insert(pair) {
            return true;
        }
        same.depth += 1;
        let is_same = compare(self, same);
        same.depth -= 1;
        if !is_same {
            // Another member of a union can be the same.
            same.pairs.remove(&pair);
        }
        is_same
    }

    fn same_type(&mut self, same: &mut Same, a: TypeId, b: TypeId) -> bool {
        if a == b {
            return true;
        }
        let mut later = LAZY_FLAGS;
        if same.is_exact {
            // The rule `creators` knows when these depend on the thread.
            later |= ObjectFlags::FROM_TYPE_NODE | ObjectFlags::NOT_FROM_TYPE_NODE;
        }
        let is_same = a.is_some()
            && b.is_some()
            && a.kind() == b.kind()
            && a.flags() == b.flags()
            && a.object_flags().without(later) == b.object_flags().without(later)
            && self.same_pair(same, (0, a.bits(), b.bits()), |c, same| {
                c.same_alias(same, a.alias(), b.alias()) && c.same_type_parts(same, a, b)
            });
        if !is_same && same.why.is_empty() {
            same.why = format!(
                "{} ({:?} {:#x} {:#x}) / {} ({:?} {:#x} {:#x})",
                self.text_of(Subject::Type(a)),
                a.kind(),
                a.flags().0,
                a.object_flags().0,
                self.text_of(Subject::Type(b)),
                b.kind(),
                b.flags().0,
                b.object_flags().0,
            );
        }
        is_same
    }

    fn same_alias(&mut self, same: &mut Same, a: TypeAliasId, b: TypeAliasId) -> bool {
        a.symbol() == b.symbol() && self.same_types(same, &a.type_arguments(), &b.type_arguments())
    }

    /// What `same_type_parts` does not look at.
    fn same_details(&mut self, same: &mut Same, a: TypeId, b: TypeId) -> bool {
        let parts: &[(&str, bool)] = match a.kind() {
            TypeKind::Literal => &[
                ("value", a.literal_value() == b.literal_value()),
                ("symbol", a.symbol() == b.symbol()),
            ],
            TypeKind::Union => &[
                ("order", self.same_types(same, &a.types(), &b.types())),
                ("origin", self.same_type(same, a.origin(), b.origin())),
            ],
            TypeKind::Tuple => {
                let labels = |t: TypeId| -> Vec<_> {
                    let infos = t.element_infos();
                    infos
                        .iter()
                        .map(|info| info.labeled_declaration())
                        .collect()
                };
                let flags = |t: TypeId| -> Vec<_> {
                    let infos = t.element_infos();
                    infos.iter().map(|info| info.flags()).collect()
                };
                &[
                    ("flags", flags(a) == flags(b)),
                    ("labels", labels(a) == labels(b)),
                    ("readonly", a.readonly() == b.readonly()),
                    (
                        "parameters",
                        a.type_parameters().len() == b.type_parameters().len(),
                    ),
                ]
            }
            _ => &[],
        };
        for (part, _) in parts.iter().filter(|(_, is_same)| !is_same) {
            let _ = write!(same.why, "{part}: ");
        }
        parts.iter().all(|&(_, is_same)| is_same)
    }

    fn same_type_parts(&mut self, same: &mut Same, a: TypeId, b: TypeId) -> bool {
        if std::mem::take(&mut same.is_exact) {
            if !self.same_details(same, a, b) {
                return false;
            }
            if a.kind() == TypeKind::Literal {
                return true;
            }
        }
        match a.kind() {
            TypeKind::Nil | TypeKind::Intrinsic => false,
            TypeKind::Literal => {
                a.literal_kind() == b.literal_kind()
                    && a.literal_text() == b.literal_text()
                    && a.symbol() == b.symbol()
                    && (a.regular_type() == a) == (b.regular_type() == b)
                    && !a.flags().intersects(TypeFlags::NUMBER_LITERAL)
            }
            TypeKind::UniqueESSymbol => self.same_symbol(same, a.symbol(), b.symbol()),
            TypeKind::TypeParameter => {
                let (x, y) = (a.symbol(), b.symbol());
                // `getUniqueTypeParameters` makes a symbol for a new name.
                let is_new = x.declarations().is_empty() && y.declarations().is_empty();
                (x == y || is_new && x.name() == y.name())
                    && a.is_this_type() == b.is_this_type()
                    && a.is_distributed() == b.is_distributed()
                    && self.same_type(same, a.target(), b.target())
            }
            TypeKind::Index => {
                a.index_flags() == b.index_flags() && self.same_type(same, a.target(), b.target())
            }
            TypeKind::IndexedAccess => {
                a.access_flags() == b.access_flags()
                    && self.same_type(same, a.object_type(), b.object_type())
                    && self.same_type(same, a.index_type(), b.index_type())
            }
            TypeKind::TemplateLiteral => {
                a.texts()[..] == b.texts()[..] && self.same_types(same, &a.types(), &b.types())
            }
            TypeKind::StringMapping => {
                a.symbol() == b.symbol() && self.same_type(same, a.target(), b.target())
            }
            TypeKind::Substitution => {
                self.same_type(same, a.base_type(), b.base_type())
                    && self.same_type(same, a.constraint(), b.constraint())
            }
            TypeKind::Conditional => {
                a.root().node() == b.root().node()
                    && self.same_type(same, a.check_type(), b.check_type())
                    && self.same_type(same, a.extends_type(), b.extends_type())
            }
            TypeKind::Union => {
                let (a, b) = (a.types(), b.types());
                a.len() == b.len()
                    && a.iter().enumerate().all(|(i, &t)| {
                        let same_place = b[i];
                        self.same_type(same, t, same_place)
                            || b.iter().any(|&other| self.same_type(same, t, other))
                    })
            }
            TypeKind::Intersection => self.same_types(same, &a.types(), &b.types()),
            TypeKind::TypeReference if a.node().is_nil() || b.node().is_nil() => {
                self.same_type(same, a.target(), b.target()) && {
                    let (a, b) = (self.get_type_arguments(a), self.get_type_arguments(b));
                    self.same_types(same, &a, &b)
                }
            }
            TypeKind::TypeReference => {
                a.node() == b.node() && self.same_instantiation(same, a, b, a.target())
            }
            TypeKind::Interface | TypeKind::Tuple => a.symbol() == b.symbol(),
            TypeKind::EvolvingArray => self.same_type(same, a.element_type(), b.element_type()),
            TypeKind::ReverseMapped => {
                self.same_type(same, a.source(), b.source())
                    && self.same_type(same, a.mapped_type(), b.mapped_type())
                    && self.same_type(same, a.constraint_type(), b.constraint_type())
            }
            TypeKind::Object | TypeKind::InstantiationExpression | TypeKind::Mapped => {
                if a.symbol() != b.symbol() && !self.same_symbol(same, a.symbol(), b.symbol()) {
                    false
                } else if a.target().is_some() && a.target() == b.target() {
                    self.same_instantiation(same, a, b, a.target())
                } else {
                    self.same_members(same, a, b)
                }
            }
        }
    }

    /// Two instantiations of `target`.
    fn same_instantiation(
        &mut self,
        same: &mut Same,
        a: TypeId,
        b: TypeId,
        target: TypeId,
    ) -> bool {
        let parameters = if a.kind() == TypeKind::TypeReference {
            self.get_outer_type_parameters(a.node(), true)
        } else {
            target.instantiation_parameters().plain().to_vec()
        };
        parameters.iter().all(|&parameter| {
            let a = self.get_mapped_type(parameter, a.mapper());
            let b = self.get_mapped_type(parameter, b.mapper());
            self.same_type(same, a, b)
        })
    }

    fn same_members(&mut self, same: &mut Same, a: TypeId, b: TypeId) -> bool {
        self.resolve_structured_type_members(a);
        self.resolve_structured_type_members(b);
        let a = self.parts_of(a);
        let b = self.parts_of(b);
        self.same_parts(same, &a, &b)
    }

    fn same_all<T: Scalar>(
        &mut self,
        same: &mut Same,
        a: &List<T>,
        b: &List<T>,
        compare: fn(&mut Self, &mut Same, T, T) -> bool,
    ) -> bool {
        if a.len() != b.len() {
            if same.why.is_empty() {
                let _ = write!(same.why, "{} parts / {} parts", a.len(), b.len());
            }
            return false;
        }
        a.iter()
            .zip(b.iter())
            .all(|(&a, &b)| compare(self, same, a, b))
    }

    /// Two types that are facts of two copies. A type with an error is only
    /// for the job of a file, and it can be another one each time.
    fn same_lazy_types(
        &mut self,
        same: &mut Same,
        slots: [Fact<TypeId>; 2],
        [a, b]: [TypeId; 2],
    ) -> bool {
        slots.iter().any(|&slot| self.get_final(slot).is_nil()) || self.same_type(same, a, b)
    }

    fn same_types(&mut self, same: &mut Same, a: &List<TypeId>, b: &List<TypeId>) -> bool {
        self.same_all(same, a, b, Self::same_type)
    }

    fn same_symbols(&mut self, same: &mut Same, a: &List<SymbolId>, b: &List<SymbolId>) -> bool {
        self.same_all(same, a, b, Self::same_symbol)
    }

    fn same_signatures(
        &mut self,
        same: &mut Same,
        a: &List<SignatureId>,
        b: &List<SignatureId>,
    ) -> bool {
        self.same_all(same, a, b, Self::same_signature)
    }

    fn same_index_infos(
        &mut self,
        same: &mut Same,
        a: &List<IndexInfoId>,
        b: &List<IndexInfoId>,
    ) -> bool {
        self.same_all(same, a, b, |c, same, a, b| {
            a == b
                || a.is_readonly() == b.is_readonly()
                    && c.same_type(same, a.key_type(), b.key_type())
                    && c.same_type(same, a.value_type(), b.value_type())
        })
    }

    fn same_parts(&mut self, same: &mut Same, a: &Parts, b: &Parts) -> bool {
        if a.members.len() != b.members.len() {
            same.why = format!("{} / {} members", a.members.len(), b.members.len());
            return false;
        }
        let others: FxHashMap<Name, SymbolId> = b.members.iter().copied().collect();
        let members = a.members.iter().all(|&(name, symbol)| {
            let other = others.get(&name).copied().unwrap_or(SymbolId::NIL);
            self.same_symbol(same, symbol, other)
        });
        members
            && a.call_signature_count == b.call_signature_count
            && self.same_signatures(same, &a.signatures, &b.signatures)
            && self.same_index_infos(same, &a.index_infos, &b.index_infos)
    }

    fn same_symbol(&mut self, same: &mut Same, a: SymbolId, b: SymbolId) -> bool {
        // Who reads a symbol asks for the merged one.
        let [a, b] = [a, b].map(|symbol| self.get_merged_symbol_without_id(symbol));
        if a == b {
            return true;
        }
        // The other flags say what is known, or where a copy comes from. A
        // copy that has the same type can also be the declared symbol.
        let content = CheckFlags::READONLY
            | CheckFlags::STRIP_OPTIONAL
            | CheckFlags::OPTIONAL_PARAMETER
            | CheckFlags::PARTIAL
            | CheckFlags::REST_PARAMETER
            | CheckFlags::CONTAINS_PUBLIC
            | CheckFlags::CONTAINS_PROTECTED
            | CheckFlags::CONTAINS_PRIVATE
            | CheckFlags::CONTAINS_STATIC;
        let transient = SymbolFlags::TRANSIENT;
        let is_same = a.is_some()
            && b.is_some()
            && a.name() == b.name()
            && a.flags().without(transient) == b.flags().without(transient)
            && a.check_flags() & content == b.check_flags() & content
            && a.declarations()[..] == b.declarations()[..]
            && self.same_pair(same, (1, a.bits(), b.bits()), |c, same| {
                let links = c.value_symbol_links_without_id(a);
                !a.flags().intersects(SymbolFlags::VALUE)
                    || same.is_from_group(links.resolved_type())
                    || {
                        let types = [a, b].map(|symbol| c.get_type_of_symbol(symbol));
                        let slots = [a, b]
                            .map(|symbol| c.value_symbol_links_without_id(symbol).resolved_type());
                        c.same_lazy_types(same, slots, types)
                    }
            });
        if !is_same {
            if same.why.is_empty() && a.is_some() && b.is_some() {
                let parts = |s: SymbolId| {
                    let mut text = format!("{:#x} {:#x}", s.flags().0, s.check_flags().0);
                    for &declaration in &s.declarations()[..] {
                        text += ", ";
                        text += &place_of_node(declaration);
                    }
                    text
                };
                same.why = format!("{} / {}", parts(a), parts(b));
            }
            // The names of the members on the way to the difference.
            let a = self.text_of(Subject::Symbol(a));
            let b = self.text_of(Subject::Symbol(b));
            let _ = write!(same.why, " in {a} / {b}");
        }
        is_same
    }

    fn same_signature(&mut self, same: &mut Same, a: SignatureId, b: SignatureId) -> bool {
        if a == b {
            return true;
        }
        let is_same = a.is_some()
            && b.is_some()
            && a.declaration() == b.declaration()
            && a.flags() == b.flags()
            && a.min_argument_count() == b.min_argument_count()
            && self.same_pair(same, (2, a.bits(), b.bits()), |c, same| {
                // The context of a function expression changes its signature
                // (`assign_contextual_parameter_types`), and its return type
                // can depend on it. That type is a fact of its own.
                let has_context = a.target().is_nil()
                    && (is_function_expression_or_arrow_function(a.declaration())
                        || is_object_literal_method(a.declaration()));
                (has_context || c.same_types(same, &a.type_parameters(), &b.type_parameters()))
                    && c.same_symbols(same, &a.parameters(), &b.parameters())
                    && (has_context || c.same_symbol(same, a.this_parameter(), b.this_parameter()))
                    && (has_context || same.is_from_group(a.resolved_return_type()) || {
                        let types = [a, b].map(|sig| c.get_return_type_of_signature(sig));
                        c.same_lazy_types(same, [a, b].map(|sig| sig.resolved_return_type()), types)
                    })
            });
        if !is_same && same.why.is_empty() {
            let a = self.text_of(Subject::Signature(a));
            let b = self.text_of(Subject::Signature(b));
            same.why = format!("{a} / {b}");
        }
        is_same
    }
}
