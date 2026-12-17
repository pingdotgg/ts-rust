//! Port of typescript-go `checker/checker.go` lines 24957-25911 (unit checker-28):
//! type constructors, literal types, widening helpers, `mapType` and union
//! type construction and reduction.

#[cfg(debug_assertions)]
use crate::checker::recheck::Call;
use crate::checker::relater_p3::{TemplateLiteralEnds, text_ends};
use crate::checker::union_runs::INCLUDES_FRESH_LITERAL;
use crate::jsnum::{Number, PseudoBigInt};
use crate::prelude::*;
use goport_cell::list::Str;
use goport_cell::small::SmallVec;
use std::hash::Hasher;

/// The object flags of a union with the `includes` of `add_types_to_union`.
fn union_object_flags(includes: TypeFlags) -> ObjectFlags {
    (if includes.intersects(TypeFlags::NOT_PRIMITIVE_UNION) {
        ObjectFlags::NONE
    } else {
        ObjectFlags::PRIMITIVE_UNION
    }) | (if includes.intersects(TypeFlags::INTERSECTION) {
        ObjectFlags::CONTAINS_INTERSECTIONS
    } else {
        ObjectFlags::NONE
    })
}
/// The bytes of the longest text that is a name at once
/// (`Checker::get_type_of_literal_text`).
const LONG_TEXT: usize = 1 << 10;

impl Checker {
    // Go: checker/checker.go:26009 newUniqueESSymbolType
    pub fn new_unique_es_symbol_type(&mut self, symbol: SymbolId, name: &str) -> TypeId {
        let t = self.new_type(
            TypeFlags::UNIQUE_ES_SYMBOL,
            ObjectFlags::NONE,
            TypeKind::UniqueESSymbol,
        );
        t.set_name(name.into());
        t.set_symbol(symbol);
        t
    }

    // Go: checker/checker.go:26017 newObjectType
    pub fn new_object_type(&mut self, object_flags: ObjectFlags, symbol: SymbolId) -> TypeId {
        let kind = if object_flags.intersects(ObjectFlags::CLASS_OR_INTERFACE) {
            TypeKind::Interface
        } else if object_flags.intersects(ObjectFlags::TUPLE) {
            TypeKind::Tuple
        } else if object_flags.intersects(ObjectFlags::REFERENCE) {
            TypeKind::TypeReference
        } else if object_flags.intersects(ObjectFlags::MAPPED) {
            TypeKind::Mapped
        } else if object_flags.intersects(ObjectFlags::REVERSE_MAPPED) {
            TypeKind::ReverseMapped
        } else if object_flags.intersects(ObjectFlags::EVOLVING_ARRAY) {
            TypeKind::EvolvingArray
        } else if object_flags.intersects(ObjectFlags::INSTANTIATION_EXPRESSION_TYPE) {
            TypeKind::InstantiationExpression
        } else if object_flags.intersects(ObjectFlags::ANONYMOUS) {
            TypeKind::Object
        } else {
            panic!("Unhandled case in newObjectType")
        };
        let t = self.new_type(TypeFlags::OBJECT, object_flags, kind);
        t.set_symbol(symbol);
        t
    }

    // Go: checker/checker.go:26053 newAnonymousType
    pub fn new_anonymous_type(
        &mut self,
        symbol: SymbolId,
        members: SymbolTable,
        call_signatures: &[SignatureId],
        construct_signatures: &[SignatureId],
        index_infos: &[IndexInfoId],
    ) -> TypeId {
        self.new_anonymous_type_ex(
            symbol,
            members,
            false, /*in_order*/
            call_signatures,
            construct_signatures,
            index_infos,
        )
    }

    /// `new_anonymous_type`. `in_order` is as in `write_type_members_ex`.
    pub fn new_anonymous_type_ex(
        &mut self,
        symbol: SymbolId,
        members: SymbolTable,
        in_order: bool,
        call_signatures: &[SignatureId],
        construct_signatures: &[SignatureId],
        index_infos: &[IndexInfoId],
    ) -> TypeId {
        let t = self.new_object_type(ObjectFlags::ANONYMOUS, symbol);
        let signatures = self.join_signatures(call_signatures, construct_signatures);
        self.write_type_members_ex(
            ResolvedMembers::of(t.bits()),
            members,
            in_order,
            signatures,
            call_signatures.len(),
            self.list(index_infos),
        );
        t.set_object_flags(t.object_flags() | ObjectFlags::MEMBERS_RESOLVED);
        t.set_has_given_members(true);
        t
    }

    /// Go `core.Concatenate(callSignatures, constructSignatures)`.
    pub(crate) fn join_signatures(
        &self,
        call_signatures: &[SignatureId],
        construct_signatures: &[SignatureId],
    ) -> List<SignatureId> {
        if construct_signatures.is_empty() {
            self.list(call_signatures)
        } else if call_signatures.is_empty() {
            self.list(construct_signatures)
        } else {
            self.list(&[call_signatures, construct_signatures].concat())
        }
    }

    /// Keeps from what the checker made `t`, for `compare_made_types` and
    /// `for_each_part`.
    pub fn keep_sources(&self, t: TypeId, left: TypeId, right: TypeId, place: u32) {
        if self.shared_rules.type_order || self.shared_rules.nesting {
            let made_from = MadeFrom::alloc(&self.heap);
            made_from.set_left(left);
            made_from.set_right(right);
            made_from.set_place(place);
            t.set_made_from(made_from);
        }
    }

    /// The largest number (`MadeFrom::place`) of the types in `spread` that the
    /// spreads of the literal `symbol` have made so far.
    pub fn last_made_place(&self, spread: TypeId, symbol: SymbolId) -> u32 {
        if !self.shared_rules.type_order && !self.shared_rules.nesting {
            return 0;
        }
        let place = |t: TypeId| {
            let is_made = t.symbol() == symbol && t.kind() == TypeKind::Object;
            let from = if is_made {
                t.made_from()
            } else {
                MadeFrom::NIL
            };
            if from.is_some() { from.place() } else { 0 }
        };
        let places = spread.distributed().into_iter().map(place);
        places.max().unwrap_or(0)
    }

    /// The number of the next type of a spread or rest
    /// (`MadeFrom::place`).
    pub fn next_made_place(&mut self) -> u32 {
        self.made_types += 1;
        self.made_types
    }

    // Go: checker/checker.go:26059 tryCreateTypeReference
    pub fn try_create_type_reference(
        &mut self,
        target: TypeId,
        type_arguments: &[TypeId],
    ) -> TypeId {
        if !type_arguments.is_empty() && target == self.empty_generic_type {
            return self.unknown_type;
        }
        self.create_type_reference(target, type_arguments)
    }

    // Go: checker/checker.go:26066 createTypeReference
    pub fn create_type_reference(&mut self, target: TypeId, type_arguments: &[TypeId]) -> TypeId {
        self.create_type_reference_ex(target, type_arguments, ObjectFlags::NONE)
    }

    // Go: checker/checker.go:26070 createTypeReferenceEx
    pub fn create_type_reference_ex(
        &mut self,
        target: TypeId,
        type_arguments: &[TypeId],
        object_flags: ObjectFlags,
    ) -> TypeId {
        let slot = Instantiation(
            instantiation_key(target.bits(), get_type_list_key(type_arguments)),
            0,
        );
        let mut object_flags = object_flags;
        if self.shared_rules.creators && !object_flags.intersects(ObjectFlags::FROM_TYPE_NODE) {
            object_flags |= ObjectFlags::NOT_FROM_TYPE_NODE;
        }
        let cached = self.get(slot);
        if cached.is_some() {
            self.note_creator(cached, object_flags);
            return cached;
        }
        let propagating = self.get_propagating_flags_of_types(type_arguments, TypeFlags::NONE);
        let t = self.new_object_type(
            ObjectFlags::REFERENCE | object_flags | propagating,
            target.symbol(),
        );
        t.set_target(target);
        t.resolved_type_arguments().init(self.list(type_arguments));
        let winner = self.set_final(slot, t);
        self.note_creator(winner, object_flags);
        winner
    }

    /// Rule `creators`: the type reference `t` was asked for with these flags. Not
    /// for a generic type with its own type parameters: its declaration makes it.
    #[inline]
    fn note_creator(&mut self, t: TypeId, object_flags: ObjectFlags) {
        if self.shared_rules.creators && !t.object_flags().contains(object_flags) && t.target() != t
        {
            t.add_object_flags(object_flags, self.has_frames());
        }
    }

    // Go: checker/checker.go:26084 createDeferredTypeReference
    pub fn create_deferred_type_reference(
        &mut self,
        target: TypeId,
        node: Node,
        mapper: MapperId,
        mut alias: TypeAliasId,
    ) -> TypeId {
        if alias.is_nil() {
            alias = self.get_alias_for_type_node(node);
            if alias.is_some() && mapper.is_some() {
                // PORT: Go mutates the freshly created alias in place.
                let type_arguments = self.instantiate_types(&alias.type_arguments(), mapper);
                alias = TypeAliasId::new(&self.heap, alias.symbol(), self.list(&type_arguments));
            }
        }
        let target = target.go_read(0x10);
        let t = self.new_object_type(ObjectFlags::REFERENCE, target.symbol());
        t.set_alias(alias);
        t.set_target(target);
        t.set_mapper(mapper);
        t.set_node(node);
        t
    }

    // Go: checker/checker.go:26100 cloneTypeReference
    pub fn clone_type_reference(&mut self, source: TypeId) -> TypeId {
        let t = self.new_object_type(ObjectFlags::REFERENCE, source.symbol());
        t.set_object_flags(source.object_flags().without(ObjectFlags::MEMBERS_RESOLVED));
        t.set_target(source.target());
        t.resolved_type_arguments()
            .init(self.get(source.resolved_type_arguments()));
        t.set_is_clone(true);
        t
    }

    // Go: checker/checker.go:26108 setStructuredTypeMembers
    /// For a new type: its members are final.
    pub fn set_structured_type_members(
        &mut self,
        t: TypeId,
        members: SymbolTable,
        call_signatures: &[SignatureId],
        construct_signatures: &[SignatureId],
        index_infos: &[IndexInfoId],
    ) {
        self.write_type_members(
            ResolvedMembers::of(t.bits()),
            members,
            call_signatures,
            construct_signatures,
            index_infos,
        );
        t.set_object_flags(t.object_flags() | ObjectFlags::MEMBERS_RESOLVED);
    }

    /// The object for the members of `t`, for `resolve_structured_type_members`.
    /// `finish` copies them to `t`.
    #[inline]
    pub(crate) fn new_members(&self, t: TypeId) -> ResolvedMembers {
        if self.has_frames() {
            ResolvedMembers::alloc(&self.heap)
        } else {
            ResolvedMembers::of(t.bits())
        }
    }

    /// Go `setStructuredTypeMembers(t, members, nil, nil, nil)` at the start
    /// of a resolve: the code that `resolve_structured_type_members` runs then
    /// finds `members` when it asks for the members of `t`.
    pub(crate) fn start_type_members(
        &mut self,
        t: TypeId,
        resolved: ResolvedMembers,
        members: SymbolTable,
    ) {
        if self.has_frames() {
            self.open_members.push((t, resolved));
        } else {
            self.set_unfinished(Members(t), resolved);
        }
        self.write_type_members(resolved, members, &[], &[], &[]);
    }

    /// Go `setStructuredTypeMembers`, for `resolve_structured_type_members`:
    /// it says that the members are complete.
    pub(crate) fn write_type_members(
        &mut self,
        resolved: ResolvedMembers,
        members: SymbolTable,
        call_signatures: &[SignatureId],
        construct_signatures: &[SignatureId],
        index_infos: &[IndexInfoId],
    ) {
        let signatures = self.join_signatures(call_signatures, construct_signatures);
        self.write_type_members_ex(
            resolved,
            members,
            false, /*in_order*/
            signatures,
            call_signatures.len(),
            self.list(index_infos),
        );
    }

    /// `write_type_members` with the final lists: `signatures` is
    /// the call signatures and then the construct signatures, and the first
    /// `call_signature_count` of them are the call signatures. The lists are
    /// stored without a copy.
    ///
    /// PERF: `resolve_object_type_members` passes the declared lists of a
    /// type without instantiation, so the type shares them, as Go shares
    /// its slices.
    ///
    /// `in_order`: `members` has only named members, in the order of
    /// `get_named_members`.
    // PERF: a sort key reads the first declaration of a member and its file.
    // Most tables are made from the members of a literal or of another type,
    // in their order, so these need no keys.
    pub(crate) fn write_type_members_ex(
        &mut self,
        resolved: ResolvedMembers,
        members: SymbolTable,
        in_order: bool,
        signatures: List<SignatureId>,
        call_signature_count: usize,
        index_infos: List<IndexInfoId>,
    ) {
        resolved.set_members(members);
        // `get_named_members` returns the final list (one exact-size
        // allocation), so it is stored without a copy.
        let properties = if in_order && !members.is_empty() {
            let column = members.column();
            List::build(&self.heap, column.len(), |i| column.get(i))
        } else {
            self.get_named_members(members)
        };
        debug_assert!(
            !in_order || *properties == *self.get_named_members(members),
            "the members of a type are not in the order of its properties"
        );
        resolved.set_properties(properties);
        resolved.set_signatures(signatures, call_signature_count as i32, index_infos);
        // After the last write. `get_named_members` above can resolve aliases
        // and run relations, and a weak bit stored then saw the old
        // properties.
        resolved.clear_weak_bits();
    }

    // Go: checker/checker.go:26139 newTypeParameter
    pub fn new_type_parameter(&mut self, symbol: SymbolId) -> TypeId {
        let t = self.new_type(
            TypeFlags::TYPE_PARAMETER,
            ObjectFlags::NONE,
            TypeKind::TypeParameter,
        );
        t.set_symbol(symbol);
        t
    }

    // This function is used to propagate certain flags when creating new object type references and union types.
    // It is only necessary to do so if a constituent type might be the undefined type, the null type, the type
    // of an object literal or a non-inferrable type. This is because there are operations in the type checker
    // that care about the presence of such types at arbitrary depth in a containing type.
    // Go: checker/checker.go:26149 getPropagatingFlagsOfTypes
    pub fn get_propagating_flags_of_types(
        &self,
        types: &[TypeId],
        exclude_kinds: TypeFlags,
    ) -> ObjectFlags {
        let mut result = ObjectFlags::NONE;
        for &t in types {
            if !t.flags().intersects(exclude_kinds) {
                result |= t.object_flags();
            }
        }
        result & (ObjectFlags::PROPAGATING_FLAGS | ObjectFlags::OF_GENERIC_MAPPED)
    }

    /// The member mask of a new union or intersection with these members
    /// (`TypeId::member_mask`). Not in Go. It reads only flags
    /// and masks of types that exist, so it makes no type and reports
    /// nothing.
    fn member_mask_of(types: &[TypeId]) -> TypeFlags {
        let mut mask = TypeFlags::NONE;
        for &m in types {
            mask |= m.flags();
            if m.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
                mask |= m.member_mask();
            }
        }
        mask
    }

    // Go: checker/checker.go:26159 newUnionType
    pub fn new_union_type(&mut self, object_flags: ObjectFlags, types: &[TypeId]) -> TypeId {
        let t = self.new_type(TypeFlags::UNION, object_flags, TypeKind::Union);
        t.set_types(self.list(types));
        t.set_member_mask(Self::member_mask_of(types));
        t
    }

    // Go: checker/checker.go:26165 newIntersectionType
    pub fn new_intersection_type(&mut self, object_flags: ObjectFlags, types: &[TypeId]) -> TypeId {
        let t = self.new_type(
            TypeFlags::INTERSECTION,
            object_flags,
            TypeKind::Intersection,
        );
        t.set_types(self.list(types));
        t.set_member_mask(Self::member_mask_of(types));
        t
    }

    // Go: checker/checker.go:26171 newIndexedAccessType
    pub fn new_indexed_access_type(
        &mut self,
        object_type: TypeId,
        index_type: TypeId,
        access_flags: AccessFlags,
    ) -> TypeId {
        let t = self.new_type(
            TypeFlags::INDEXED_ACCESS,
            ObjectFlags::NONE,
            TypeKind::IndexedAccess,
        );
        t.set_object_type(object_type);
        t.set_index_type(index_type);
        t.set_access_flags(access_flags);
        t
    }

    // Go: checker/checker.go:26179 newIndexType
    pub fn new_index_type(&mut self, target: TypeId, index_flags: IndexFlags) -> TypeId {
        let t = self.new_type(TypeFlags::INDEX, ObjectFlags::NONE, TypeKind::Index);
        t.set_target(target);
        t.set_index_flags(index_flags);
        t
    }

    // Go: checker/checker.go:26186 newTemplateLiteralType
    pub fn new_template_literal_type(&mut self, texts: &[Name], types: &[TypeId]) -> TypeId {
        let t = self.new_type(
            TypeFlags::TEMPLATE_LITERAL,
            ObjectFlags::NONE,
            TypeKind::TemplateLiteral,
        );
        t.set_texts(self.list(texts));
        t.set_types(self.list(types));
        let plain = !texts
            .iter()
            .any(|text| crate::scanner_util::contains_go_string_marker(text));
        t.set_go_plain(plain);
        if plain {
            let start = texts[0].as_str().as_bytes();
            let end = texts[texts.len() - 1].as_str().as_bytes();
            t.set_text_ends(text_ends(start, end));
            let ones = [0xff; 4];
            t.set_text_ends_mask(text_ends(
                &ones[..start.len().min(4)],
                &ones[..end.len().min(4)],
            ));
        }
        t
    }

    // Go: checker/checker.go:26193 newStringMappingType
    pub fn new_string_mapping_type(&mut self, symbol: SymbolId, target: TypeId) -> TypeId {
        let t = self.new_type(
            TypeFlags::STRING_MAPPING,
            ObjectFlags::NONE,
            TypeKind::StringMapping,
        );
        t.set_symbol(symbol);
        t.set_target(target);
        t
    }

    // Go: checker/checker.go:26201 newConditionalType
    pub fn new_conditional_type(
        &mut self,
        root: ConditionalRootId,
        mapper: MapperId,
        combined_mapper: MapperId,
    ) -> TypeId {
        let check_type = self.instantiate_type(root.check_type(), mapper);
        let extends_type = self.instantiate_type(root.extends_type(), mapper);
        let t = self.new_type(
            TypeFlags::CONDITIONAL,
            ObjectFlags::NONE,
            TypeKind::Conditional,
        );
        t.set_root(root);
        t.set_check_type(check_type);
        t.set_extends_type(extends_type);
        t.set_mapper(mapper);
        t.set_combined_mapper(combined_mapper);
        t
    }

    // Go: checker/checker.go:26211 newSubstitutionType
    pub fn new_substitution_type(&mut self, base_type: TypeId, constraint: TypeId) -> TypeId {
        let t = self.new_type(
            TypeFlags::SUBSTITUTION,
            ObjectFlags::NONE,
            TypeKind::Substitution,
        );
        t.set_base_type(base_type);
        t.set_constraint(constraint);
        t
    }

    // Go: checker/checker.go:26218 newSignature
    // PORT: the type parameters and the parameters are lists, so a list that
    // Go shares between signatures is the same `List` here (Go `core.Same`).
    pub fn new_signature(
        &mut self,
        flags: SignatureFlags,
        declaration: Node,
        type_parameters: List<TypeId>,
        this_parameter: SymbolId,
        parameters: List<SymbolId>,
        resolved_return_type: TypeId,
        resolved_type_predicate: TypePredicateId,
        min_argument_count: i32,
    ) -> SignatureId {
        self.signature_count += 1;
        let sig = SignatureId::alloc(&self.heap);
        #[cfg(debug_assertions)]
        if let Some(recheck) = &mut self.recheck {
            recheck.note_signature(sig);
        }
        sig.set_id(self.signature_ids.id(self.signature_count));
        sig.set_flags(flags);
        sig.set_declaration(declaration);
        sig.set_type_parameters(type_parameters);
        sig.set_parameters(parameters);
        sig.set_this_parameter(this_parameter);
        sig.resolved_return_type().init(resolved_return_type);
        sig.resolved_type_predicate().init(resolved_type_predicate);
        sig.set_min_argument_count(min_argument_count);
        sig
    }

    /// Go `classType.AsInterfaceType().LocalTypeParameters()` as one list for
    /// each class: Go gives a slice of `allTypeParameters`, which is the same
    /// slice for each call (`core.Same`). Go returns nil only when
    /// `allTypeParameters` is empty. A class always holds its this-type
    /// there, so a non-generic class gets an empty list that is not nil (read
    /// by the language service `getPossibleGenericSignatures`).
    pub fn class_local_type_parameters(&mut self, class_type: TypeId) -> List<TypeId> {
        if class_type.all_type_parameters().is_empty() {
            return List::NIL;
        }
        if let Some(list) = self.tables.class_local_type_parameters.get(class_type) {
            return list;
        }
        let list = self.list_non_nil(&class_type.local_type_parameters());
        self.tables
            .class_local_type_parameters
            .insert(&self.heap, class_type, list)
    }

    // Go `core.Same(source.typeParameters, target.typeParameters)`: same
    // length, and either empty or the same backing slice.
    pub fn same_signature_type_parameters(&self, source: SignatureId, target: SignatureId) -> bool {
        let (s, t) = (source.type_parameters(), target.type_parameters());
        s.same(t) || s.is_empty() && t.is_empty()
    }

    // Go: checker/checker.go:26234 newIndexInfo
    pub fn new_index_info(
        &mut self,
        key_type: TypeId,
        value_type: TypeId,
        is_readonly: bool,
        declaration: Node,
        components: &[Node],
    ) -> IndexInfoId {
        let info = IndexInfoId::alloc(&self.heap);
        info.set_key_type(key_type);
        info.set_value_type(value_type);
        info.set_is_readonly(is_readonly);
        info.set_declaration(declaration);
        info.set_components(self.list(components));
        info
    }

    // Go: checker/checker.go:26244 getRegularTypeOfLiteralType
    pub fn get_regular_type_of_literal_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::FRESHABLE) {
            return t.regular_type();
        }
        if flags.intersects(TypeFlags::UNION) {
            let mut regular = t.as_union_type().regular_union_type().plain();
            if regular.is_nil() {
                regular = self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                    c.get_regular_type_of_literal_type(t)
                });
                regular = t.regular_union_type().put(regular, self.has_frames());
            }
            return regular;
        }
        t
    }

    // Go: checker/checker.go:26258 getFreshTypeOfLiteralType
    pub fn get_fresh_type_of_literal_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::FRESHABLE) {
            let mut fresh = t.as_literal_type().fresh_type().plain();
            if fresh.is_nil() {
                let text = t.unnamed_text();
                fresh = if text.is_empty() {
                    self.new_literal_type(flags, t.literal_value(), t)
                } else {
                    self.new_long_string_literal_type(text, t)
                };
                fresh.set_symbol(t.symbol());
                fresh.fresh_type().init(fresh);
                fresh = t.fresh_type().put(fresh, self.has_frames());
            }
            return fresh;
        }
        t
    }

    // Go: checker/checker.go:26272 isFreshLiteralType
    pub fn is_fresh_literal_type(&self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::FRESHABLE) && t.as_literal_type().fresh_type().plain() == t
    }

    // Go: checker/checker.go:26276 getStringLiteralType
    pub fn get_string_literal_type(&mut self, value: impl Into<Name>) -> TypeId {
        let value = value.into();
        if let Some(t) = self.tables.string_literal_types.get(value) {
            return t;
        }
        let new = |c: &mut Self| {
            let value = Some(LiteralValue::String(value));
            c.new_literal_type(TypeFlags::STRING_LITERAL, value, TypeId::NIL)
        };
        let t = if value.len() > LONG_TEXT {
            self.get_long_string_literal_type(value.as_str(), new)
        } else {
            new(self)
        };
        self.tables
            .string_literal_types
            .insert(&self.heap, value, t)
    }

    /// `get_string_literal_type` for the text of a node.
    ///
    /// PORT: a long text becomes a name only when code reads the value of the
    /// type (`TypeId::literal_text`). A name is never freed, and in an editor
    /// each key gives another text.
    #[inline]
    pub fn get_type_of_literal_text(&mut self, text: Str) -> TypeId {
        if text.len() > LONG_TEXT {
            return self.get_long_string_literal_type(&text, |c| {
                c.new_long_string_literal_type(text, TypeId::NIL)
            });
        }
        self.get_string_literal_type(text.as_str())
    }

    fn get_long_string_literal_type(
        &mut self,
        text: &str,
        new: impl FnOnce(&mut Self) -> TypeId,
    ) -> TypeId {
        let key = text_key(text);
        if let Some(t) = self.tables.long_string_literal_types.get(key) {
            return t;
        }
        let t = new(self);
        self.tables
            .long_string_literal_types
            .insert(&self.heap, key, t)
    }

    fn new_long_string_literal_type(&mut self, text: Str, regular_type: TypeId) -> TypeId {
        let value = Some(LiteralValue::String(Name::EMPTY));
        let t = self.new_literal_type(TypeFlags::STRING_LITERAL, value, regular_type);
        t.set_long_text(text);
        t
    }

    // Go: checker/checker.go:26285 getNumberLiteralType
    pub fn get_number_literal_type(&mut self, value: Number) -> TypeId {
        let key = NumberKey::from(value);
        if let Some(t) = self.tables.number_literal_types.get(key) {
            return t;
        }
        let t = self.new_literal_type(
            TypeFlags::NUMBER_LITERAL,
            Some(LiteralValue::Number(value)),
            TypeId::NIL,
        );
        self.tables.number_literal_types.insert(&self.heap, key, t)
    }

    // Go: checker/checker.go:26302 getBigIntLiteralType
    pub fn get_big_int_literal_type(&mut self, value: PseudoBigInt) -> TypeId {
        let key = PseudoBigIntKey::from(&value);
        if let Some(t) = self.tables.bigint_literal_types.get(key) {
            return t;
        }
        let t = self.new_literal_type(
            TypeFlags::BIG_INT_LITERAL,
            Some(LiteralValue::PseudoBigInt(value)),
            TypeId::NIL,
        );
        self.tables.bigint_literal_types.insert(&self.heap, key, t)
    }

    // text is a valid bigint string excluding a trailing `n`, but including a possible prefix `-`.
    // Use `isValidBigIntString(text, roundTripOnly)` before calling this function.
    // Go: checker/checker.go:26313 parseBigIntLiteralType
    pub fn parse_big_int_literal_type(&mut self, text: &str) -> TypeId {
        self.get_big_int_literal_type(PseudoBigInt::parse_valid(text))
    }

    // Go: checker/checker.go:26317 getStringLiteralValue
    pub fn get_string_literal_value(&self, t: TypeId) -> &'static str {
        crate::checker::literal_string_value(t).as_str()
    }

    // PORT: perf, no Go function. True when the string literal type `t` has
    // a value with no `scanner_util::GO_STRING_MARKER`, so the value is its own
    // Go bytes and needs no `go_string_bytes`. Computed once per type.
    pub fn string_literal_go_plain(&self, t: TypeId) -> bool {
        let literal = t.as_literal_type();
        if !literal.go_plain_known() {
            let plain = literal.literal_kind() == LiteralKind::String
                && !crate::scanner_util::contains_go_string_marker(&literal.literal_text());
            let shared = self.has_frames();
            literal.put_go_plain(plain, shared);
            literal.put_go_plain_known(true, shared);
        }
        literal.go_plain()
    }

    // Go: checker/checker.go:26321 getNumberLiteralValue
    pub fn get_number_literal_value(&self, t: TypeId) -> Number {
        match t.as_literal_type().literal_value() {
            Some(LiteralValue::Number(n)) => n,
            _ => panic!("interface conversion: interface {{}} is not jsnum.Number"),
        }
    }

    // Go: checker/checker.go:26325 getBigIntLiteralValue
    pub fn get_big_int_literal_value(&self, t: TypeId) -> PseudoBigInt {
        match t.as_literal_type().literal_value() {
            Some(LiteralValue::PseudoBigInt(v)) => v,
            _ => panic!("interface conversion: interface {{}} is not jsnum.PseudoBigInt"),
        }
    }

    // Go: checker/checker.go:26329 getBooleanLiteralValue
    pub fn get_boolean_literal_value(&self, t: TypeId) -> bool {
        match t.as_literal_type().literal_value() {
            Some(LiteralValue::Bool(b)) => b,
            _ => panic!("interface conversion: interface {{}} is not bool"),
        }
    }

    // Go: checker/checker.go:26333 getEnumLiteralType
    pub fn get_enum_literal_type(
        &mut self,
        value: LiteralValue,
        enum_symbol: SymbolId,
        symbol: SymbolId,
    ) -> TypeId {
        let kind = match &value {
            LiteralValue::String(_) => TypeFlags::STRING_LITERAL,
            LiteralValue::Number(_) => TypeFlags::NUMBER_LITERAL,
            _ => panic!("Unhandled case in getEnumLiteralType"),
        };
        let key = EnumLiteralKey {
            enum_symbol,
            value: LiteralValueKey::from(&value),
        };
        if let Some(t) = self.tables.enum_literal_types.get(key) {
            return t;
        }
        let t = self.new_literal_type(TypeFlags::ENUM_LITERAL | kind, Some(value), TypeId::NIL);
        t.set_symbol(symbol);
        self.tables.enum_literal_types.insert(&self.heap, key, t)
    }

    // Look up the plain literal that contains this enum member without creating a new type.
    // PORT: the callers only look if a list has it. So it does not matter that
    // another job can have made it (`job_order.rs`).
    // Go: checker/checker.go:26365 getMatchingNonEnumLiteral
    pub fn get_matching_non_enum_literal(&self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if !flags.intersects(TypeFlags::ENUM_LITERAL) {
            return TypeId::NIL;
        }
        let literal = if flags.intersects(TypeFlags::STRING_LITERAL) {
            let value = t.literal_text();
            let known = self.tables.string_literal_types.get(value);
            if known.is_none() && value.len() > LONG_TEXT {
                let key = text_key(value.as_str());
                self.tables.long_string_literal_types.get(key)
            } else {
                known
            }
        } else if flags.intersects(TypeFlags::NUMBER_LITERAL) {
            let value = self.get_number_literal_value(t);
            // A Go map never finds NaN.
            let key = (!value.is_nan()).then(|| NumberKey::from(value));
            key.and_then(|key| self.tables.number_literal_types.get(key))
        } else {
            None
        };
        literal.unwrap_or_default()
    }

    // Go: checker/checker.go:26377 isLiteralType
    pub fn is_literal_type(&self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::BOOLEAN) {
            return true;
        }
        if t.flags().intersects(TypeFlags::UNION) {
            if t.flags().intersects(TypeFlags::ENUM_LITERAL) {
                return true;
            }
            return t.types().iter().all(|&u| self.is_unit_type(u));
        }
        self.is_unit_type(t)
    }

    // Go: checker/checker.go:26390 isNeitherUnitTypeNorNever
    pub fn is_neither_unit_type_nor_never(&self, t: TypeId) -> bool {
        !t.flags().intersects(TypeFlags::UNIT | TypeFlags::NEVER)
    }

    // Go: checker/checker.go:26394 isUnitType
    pub fn is_unit_type(&self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::UNIT)
    }

    // Go: checker/checker.go:26398 isUnitLikeType
    pub fn is_unit_like_type(&mut self, t: TypeId) -> bool {
        // Intersections that reduce to 'never' (e.g. 'T & null' where 'T extends {}') are not unit types.
        let t = self.get_base_constraint_or_type(t);
        // Scan intersections such that tagged literal types are considered unit types.
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            return t.types().iter().any(|&u| self.is_unit_type(u));
        }
        self.is_unit_type(t)
    }

    // Go: checker/checker.go:26408 extractUnitType
    pub fn extract_unit_type(&self, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            let u = t
                .types()
                .into_iter()
                .find(|&u| self.is_unit_type(u))
                .unwrap_or_default();
            if u.is_some() {
                return u;
            }
        }
        t
    }

    // Go: checker/checker.go:26418 getBaseTypeOfLiteralType
    pub fn get_base_type_of_literal_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::ENUM_LIKE) {
            return self.get_base_type_of_enum_like_type(t);
        } else if flags.intersects(
            TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING,
        ) {
            return self.string_type;
        } else if flags.intersects(TypeFlags::NUMBER_LITERAL) {
            return self.number_type;
        } else if flags.intersects(TypeFlags::BIG_INT_LITERAL) {
            return self.bigint_type;
        } else if flags.intersects(TypeFlags::BOOLEAN_LITERAL) {
            return self.boolean_type;
        } else if flags.intersects(TypeFlags::UNION) {
            return self.get_base_type_of_literal_type_union(t);
        }
        t
    }

    // This like getBaseTypeOfLiteralType, but instead treats enum literals as strings/numbers instead
    // of returning their enum base type (which depends on the types of other literals in the enum).
    // Go: checker/checker.go:26438 getBaseTypeOfLiteralTypeForComparison
    pub fn get_base_type_of_literal_type_for_comparison(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(
            TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING,
        ) {
            return self.string_type;
        } else if flags.intersects(TypeFlags::NUMBER_LITERAL | TypeFlags::ENUM) {
            return self.number_type;
        } else if flags.intersects(TypeFlags::BIG_INT_LITERAL) {
            return self.bigint_type;
        } else if flags.intersects(TypeFlags::BOOLEAN_LITERAL) {
            return self.boolean_type;
        } else if flags.intersects(TypeFlags::UNION) {
            return self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.get_base_type_of_literal_type_for_comparison(t)
            });
        }
        t
    }

    // Go: checker/checker.go:26454 getBaseTypeOfEnumLikeType
    pub fn get_base_type_of_enum_like_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        let symbol = t.symbol();
        if flags.intersects(TypeFlags::ENUM_LIKE)
            && symbol.flags().intersects(SymbolFlags::ENUM_MEMBER)
        {
            let parent = self.get_parent_of_symbol(symbol);
            return self.get_declared_type_of_symbol(parent);
        }
        t
    }

    // Go: checker/checker.go:26461 getBaseTypeOfLiteralTypeUnion
    pub fn get_base_type_of_literal_type_union(&mut self, t: TypeId) -> TypeId {
        let slot = CachedType(CachedTypeKey {
            kind: CachedTypeKind::LITERAL_UNION_BASE_TYPE,
            type_id: t,
        });
        let cached = self.get(slot);
        if cached.is_some() {
            return cached;
        }
        let frame = self.begin_fact(slot);
        let result = self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
            c.get_base_type_of_literal_type(t)
        });
        self.finish(frame, slot, result)
    }

    // Go: checker/checker.go:26471 getWidenedLiteralType
    pub fn get_widened_literal_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::ENUM_LIKE) && self.is_fresh_literal_type(t) {
            return self.get_base_type_of_enum_like_type(t);
        } else if flags.intersects(TypeFlags::STRING_LITERAL) && self.is_fresh_literal_type(t) {
            return self.string_type;
        } else if flags.intersects(TypeFlags::NUMBER_LITERAL) && self.is_fresh_literal_type(t) {
            return self.number_type;
        } else if flags.intersects(TypeFlags::BIG_INT_LITERAL) && self.is_fresh_literal_type(t) {
            return self.bigint_type;
        } else if flags.intersects(TypeFlags::BOOLEAN_LITERAL) && self.is_fresh_literal_type(t) {
            return self.boolean_type;
        } else if flags.intersects(TypeFlags::UNION) {
            return self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.get_widened_literal_type(t)
            });
        }
        t
    }

    // Go: checker/checker.go:26489 getWidenedUniqueESSymbolType
    pub fn get_widened_unique_es_symbol_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
            return self.es_symbol_type;
        } else if flags.intersects(TypeFlags::UNION) {
            return self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.get_widened_unique_es_symbol_type(t)
            });
        }
        t
    }

    // Go: checker/checker.go:26499 getWidenedLiteralLikeTypeForContextualType
    pub fn get_widened_literal_like_type_for_contextual_type(
        &mut self,
        mut t: TypeId,
        contextual_type: TypeId,
    ) -> TypeId {
        if !self.is_literal_of_contextual_type(t, contextual_type) {
            let widened = self.get_widened_literal_type(t);
            t = self.get_widened_unique_es_symbol_type(widened);
        }
        self.get_regular_type_of_literal_type(t)
    }

    // Go: checker/checker.go:26506 isLiteralOfContextualType
    pub fn is_literal_of_contextual_type(
        &mut self,
        candidate_type: TypeId,
        contextual_type: TypeId,
    ) -> bool {
        if contextual_type.is_some() {
            let contextual_flags = contextual_type.flags();
            if contextual_flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
                return contextual_type
                    .types()
                    .into_iter()
                    .any(|t| self.is_literal_of_contextual_type(candidate_type, t));
            }
            if contextual_flags.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE) {
                // If the contextual type is a type variable constrained to a primitive type, consider
                // this a literal context for literals of that primitive type. For example, given a
                // type parameter 'T extends string', infer string literal types for T.
                let mut constraint = self.get_base_constraint_of_type(contextual_type);
                if constraint.is_nil() {
                    constraint = self.unknown_type;
                }
                return self.maybe_type_of_kind(constraint, TypeFlags::STRING)
                    && self.maybe_type_of_kind(candidate_type, TypeFlags::STRING_LITERAL)
                    || self.maybe_type_of_kind(constraint, TypeFlags::NUMBER)
                        && self.maybe_type_of_kind(candidate_type, TypeFlags::NUMBER_LITERAL)
                    || self.maybe_type_of_kind(constraint, TypeFlags::BIG_INT)
                        && self.maybe_type_of_kind(candidate_type, TypeFlags::BIG_INT_LITERAL)
                    || self.maybe_type_of_kind(constraint, TypeFlags::ES_SYMBOL)
                        && self.maybe_type_of_kind(candidate_type, TypeFlags::UNIQUE_ES_SYMBOL)
                    || self.is_literal_of_contextual_type(candidate_type, constraint);
            }
            // If the contextual type is a literal of a particular primitive type, we consider this a
            // literal context for all literals of that primitive type.
            return contextual_flags.intersects(
                TypeFlags::STRING_LITERAL
                    | TypeFlags::INDEX
                    | TypeFlags::TEMPLATE_LITERAL
                    | TypeFlags::STRING_MAPPING,
            ) && self.maybe_type_of_kind(candidate_type, TypeFlags::STRING_LITERAL)
                || contextual_flags.intersects(TypeFlags::NUMBER_LITERAL)
                    && self.maybe_type_of_kind(candidate_type, TypeFlags::NUMBER_LITERAL)
                || contextual_flags.intersects(TypeFlags::BIG_INT_LITERAL)
                    && self.maybe_type_of_kind(candidate_type, TypeFlags::BIG_INT_LITERAL)
                || contextual_flags.intersects(TypeFlags::BOOLEAN_LITERAL)
                    && self.maybe_type_of_kind(candidate_type, TypeFlags::BOOLEAN_LITERAL)
                || contextual_flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL)
                    && self.maybe_type_of_kind(candidate_type, TypeFlags::UNIQUE_ES_SYMBOL);
        }
        false
    }

    // Go: checker/checker.go:26538 mapTypeWithAlias
    pub fn map_type_with_alias(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> TypeId,
        alias: TypeAliasId,
    ) -> TypeId {
        if t.flags().intersects(TypeFlags::UNION) && alias.is_some() {
            let mapped: Vec<TypeId> = t.types().into_iter().map(|u| f(self, u)).collect();
            return self.get_union_type_ex(&mapped, UnionReduction::LITERAL, alias, TypeId::NIL);
        }
        self.map_type(t, f)
    }

    // Go: checker/checker.go:26545 mapType
    pub fn map_type(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> TypeId,
    ) -> TypeId {
        self.map_type_ex(t, f, false /*noReductions*/)
    }

    // Go: checker/checker.go:26549 mapTypeEx
    pub fn map_type_ex(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> TypeId,
        no_reductions: bool,
    ) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::NEVER) {
            return t;
        }
        if !flags.intersects(TypeFlags::UNION) {
            return f(self, t);
        }
        let origin = t.origin();
        let types = if origin.is_some() && origin.flags().intersects(TypeFlags::UNION) {
            origin.types()
        } else {
            t.types()
        };
        // PORT: until the first changed element every mapped type equals its
        // non-nil source, so the mapped list is built only from the first
        // change, and a mapping that changes nothing costs no copy (Go
        // `changed` is `mapped_types.is_some()`). The list is a stack
        // `TypeSet`, as Go's `getTemporaryTypeSet` (`inline [16]`).
        // PERF: the prefix is copied with an iterator, as
        // `extend_from_slice` on a `SmallVec` costs a memmove and a memcpy
        // call. Go keeps spilled sets on a free list; a port of that list
        // measured slower than these stack sets, so the port has none.
        let mut mapped_types: Option<TypeSet> = None;
        for (i, s) in types.into_iter().enumerate() {
            let mapped = if s.flags().intersects(TypeFlags::UNION) {
                self.map_type_ex(s, f, no_reductions)
            } else {
                f(self, s)
            };
            if let Some(list) = &mut mapped_types {
                if mapped.is_some() {
                    list.push(mapped);
                }
            } else if mapped != s {
                let mut list = TypeSet::with_capacity(types.len());
                list.extend(types[..i].iter().copied());
                if mapped.is_some() {
                    list.push(mapped);
                }
                mapped_types = Some(list);
            }
        }
        if let Some(mapped_types) = mapped_types {
            if mapped_types.is_empty() {
                return TypeId::NIL;
            }
            let reduction = if no_reductions {
                UnionReduction::NONE
            } else {
                UnionReduction::LITERAL
            };
            return self.get_union_type_ex(
                &mapped_types,
                reduction,
                TypeAliasId::NIL, /*alias*/
                TypeId::NIL,      /*origin*/
            );
        }
        t
    }

    // Go: checker/checker.go:26604 getUnionOrIntersectionType
    pub fn get_union_or_intersection_type(
        &mut self,
        types: &[TypeId],
        is_union: bool,
        union_reduction: UnionReduction,
    ) -> TypeId {
        if is_union {
            return self.get_union_type_ex(types, union_reduction, TypeAliasId::NIL, TypeId::NIL);
        }
        self.get_intersection_type(types)
    }

    // Go: checker/checker.go:26611 getUnionType
    pub fn get_union_type(&mut self, types: &[TypeId]) -> TypeId {
        self.get_union_type_ex(
            types,
            UnionReduction::LITERAL,
            TypeAliasId::NIL, /*alias*/
            TypeId::NIL,      /*origin*/
        )
    }

    // We sort and deduplicate the constituent types based on object identity. If the subtypeReduction
    // flag is specified we also reduce the constituent type set to only include types that aren't subtypes
    // of other types. Subtype reduction is expensive for large union types and is possible only when union
    // types are known not to circularly reference themselves (as is the case with union types created by
    // expression constructs such as array literals and the || and ?: operators). Named types can
    // circularly reference themselves and therefore cannot be subtype reduced during their declaration.
    // For example, "type Item = string | (() => Item" is a named type that circularly references itself.
    // Go: checker/checker.go:26622 getUnionTypeEx
    pub fn get_union_type_ex(
        &mut self,
        types: &[TypeId],
        union_reduction: UnionReduction,
        alias: TypeAliasId,
        origin: TypeId,
    ) -> TypeId {
        if types.is_empty() {
            return self.never_type;
        }
        if types.len() == 1 {
            return types[0];
        }
        // We optimize for the common case of unioning a union type with some other type (such as `undefined`).
        if types.len() == 2
            && origin.is_nil()
            && (types[0].flags().intersects(TypeFlags::UNION)
                || types[1].flags().intersects(TypeFlags::UNION))
        {
            let (mut id1, mut id2) = (types[0], types[1]);
            // Go compares the ids. Any order does, if it is the same in each
            // call.
            if id1.bits() > id2.bits() {
                std::mem::swap(&mut id1, &mut id2);
            }
            let key = UnionOfUnionKey {
                id1,
                id2,
                r: union_reduction,
                a: get_alias_key(alias),
            };
            let mut t = self.get(UnionOfUnion(key));
            if t.is_nil() {
                #[cfg(debug_assertions)]
                self.note_call(
                    UnionOfUnion(key),
                    Call::Union(types.to_vec(), union_reduction, alias),
                );
                let frame = self.begin_fact(UnionOfUnion(key));
                t = self.get_union_type_worker(
                    types,
                    union_reduction,
                    alias,
                    TypeId::NIL, /*origin*/
                );
                t = self.finish(frame, UnionOfUnion(key), t);
            }
            return t;
        }
        // PERF (unionmemo1, not in Go): the memo of recent calls.
        if origin.is_nil() && union_reduction != UnionReduction::SUBTYPE {
            return self.get_union_type_kept(types, union_reduction, alias);
        }
        self.get_union_type_worker(types, union_reduction, alias, origin)
    }

    /// PERF (unionmemo1, not in Go): `get_union_type_worker` for a call with
    /// no origin and no subtype reduction, through the memo of recent calls
    /// (`UnionCalls`). Go runs the worker again on every call.
    fn get_union_type_kept(
        &mut self,
        types: &[TypeId],
        union_reduction: UnionReduction,
        alias: TypeAliasId,
    ) -> TypeId {
        let call = UnionCall {
            reduction: union_reduction,
            alias,
            types,
        };
        let hash = call.hash();
        if let Some((t, makes_origin)) = self.union_calls.get(hash, &call) {
            if makes_origin {
                // Go makes the origin type again and drops it. Its id is used.
                self.union_calls.origins += 1;
                self.type_count += 1;
            }
            return t;
        }
        let UnionCalls { mark, origins, .. } = self.union_calls;
        let t = self.get_union_type_worker(types, union_reduction, alias, TypeId::NIL);
        if self.union_calls.mark == mark && t != self.error_type {
            let makes_origin = self.union_calls.origins != origins;
            self.union_calls.put(hash, &call, t, makes_origin);
        }
        t
    }

    // Go: checker/checker.go:26647 getUnionTypeWorker
    pub fn get_union_type_worker(
        &mut self,
        types: &[TypeId],
        union_reduction: UnionReduction,
        alias: TypeAliasId,
        mut origin: TypeId,
    ) -> TypeId {
        // PORT: the set is built in a stack `TypeSet` and reduced in place.
        // `get_union_type_from_sorted_list` copies it only when it creates
        // the union.
        let mut type_set = TypeSet::new();
        let (includes, ordered) = self.add_types_to_union(types, &mut type_set);
        // PERF: the set before the reductions, for `types_not_in_named_unions`.
        let mut full_set = TypeSet::new();
        if ordered && origin.is_nil() && includes.intersects(TypeFlags::UNION) {
            full_set.extend_from_slice(&type_set);
        }
        if union_reduction != UnionReduction::NONE {
            if includes.intersects(TypeFlags::ANY_OR_UNKNOWN) {
                if includes.intersects(TypeFlags::ANY) {
                    if includes.intersects(TypeFlags::INCLUDES_WILDCARD) {
                        return self.wildcard_type;
                    } else if includes.intersects(TypeFlags::INCLUDES_ERROR) {
                        return self.error_type;
                    }
                    return self.any_type;
                }
                return self.unknown_type;
            }
            if includes.intersects(TypeFlags::UNDEFINED) {
                // If type set contains both undefinedType and missingType, remove missingType
                if type_set.len() >= 2
                    && type_set[0] == self.undefined_type
                    && type_set[1] == self.missing_type
                {
                    type_set.remove(1);
                }
            }
            let reduce_void_undefined = union_reduction == UnionReduction::SUBTYPE;
            if Self::may_have_redundant_literal_types(includes, reduce_void_undefined) {
                self.remove_redundant_literal_types(&mut type_set, includes, reduce_void_undefined);
            }
            if includes.intersects(TypeFlags::STRING_LITERAL)
                && includes.intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
            {
                self.remove_string_literals_matched_by_template_literals(&mut type_set);
            }
            if includes.intersects(TypeFlags::INCLUDES_CONSTRAINED_TYPE_VARIABLE) {
                self.union_calls.mark += 1;
                self.remove_constrained_type_variables(&mut type_set);
                // This can add a type.
                full_set.clear();
            }
            if union_reduction == UnionReduction::SUBTYPE
                && !self.remove_subtypes(&mut type_set, includes.intersects(TypeFlags::OBJECT))
            {
                return self.error_type;
            }
            if type_set.is_empty() {
                if includes.intersects(TypeFlags::NULL) {
                    if includes.intersects(TypeFlags::INCLUDES_NON_WIDENING_TYPE) {
                        return self.null_type;
                    }
                    return self.null_widening_type;
                } else if includes.intersects(TypeFlags::UNDEFINED) {
                    if includes.intersects(TypeFlags::INCLUDES_NON_WIDENING_TYPE) {
                        return self.undefined_type;
                    }
                    return self.undefined_widening_type;
                }
                return self.never_type;
            }
        }
        if origin.is_nil() && includes.intersects(TypeFlags::UNION) {
            let named_unions = self.add_named_unions(Vec::new(), types);
            let reduced_types = types_not_in_named_unions(&full_set, &type_set, &named_unions);
            let mut reduced_types = reduced_types.unwrap_or_else(|| {
                let types = named_unions.iter().flat_map(|u| u.types());
                let named_types: FxHashSet<TypeId> = types.collect();
                let types = type_set.iter().copied();
                types.filter(|t| !named_types.contains(t)).collect()
            });
            if alias.is_nil() && named_unions.len() == 1 && reduced_types.is_empty() {
                return named_unions[0];
            }
            // We create a denormalized origin type only when the union was created from one or more named unions
            // (unions with alias symbols or origins) and when there is no overlap between those named unions.
            let mut named_types_count = 0;
            for &u in &named_unions {
                named_types_count += u.types().len();
            }
            if named_types_count + reduced_types.len() == type_set.len() {
                for &t in &named_unions {
                    self.insert_type(&mut reduced_types, t);
                }
                self.union_calls.origins += 1;
                if self.tracer.is_some() {
                    // The trace has each origin type.
                    self.union_calls.mark += 1;
                }
                origin = self.new_union_type(ObjectFlags::NONE, &reduced_types);
            }
        }
        self.get_union_type_from_sorted_list(&type_set, union_object_flags(includes), alias, origin)
    }

    // This function assumes the constituent type list is sorted and deduplicated.
    // Go: checker/checker.go:26740 getUnionTypeFromSortedList
    pub fn get_union_type_from_sorted_list(
        &mut self,
        types: &[TypeId],
        mut precomputed_object_flags: ObjectFlags,
        alias: TypeAliasId,
        origin: TypeId,
    ) -> TypeId {
        if types.is_empty() {
            return self.never_type;
        }
        if types.len() == 1 {
            return types[0];
        }
        let key = get_union_key(types, origin, alias);
        if let Some(t) = self.tables.union_types.get(key) {
            return t;
        }
        // The includes of the first creator can hold a type that it removed
        // from the list. Then Go misses these flags (checker.go:26331).
        if self.shared_rules.creators {
            // The two flags need no more of `includes_of_union_member`.
            let flags = types.iter().fold(TypeFlags::NONE, |all, t| all | t.flags());
            let mut includes = flags & TypeFlags::INCLUDES_MASK;
            if flags.intersects(TypeFlags::INSTANTIABLE) {
                includes |= TypeFlags::INCLUDES_INSTANTIABLE;
            }
            precomputed_object_flags = union_object_flags(includes);
        }
        let propagating = self.get_propagating_flags_of_types(types, TypeFlags::NULLABLE);
        let t = self.new_union_type(precomputed_object_flags | propagating, types);
        t.as_union_type().set_origin(origin);
        t.set_alias(alias);
        if types.len() == 2
            && types[0].flags().intersects(TypeFlags::BOOLEAN_LITERAL)
            && types[1].flags().intersects(TypeFlags::BOOLEAN_LITERAL)
        {
            t.set_flags(t.flags() | TypeFlags::BOOLEAN);
        }
        // The declared type of an enum: no type alias has the symbol of an
        // enum. PORT: Go does this in `getDeclaredTypeOfEnum`, but there
        // another thread can have the union.
        let symbol = alias.symbol();
        if symbol.flags().intersects(SymbolFlags::ENUM) {
            t.set_flags(t.flags() | TypeFlags::ENUM_LITERAL);
            t.set_symbol(symbol);
        }
        self.tables.union_types.insert(&self.heap, key, t)
    }

    // Go: checker/checker.go:26761 UnionTypes
    // PORT: Go returns `iter.Seq[*Type]` over the map values; this returns
    // them as a `Vec` (map order, like Go).
    pub fn union_types(&self) -> Vec<TypeId> {
        self.tables.union_types.own().values().collect()
    }

    // Go: checker/checker.go:26765 addTypesToUnion
    // PORT: `types` is empty before. The last value is true when
    // `CompareTypes` is a strict total order on the types (see `union_runs`).
    pub fn add_types_to_union(
        &mut self,
        source_types: &[TypeId],
        types: &mut TypeSet,
    ) -> (TypeFlags, bool) {
        types.reserve(source_types.len());
        let mut includes = TypeFlags::NONE;
        // The places of the members of each union in `types`.
        let mut unions: SmallVec<[(usize, usize); 4]> = SmallVec::new();
        let mut last_type = TypeId::NIL;
        for &t in source_types {
            if t != last_type {
                if t.flags().intersects(TypeFlags::UNION) {
                    if t.alias().is_some() || t.as_union_type().origin().is_some() {
                        includes |= TypeFlags::UNION;
                    }
                    // PERF: a union has no member that Go `addType` leaves
                    // out: its members came through here.
                    includes |= self.includes_of_union_members(t);
                    let start = types.len();
                    types.extend_from_slice(&t.types());
                    unions.push((start, types.len()));
                } else if !t.flags().intersects(TypeFlags::NEVER) {
                    // We ignore 'never' types in unions
                    includes |= self.includes_of_union_member(t);
                    if self.strict_null_checks || !t.flags().intersects(TypeFlags::NULLABLE) {
                        types.push(t);
                    }
                }
                last_type = t;
            }
        }
        // Sort and deduplicate types
        let ordered = self.merge_sorted_runs(types, &unions);
        if !ordered {
            // Go: checker/checker.go:26410 slices.SortStableFunc(types, CompareTypes)
            crate::gostd::slices::sort_stable_func(types, |&a, &b| self.compare_types(a, b));
            types.dedup();
        }
        (includes, ordered)
    }

    // Go: checker/checker.go:26827 addNamedUnions
    pub fn add_named_unions(&self, mut named_unions: Vec<TypeId>, types: &[TypeId]) -> Vec<TypeId> {
        for &t in types {
            if t.flags().intersects(TypeFlags::UNION) {
                let origin = t.as_union_type().origin();
                let origin_is_union =
                    origin.is_some() && origin.flags().intersects(TypeFlags::UNION);
                if t.alias().is_some() || origin.is_some() && !origin_is_union {
                    if !named_unions.contains(&t) {
                        named_unions.push(t);
                    }
                } else if origin.is_some() && origin_is_union {
                    named_unions = self.add_named_unions(named_unions, &origin.types());
                }
            }
        }
        named_unions
    }

    /// False when `remove_redundant_literal_types` removes nothing.
    // PERF: Go looks at each member when `includes` has a literal flag.
    fn may_have_redundant_literal_types(includes: TypeFlags, reduce_void_undefined: bool) -> bool {
        let has = |flags: TypeFlags| includes.intersects(flags);
        has(INCLUDES_FRESH_LITERAL)
            || has(TypeFlags::STRING)
                && has(TypeFlags::STRING_LITERAL
                    | TypeFlags::TEMPLATE_LITERAL
                    | TypeFlags::STRING_MAPPING)
            || has(TypeFlags::NUMBER) && has(TypeFlags::NUMBER_LITERAL)
            || has(TypeFlags::BIG_INT) && has(TypeFlags::BIG_INT_LITERAL)
            || has(TypeFlags::ES_SYMBOL) && has(TypeFlags::UNIQUE_ES_SYMBOL)
            || reduce_void_undefined && has(TypeFlags::VOID) && has(TypeFlags::UNDEFINED)
    }

    // Go: checker/checker.go:26841 removeRedundantLiteralTypes
    // PORT: Go returns the filtered slice; Rust filters `types` in place.
    pub fn remove_redundant_literal_types(
        &mut self,
        types: &mut TypeSet,
        includes: TypeFlags,
        reduce_void_undefined: bool,
    ) {
        let mut i = types.len();
        while i > 0 {
            i -= 1;
            let t = types[i];
            let flags = t.flags();
            let remove = flags.intersects(
                TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING,
            ) && includes.intersects(TypeFlags::STRING)
                || flags.intersects(TypeFlags::NUMBER_LITERAL)
                    && includes.intersects(TypeFlags::NUMBER)
                || flags.intersects(TypeFlags::BIG_INT_LITERAL)
                    && includes.intersects(TypeFlags::BIG_INT)
                || flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL)
                    && includes.intersects(TypeFlags::ES_SYMBOL)
                || reduce_void_undefined
                    && flags.intersects(TypeFlags::UNDEFINED)
                    && includes.intersects(TypeFlags::VOID)
                || self.is_fresh_literal_type(t)
                    && self.contains_type(types, t.as_literal_type().regular_type());
            if remove {
                types.remove(i);
            }
        }
    }

    // Go: checker/checker.go:26860 removeStringLiteralsMatchedByTemplateLiterals
    // PORT: Go returns the filtered slice; Rust filters `types` in place.
    // PERF: Go calls `isTypeMatchedByTemplateLiteralOrStringMapping`
    // for each template until one matches. For a template literal, that call
    // first tests the start and end texts (Go `inferFromLiteralPartsToTemplateLiteral`)
    // and returns false with no other effect when they do not match, which
    // is almost every pair. So the end texts of all templates are read once
    // (`TemplateLiteralEnds`), each string literal is tested against them,
    // and only the templates that pass (and string mappings) get Go's call,
    // in Go's order. The calls with an effect and their order are Go's.
    pub fn remove_string_literals_matched_by_template_literals(&mut self, types: &mut TypeSet) {
        let templates: Vec<TypeId> = types
            .iter()
            .copied()
            .filter(|&t| self.is_pattern_literal_type(t))
            .collect();
        if !templates.is_empty() {
            // A repeat of the reduction has no effect when the text of a
            // literal decides alone (see `UnionCalls`).
            let is_plain = |t: TypeId| {
                t.flags().intersects(
                    TypeFlags::ANY | TypeFlags::STRING | TypeFlags::NUMBER | TypeFlags::BIG_INT,
                )
            };
            if !templates.iter().all(|t| {
                t.flags().intersects(TypeFlags::TEMPLATE_LITERAL)
                    && t.types().into_iter().all(is_plain)
            }) {
                self.union_calls.mark += 1;
            }
            let ends = TemplateLiteralEnds::new(&templates);
            let mut candidates: SmallVec<[TypeId; 4]> = SmallVec::new();
            let mut i = types.len();
            while i > 0 {
                i -= 1;
                let t = types[i];
                if !t.flags().intersects(TypeFlags::STRING_LITERAL) {
                    continue;
                }
                candidates.clear();
                self.template_candidates_of_string_literal(t, &templates, &ends, &mut candidates);
                if candidates.iter().any(|&template| {
                    self.is_type_matched_by_template_literal_or_string_mapping(t, template)
                }) {
                    types.remove(i);
                }
            }
        }
    }

    // Go: checker/checker.go:26877 isTypeMatchedByTemplateLiteralOrStringMapping
    pub fn is_type_matched_by_template_literal_or_string_mapping(
        &mut self,
        t: TypeId,
        template: TypeId,
    ) -> bool {
        if template.flags().intersects(TypeFlags::TEMPLATE_LITERAL) {
            // PERF: most pairs fail the start and end text test,
            // so it runs before the inference.
            if t.flags().intersects(TypeFlags::STRING_LITERAL)
                && self.string_literal_misses_template_literal_ends(t, template)
            {
                return false;
            }
            return self.is_type_matched_by_template_literal_type(
                t,
                template,
                TypeComparer::Assignable,
            );
        }
        self.is_member_of_string_mapping(t, template)
    }

    // Go: checker/checker.go:26884 removeConstrainedTypeVariables
    // PORT: Go returns the new slice; Rust changes `types` in place.
    pub fn remove_constrained_type_variables(&mut self, types: &mut TypeSet) {
        let mut type_variables: Vec<TypeId> = Vec::new();
        // First collect a list of the type variables occurring in constraining intersections.
        for &t in types.iter() {
            if let Some((variable, _)) = self.constrained_type_variable_parts_p28(t) {
                if !type_variables.contains(&variable) {
                    type_variables.push(variable);
                }
            }
        }
        // For each type variable, check if the constraining intersections for that type variable fully
        // cover the constraint of the type variable; if so, remove the constraining intersections and
        // substitute the type variable.
        for type_variable in type_variables {
            let mut primitives: Vec<TypeId> = Vec::new();
            // First collect the primitive types from the constraining intersections.
            for &t in types.iter() {
                if let Some((variable, primitive)) = self.constrained_type_variable_parts_p28(t) {
                    if variable == type_variable {
                        self.insert_type(&mut primitives, primitive);
                    }
                }
            }
            // If every constituent in the type variable's constraint is covered by an intersection of the type
            // variable and that constituent, remove those intersections and substitute the type variable.
            let constraint = self.get_base_constraint_of_type(type_variable);
            let covered = {
                let primitives = &primitives;
                self.every_type(constraint, &mut |c: &mut Checker, t: TypeId| {
                    c.contains_type(primitives, t)
                })
            };
            if covered {
                let mut i = types.len();
                while i > 0 {
                    i -= 1;
                    let t = types[i];
                    if let Some((variable, primitive)) = self.constrained_type_variable_parts_p28(t)
                    {
                        if variable == type_variable && self.contains_type(&primitives, primitive) {
                            types.remove(i);
                        }
                    }
                }
                // Go `insertType(types, typeVariable)`, in place.
                let (index, found) = self.search_union_types(types, type_variable);
                if !found {
                    types.insert(index, type_variable);
                }
            }
        }
    }

    // PORT: shared helper for the three identical blocks in Go
    // removeConstrainedTypeVariables. For an intersection flagged
    // IsConstrainedTypeVariable it returns (types[index], types[1-index]),
    // where index is 0 when types[0] is a type variable and 1 otherwise.
    fn constrained_type_variable_parts_p28(&self, t: TypeId) -> Option<(TypeId, TypeId)> {
        if t.flags().intersects(TypeFlags::INTERSECTION)
            && t.object_flags()
                .intersects(ObjectFlags::IS_CONSTRAINED_TYPE_VARIABLE)
        {
            let types = t.types();
            let index = usize::from(!types[0].flags().intersects(TypeFlags::TYPE_VARIABLE));
            return Some((types[index], types[1 - index]));
        }
        None
    }

    // Go: checker/checker.go:26937 removeSubtypes
    // PORT: Go returns the reduced slice, or nil when the union is too
    // complex. Rust reduces `types` in place and returns false for nil.
    pub fn remove_subtypes(&mut self, types: &mut TypeSet, has_object_types: bool) -> bool {
        // [] and [T] immediately reduce to [] and [T] respectively
        if types.len() < 2 {
            return true;
        }
        let slot = SubtypeReduction(get_type_list_key(types));
        let cached = self.get(slot);
        if cached.is_some() {
            types.clear();
            types.extend_from_slice(&cached);
            return true;
        }
        #[cfg(debug_assertions)]
        self.note_call(slot, Call::Subtypes(types.to_vec(), has_object_types));
        let frame = self.begin_fact(slot);
        let sorted = self.sort_forms(types);
        let done = self.remove_subtypes_worker(types, has_object_types);
        if let Some(mut sorted) = sorted {
            sorted.retain(|t| types.contains(t));
            *types = sorted;
        }
        // Go clones the list into an arena, which gives nil when no type is
        // left. So the caller returns its error type, as after an error.
        if !done || types.is_empty() {
            self.end(frame);
            return false;
        }
        let list = self.list(types);
        let reduced = self.finish(frame, slot, list);
        if !reduced.same(list) {
            types.clear();
            types.extend_from_slice(&reduced);
        }
        true
    }

    /// The part of Go `removeSubtypes` after the read of the cache.
    fn remove_subtypes_worker(&mut self, types: &mut TypeSet, has_object_types: bool) -> bool {
        // We assume that redundant primitive types have already been removed from the types array and that there
        // are no any and unknown types in the array. Thus, the only possible supertypes for primitive types are empty
        // object types, and if none of those are present we can exclude primitive types from the subtype check.
        let mut has_empty_object = false;
        if has_object_types {
            for &t in types.iter() {
                if t.flags().intersects(TypeFlags::OBJECT) && !self.is_generic_mapped_type(t) {
                    let resolved = self.resolve_structured_type_members(t);
                    if self.is_empty_resolved_type(t, resolved) {
                        has_empty_object = true;
                        break;
                    }
                }
            }
        }
        let length = types.len();
        let mut i = length;
        let mut count: usize = 0;
        while i > 0 {
            i -= 1;
            let source = types[i];
            let source_flags = source.flags();
            if has_empty_object || source_flags.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) {
                // A type parameter with a union constraint may be a subtype of some union, but not a subtype of the
                // individual constituents of that union. For example, `T extends A | B` is a subtype of `A | B`, but not
                // a subtype of just `A` or just `B`. When we encounter such a type parameter, we therefore check if the
                // type parameter is a subtype of a union of all the other types.
                if source_flags.intersects(TypeFlags::TYPE_PARAMETER) {
                    let base = self.get_base_constraint_or_type(source);
                    if base.flags().intersects(TypeFlags::UNION) {
                        let never = self.never_type;
                        let others: Vec<TypeId> = types
                            .iter()
                            .map(|&t| if t == source { never } else { t })
                            .collect();
                        let others_union = self.get_union_type(&others);
                        let relation = self.strict_subtype_relation.clone();
                        if self.is_type_related_to(source, others_union, &relation) {
                            types.remove(i);
                        }
                        continue;
                    }
                }
                // Find the first property with a unit type, if any. When constituents have a property by the same name
                // but of a different unit type, we can quickly disqualify them from subtype checks. This helps subtype
                // reduction of large discriminated union types.
                let mut key_property = SymbolId::NIL;
                let mut key_property_type = TypeId::NIL;
                if source_flags.intersects(
                    TypeFlags::OBJECT
                        | TypeFlags::INTERSECTION
                        | TypeFlags::INSTANTIABLE_NON_PRIMITIVE,
                ) {
                    for p in self.get_properties_of_type(source) {
                        let prop_type = self.get_type_of_symbol(p);
                        if self.is_unit_type(prop_type) {
                            key_property = p;
                            break;
                        }
                    }
                }
                if key_property.is_some() {
                    let prop_type = self.get_type_of_symbol(key_property);
                    key_property_type = self.get_regular_type_of_literal_type(prop_type);
                }
                // PORT: Go ranges over the slice captured at loop start and
                // breaks right after a delete, so indexing the live Vec matches.
                let mut j = 0;
                while j < types.len() {
                    let target = types[j];
                    j += 1;
                    if source != target {
                        if count == 100000 {
                            // After 100000 subtype checks we estimate the remaining amount of work by assuming the
                            // same ratio of checks per element. If the estimated number of remaining type checks is
                            // greater than 1M we deem the union type too complex to represent. This for example
                            // caps union types at 1000 unique object types.
                            let estimated_count = (count / (length - i)) * length;
                            if estimated_count > 1000000 {
                                if let Some(tr) = self.tracer {
                                    tr.instant(
                                        crate::tracing::Phase::CheckTypes,
                                        "removeSubtypes_DepthLimit",
                                        vec![("estimatedCount", estimated_count.into())],
                                    );
                                }
                                self.error_at_current_node(diag::Expression_produces_a_union_type_that_is_too_complex_to_represent, args![]);
                                return false;
                            }
                        }
                        count += 1;
                        if key_property.is_some()
                            && target.flags().intersects(
                                TypeFlags::OBJECT
                                    | TypeFlags::INTERSECTION
                                    | TypeFlags::INSTANTIABLE_NON_PRIMITIVE,
                            )
                        {
                            let name = key_property.name();
                            let t = self.get_type_of_property_of_type(target, &name);
                            if t.is_some()
                                && self.is_unit_type(t)
                                && self.get_regular_type_of_literal_type(t) != key_property_type
                            {
                                continue;
                            }
                        }
                        if (source == self.empty_object_type
                            || source == self.unknown_empty_object_type)
                            && target.symbol().is_some()
                            && self.is_empty_anonymous_object_type(target)
                        {
                            continue;
                        }
                        let relation = self.strict_subtype_relation.clone();
                        if self.is_type_related_to(source, target, &relation)
                            && (!self
                                .get_target_type(source)
                                .object_flags()
                                .intersects(ObjectFlags::CLASS)
                                || !self
                                    .get_target_type(target)
                                    .object_flags()
                                    .intersects(ObjectFlags::CLASS)
                                || self.is_type_derived_from(source, target))
                        {
                            if self.is_older_form(source, target) {
                                types[j - 1] = source;
                            }
                            types.remove(i);
                            break;
                        }
                    }
                }
            }
        }
        true
    }
}

/// One call of `Checker::get_union_type_kept`, the key of `UnionCalls`.
struct UnionCall<'a> {
    reduction: UnionReduction,
    alias: TypeAliasId,
    /// The types as the caller passed them (not flattened, sorted or
    /// deduplicated).
    types: &'a [TypeId],
}

impl UnionCall<'_> {
    #[inline]
    fn hash(&self) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        h.write_u32(self.reduction.0 as u32);
        h.write_u32(self.alias.symbol().bits());
        for t in self.alias.type_arguments() {
            h.write_u32(t.bits());
        }
        h.write_usize(self.types.len());
        for t in self.types {
            h.write_u32(t.bits());
        }
        h.finish()
    }
}

/// A slot of `UnionCalls`.
#[derive(Clone, Copy, Default)]
struct KeptUnionCall {
    hash: u64,
    /// The call's types, then its alias type arguments, start here in
    /// `UnionCalls::types`.
    start: u32,
    /// 0 in an empty slot: a kept call has at least 2 types.
    types: u32,
    alias_type_arguments: u32,
    alias: SymbolId,
    reduction: i16,
    /// The worker makes an origin type (`UnionCalls::origins`).
    makes_origin: bool,
    answer: TypeId,
}

/// The types of `type_set` that are in none of `named_unions`. `full_set` is
/// the set before the reductions. It has all members of the named unions, or it
/// is empty: then this gives `None`.
// PERF: the lists have one order, so this walks them together. Go makes a set.
// `None` also when they do not: `CompareTypes` can have a circle. And when there
// are many unions: a walk looks at each of them for each type.
fn types_not_in_named_unions(
    full_set: &[TypeId],
    type_set: &[TypeId],
    named_unions: &[TypeId],
) -> Option<Vec<TypeId>> {
    if named_unions.len() > 8 {
        return None;
    }
    let mut named: SmallVec<[_; 4]> = named_unions
        .iter()
        .map(|u| u.types().into_iter().peekable())
        .collect();
    let mut kept = type_set.iter().peekable();
    let mut result = Vec::new();
    for &t in full_set {
        let mut in_named = false;
        for types in &mut named {
            in_named |= types.next_if_eq(&t).is_some();
        }
        if kept.next_if_eq(&&t).is_some() && !in_named {
            result.push(t);
        }
    }
    let at_end = named.iter_mut().all(|types| types.peek().is_none());
    (at_end && kept.peek().is_none()).then_some(result)
}

/// PERF (unionmemo1, not in Go; Bun `UnionCalls`, `check/unions.rs`):
/// `Checker::union_calls`, the results of recent `get_union_type_ex` calls
/// that have no origin and no subtype reduction and do not take Go's 2-type
/// union-of-unions path. The key is (reduction, alias, the types in call
/// order). A hit skips `add_types_to_union`, the reductions and the union
/// key. Go runs `getUnionTypeWorker` again on every call.
///
/// A kept result is what Go's worker returns for the same call at any later
/// time, and that later worker makes nothing:
/// - It reads only data that does not change once a type exists: type flags,
///   the object flags that it tests, alias, union origin and members, the
///   fresh and regular links of literals, and the sort data of
///   `compare_types` (Go writes `alias` and `origin` only directly after it
///   makes the type).
/// - Its sort makes the comparisons of the first call, so it asks only for
///   lazy symbol ids that the first call assigned.
/// - `union_types` only grows, so its lookup in
///   `get_union_type_from_sorted_list` finds the union that the first call
///   found or made.
/// - The one type that the later worker can make is an origin type for named
///   unions, which it drops when it finds that union. A hit gives the origin
///   type its id and does not make it. So type ids and creation order stay
///   Go's.
/// - A call is kept only if `mark` did not move during its worker. The
///   constrained type variable reduction moves it (it relates and
///   instantiates). The template literal reduction moves it when a template
///   has a placeholder that is not `any`, `string`, `number` or `bigint`:
///   for these four a match reads only the texts, and makes only string
///   literal types that the first call made. An `error_type` result is not
///   kept.
///
/// Direct-mapped, at most 4096 slots. The types of the kept calls take at
/// most 2^18 places (1 MiB): when they are full, the types of overwritten
/// calls go (`compact`), and all calls go when the rest fill half of them. A
/// call with more than 2^16 types is not kept.
pub(crate) struct UnionCalls {
    /// A power of two of slots.
    slots: Box<[KeptUnionCall]>,
    /// A hash shifted right by this amount is a slot index.
    shift: u32,
    /// Calls kept since the table last grew or was cleared.
    added: usize,
    /// The types and alias type arguments of the kept calls, end to end.
    types: Vec<TypeId>,
    /// Moves at each step of `get_union_type_worker` that makes its call
    /// unsafe to keep.
    pub(crate) mark: u32,
    /// The origin types that Go's `getUnionTypeWorker` made so far.
    pub(crate) origins: u32,
}

impl Default for UnionCalls {
    fn default() -> Self {
        Self::with_slots(64)
    }
}

impl UnionCalls {
    const MOST_SLOTS: usize = 1 << 12;
    const MOST_TYPES: usize = 1 << 18;

    fn with_slots(len: usize) -> Self {
        Self {
            slots: vec![KeptUnionCall::default(); len].into_boxed_slice(),
            shift: 64 - len.trailing_zeros(),
            added: 0,
            types: Vec::new(),
            mark: 0,
            origins: 0,
        }
    }

    #[inline]
    fn slot(&self, hash: u64) -> usize {
        (hash.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize
    }

    #[inline]
    fn get(&self, hash: u64, call: &UnionCall<'_>) -> Option<(TypeId, bool)> {
        let kept = &self.slots[self.slot(hash)];
        let args = call.alias.type_arguments();
        if kept.hash != hash
            || kept.types as usize != call.types.len()
            || kept.alias_type_arguments as usize != args.len()
            || i32::from(kept.reduction) != call.reduction.0
            || kept.alias != call.alias.symbol()
        {
            return None;
        }
        let (types, rest) = self.types[kept.start as usize..].split_at(call.types.len());
        (types == call.types && rest[..args.len()] == *args)
            .then_some((kept.answer, kept.makes_origin))
    }

    fn put(&mut self, hash: u64, call: &UnionCall<'_>, answer: TypeId, makes_origin: bool) {
        let args = call.alias.type_arguments();
        let len = call.types.len() + args.len();
        if len > Self::MOST_TYPES / 4 {
            return;
        }
        if self.types.len() + len > Self::MOST_TYPES {
            self.compact();
            if self.types.len() + len > Self::MOST_TYPES / 2 {
                self.clear();
            }
        }
        if self.added == self.slots.len() && self.slots.len() < Self::MOST_SLOTS {
            self.grow();
        }
        self.added += 1;
        let slot = self.slot(hash);
        self.slots[slot] = KeptUnionCall {
            hash,
            start: self.types.len() as u32,
            types: call.types.len() as u32,
            alias_type_arguments: args.len() as u32,
            alias: call.alias.symbol(),
            reduction: call.reduction.0 as i16,
            makes_origin,
            answer,
        };
        self.types.extend_from_slice(call.types);
        self.types.extend_from_slice(&args);
    }

    #[cold]
    fn grow(&mut self) {
        let len = self.slots.len() * 4;
        let new = vec![KeptUnionCall::default(); len].into_boxed_slice();
        let old = std::mem::replace(&mut self.slots, new);
        self.shift = 64 - len.trailing_zeros();
        self.added = 0;
        for kept in old.iter().filter(|kept| kept.types != 0) {
            let slot = self.slot(kept.hash);
            self.slots[slot] = *kept;
        }
    }

    /// Keeps only the types of the calls in the slots.
    #[cold]
    fn compact(&mut self) {
        let mut types = Vec::with_capacity(self.types.capacity());
        for kept in self.slots.iter_mut().filter(|kept| kept.types != 0) {
            let start = kept.start as usize;
            let end = start + (kept.types + kept.alias_type_arguments) as usize;
            kept.start = types.len() as u32;
            types.extend_from_slice(&self.types[start..end]);
        }
        self.types = types;
    }

    #[cold]
    fn clear(&mut self) {
        self.slots.fill(KeptUnionCall::default());
        self.types.clear();
        self.added = 0;
    }
}
