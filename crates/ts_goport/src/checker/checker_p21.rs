//! Port of `checker/checker.go` lines 18536-19435: optionality helpers,
//! cached node/modifier flags, the type resolution stack, property, signature
//! and index info lookup, structured member resolution, base types, and
//! signature instantiation.

use crate::checker::checker_p01::ResolutionMark;
use crate::checker::member_layout::{LayoutBase, LazyMembers, NamedMembers};
use crate::prelude::*;
use goport_cell::small::SmallVec;
use goport_cell::writers::allow;
use std::borrow::Cow;

use super::file_job::deferred_place;
use super::relater_p3::misses_text_ends;

impl Checker {
    // Go: checker/checker.go:19065 addOptionality
    pub fn add_optionality(&mut self, t: TypeId) -> TypeId {
        self.add_optionality_ex(t, false /*isProperty*/, true /*isOptional*/)
    }

    // Go: checker/checker.go:19069 addOptionalityEx
    pub fn add_optionality_ex(
        &mut self,
        t: TypeId,
        is_property: bool,
        is_optional: bool,
    ) -> TypeId {
        if self.strict_null_checks && is_optional {
            return self.get_optional_type(t, is_property);
        }
        t
    }

    // Go: checker/checker.go:19076 getOptionalType
    // Not `go_assert!`: Go stops here for `class C { static x; static { this.x = 1; } static y = this.x; }`
    // without `strictNullChecks`. We go on (decision sweepN3-go-assert-2026-10-01).
    pub fn get_optional_type(&mut self, t: TypeId, is_property: bool) -> TypeId {
        debug_assert!(self.strict_null_checks);
        let missing_or_undefined = if is_property {
            self.undefined_or_missing_type
        } else {
            self.undefined_type
        };
        if t == missing_or_undefined
            || t.flags().intersects(TypeFlags::UNION) && t.types()[0] == missing_or_undefined
        {
            return t;
        }
        self.get_union_type(&[t, missing_or_undefined])
    }

    // Go: checker/checker.go:19086 getNullableType
    // Add undefined or null or both to a type if they are missing.
    pub fn get_nullable_type(&mut self, t: TypeId, flags: TypeFlags) -> TypeId {
        let missing = (flags & !t.flags()) & (TypeFlags::UNDEFINED | TypeFlags::NULL);
        if missing.is_empty() {
            return t;
        } else if missing == TypeFlags::UNDEFINED {
            let undefined_type = self.undefined_type;
            return self.get_union_type(&[t, undefined_type]);
        } else if missing == TypeFlags::NULL {
            let null_type = self.null_type;
            return self.get_union_type(&[t, null_type]);
        }
        let undefined_type = self.undefined_type;
        let null_type = self.null_type;
        self.get_union_type(&[t, undefined_type, null_type])
    }

    // Go: checker/checker.go:19099 GetNonNullableType
    pub fn get_non_nullable_type(&mut self, t: TypeId) -> TypeId {
        if self.strict_null_checks {
            return self.get_adjusted_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL);
        }
        t
    }

    // Go: checker/checker.go:19106 IsNullableType
    pub fn is_nullable_type(&mut self, t: TypeId) -> bool {
        self.has_type_facts(t, TypeFacts::IS_UNDEFINED_OR_NULL)
    }

    // Go: checker/checker.go:19110 getNonNullableTypeIfNeeded
    pub fn get_non_nullable_type_if_needed(&mut self, t: TypeId) -> TypeId {
        if self.is_nullable_type(t) {
            return self.get_non_nullable_type(t);
        }
        t
    }

    // Go: checker/checker.go:19117 getDeclarationNodeFlagsFromSymbol
    pub fn get_declaration_node_flags_from_symbol(&mut self, s: SymbolId) -> NodeFlags {
        let value_declaration = s.value_declaration();
        if value_declaration.is_some() {
            return self.get_combined_node_flags_cached(value_declaration);
        }
        NodeFlags::NONE
    }

    // Go: checker/checker.go:19124 getCombinedNodeFlagsCached
    pub fn get_combined_node_flags_cached(&mut self, node: Node) -> NodeFlags {
        // we hold onto the last node and result to speed up repeated lookups against the same node.
        if self.last_get_combined_node_flags_node == node {
            return self.last_get_combined_node_flags_result;
        }
        self.last_get_combined_node_flags_node = lasting(node);
        self.last_get_combined_node_flags_result = get_combined_node_flags(node);
        self.last_get_combined_node_flags_result
    }

    // Go: checker/checker.go:19134 isVarConstLike
    pub fn is_var_const_like(&mut self, node: Node) -> bool {
        let block_scope_kind = self.get_combined_node_flags_cached(node) & NodeFlags::BLOCK_SCOPED;
        block_scope_kind == NodeFlags::CONST
            || block_scope_kind == NodeFlags::USING
            || block_scope_kind == NodeFlags::AWAIT_USING
    }

    // Go: checker/checker.go:19139 getEffectivePropertyNameForPropertyNameNode
    pub fn get_effective_property_name_for_property_name_node(
        &mut self,
        node: Node,
    ) -> (Cow<'static, str>, bool) {
        let name = get_property_name_for_property_name_node(node);
        if name != INTERNAL_SYMBOL_NAME_MISSING.as_str() {
            return (Cow::Borrowed(name), true);
        } else if is_computed_property_name(node) {
            // This is cached so `getTypeOfExpression` isn't constantly reinvoked for every property name lookup
            // PORT: the fact is `InternalSymbolNameMissing` for Go `hasName == TSFalse`. A name that is "" is
            // computed at each read.
            let mut name = self.get(self.find_computed_name_links(node).name());
            if name.is_empty() {
                let slot = self.computed_name_links(node).name();
                let frame = self.begin_fact(slot);
                let t = self.get_type_of_expression(node.expression());
                let (type_name, exists) = self.try_get_name_from_type(t);
                name = if exists {
                    type_name
                } else {
                    INTERNAL_SYMBOL_NAME_MISSING.into()
                };
                name = self.finish(frame, slot, name);
            }
            if name == INTERNAL_SYMBOL_NAME_MISSING {
                return (Cow::Borrowed(""), false);
            }
            return (Cow::Borrowed(name.as_str()), true);
        }
        (Cow::Borrowed(""), false)
    }

    /// `get_effective_property_name_for_property_name_node` as the interned
    /// `Name` of Go's string, or `None` when Go's `ok` is false. Equal texts
    /// give equal names, so `a`, `"a"`, `["a"]` and a computed name whose
    /// type is the literal "a" give one key, as Go's string does.
    // PERF: An identifier has its name: no text read and no intern. The other
    // names intern Go's string.
    pub fn get_effective_property_name_key(&mut self, node: Node) -> Option<Name> {
        if matches!(
            node.kind(),
            SyntaxKind::Identifier | SyntaxKind::PrivateIdentifier
        ) {
            // PORT: Go tests the text against `InternalSymbolNameMissing`
            // first. An identifier's text never has its U+FDD0 (not an
            // identifier character; a missing identifier has the text ""),
            // so the identifier name is always Go's `(name, true)`.
            let name = node.text_name();
            debug_assert_ne!(name.as_str(), INTERNAL_SYMBOL_NAME_MISSING.as_str());
            return Some(name);
        }
        let (text, ok) = self.get_effective_property_name_for_property_name_node(node);
        ok.then(|| Name::from(text.as_ref()))
    }

    // Go: checker/checker.go:19158 tryGetNameFromType
    pub fn try_get_name_from_type(&self, t: TypeId) -> (Name, bool) {
        let flags = t.flags();
        if flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
            (t.as_unique_es_symbol_type().name(), true)
        } else if flags.intersects(TypeFlags::STRING_LITERAL) {
            let text = t.as_literal_type().literal_text();
            (self.property_name_of_text(text), true)
        } else if flags.intersects(TypeFlags::NUMBER_LITERAL) {
            (self.get_number_literal_value(t).to_string().into(), true)
        } else {
            (Name::EMPTY, false)
        }
    }

    // Go: checker/checker.go:19173 getCombinedModifierFlagsCached
    pub fn get_combined_modifier_flags_cached(&mut self, node: Node) -> ModifierFlags {
        // we hold onto the last node and result to speed up repeated lookups against the same node.
        if self.last_get_combined_modifier_flags_node == node {
            return self.last_get_combined_modifier_flags_result;
        }
        self.last_get_combined_modifier_flags_node = lasting(node);
        self.last_get_combined_modifier_flags_result = get_combined_modifier_flags(node);
        self.last_get_combined_modifier_flags_result
    }

    // Go: checker/checker.go:19194 pushTypeResolution
    /// Push an entry on the type resolution stack. If an entry with the given target and the given property name
    /// is already on the stack, and no entries in between already have a type, then a circularity has occurred.
    /// In this case, the result values of the existing entry and all entries pushed after it are changed to false,
    /// and the value false is returned. Otherwise, the new entry is just pushed onto the stack, and true is returned.
    /// In order to see if the same query has already been done before, the target object and the propertyName both
    /// must match the one passed in.
    ///
    /// target: The symbol, type, or signature whose type is being queried
    /// property_name: The property name that should be used to query the target for its type
    pub fn push_type_resolution(
        &mut self,
        target: TypeSystemEntity,
        property_name: TypeSystemPropertyName,
    ) -> bool {
        if self.resolution_log.is_some() {
            self.log_resolution(target, property_name);
        }
        let resolution_cycle_start_index =
            self.find_resolution_cycle_start_index(target, property_name);
        if resolution_cycle_start_index >= 0 {
            // A cycle was found
            self.close_resolution_cycle(resolution_cycle_start_index as usize);
            return false;
        }
        // A call hides the resolutions around it from the search above, so a
        // value can be asked for again in itself. When the text of an error
        // asks, the text depends on the value that was asked for first.
        let in_table = !self.open_tables.is_empty();
        let in_text = self.serialization_level > 0;
        if (in_table || in_text)
            && self
                .type_resolutions
                .iter()
                .any(|r| r.target == target && r.property_name == property_name)
        {
            if in_table {
                self.cycle_decides();
            }
            if in_text {
                self.first_decides();
            }
        }
        // In a store the caller has begun the computation. Where the circle
        // starts decides its values and its errors. A check inside of a call
        // can start it (`f<ReturnType<typeof g>>()` in the body of `g`), and
        // who takes the signature of the call does not find the circle.
        if self.has_frames()
            && let Some(time) = self.in_itself_since()
            && !self.is_own_context(target)
        {
            self.close_cycle(time);
        }
        self.type_resolutions.push(TypeResolution {
            time: self.now(),
            target,
            property_name,
            result: true,
        });
        true
    }

    /// The return type of a function expression asks for itself: a call in the
    /// body takes its contextual type from it. This circle has one start,
    /// because each checker comes to the function from the code around it.
    fn is_own_context(&self, target: TypeSystemEntity) -> bool {
        let TypeSystemEntity::Signature(signature) = target else {
            return false;
        };
        let outer = self.type_resolutions.last();
        outer.is_some_and(|outer| outer.target == target)
            && is_function_expression_or_arrow_function(signature.declaration())
    }

    /// Fast mode: the last value that is computed needs the value at `start`
    /// of the stack. Does the file that asks first decide a type?
    #[cold]
    fn note_cycle(&mut self, start: usize) {
        let (last, others) = self
            .type_resolutions
            .split_last()
            .expect("cycle of nothing");
        if last.property_name != TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT {
            let what = |it: &TypeResolution| (it.target, it.property_name);
            for resolution in &self.type_resolutions[start..] {
                self.note_first(what(resolution), what(&self.type_resolutions[start]));
            }
        }
        let decides = match last.property_name {
            // All base constraints of a cycle get the same answer.
            TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT => false,
            // A cycle of one value has one start. But when a call in the
            // value hides it (`resolution_start`), it is computed two times,
            // and the file that asks first gets the type of the first time
            // (checker.go:16967).
            _ if start == others.len() => {
                last.property_name == TypeSystemPropertyName::TYPE
                    && others.iter().any(|other| {
                        other.target == last.target && other.property_name == last.property_name
                    })
            }
            _ => true,
        };
        if decides {
            self.cycle_decides = true;
            self.never_final();
            let mut cycle = self.type_resolutions[start..].iter();
            let is_inner = cycle.any(|it| self.is_in_deferred_code(it.target));
            self.job.has_inner_cycle |= is_inner;
        }
    }

    fn is_in_deferred_code(&self, target: TypeSystemEntity) -> bool {
        let node = match target {
            TypeSystemEntity::Signature(signature) => signature.declaration(),
            TypeSystemEntity::Symbol(symbol) => symbol.value_declaration(),
            _ => return false,
        };
        node.is_some()
            && get_source_file_of_node(node) == self.checking_file
            && deferred_place(node).is_none()
    }

    /// The part of Go `pushTypeResolution` for a cycle. Who asks first decides
    /// which fact of the cycle gets the error, so nothing that comes from here
    /// is for other threads.
    #[cold]
    fn close_resolution_cycle(&mut self, start: usize) {
        self.note_cycle(start);
        let time = self.type_resolutions[start].time;
        if !self.is_circular_in_each_order(start) {
            self.close_cycle(time);
        }
        self.changes_older(time);
        for resolution in &mut self.type_resolutions[start..] {
            resolution.result = false;
        }
    }

    /// Is the cycle from `start` the base constraint of one type, which needs
    /// itself? That is circular whoever asks first. Who asks inside of it gets
    /// this answer at once, so all values from there are right, too. The text of
    /// an error depends on who asks.
    fn is_circular_in_each_order(&self, start: usize) -> bool {
        let last = &self.type_resolutions[start];
        let TypeSystemEntity::Type(t) = last.target else {
            return false;
        };
        start + 1 == self.type_resolutions.len()
            && last.property_name == TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT
            && !(t.flags().intersects(TypeFlags::TYPE_PARAMETER)
                && self.get_constraint_declaration(t).is_some())
    }

    // Go: checker/checker.go:19211 popTypeResolution
    /// Pop an entry from the type resolution stack and return its associated result value. The result value will
    /// be true if no circularities were detected, or false if a circularity was found.
    pub fn pop_type_resolution(&mut self) -> bool {
        let last = self
            .type_resolutions
            .pop()
            .expect("popTypeResolution on empty stack");
        if !last.result {
            self.end_circle(last.property_name);
        }
        last.result
    }

    /// A resolution of `property` with a circle has ended. A fact that has asked
    /// for the type of `exports` leaves an entry on the stack of Go
    /// (`ask_module_exports`), and a job that takes the fact does not have it. Then
    /// Go takes another answer from the stack here.
    #[cold]
    fn end_circle(&mut self, property: TypeSystemPropertyName) {
        if property != TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT {
            self.job.expect_cycle_error();
        }
        if self.asks_for_exports_in_fact() {
            self.first_decides();
        }
    }

    /// For the start of a file. Go pushes an entry for the type of a
    /// `module.exports` and never pops it (checker.go:17003 to 17013). An entry
    /// whose value is known only ends the search for a circle, so nothing
    /// changes without it. In a store, the value can be gone with its job. The
    /// next question for it would find a circle in this entry.
    // PERF: the memos that ask for no running resolution work again.
    pub(crate) fn drop_ended_resolutions(&mut self) {
        let left = std::mem::take(&mut self.type_resolutions);
        if !self.has_frames()
            && !(left.iter()).all(|resolution| self.type_resolution_has_property(resolution))
        {
            self.type_resolutions = left;
        }
    }

    /// This job asks for the type of `symbol`, the `module` or the `exports` of a
    /// JS file. The first time Go leaves an entry on the stack
    /// (`drop_ended_resolutions`), and that hides the circle of
    /// `module.exports.b = module.exports.a`. So the entry has to be there also
    /// when another job has found the type.
    #[cold]
    pub(super) fn ask_module_exports(&mut self, symbol: SymbolId) {
        self.note_exports_in_fact();
        if self.job.asks_for_exports(symbol) && self.known_type_of_symbol(symbol).is_some() {
            self.type_resolutions.push(TypeResolution {
                time: self.now(),
                target: TypeSystemEntity::Symbol(symbol),
                property_name: TypeSystemPropertyName::TYPE,
                result: true,
            });
        }
    }

    pub(super) fn resolution_mark(&self) -> ResolutionMark {
        ResolutionMark {
            entries: self.type_resolutions.len(),
            exports: self.job.asked_exports.len(),
        }
    }

    /// What was asked since `resolution_mark` is lost.
    pub(super) fn drop_lost_resolutions(&mut self, mark: ResolutionMark) {
        self.type_resolutions.truncate(mark.entries);
        self.job.asked_exports.truncate(mark.exports);
    }

    // Go: checker/checker.go:19219 findResolutionCycleStartIndex
    pub fn find_resolution_cycle_start_index(
        &mut self,
        target: TypeSystemEntity,
        property_name: TypeSystemPropertyName,
    ) -> i32 {
        let mut i = self.type_resolutions.len() as i32 - 1;
        while i >= self.resolution_start {
            let resolution = self.type_resolutions[i as usize];
            if self.type_resolution_has_property(&resolution) {
                break;
            }
            if resolution.target == target && resolution.property_name == property_name {
                self.sees_unfinished(resolution.time);
                return i;
            }
            i -= 1;
        }
        // An older entry can be the one that this looks for. In a store the
        // `begin_fact` of the caller finds that.
        -1
    }

    // Go: checker/checker.go:19232 typeResolutionHasProperty
    pub fn type_resolution_has_property(&mut self, r: &TypeResolution) -> bool {
        let as_symbol = |e: TypeSystemEntity| match e {
            TypeSystemEntity::Symbol(s) => s,
            _ => panic!("interface conversion: TypeSystemEntity is not *ast.Symbol"),
        };
        let as_type = |e: TypeSystemEntity| match e {
            TypeSystemEntity::Type(t) => t,
            _ => panic!("interface conversion: TypeSystemEntity is not *Type"),
        };
        match r.property_name {
            // Go `Get` gives no id here: each push site read the symbol first.
            TypeSystemPropertyName::TYPE => {
                let links = self.value_symbol_links_without_id(as_symbol(r.target));
                self.get(links.resolved_type()).is_some()
            }
            TypeSystemPropertyName::DECLARED_TYPE => {
                let links = self.find_type_alias_links(as_symbol(r.target));
                self.get(links.declared_type()).is_some()
            }
            TypeSystemPropertyName::RESOLVED_TYPE_ARGUMENTS => {
                let slot = as_type(r.target).as_type_reference();
                self.get(slot.resolved_type_arguments()).is_some()
            }
            TypeSystemPropertyName::RESOLVED_BASE_TYPES => {
                let slot = as_type(r.target).as_interface_type();
                self.get(slot.resolved_base_types()).is_some()
            }
            TypeSystemPropertyName::RESOLVED_BASE_CONSTRUCTOR_TYPE => {
                let slot = as_type(r.target).as_interface_type();
                self.get(slot.resolved_base_constructor_type()).is_some()
            }
            TypeSystemPropertyName::RESOLVED_RETURN_TYPE => match r.target {
                TypeSystemEntity::Signature(s) => self.get(s.resolved_return_type()).is_some(),
                _ => panic!("interface conversion: TypeSystemEntity is not *Signature"),
            },
            TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT => {
                let (known, is_late) = self.known_base_constraint(as_type(r.target));
                known.is_some() && !is_late
            }
            TypeSystemPropertyName::INITIALIZER_IS_UNDEFINED => match r.target {
                TypeSystemEntity::Node(n) => {
                    self.get(InitializerIsUndefined(n)) != NodeCheckFlags::NONE
                }
                _ => panic!("interface conversion: TypeSystemEntity is not *ast.Node"),
            },
            // Go `Get` gives no id here: each push site read the symbol first.
            TypeSystemPropertyName::WRITE_TYPE => {
                let links = self.value_symbol_links_without_id(as_symbol(r.target));
                self.get(links.write_type()).is_some()
            }
            TypeSystemPropertyName::ALIAS_TARGET => {
                let links = self.find_alias_symbol_links(as_symbol(r.target));
                self.get(links.alias_target()).is_some()
            }
            _ => panic!("Unhandled case in typeResolutionHasProperty"),
        }
    }

    // Go: checker/checker.go:19258 reportCircularityError
    pub fn report_circularity_error(&mut self, symbol: SymbolId) -> TypeId {
        let declaration = symbol.value_declaration();
        // Check if variable has type annotation that circularly references the variable itself
        if declaration.is_some() {
            if declaration.type_().is_some() {
                let name = self.symbol_to_string(symbol);
                self.error(
                    declaration,
                    diag::X_0_is_referenced_directly_or_indirectly_in_its_own_type_annotation,
                    args![name],
                );
                return self.error_type;
            }
            // Check if variable has initializer that circularly references the variable itself
            if self.reports_circles()
                && (!is_parameter_declaration(declaration) || declaration.initializer().is_some())
            {
                let name = self.symbol_to_string(symbol);
                self.error(
                    declaration,
                    diag::X_0_implicitly_has_type_any_because_it_does_not_have_a_type_annotation_and_is_referenced_directly_or_indirectly_in_its_own_initializer,
                    args![name],
                );
            }
        } else if symbol.flags().intersects(SymbolFlags::ALIAS) {
            let node = self.get_declaration_of_alias_symbol(symbol);
            if node.is_some() {
                let name = self.symbol_to_string(symbol);
                self.error(
                    node,
                    diag::Circular_definition_of_import_alias_0,
                    args![name],
                );
            }
        }
        // Circularities could also result from parameters in function expressions that end up
        // having themselves as contextual types following type argument inference. In those cases
        // we have already reported an implicit any error so we don't report anything here.
        self.any_type
    }

    // Go: checker/checker.go:19282 getPropertiesOfType
    pub fn get_properties_of_type(&mut self, t: TypeId) -> List<SymbolId> {
        let t = self.get_reduced_apparent_type(t);
        if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return self.get_properties_of_union_or_intersection_type(t);
        }
        self.get_properties_of_object_type(t)
    }

    // Go: checker/checker.go:19290 getPropertiesOfObjectType
    pub fn get_properties_of_object_type(&mut self, t: TypeId) -> List<SymbolId> {
        if t.flags().intersects(TypeFlags::OBJECT) {
            let resolved = self.resolve_structured_type_members(t);
            return self.get_properties(resolved);
        }
        List::NIL
    }

    // Go: checker/checker.go:19297 getPropertiesOfUnionOrIntersectionType
    pub fn get_properties_of_union_or_intersection_type(&mut self, t: TypeId) -> List<SymbolId> {
        let d = t.as_union_or_intersection_type();
        let mut properties = self.get(d.resolved_properties());
        if properties.is_nil() {
            let frame = self.begin_fact(d.resolved_properties());
            let mut checked: FlatMap<Name, ()> = FlatMap::default();
            let mut props: Vec<SymbolId> = Vec::new();
            let t_flags = t.flags();
            let types = d.types();
            let has_tables = t_flags.intersects(TypeFlags::INTERSECTION)
                && types.into_iter().all(|u| {
                    plain_object_members(u).is_some()
                        && !u.symbol().flags().intersects(SymbolFlags::VALUE_MODULE)
                });
            let cached = |name| UnionProperty {
                t,
                name,
                without_augment: true,
            };
            for (i, current) in types.into_iter().enumerate() {
                let current_props = self.lazy_properties_of_type(current);
                // PORT: room for this constituent's properties up front. A
                // union usually stops after its first constituent, so the set
                // and the list grow once.
                if !has_tables {
                    checked.reserve(current_props.len());
                }
                props.reserve(current_props.len());
                let names = current_props.names();
                for (k, (prop_name, declared)) in names.zip(current_props.declared()).enumerate() {
                    // PERF: most names of an intersection are in the table of
                    // one constituent. That property is the property of the
                    // intersection. Go keeps it in the property caches. Here
                    // they get it only when a later lookup could give another
                    // answer: a table can still change, or the name can be a
                    // member of `Object` or `Function`, which a lookup without
                    // `skip_object_function_property_augment` adds. In a store
                    // each table that is seen here is complete.
                    if has_tables
                        && !types.into_iter().enumerate().any(|(j, u)| {
                            let members = u.known_members().layout_members();
                            j != i && members.get(prop_name).is_some()
                        })
                        && !self.is_declared_by_call(declared)
                        && d.property_cache_without_function_property_augment()
                            .get(prop_name)
                            .is_nil()
                        && self.get_private(cached(prop_name)).is_nil()
                    {
                        let mut prop = self.property_at(current_props, k, declared);
                        if (self.shows_part() && !self.has_frames())
                            || self.augment_filters.all.as_ref().is_none_or(|all| {
                                augment_filter_has(all, augment_filter_bits(&prop_name))
                            })
                        {
                            prop = self.set(cached(prop_name), prop);
                        }
                        props.push(prop);
                    } else if checked.insert(prop_name, ()).is_none() {
                        // PORT: a `Name` key, so the lookups compare ids.
                        let combined_prop = self.get_property_of_union_or_intersection_type_key(
                            t,
                            TableKey::Name(prop_name),
                            t_flags.intersects(TypeFlags::INTERSECTION), /*skipObjectFunctionPropertyAugment*/
                        );
                        if combined_prop.is_some() {
                            props.push(combined_prop);
                        }
                    }
                }
                // The properties of a union type are those that are present in all constituent types, so
                // we only need to check the properties of the first type without index signature
                if t_flags.intersects(TypeFlags::UNION)
                    && self.get_index_infos_of_type(current).is_empty()
                {
                    break;
                }
            }
            properties = self.list_non_nil(&props);
            properties = self.finish(frame, d.resolved_properties(), properties);
        }
        properties
    }

    // Go: checker/checker.go:19323 getPropertyOfType
    // PORT: `name` is a `&str` or a `Name` (`TableKey`), as in
    // `get_property_of_type_ex`.
    pub fn get_property_of_type<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
    ) -> SymbolId {
        self.get_property_of_type_ex(
            t, name, false, /*skipObjectFunctionPropertyAugment*/
            false, /*includeTypeOnlyMembers*/
        )
    }

    /// `get_property_of_type(t, name)` in a loop over the properties of
    /// another type. `next` starts at 0 (`SymbolTable::get_in_order`).
    // PERF: these loops make most property lookups. The two types mostly
    // have the same names in the same order, or `t` lacks the name: the part
    // in the loop answers these.
    #[inline(always)]
    pub fn get_property_of_type_in_order(
        &mut self,
        t: TypeId,
        name: Name,
        next: &mut u32,
    ) -> SymbolId {
        self.find_property_in_order(t, name, next, true)
    }

    /// True when `get_property_of_type_in_order` gives a property. It is not
    /// made for this.
    #[inline(always)]
    pub fn has_property_of_type_in_order(&mut self, t: TypeId, name: Name, next: &mut u32) -> bool {
        self.find_property_in_order(t, name, next, false).is_some()
    }

    #[inline(always)]
    fn find_property_in_order(
        &mut self,
        t: TypeId,
        name: Name,
        next: &mut u32,
        make: bool,
    ) -> SymbolId {
        let resolved = plain_object_members(t);
        if resolved.is_some() {
            let members = resolved.layout_members();
            let declared = members.get_at(*next, name);
            if is_value_member(t, declared) {
                *next += 1;
                return if make {
                    self.member_at(resolved, *next - 1, declared)
                } else {
                    declared
                };
            }
            if members.lacks(name)
                && let Some(all) = &self.augment_filters.all
                && !augment_filter_has(all, augment_filter_bits(&name))
            {
                return SymbolId::NIL;
            }
        }
        self.find_property_out_of_order(t, name, next, make)
    }

    #[inline(never)]
    fn find_property_out_of_order(
        &mut self,
        t: TypeId,
        name: Name,
        next: &mut u32,
        make: bool,
    ) -> SymbolId {
        let resolved = plain_object_members(t);
        if resolved.is_some() {
            let declared = resolved.layout_members().get_in_order(name, next);
            if is_value_member(t, declared) {
                return if make {
                    self.member_at(resolved, *next - 1, declared)
                } else {
                    declared
                };
            }
            if declared.is_nil() && self.augment_lookups_miss(t, resolved, &name) {
                return SymbolId::NIL;
            }
        }
        self.get_property_of_type(t, name)
    }

    // Go: checker/checker.go:19335 getPropertyOfTypeEx
    /// Return the symbol for the property with the given name in the given type. Creates synthetic union properties when
    /// necessary, maps primitive types and type parameters are to their apparent types, and augments with properties from
    /// Object and Function as appropriate.
    ///
    /// t: a type to look up property from
    /// name: a name of property to look up in a given type
    // PORT: `name` is a `&str` or a `Name` (`TableKey`). With a `Name`, the
    // members lookup compares ids instead of hashing and comparing text.
    // PERF: the key goes to the body by its variant, as a
    // `Name` or a `&str` in registers. Rust passes a `TableKey` (16 bytes)
    // by pointer: the caller wrote it with two 8-byte stores just before
    // the call, and the body read it back at once with one 16-byte load,
    // which the CPU cannot forward from two stores (Sentry st: 31 M such
    // stalls, most in discriminate_type_by_discriminable_items; with the
    // get_reduced_apparent_type intersection fast path, -0.5% cycles).
    #[inline(always)]
    pub fn get_property_of_type_ex<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
        skip_object_function_property_augment: bool,
        include_type_only_members: bool,
    ) -> SymbolId {
        match name.into() {
            TableKey::Name(name) => self.get_property_of_type_ex_body(
                t,
                name,
                skip_object_function_property_augment,
                include_type_only_members,
            ),
            TableKey::Text(text) => self.get_property_of_type_ex_body(
                t,
                text,
                skip_object_function_property_augment,
                include_type_only_members,
            ),
        }
    }

    /// Has the module of a type the export `name` from an `export type *`, as far as
    /// the checker knows?
    ///
    /// The type of a copy of a module (`clone_type_as_module_type`) has its members
    /// from the start. Go knows where they come from only after a use like `ns.T` has
    /// asked for the exports of the copy. So the files before this one decide.
    fn is_seen_as_type_only(&mut self, module: SymbolId, name: TableKey<'_>) -> bool {
        if self.has_frames() {
            let original = self.find_export_type_links(module).target();
            if original.is_some() && self.type_only_export_star(original, name).is_some() {
                self.first_decides();
            }
        }
        self.type_only_export_star(module, name).is_some()
    }

    /// The body of `get_property_of_type_ex`, for a `Name` or a `&str`.
    fn get_property_of_type_ex_body<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
        skip_object_function_property_augment: bool,
        include_type_only_members: bool,
    ) -> SymbolId {
        let name: TableKey<'a> = name.into();
        let t = self.get_reduced_apparent_type(t);
        let flags = t.flags();
        if flags.intersects(TypeFlags::OBJECT) {
            let resolved = self.resolve_structured_type_members(t);
            let mut symbol = self.get_member(resolved, name);
            if symbol.is_some() {
                let t_symbol = t.symbol();
                if !include_type_only_members
                    && t_symbol.is_some()
                    && t_symbol.flags().intersects(SymbolFlags::VALUE_MODULE)
                    && self.is_seen_as_type_only(t_symbol, name)
                {
                    // If this is the type of a module, `resolved.members.get(name)` might have effectively skipped over
                    // an `export type * from './foo'`, leaving `symbolIsValue` unable to see that the symbol is being
                    // viewed through a type-only export.
                    return SymbolId::NIL;
                }
                if self.symbol_is_value_ex(symbol, include_type_only_members) {
                    return symbol;
                }
            }
            if skip_object_function_property_augment {
                return SymbolId::NIL;
            }
            // PERF: Go next reads the signatures of `t` and
            // looks the name up in the function type and in Object
            // (checker.go:19326-19341, getPropertyOfObjectType at :21807).
            // When those types are resolved, each lookup is one map read,
            // so a name that the filters of their member names reject
            // gives nil and changes no state. The filters return that nil
            // with no lookups. A text key takes the lookups.
            if let TableKey::Name(key) = name {
                if self.augment_lookups_miss(t, resolved, &key) {
                    return SymbolId::NIL;
                }
            }
            let function_type = if t == self.any_function_type {
                self.global_function_type
            } else if !resolved.call_signatures().is_empty() {
                self.global_callable_function_type
            } else if !resolved.construct_signatures().is_empty() {
                self.global_newable_function_type
            } else {
                TypeId::NIL
            };
            // PORT: the fallbacks below get the key, not its text, so a
            // `Name` key stays an id compare down the whole lookup.
            if function_type.is_some() {
                symbol = self.get_property_of_object_type_key(function_type, name);
                if symbol.is_some() {
                    return symbol;
                }
            }
            let global_object_type = self.global_object_type;
            return self.get_property_of_object_type_key(global_object_type, name);
        } else if flags.intersects(TypeFlags::INTERSECTION) {
            let prop = self.get_property_of_union_or_intersection_type_key(
                t, name, true, /*skipObjectFunctionPropertyAugment*/
            );
            if prop.is_some() {
                return prop;
            }
            if !skip_object_function_property_augment {
                return self.get_property_of_union_or_intersection_type_key(
                    t,
                    name,
                    skip_object_function_property_augment,
                );
            }
            return SymbolId::NIL;
        } else if flags.intersects(TypeFlags::UNION) {
            return self.get_property_of_union_or_intersection_type_key(
                t,
                name,
                skip_object_function_property_augment,
            );
        }
        SymbolId::NIL
    }

    /// True when `get_property_of_type_ex` of the apparent type of `t` gives
    /// nil with a few reads. `name` is that of a `TableKey`. Else unknown.
    // PERF, not in Go.
    #[inline(always)]
    pub(super) fn lacks_property(
        &mut self,
        t: TypeId,
        name: Option<Name>,
        skip_object_function_property_augment: bool,
    ) -> bool {
        let Some(name) = name else { return false };
        let members = plain_object_members(t);
        members.is_some()
            && members.layout_members().get(name).is_nil()
            && (skip_object_function_property_augment
                || self.augment_lookups_miss(t, members, &name))
    }

    /// True when Go's lookups of `name` in the function type of `t` and in
    /// Object give nil, by the filters of their member names. `resolved` are
    /// the members of `t`. False when a
    /// filter keeps the name, and while a type that the lookups read is
    /// not resolved: the lookups then run and resolve it, as in Go. No Go
    /// counterpart.
    #[inline]
    fn augment_lookups_miss(&mut self, t: TypeId, resolved: ResolvedMembers, name: &Name) -> bool {
        let bits = augment_filter_bits(name);
        match &self.augment_filters.all {
            Some(all) => !augment_filter_has(all, bits),
            None => self.augment_lookups_miss_partial(t, resolved, bits),
        }
    }

    /// `augment_lookups_miss` while not all 4 filters are built: tests the
    /// filters of the two types that Go reads for `t`.
    #[inline(never)]
    fn augment_lookups_miss_partial(
        &mut self,
        t: TypeId,
        resolved: ResolvedMembers,
        bits: (usize, usize),
    ) -> bool {
        // The function type of checker.go:19329-19335.
        let function_slot = if t == self.any_function_type {
            Some(AUGMENT_FUNCTION)
        } else if !resolved.call_signatures().is_empty() {
            Some(AUGMENT_CALLABLE)
        } else if !resolved.construct_signatures().is_empty() {
            Some(AUGMENT_NEWABLE)
        } else {
            None
        };
        function_slot.is_none_or(|slot| self.augment_filter_rejects(slot, bits))
            && self.augment_filter_rejects(AUGMENT_OBJECT, bits)
    }

    /// True when the filter of `slot` rejects the name with `bits`. Builds
    /// the filter first when its type has members that `augment_members_set`
    /// did not see: they were set before the checker set the global, or
    /// the type has no table. False while the type is nil or not resolved.
    #[inline]
    pub(crate) fn augment_filter_rejects(&mut self, slot: usize, bits: (usize, usize)) -> bool {
        let g = self.augment_globals()[slot];
        if g.is_nil() {
            return false;
        }
        if self.augment_filters.of[slot] != g {
            let members = self.get(Members(g));
            if g.flags().intersects(TypeFlags::OBJECT) && members.is_nil() {
                return false;
            }
            self.build_augment_filter(g, members);
        }
        !augment_filter_has(&self.augment_filters.bits[slot], bits)
    }

    /// The types of the slots of `augment_filters`, in slot order.
    pub(crate) fn augment_globals(&self) -> [TypeId; 4] {
        [
            self.global_function_type,
            self.global_callable_function_type,
            self.global_newable_function_type,
            self.global_object_type,
        ]
    }

    /// Builds the filters of `t` from the members that
    /// `resolve_object_type_members` just set, when `t` is one of the 4
    /// types. A nested resolution of `t` (a late bound name of `t` that
    /// needs `t`) sets members that the outer one then replaces, so each
    /// set builds again.
    #[inline]
    pub(crate) fn augment_members_set(&mut self, t: TypeId, members: ResolvedMembers) {
        if self.augment_globals().contains(&t) {
            self.build_augment_filter(t, members);
        }
    }

    /// Builds again the filters that are built, from the current tables of
    /// their types. Go `mergeModuleAugmentation` can add names in place to
    /// the members map of Object or Function (`mergeSymbol`, checker.go:1487
    /// and :14414), and a type with no late bound members has that map as
    /// its members (`combineSymbolTables` returns it, :14331-14336).
    /// `initialize_checker` calls this after each module augmentation
    /// merge. No Go counterpart.
    pub fn rebuild_augment_filters(&mut self) {
        self.long_lists.clear();
        let of = self.augment_filters.of;
        self.augment_filters = AugmentFilters::default();
        for (slot, g) in of.into_iter().enumerate() {
            if g.is_some() && self.augment_filters.of[slot] != g {
                self.build_augment_filter(g, self.get(Members(g)));
            }
        }
    }

    /// Builds the filter of `g` from its members, in each slot of
    /// `g` (with `strictBindCallApply` off, the 3 function slots are all
    /// Function), and the union when all 4 types are set and their slots
    /// are built. While `initialize_checker` has not set a type, its slot
    /// is nil, and a union then would miss its names when it is set. A type
    /// that is not an object type has no members (Go
    /// `getPropertyOfObjectType` gives nil for it), and its filter is
    /// empty.
    #[cold]
    #[inline(never)]
    fn build_augment_filter(&mut self, g: TypeId, members: ResolvedMembers) {
        let mut bits = [0u64; 4];
        augment_filter_add_members(&mut bits, members);
        let globals = self.augment_globals();
        let filters = &mut self.augment_filters;
        for (slot, global) in globals.into_iter().enumerate() {
            if global == g {
                filters.of[slot] = g;
                filters.bits[slot] = bits;
            }
        }
        filters.all = None;
        if globals.iter().all(|global| global.is_some()) && filters.of == globals {
            let mut all = [0u64; 4];
            for slot_bits in &filters.bits {
                for (word, slot_word) in all.iter_mut().zip(slot_bits) {
                    *word |= slot_word;
                }
            }
            filters.all = Some(all);
        }
    }

    /// Drops the filters of `t` and the union at the `get_base_types`
    /// reset: the members of `t` resolve again, and
    /// `augment_members_set` builds them then.
    #[inline]
    fn drop_augment_filter_of(&mut self, t: TypeId) {
        let filters = &mut self.augment_filters;
        for of in &mut filters.of {
            if *of == t {
                *of = TypeId::NIL;
                filters.all = None;
            }
        }
    }

    // Go: checker/checker.go:19387 getTypeOfPropertyOfType
    // Return the type of the given property in the given type, or nil if no such property exists
    // PERF: A `Name` key looks the property up by id.
    pub fn get_type_of_property_of_type<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
    ) -> TypeId {
        let prop = self.get_property_of_type_ex(
            t, name, false, /*skipObjectFunctionPropertyAugment*/
            false, /*includeTypeOnlyMembers*/
        );
        if prop.is_some() {
            return self.get_type_of_symbol(prop);
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:19395 getSignaturesOfType
    pub fn get_signatures_of_type(&mut self, t: TypeId, kind: SignatureKind) -> Span<SignatureId> {
        let reduced = self.get_reduced_apparent_type(t);
        self.get_signatures_of_structured_type(reduced, kind)
    }

    // Go: checker/checker.go:19399 getSignaturesOfStructuredType
    pub fn get_signatures_of_structured_type(
        &mut self,
        t: TypeId,
        kind: SignatureKind,
    ) -> Span<SignatureId> {
        if !t.flags().intersects(TypeFlags::STRUCTURED_TYPE) {
            return List::NIL.all();
        }
        let resolved = self.resolve_structured_type_members(t);
        if kind == SignatureKind::CALL {
            return resolved.call_signatures();
        }
        resolved.construct_signatures()
    }

    // Go: checker/checker.go:19413 getIndexInfosOfType
    pub fn get_index_infos_of_type(&mut self, t: TypeId) -> List<IndexInfoId> {
        let reduced = self.get_reduced_apparent_type(t);
        self.get_index_infos_of_structured_type(reduced)
    }

    // Go: checker/checker.go:19417 getIndexInfosOfStructuredType
    pub fn get_index_infos_of_structured_type(&mut self, t: TypeId) -> List<IndexInfoId> {
        if t.flags().intersects(TypeFlags::STRUCTURED_TYPE) {
            return self.resolve_structured_type_members(t).index_infos();
        }
        List::NIL
    }

    // Go: checker/checker.go:19426 getIndexInfoOfType
    // Return the indexing info of the given kind in the given type. Creates synthetic union index types when necessary and
    // maps primitive types and type parameters are to their apparent types.
    pub fn get_index_info_of_type(&mut self, t: TypeId, key_type: TypeId) -> IndexInfoId {
        let index_infos = self.get_index_infos_of_type(t);
        self.find_index_info(&index_infos, key_type)
    }

    // Go: checker/checker.go:19432 getIndexTypeOfType
    // Return the index type of the given kind in the given type. Creates synthetic union index types when necessary and
    // maps primitive types and type parameters are to their apparent types.
    pub fn get_index_type_of_type(&mut self, t: TypeId, key_type: TypeId) -> TypeId {
        let info = self.get_index_info_of_type(t, key_type);
        if info.is_some() {
            return info.value_type();
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:19440 getIndexTypeOfTypeEx
    pub fn get_index_type_of_type_ex(
        &mut self,
        t: TypeId,
        key_type: TypeId,
        default_type: TypeId,
    ) -> TypeId {
        let result = self.get_index_type_of_type(t, key_type);
        if result.is_some() {
            return result;
        }
        default_type
    }

    // Go: checker/checker.go:19447 getApplicableIndexInfo
    pub fn get_applicable_index_info(&mut self, t: TypeId, key_type: TypeId) -> IndexInfoId {
        let index_infos = self.get_index_infos_of_type(t);
        self.find_applicable_index_info(index_infos, key_type)
    }

    // Go: checker/checker.go:19451 getApplicableIndexInfoForName
    pub fn get_applicable_index_info_for_name(
        &mut self,
        t: TypeId,
        name: TableKey<'_>,
    ) -> IndexInfoId {
        // PERF: one test of the first byte for a late bound name and for a private one.
        let key_type = if is_internal_name(name.text()) {
            self.get_key_type_of_internal_name(name)
        } else {
            self.get_string_literal_type(name)
        };
        self.get_applicable_index_info(t, key_type)
    }

    // Go: checker/checker.go:19458 findApplicableIndexInfo
    pub fn find_applicable_index_info(
        &mut self,
        index_infos: List<IndexInfoId>,
        key_type: TypeId,
    ) -> IndexInfoId {
        // PERF: a mapped type over template keys has hundreds of index infos,
        // and asks for each of its keys. Another mapped type over it asks for
        // the same keys again (Sentry: 7,937 calls, 3,197 distinct). A repeat
        // for such a key only reads the relation cache. It makes a new info
        // when it finds more than one, so that result is not kept.
        let ends = if index_infos.len() > 8 && self.tracer.is_none() {
            self.literal_text_ends(key_type)
        } else {
            None
        };
        if ends.is_none() {
            return self.find_applicable_index_info_worker(index_infos, key_type, None);
        }
        // `is_type_assignable_to` does the same with a fresh literal.
        let key_type = if self.is_fresh_literal_type(key_type) {
            key_type.as_literal_type().regular_type()
        } else {
            key_type
        };
        let key = (index_infos.bits(), key_type);
        if let Some(&info) = self.applicable_index_infos.get(&key) {
            return info;
        }
        let reads = self.unfinished_reads();
        let info = self.find_applicable_index_info_worker(index_infos, key_type, ends);
        if (info.is_nil() || info.key_type() != self.unknown_type)
            && reads == self.unfinished_reads()
        {
            self.applicable_index_infos.insert(key, info);
        }
        info
    }

    /// `ends` is the `literal_text_ends` of `key_type`, to skip the infos
    /// that do not have them.
    fn find_applicable_index_info_worker(
        &mut self,
        index_infos: List<IndexInfoId>,
        key_type: TypeId,
        ends: Option<u64>,
    ) -> IndexInfoId {
        // Index signatures for type 'string' are considered only when no other index signatures apply.
        let mut string_index_info = IndexInfoId::NIL;
        // PORT: most types have a few index infos, so the lists stay on the
        // stack.
        let mut applicable_infos: SmallVec<[IndexInfoId; 8]> = SmallVec::new();
        for info in index_infos {
            let info_key_type = info.key_type();
            if info_key_type == self.string_type {
                string_index_info = info;
                continue;
            }
            let is_rejected = ends.is_some_and(|ends| misses_text_ends(ends, info_key_type))
                && self.count_template_failure(key_type, info_key_type, RelationKind::Assignable);
            if !is_rejected && self.is_applicable_index_type(key_type, info_key_type) {
                applicable_infos.push(info);
            }
        }
        // When more than one index signature is applicable we create a synthetic IndexInfo. Instead of computing
        // the intersected key type, we just use unknownType for the key type as nothing actually depends on the
        // keyType property of the returned IndexInfo.
        match applicable_infos.len() {
            0 => {
                let string_type = self.string_type;
                if string_index_info.is_some()
                    && self.is_applicable_index_type(key_type, string_type)
                {
                    return string_index_info;
                }
                IndexInfoId::NIL
            }
            1 => applicable_infos[0],
            _ => {
                let mut is_readonly = true;
                let mut types: SmallVec<[TypeId; 8]> =
                    SmallVec::with_capacity(applicable_infos.len());
                for &info in &applicable_infos {
                    types.push(info.value_type());
                    if !info.is_readonly() {
                        is_readonly = false;
                    }
                }
                let unknown_type = self.unknown_type;
                let value_type = self.get_intersection_type(&types);
                self.new_index_info(unknown_type, value_type, is_readonly, Node::NIL, &[])
            }
        }
    }

    // Go: checker/checker.go:19493 isApplicableIndexType
    pub fn is_applicable_index_type(&mut self, source: TypeId, target: TypeId) -> bool {
        // A 'string' index signature applies to types assignable to 'string' or 'number', and a 'number' index
        // signature applies to types assignable to 'number', `${number}` and numeric string literal types.
        if self.is_type_assignable_to(source, target) {
            return true;
        }
        if target == self.string_type {
            let number_type = self.number_type;
            if self.is_type_assignable_to(source, number_type) {
                return true;
            }
        }
        target == self.number_type
            && (source == self.numeric_string_type
                || source.flags().intersects(TypeFlags::STRING_LITERAL)
                    && is_numeric_literal_name(self.get_string_literal_value(source)))
    }

    // Go: checker/checker.go:19501 resolveStructuredTypeMembers
    // PORT: the resolved case is the common one, so it stays inline and the
    // dispatch below is out of line.
    #[inline]
    pub fn resolve_structured_type_members(&mut self, t: TypeId) -> ResolvedMembers {
        let resolved = t.as_structured_type().known_members();
        if resolved.is_some() {
            return resolved;
        }
        self.resolve_structured_type_members_slow(t)
    }

    /// In a store: the members that `t` has now, when they are in work, and
    /// since when they are.
    pub(crate) fn members_so_far(&self, t: TypeId) -> Option<(ResolvedMembers, Time)> {
        // PERF: ten thousands of types can be in work, each inside of another.
        let time = self.frames.values.running_since(Members(t).code())?;
        let members = self.open_members.iter().rfind(|members| members.0 == t);
        members.map(|members| (members.1, time))
    }

    /// The member resolution dispatch of `resolve_structured_type_members`.
    #[inline(never)]
    fn resolve_structured_type_members_slow(&mut self, t: TypeId) -> ResolvedMembers {
        // The members are not final, or they are in work.
        let resolved = self.get(Members(t));
        if resolved.is_some() {
            return resolved;
        }
        let flags = t.flags();
        let object_flags = t.object_flags();
        // An open anonymous type is that of a function whose signature gets
        // more from the context. It has members.
        if object_flags.intersects(ObjectFlags::ANONYMOUS) && self.infer_memo.read(t.bits()) {
            return ResolvedMembers::of(t.bits());
        }
        let open = self.open_members.len();
        if let Some((so_far, time)) = self.members_so_far(t) {
            // Who asks after the end gets more members.
            self.close_cycle(time);
            let last = self.type_resolutions.last();
            if last.is_some_and(|last| last.property_name == TypeSystemPropertyName::ALIAS_TARGET) {
                // The members ask for an alias, and its target asks for them.
                // It is a circle only for who asks first for the alias.
                self.reach_limit();
            }
            return so_far;
        }
        let frame = self.begin_fact(Members(t));
        let resolved = self.new_members(t);
        self.members_in_progress += 1;
        let shows_part = object_flags.intersects(SHOWS_PART);
        if shows_part {
            self.open_part();
        }
        if flags.intersects(TypeFlags::OBJECT) {
            if object_flags.intersects(ObjectFlags::REFERENCE) {
                self.resolve_type_reference_members(t, resolved);
            } else if object_flags.intersects(ObjectFlags::CLASS_OR_INTERFACE) {
                self.resolve_class_or_interface_members(t, resolved);
            } else if object_flags.intersects(ObjectFlags::REVERSE_MAPPED) {
                self.resolve_reverse_mapped_type_members(t, resolved);
            } else if object_flags.intersects(ObjectFlags::ANONYMOUS) {
                self.resolve_anonymous_type_members(t, resolved);
            } else if object_flags.intersects(ObjectFlags::MAPPED) {
                self.resolve_mapped_type_members(t, resolved);
            } else {
                crate::core::go_panic("Unhandled case in resolveStructuredTypeMembers".to_string());
            }
        } else if flags.intersects(TypeFlags::UNION) {
            self.resolve_union_type_members(t, resolved);
        } else if flags.intersects(TypeFlags::INTERSECTION) {
            self.resolve_intersection_type_members(t, resolved);
        } else {
            crate::core::go_panic("Unhandled case in resolveStructuredTypeMembers".to_string());
        }
        self.members_in_progress -= 1;
        self.open_members.truncate(open);
        if shows_part {
            self.close_part();
        }
        // PERF (identmatch1, not in Go): `empty_anonymous_resolves`. Go's
        // IsEmptyAnonymousObjectType gives false for `t` before this resolve
        // (unless the TypeLiteral test gives true) and `is_empty_resolved_type`
        // after it. Inside the resolve it can read the partial members, but
        // those reads are nested in this call.
        if flags.intersects(TypeFlags::OBJECT)
            && object_flags.intersects(ObjectFlags::ANONYMOUS)
            && self.is_empty_resolved_type(t, resolved)
        {
            self.empty_anonymous_resolves += 1;
        }
        self.finish(frame, Members(t), resolved)
    }

    // Go: checker/checker.go:19530 resolveClassOrInterfaceMembers
    pub fn resolve_class_or_interface_members(&mut self, t: TypeId, resolved: ResolvedMembers) {
        self.resolve_object_type_members(t, resolved, t, List::NIL, List::NIL);
    }

    // Go: checker/checker.go:19534 resolveTypeReferenceMembers
    pub fn resolve_type_reference_members(&mut self, t: TypeId, resolved: ResolvedMembers) {
        let source = t.target();
        let type_parameters = source.as_interface_type().all_type_parameters();
        let type_arguments = self.get_type_arguments(t);
        let mut padded_type_arguments = type_arguments;
        if type_arguments.len() + 1 == type_parameters.len() {
            padded_type_arguments = type_arguments.with(&self.heap, t);
        }
        self.resolve_object_type_members(
            t,
            resolved,
            source,
            type_parameters,
            padded_type_arguments,
        );
    }

    // Go: checker/checker.go:19545 resolveObjectTypeMembers
    pub fn resolve_object_type_members(
        &mut self,
        t: TypeId,
        resolved: ResolvedMembers,
        source: TypeId,
        type_parameters: List<TypeId>,
        type_arguments: List<TypeId>,
    ) {
        let declared = self.resolve_declared_members(source);
        let declared_members = declared.members();
        let mut call_signatures = declared.call_signatures();
        let mut construct_signatures = declared.construct_signatures();
        let mut index_infos = declared.index_infos();
        let mut mapper = MapperId::NIL;
        let mut named_members = NamedMembers::default();
        let mut lazy = LazyMembers::NIL;
        if *type_parameters != *type_arguments {
            mapper = self.new_type_mapper_shared(type_parameters, type_arguments);
            named_members = self.declared_named_members(declared_members);
            lazy = self.new_lazy_members(source.symbol(), &mut named_members, mapper);
            call_signatures = self.instantiate_shared_list(
                call_signatures,
                mapper,
                Checker::instantiate_signature,
            );
            construct_signatures = self.instantiate_shared_list(
                construct_signatures,
                mapper,
                Checker::instantiate_signature,
            );
            index_infos =
                self.instantiate_shared_list(index_infos, mapper, Checker::instantiate_index_info);
        }
        let base_types = self.get_base_types(source);
        if lazy.is_nil() {
            if base_types.is_empty() {
                // The type shares the declared table.
                self.write_type_members_ex(
                    resolved,
                    declared_members,
                    false, /*in_order*/
                    self.concat_lists(call_signatures, construct_signatures),
                    call_signatures.len(),
                    index_infos,
                );
                self.augment_members_set(t, resolved);
                return;
            }
            named_members = self.declared_named_members(declared_members);
            lazy = LazyMembers::alloc(&self.heap);
        }
        let this_argument = type_arguments.last().copied().unwrap_or(TypeId::NIL);
        let mut bases: SmallVec<[LayoutBase; 4]> = SmallVec::new();
        for base_type in base_types {
            let mut instantiated_base_type = base_type;
            if this_argument.is_some() {
                let instantiated_type = self.instantiate_type(base_type, mapper);
                instantiated_base_type = self.get_type_with_this_argument(
                    instantiated_type,
                    this_argument,
                    false, /*needsApparentType*/
                );
            }
            bases.push(self.layout_base(instantiated_base_type));
            // Go asks for the reduced type for each list. It is the same one.
            let base = self.get_reduced_apparent_type(instantiated_base_type);
            let mut inherited_index_infos = List::NIL;
            if base.flags().intersects(TypeFlags::STRUCTURED_TYPE) {
                let base = self.resolve_structured_type_members(base);
                inherited_index_infos = base.index_infos();
                if !base.signatures().is_empty() {
                    let (calls, constructs) = (base.call_signatures(), base.construct_signatures());
                    call_signatures = self.inherit_signatures(call_signatures, base, calls);
                    construct_signatures =
                        self.inherit_signatures(construct_signatures, base, constructs);
                }
            } else if instantiated_base_type == self.any_type {
                inherited_index_infos = self.list(&[self.any_base_type_index_info]);
            }
            if !inherited_index_infos.is_empty() {
                let new_index_infos: SmallVec<[IndexInfoId; 4]> = inherited_index_infos
                    .into_iter()
                    .filter(|info| self.find_index_info(&index_infos, info.key_type()).is_nil())
                    .collect();
                index_infos = self.append_to_list(index_infos, &new_index_infos);
            }
        }
        self.set_lazy_members(resolved, source, lazy, named_members, &bases);
        resolved.set_signatures(
            self.concat_lists(call_signatures, construct_signatures),
            call_signatures.len() as i32,
            index_infos,
        );
        resolved.clear_weak_bits();
        self.augment_members_set(t, resolved);
    }

    /// Go `core.Concatenate(list, inherited)` for the call or the construct
    /// signatures of a base type, whose members are `base`. An empty `list` gives
    /// the list of `base` itself, so that both types have one list as in Go
    /// (`get_union_signatures` asks). A type with signatures of both kinds makes
    /// its own list in any case.
    fn inherit_signatures(
        &self,
        list: List<SignatureId>,
        base: ResolvedMembers,
        inherited: Span<SignatureId>,
    ) -> List<SignatureId> {
        if list.is_empty() && inherited.len() == base.signatures().len() {
            return base.signatures();
        }
        self.append_to_list(list, &inherited)
    }

    /// Go `core.Concatenate(list, items)`.
    pub(crate) fn append_to_list<T: goport_cell::list::Scalar>(
        &self,
        list: List<T>,
        items: &[T],
    ) -> List<T> {
        if items.is_empty() {
            return list;
        }
        let n = list.len();
        List::build(&self.heap, n + items.len(), |i| {
            if i < n { list[i] } else { items[i - n] }
        })
    }

    /// Go `instantiateList` on a shared list. When no element changes, the
    /// result is `values` itself, as Go returns the input slice.
    pub(crate) fn instantiate_shared_list<T: goport_cell::list::Scalar + PartialEq>(
        &mut self,
        values: List<T>,
        m: MapperId,
        instantiator: fn(&mut Checker, T, MapperId) -> T,
    ) -> List<T> {
        match self.instantiate_list_if_changed(&values, m, instantiator) {
            Some(list) => self.list(&list),
            None => values,
        }
    }
}

// Go: checker/checker.go:19594 findIndexInfo
// PORT: package-level Go function that reads index info data, so it is a
// `Checker` method (`&self`).
impl Checker {
    pub fn find_index_info(&self, index_infos: &[IndexInfoId], key_type: TypeId) -> IndexInfoId {
        for &info in index_infos {
            if info.key_type() == key_type {
                return info;
            }
        }
        IndexInfoId::NIL
    }

    // Go: checker/checker.go:19603 getBaseTypes
    pub fn get_base_types(&mut self, t: TypeId) -> List<TypeId> {
        if !t
            .object_flags()
            .intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::TUPLE)
        {
            return List::NIL;
        }
        let slot = t.as_interface_type().resolved_base_types();
        let known = self.get(slot);
        if known.is_some() {
            return known;
        }
        let frame = self.begin_fact(slot);
        if !self.push_type_resolution(
            TypeSystemEntity::Type(t),
            TypeSystemPropertyName::RESOLVED_BASE_TYPES,
        ) {
            self.end(frame);
            return self.base_types_so_far(t).list();
        }
        // The base types can be seen one by one.
        self.members_in_progress += 1;
        let found = self.base_types_so_far(t);
        self.found_base_types.push(BaseTypesRun {
            of: t,
            found,
            is_seen: false,
        });
        let t_symbol = t.symbol();
        if t.object_flags().intersects(ObjectFlags::TUPLE) {
            let base = self.get_tuple_base_type(t);
            self.set_base_types_so_far(self.list(&[base]));
        } else if t_symbol
            .flags()
            .intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE)
        {
            if t_symbol.flags().intersects(SymbolFlags::CLASS) {
                self.resolve_base_types_of_class(t);
            }
            if t_symbol.flags().intersects(SymbolFlags::INTERFACE) {
                self.resolve_base_types_of_interface(t);
            }
        } else {
            panic!("Unhandled case in getBaseTypes");
        }
        if !self.pop_type_resolution() {
            for declaration in t_symbol.declarations() {
                if is_class_declaration(declaration) || is_interface_declaration(declaration) {
                    self.report_circular_base_type(declaration, t);
                }
            }
        }
        // In general, base type resolution always precedes member resolution. However, it is possible
        // for resolution of type parameter defaults to cause circularity errors, possibly leaving
        // members partially resolved. Here we ensure any such partial resolution is reset.
        // See https://github.com/microsoft/TypeScript/issues/16861 for an example.
        self.clear(Members(t));
        self.drop_augment_filter_of(t);
        self.members_in_progress -= 1;
        let run = (self.found_base_types.pop()).expect("it is added above");
        if let Some(outer) = self.base_types_run_of(t) {
            outer.found = run.found;
            outer.is_seen = true;
        }
        self.finish(frame, slot, run.found.list())
    }

    fn base_types_run_of(&mut self, t: TypeId) -> Option<&mut BaseTypesRun> {
        self.found_base_types.iter_mut().rfind(|run| run.of == t)
    }

    /// Go `data.resolvedBaseTypes` while `get_base_types(t)` runs. A reentrant
    /// call sees each partial list.
    fn base_types_so_far(&mut self, t: TypeId) -> Grow<TypeId> {
        self.base_types_run_of(t)
            .map_or(Grow::EMPTY, |run| run.found)
    }

    /// Go `data.resolvedBaseTypes = found` in the running `get_base_types`.
    fn set_base_types_so_far(&mut self, found: Grow<TypeId>) {
        let run = (self.found_base_types.last_mut()).expect("getBaseTypes runs");
        run.found = found;
        if run.is_seen {
            let slot = run.of.as_interface_type().resolved_base_types();
            let _ = self.set(slot, found.list());
        }
    }

    /// Go `data.resolvedBaseTypes = append(data.resolvedBaseTypes, base)` in
    /// the running `get_base_types`.
    // PERF: an interface can have thousands of bases, so the list grows in
    // place. Not when the slot has it: other threads can read it there.
    fn add_base_type(&mut self, base: TypeId) {
        let run = (self.found_base_types.last()).expect("getBaseTypes runs");
        let found = if run.is_seen {
            run.found.with(&self.heap, base)
        } else {
            run.found.push(&self.heap, base)
        };
        self.set_base_types_so_far(found);
    }

    // Go: checker/checker.go:19642 getTupleBaseType
    pub fn get_tuple_base_type(&mut self, t: TypeId) -> TypeId {
        let type_parameters = t.as_tuple_type().type_parameters();
        let element_infos = t.as_tuple_type().element_infos();
        let mut element_types: Vec<TypeId> = Vec::with_capacity(type_parameters.len());
        for (i, tp) in type_parameters.into_iter().enumerate() {
            if element_infos[i].flags().intersects(ElementFlags::VARIADIC) {
                let number_type = self.number_type;
                element_types.push(self.get_indexed_access_type(tp, number_type));
            } else {
                element_types.push(tp);
            }
        }
        let element_type = self.get_union_type(&element_types);
        self.create_array_type_ex(element_type, t.as_tuple_type().readonly())
    }

    // Go: checker/checker.go:19656 resolveBaseTypesOfClass
    pub fn resolve_base_types_of_class(&mut self, t: TypeId) {
        let base_constructor_type_of_class = self.get_base_constructor_type_of_class(t);
        let base_constructor_type = self.get_apparent_type(base_constructor_type_of_class);
        if !base_constructor_type
            .flags()
            .intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::ANY)
        {
            return;
        }
        let base_type_node = self.get_base_type_node_of_class(t);
        let base_type: TypeId;
        let mut original_base_type = TypeId::NIL;
        let base_constructor_symbol = base_constructor_type.symbol();
        if base_constructor_symbol.is_some() {
            original_base_type = self.get_declared_type_of_symbol(base_constructor_symbol);
        }
        if base_constructor_symbol.is_some()
            && base_constructor_symbol
                .flags()
                .intersects(SymbolFlags::CLASS)
            && self.are_all_outer_type_parameters_applied(original_base_type)
        {
            // When base constructor type is a class with no captured type arguments we know that the constructors all have the same type parameters as the
            // class and all return the instance type of the class. There is no need for further checks and we can apply the
            // type arguments in the same manner as a type reference to get the same error reporting experience.
            base_type = self.get_type_from_class_or_interface_reference(
                base_type_node,
                base_constructor_symbol,
            );
        } else if base_constructor_type.flags().intersects(TypeFlags::ANY) {
            base_type = base_constructor_type;
        } else {
            // The class derives from a "class-like" constructor function, check that we have at least one construct signature
            // with a matching number of type parameters and use the return type of the first instantiated signature. Elsewhere
            // we check that all instantiated signatures return the same type.
            let constructors = self.get_instantiated_constructors_for_type_arguments(
                base_constructor_type,
                &base_type_node.type_arguments(),
                base_type_node,
            );
            if constructors.is_empty() {
                self.error(
                    base_type_node.expression(),
                    diag::No_base_constructor_has_the_specified_number_of_type_arguments,
                    args![],
                );
                return;
            }
            base_type = self.get_return_type_of_signature(constructors[0]);
        }
        if self.is_error_type(base_type) {
            return;
        }
        let reduced_base_type = self.get_reduced_type(base_type);
        if !self.is_valid_base_type(reduced_base_type) {
            let error_node = base_type_node.expression();
            let diagnostic = self.elaborate_never_intersection(None, error_node, base_type);
            let type_string = self.type_to_string_exported(reduced_base_type);
            let diagnostic = new_diagnostic_chain_for_node(
                diagnostic,
                error_node,
                diag::Base_constructor_return_type_0_is_not_an_object_type_or_intersection_of_object_types_with_statically_known_members,
                args![type_string],
            );
            self.add_diagnostic(diagnostic);
            return;
        }
        if t == reduced_base_type || self.has_base_type(reduced_base_type, t) {
            let value_declaration = t.symbol().value_declaration();
            let type_string = self.type_to_string_exported(t);
            self.error(
                value_declaration,
                diag::Type_0_recursively_references_itself_as_a_base_type,
                args![type_string],
            );
            return;
        }
        self.set_base_types_so_far(self.list(&[reduced_base_type]));
    }

    // Go: checker/checker.go:19703 getBaseTypeNodeOfClass
    // PORT: package-level Go function that reads type data, so it is a
    // `Checker` method.
    pub fn get_base_type_node_of_class(&self, t: TypeId) -> Node {
        let decl = get_class_like_declaration_of_symbol(t.symbol());
        if decl.is_some() {
            return get_class_extends_heritage_element(decl);
        }
        Node::NIL
    }

    // Go: checker/checker.go:19711 getInstantiatedConstructorsForTypeArguments
    pub fn get_instantiated_constructors_for_type_arguments(
        &mut self,
        t: TypeId,
        type_argument_nodes: &[Node],
        location: Node,
    ) -> Vec<SignatureId> {
        let signatures = self.get_constructors_for_type_arguments(t, type_argument_nodes, location);
        let type_arguments: Vec<TypeId> = type_argument_nodes
            .iter()
            .map(|&n| self.get_type_from_type_node(n))
            .collect();
        let mut result = Vec::with_capacity(signatures.len());
        for sig in signatures {
            if !sig.type_parameters().is_empty() {
                result.push(self.get_signature_instantiation(
                    sig,
                    &type_arguments,
                    is_in_js_file(location),
                    List::NIL,
                ));
            } else {
                result.push(sig);
            }
        }
        result
    }

    // Go: checker/checker.go:19722 getConstructorsForTypeArguments
    pub fn get_constructors_for_type_arguments(
        &mut self,
        t: TypeId,
        type_argument_nodes: &[Node],
        location: Node,
    ) -> Vec<SignatureId> {
        let type_arg_count = type_argument_nodes.len() as i32;
        let signatures = self.get_signatures_of_type(t, SignatureKind::CONSTRUCT);
        let mut result = Vec::new();
        for sig in signatures {
            let type_parameters = sig.type_parameters();
            if type_arg_count >= self.get_min_type_argument_count(&type_parameters)
                && type_arg_count <= type_parameters.len() as i32
            {
                result.push(sig);
            }
        }
        result
    }

    // Go: checker/checker.go:19729 getSignatureInstantiation
    pub fn get_signature_instantiation(
        &mut self,
        sig: SignatureId,
        type_arguments: &[TypeId],
        is_java_script: bool,
        inferred_type_parameters: List<TypeId>,
    ) -> SignatureId {
        let type_parameters = sig.type_parameters();
        let min_type_argument_count = self.get_min_type_argument_count(&type_parameters);
        let filled = self.fill_missing_type_arguments(
            type_arguments,
            &type_parameters,
            min_type_argument_count,
            is_java_script,
        );
        let instantiated_signature =
            self.get_signature_instantiation_without_filling_in_type_arguments(sig, &filled);
        if !inferred_type_parameters.is_empty() {
            let return_type = self.get_return_type_of_signature(instantiated_signature);
            let return_signature = self.get_single_call_or_construct_signature(return_type);
            if return_signature.is_some() {
                let new_return_signature = self.clone_signature(return_signature);
                new_return_signature.set_type_parameters(inferred_type_parameters);
                let new_return_type = self.get_or_create_type_from_signature(new_return_signature);
                let instantiated_mapper = instantiated_signature.mapper();
                // No other thread has the signature, so none has its type.
                allow(|| {
                    new_return_type
                        .as_object_type()
                        .set_mapper(instantiated_mapper);
                });
                let new_instantiated_signature = self.clone_signature(instantiated_signature);
                new_instantiated_signature
                    .resolved_return_type()
                    .init(new_return_type);
                return new_instantiated_signature;
            }
        }
        instantiated_signature
    }

    // Go: checker/checker.go:19746 cloneSignature
    pub fn clone_signature(&mut self, sig: SignatureId) -> SignatureId {
        let result = self.new_signature(
            sig.flags() & SignatureFlags::PROPAGATING_FLAGS,
            sig.declaration(),
            sig.type_parameters(),
            sig.this_parameter(),
            sig.parameters(),
            TypeId::NIL,
            TypePredicateId::NIL,
            sig.min_argument_count(),
        );
        result.set_target(sig.target());
        result.set_mapper(sig.mapper());
        result.set_composite(sig.composite());
        result
    }

    // Go: checker/checker.go:19754 getSignatureInstantiationWithoutFillingInTypeArguments
    pub fn get_signature_instantiation_without_filling_in_type_arguments(
        &mut self,
        sig: SignatureId,
        type_arguments: &[TypeId],
    ) -> SignatureId {
        let slot = CachedSignature(CachedSignatureKey {
            sig,
            key: get_type_list_key(type_arguments),
        });
        let mut instantiation = self.get(slot);
        if instantiation.is_nil() {
            instantiation = self.create_signature_instantiation(sig, type_arguments);
            instantiation = self.set_final(slot, instantiation);
        }
        instantiation
    }

    // Go: checker/checker.go:19764 createSignatureInstantiation
    pub fn create_signature_instantiation(
        &mut self,
        sig: SignatureId,
        type_arguments: &[TypeId],
    ) -> SignatureId {
        let mapper = self.create_signature_type_mapper(sig, type_arguments);
        self.instantiate_signature_ex(sig, mapper, true /*eraseTypeParameters*/)
    }

    // Go: checker/checker.go:19768 createSignatureTypeMapper
    pub fn create_signature_type_mapper(
        &mut self,
        sig: SignatureId,
        type_arguments: &[TypeId],
    ) -> MapperId {
        let type_parameters = self.get_type_parameters_for_mapper(sig);
        self.new_type_mapper(&type_parameters, type_arguments)
    }

    // Go: checker/checker.go:19772 getTypeParametersForMapper
    pub fn get_type_parameters_for_mapper(&mut self, sig: SignatureId) -> Vec<TypeId> {
        let type_parameters = sig.type_parameters();
        let mut result = Vec::with_capacity(type_parameters.len());
        for tp in type_parameters {
            let mapper = tp.mapper();
            result.push(self.instantiate_type(tp, mapper));
        }
        result
    }

    // Go: checker/checker.go:19777 getSingleCallSignature
    // If type has a single call signature and no other members, return that signature. Otherwise, return nil.
    pub fn get_single_call_signature(&mut self, t: TypeId) -> SignatureId {
        self.get_single_signature(t, SignatureKind::CALL, false /*allowMembers*/)
    }

    // Go: checker/checker.go:19781 getSingleCallOrConstructSignature
    pub fn get_single_call_or_construct_signature(&mut self, t: TypeId) -> SignatureId {
        let call_sig =
            self.get_single_signature(t, SignatureKind::CALL, false /*allowMembers*/);
        if call_sig.is_some() {
            return call_sig;
        }
        self.get_single_signature(t, SignatureKind::CONSTRUCT, false /*allowMembers*/)
    }

    // Go: checker/checker.go:19789 getSingleSignature
    pub fn get_single_signature(
        &mut self,
        t: TypeId,
        kind: SignatureKind,
        allow_members: bool,
    ) -> SignatureId {
        if t.flags().intersects(TypeFlags::OBJECT) {
            let resolved = self.resolve_structured_type_members(t);
            if allow_members
                || resolved.properties().is_empty() && resolved.index_infos().is_empty()
            {
                if kind == SignatureKind::CALL
                    && resolved.call_signatures().len() == 1
                    && resolved.construct_signatures().is_empty()
                {
                    return resolved.call_signatures()[0];
                }
                if kind == SignatureKind::CONSTRUCT
                    && resolved.construct_signatures().len() == 1
                    && resolved.call_signatures().is_empty()
                {
                    return resolved.construct_signatures()[0];
                }
            }
        }
        SignatureId::NIL
    }

    // Go: checker/checker.go:19804 getOrCreateTypeFromSignature
    pub fn get_or_create_type_from_signature(&mut self, sig: SignatureId) -> TypeId {
        // There are two ways to declare a construct signature, one is by declaring a class constructor
        // using the constructor keyword, and the other is declaring a bare construct signature in an
        // object type literal or interface (using the new keyword). Each way of declaring a constructor
        // will result in a different declaration kind.
        let mut t = self.get(sig.isolated_signature_type());
        if t.is_nil() {
            let declaration = sig.declaration();
            let kind = if declaration.is_some() {
                declaration.kind()
            } else {
                SyntaxKind::Unknown
            };
            // If declaration is undefined, it is likely to be the signature of the default constructor.
            let is_constructor = kind == SyntaxKind::Unknown
                || kind == SyntaxKind::Constructor
                || kind == SyntaxKind::ConstructSignature
                || kind == SyntaxKind::ConstructorType;

            let symbol = if declaration.is_some() {
                declaration.symbol()
            } else {
                SymbolId::NIL
            };
            t = self.new_object_type(
                ObjectFlags::ANONYMOUS | ObjectFlags::SINGLE_SIGNATURE_TYPE,
                symbol,
            );
            if is_constructor {
                self.set_structured_type_members(t, SymbolTable::NIL, &[], &[sig], &[]);
            } else {
                self.set_structured_type_members(t, SymbolTable::NIL, &[sig], &[], &[]);
            }
            t.set_has_given_members(true);
            t = self.set_final(sig.isolated_signature_type(), t);
        }
        t
    }

    // Go: checker/checker.go:19832 getErasedSignature
    pub fn get_erased_signature(&mut self, signature: SignatureId) -> SignatureId {
        if signature.type_parameters().is_empty() {
            return signature;
        }
        let slot = CachedSignature(CachedSignatureKey {
            sig: signature,
            key: SIGNATURE_KEY_ERASED,
        });
        let mut erased = self.get(slot);
        if erased.is_nil() {
            let type_parameters = signature.type_parameters();
            let any_type = self.any_type;
            let mapper = self.new_array_to_single_type_mapper(&type_parameters, any_type);
            erased =
                self.instantiate_signature_ex(signature, mapper, true /*eraseTypeParameters*/);
            erased = self.set_final(slot, erased);
        }
        erased
    }

    // Go: checker/checker.go:19845 getCanonicalSignature
    pub fn get_canonical_signature(&mut self, signature: SignatureId) -> SignatureId {
        if signature.type_parameters().is_empty() {
            return signature;
        }
        let slot = CachedSignature(CachedSignatureKey {
            sig: signature,
            key: SIGNATURE_KEY_CANONICAL,
        });
        let mut canonical = self.get(slot);
        if canonical.is_nil() {
            let frame = self.begin_fact(slot);
            canonical = self.create_canonical_signature(signature);
            canonical = self.finish(frame, slot, canonical);
        }
        canonical
    }

    // Go: checker/checker.go:19858 createCanonicalSignature
    pub fn create_canonical_signature(&mut self, signature: SignatureId) -> SignatureId {
        // Create an instantiation of the signature where each unconstrained type parameter is replaced with
        // its original. When a generic class or interface is instantiated, each generic method in the class or
        // interface is instantiated with a fresh set of cloned type parameters (which we need to handle scenarios
        // where different generations of the same type parameter are in scope). This leads to a lot of new type
        // identities, and potentially a lot of work comparing those identities, so here we create an instantiation
        // that uses the original type identities for all unconstrained type parameters.
        let type_parameters = signature.type_parameters();
        let mut type_arguments = Vec::with_capacity(type_parameters.len());
        for tp in type_parameters {
            let target = tp.target();
            if target.is_some() && self.get_constraint_of_type_parameter(target).is_nil() {
                type_arguments.push(target);
            } else {
                type_arguments.push(tp);
            }
        }
        let declaration = signature.declaration();
        self.get_signature_instantiation(
            signature,
            &type_arguments,
            is_in_js_file(declaration),
            List::NIL, /*inferredTypeParameters*/
        )
    }

    // Go: checker/checker.go:19874 getBaseSignature
    pub fn get_base_signature(&mut self, signature: SignatureId) -> SignatureId {
        let type_parameters = signature.type_parameters();
        if type_parameters.is_empty() {
            return signature;
        }
        let slot = CachedSignature(CachedSignatureKey {
            sig: signature,
            key: SIGNATURE_KEY_BASE,
        });
        let cached = self.get(slot);
        if cached.is_some() {
            return cached;
        }
        let frame = self.begin_fact(slot);
        // PERF: the constraints and the passes use stack lists
        // (`base_constraints` and `scratch` swap after each pass). The calls
        // and their order are Go's.
        let mut constraints: SmallVec<[TypeId; 8]> = SmallVec::with_capacity(type_parameters.len());
        for tp in type_parameters {
            let constraint = self.get_constraint_of_type_parameter(tp);
            constraints.push(if constraint.is_some() {
                constraint
            } else {
                self.unknown_type
            });
        }
        let base_constraint_mapper = self.new_type_mapper(&type_parameters, &constraints);
        let mut base_constraints: SmallVec<[TypeId; 8]> = SmallVec::new();
        self.instantiate_types_into(
            &type_parameters,
            base_constraint_mapper,
            &mut base_constraints,
        );
        let mut scratch: SmallVec<[TypeId; 8]> = SmallVec::new();
        // Run the immediate constraint mapper N-1 times so non-circular interdependent type parameters
        // resolve to their external dependencies without adding an extra expansion step for self-recursive constraints.
        for _ in 0..type_parameters.len() - 1 {
            self.instantiate_types_into(&base_constraints, base_constraint_mapper, &mut scratch);
            std::mem::swap(&mut base_constraints, &mut scratch);
        }
        // and then apply a type eraser to remove any remaining circularly dependent type parameters
        let any_type = self.any_type;
        let eraser = self.new_array_to_single_type_mapper(&type_parameters, any_type);
        self.instantiate_types_into(&base_constraints, eraser, &mut scratch);
        std::mem::swap(&mut base_constraints, &mut scratch);
        let mapper = self.new_type_mapper(&type_parameters, &base_constraints);
        let result =
            self.instantiate_signature_ex(signature, mapper, true /*eraseTypeParameters*/);
        self.finish(frame, slot, result)
    }

    // Go: checker/checker.go:19902 instantiateSignatureInContextOf
    // Instantiate a generic signature in the context of a non-generic signature (section 3.8.5 in TypeScript spec)
    pub fn instantiate_signature_in_context_of(
        &mut self,
        signature: SignatureId,
        contextual_signature: SignatureId,
        inference_context: InferenceContextId,
        compare_types: TypeComparer,
    ) -> SignatureId {
        let type_parameters = self.get_type_parameters_for_mapper(signature);
        let context = self.new_inference_context(
            &type_parameters,
            signature,
            InferenceFlags::NONE,
            compare_types,
        );
        // We clone the inferenceContext to avoid fixing. For example, when the source signature is <T>(x: T) => T[] and
        // the contextual signature is (...args: A) => B, we want to infer the element type of A's constraint (say 'any')
        // for T but leave it possible to later infer '[any]' back to A.
        let rest_type = self.get_effective_rest_type(contextual_signature);
        let mut mapper = MapperId::NIL;
        if inference_context.is_some() {
            if rest_type.is_some() && rest_type.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                mapper = inference_context.non_fixing_mapper();
            } else {
                mapper = inference_context.mapper();
            }
        }
        let source_signature = if mapper.is_some() {
            self.instantiate_signature(contextual_signature, mapper)
        } else {
            contextual_signature
        };
        self.apply_to_parameter_types(
            source_signature,
            signature,
            &mut |c: &mut Checker, source: TypeId, target: TypeId| {
                // Type parameters from outer context referenced by source type are fixed by instantiation of the source type
                c.infer_types(
                    context.inferences(),
                    source,
                    target,
                    InferencePriority::NONE,
                    false,
                );
            },
        );
        if inference_context.is_nil() {
            self.apply_to_return_types(
                contextual_signature,
                signature,
                &mut |c: &mut Checker, source: TypeId, target: TypeId| {
                    c.infer_types(
                        context.inferences(),
                        source,
                        target,
                        InferencePriority::RETURN_TYPE,
                        false,
                    );
                },
            );
        }
        let inferred_types = self.get_inferred_types(context);
        let declaration = contextual_signature.declaration();
        self.get_signature_instantiation(
            signature,
            &inferred_types,
            is_in_js_file(declaration),
            List::NIL, /*inferredTypeParameters*/
        )
    }

    // Go: checker/checker.go:19934 resolveBaseTypesOfInterface
    pub fn resolve_base_types_of_interface(&mut self, t: TypeId) {
        for declaration in t.symbol().declarations() {
            if is_interface_declaration(declaration) {
                for node in get_extends_heritage_clause_elements(declaration) {
                    let type_from_node = self.get_type_from_type_node(node);
                    let base_type = self.get_reduced_type(type_from_node);
                    if !self.is_error_type(base_type) {
                        if self.is_valid_base_type(base_type) {
                            if t != base_type && !self.has_base_type(base_type, t) {
                                self.add_base_type(base_type);
                            } else {
                                self.report_circular_base_type(declaration, t);
                            }
                        } else {
                            self.error(
                                node,
                                diag::An_interface_can_only_extend_an_object_type_or_intersection_of_object_types_with_statically_known_members,
                                args![],
                            );
                        }
                    }
                }
            }
        }
    }

    // Go: checker/checker.go:19956 areAllOuterTypeParametersApplied
    pub fn are_all_outer_type_parameters_applied(&mut self, t: TypeId) -> bool {
        // An unapplied type parameter has its symbol still the same as the matching argument symbol.
        // Since parameters are applied outer-to-inner, only the last outer parameter needs to be checked.
        let outer_type_parameters = t.as_interface_type().outer_type_parameters();
        if !outer_type_parameters.is_empty() {
            let last = outer_type_parameters.len() - 1;
            let type_arguments = self.get_type_arguments(t);
            return outer_type_parameters[last].symbol() != type_arguments[last].symbol();
        }
        true
    }

    // Go: checker/checker.go:19968 reportCircularBaseType
    pub fn report_circular_base_type(&mut self, node: Node, t: TypeId) {
        let type_string = self.type_to_string_ex(
            t,
            Node::NIL,
            TypeFormatFlags::WRITE_ARRAY_AS_GENERIC_TYPE,
            None,
        );
        self.error(
            node,
            diag::Type_0_recursively_references_itself_as_a_base_type,
            args![type_string],
        );
    }
}

/// A running call of `get_base_types`. Go has one list for each type, also when
/// such a call runs inside of another one for the same type.
pub struct BaseTypesRun {
    of: TypeId,
    found: Grow<TypeId>,
    /// A call inside of this one has ended, so the type has a value now.
    is_seen: bool,
}

/// PERF: 256-bit filters of the member names of the 4 types
/// that `get_property_of_type_ex` falls back to, 2 bits for each name
/// (`augment_filter_bits`). No Go counterpart.
#[derive(Clone, Copy, Default)]
pub struct AugmentFilters {
    /// For each slot (`AUGMENT_FUNCTION` and the others), the type that
    /// `bits` holds the names of. Nil while the slot has no filter.
    pub of: [TypeId; 4],
    pub bits: [[u64; 4]; 4],
    /// The union of the 4 filters, once all 4 are built.
    pub all: Option<[u64; 4]>,
}

/// The slots of `Checker::augment_filters`: Go `globalFunctionType`,
/// `globalCallableFunctionType`, `globalNewableFunctionType` and
/// `globalObjectType`.
pub const AUGMENT_FUNCTION: usize = 0;
pub const AUGMENT_CALLABLE: usize = 1;
pub const AUGMENT_NEWABLE: usize = 2;
pub const AUGMENT_OBJECT: usize = 3;

/// Go sets the members of these types before all of them are there.
pub(crate) const SHOWS_PART: ObjectFlags = ObjectFlags::ANONYMOUS.union(ObjectFlags::MAPPED);

/// The members of an object type with a complete member table that is its own
/// apparent type, else nil. For such a type, a lookup in that table is all that
/// `get_property_of_type` does before the augment lookups.
#[inline(always)]
fn plain_object_members(t: TypeId) -> ResolvedMembers {
    if t.flags().intersects(TypeFlags::OBJECT)
        && (!t.object_flags().intersects(ObjectFlags::MAPPED)
            || t.as_mapped_type().resolved_apparent_type().ready() == Some(t))
    {
        t.known_members()
    } else {
        ResolvedMembers::NIL
    }
}

/// True when `prop`, found in the member table of `t`, is the property (see
/// `symbol_is_value`). A module needs the full lookup. False for nil.
#[inline(always)]
fn is_value_member(t: TypeId, prop: SymbolId) -> bool {
    prop.flags().intersects(SymbolFlags::VALUE)
        && !t.symbol().flags().intersects(SymbolFlags::VALUE_MODULE)
}

/// The two bits of `name` in an `AugmentFilters` filter, from its id.
/// Equal texts have one id.
#[inline]
pub(crate) fn augment_filter_bits(name: &Name) -> (usize, usize) {
    let mixed = name.id().wrapping_mul(0x9E37_79B9);
    ((mixed >> 24) as usize, ((mixed >> 16) & 255) as usize)
}

/// Adds the names of the members of a resolved type to `filter`.
pub(crate) fn augment_filter_add_members(filter: &mut [u64; 4], t: ResolvedMembers) {
    for (name, _) in t.layout_members() {
        let (a, b) = augment_filter_bits(&name);
        filter[a >> 6] |= 1 << (a & 63);
        filter[b >> 6] |= 1 << (b & 63);
    }
}

/// False when `filter` rejects the name with `bits`.
#[inline]
pub(crate) fn augment_filter_has(filter: &[u64; 4], (a, b): (usize, usize)) -> bool {
    filter[a >> 6] & (1 << (a & 63)) != 0 && filter[b >> 6] & (1 << (b & 63)) != 0
}

#[cfg(test)]
pub(super) mod augment_filter_tests {
    use super::*;

    /// The types of the type aliases of `a.ts`, in source order. Each
    /// scenario declares the same 10 aliases, so every lookup runs on a
    /// plain object, a callable, a newable, a type with both signatures,
    /// a class constructor, `Function`, `Object`, an array, `{}` and a
    /// primitive (its apparent type).
    const ALIASES: &str = r#"
type T0 = { a: number };
type T1 = () => void;
type T2 = new () => {};
type T3 = { (): void; new (): {} };
type T4 = typeof K;
type T5 = Function;
type T6 = Object;
type T7 = string[];
type T8 = {};
type T9 = string;
"#;

    /// `with_diagnostics_of_a`, but only the codes of the diagnostics.
    pub(super) fn with_checked_a<R: Send + 'static>(
        files: &[(&str, String)],
        options: &str,
        f: impl FnOnce(&mut Checker, Vec<i32>, Vec<TypeId>) -> R + Send + 'static,
    ) -> R {
        with_diagnostics_of_a(files, options, |c, diagnostics, types| {
            f(c, diagnostics.iter().map(|d| d.code).collect(), types)
        })
    }

    /// Loads `files` with the `compilerOptions` body `options`, checks
    /// `a.ts`, and calls `f` on its checker with its diagnostics and the
    /// types of its type aliases. Each call writes its files in a temp dir
    /// of its own.
    pub(in crate::checker) fn with_diagnostics_of_a<R: Send + 'static>(
        files: &[(&str, String)],
        options: &str,
        f: impl FnOnce(&mut Checker, Vec<Diagnostic>, Vec<TypeId>) -> R + Send + 'static,
    ) -> R {
        static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ts_goport_augfilter_{}_{call}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let list: Vec<String> = files.iter().map(|(name, _)| format!("{name:?}")).collect();
        std::fs::write(
            dir.join("tsconfig.json"),
            format!(
                r#"{{ "compilerOptions": {{ {options} }}, "files": [{}] }}"#,
                list.join(", ")
            ),
        )
        .unwrap();
        let config = dir.join("tsconfig.json");
        let program = crate::program::try_load_version(&config.to_string_lossy(), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
        let _ = std::fs::remove_dir_all(&dir);
        let scope = crate::core::enter_program(Some(program));
        let file = program
            .source_files()
            .find(|file| file.info.file_name().ends_with("/a.ts"))
            .expect("a.ts is not in the program")
            .root;
        let result = crate::program::with_type_checker_for_file(file, move |checker| {
            let ctx = crate::gostd::context::background();
            let diagnostics = checker.get_diagnostics_exported(&ctx, file);
            let types = file
                .statements()
                .iter()
                .filter(|s| s.kind() == SyntaxKind::TypeAliasDeclaration)
                .map(|alias| checker.get_type_from_type_node(alias.type_()))
                .collect();
            f(checker, diagnostics, types)
        });
        drop(scope);
        crate::program::release_program(program);
        result
    }

    /// Go `getPropertyOfTypeEx(t, name, false, false)` for a type whose
    /// apparent type is an object type, with the two lookups of
    /// checker.go:19326-19341 always made.
    fn go_property_of_type(c: &mut Checker, t: TypeId, name: &Name) -> SymbolId {
        let own = c.get_property_of_type_ex(t, name, true, false);
        if own.is_some() {
            return own;
        }
        let t = c.get_reduced_apparent_type(t);
        let resolved = c.resolve_structured_type_members(t);
        let (calls, constructs) = (
            resolved.call_signatures().len(),
            resolved.construct_signatures().len(),
        );
        let function_type = if t == c.any_function_type {
            c.global_function_type
        } else if calls != 0 {
            c.global_callable_function_type
        } else if constructs != 0 {
            c.global_newable_function_type
        } else {
            TypeId::NIL
        };
        if function_type.is_some() {
            let symbol = c.get_property_of_object_type_key(function_type, TableKey::Name(*name));
            if symbol.is_some() {
                return symbol;
            }
        }
        let object = c.global_object_type;
        c.get_property_of_object_type_key(object, TableKey::Name(*name))
    }

    /// The names to look up: the members of the 4 filter types, every
    /// global and the members and exports of each, `extra`, and 256 names
    /// that no declaration has.
    fn names_to_try(c: &Checker, extra: &[&str]) -> Vec<Name> {
        let mut seen = FxHashSet::default();
        let mut names = Vec::new();
        let mut add = |name: Name| {
            if seen.insert(name.id()) {
                names.push(name);
            }
        };
        for g in [
            c.global_function_type,
            c.global_callable_function_type,
            c.global_newable_function_type,
            c.global_object_type,
        ] {
            for (name, _) in g.known_members().layout_members() {
                add(name);
            }
        }
        for (name, symbol) in c.globals.iter() {
            add(name);
            for table in [symbol.members(), symbol.exports()] {
                for (member, _) in table.iter() {
                    add(member);
                }
            }
        }
        for &text in extra {
            add(Name::from(text));
        }
        for i in 0..256 {
            add(Name::from(format!("noSuchMember{i}")));
        }
        names
    }

    /// True when each slot of `augment_filters` holds the filter of its
    /// type, and the union is built.
    fn all_filters_built(c: &Checker) -> bool {
        c.augment_filters.of == c.augment_globals() && c.augment_filters.all.is_some()
    }

    /// Resolves the 4 filter types by lookups that Go makes too, then
    /// misses once on each kind of type, so the 4 filters are built.
    fn build_filter(c: &mut Checker, types: &[TypeId]) {
        let (plain, callable, newable) = (types[0], types[1], types[2]);
        let miss = Name::from("noSuchMember0");
        for t in [callable, newable, c.any_function_type, plain] {
            c.get_property_of_type(t, "toString");
            assert!(c.get_property_of_type_ex(t, &miss, false, false).is_nil());
        }
        assert!(all_filters_built(c), "the filters are not built");
    }

    /// Every name on every alias type (and on Go's any function type) gives
    /// Go's symbol. Returns how many names the filters reject on a
    /// callable, so a test can check that it skipped lookups.
    fn assert_lookups_match_go(c: &mut Checker, types: &[TypeId], extra: &[&str]) -> usize {
        build_filter(c, types);
        let names = names_to_try(c, extra);
        let mut all = types.to_vec();
        all.push(c.any_function_type);
        for &t in &all {
            let apparent = c.get_reduced_apparent_type(t);
            assert!(apparent.flags().intersects(TypeFlags::OBJECT));
            for name in &names {
                let want = go_property_of_type(c, t, name);
                let got = c.get_property_of_type_ex(t, name, false, false);
                assert_eq!(got, want, "{:?} on type {t:?}", name.as_str());
            }
        }
        assert!(all_filters_built(c), "a filter was dropped");
        names
            .iter()
            .filter(|name| misses(c, types[1], name))
            .count()
    }

    fn misses(c: &mut Checker, t: TypeId, name: &Name) -> bool {
        c.augment_lookups_miss(t, t.known_members(), name)
    }

    /// True when `name` on `t` is found and declared in `a.ts` or `b.ts`.
    fn found_in_test_file(c: &mut Checker, t: TypeId, name: &str) -> bool {
        let name = Name::from(name);
        let symbol = c.get_property_of_type_ex(t, &name, false, false);
        symbol.is_some()
            && symbol.declarations().iter().any(|d| {
                let file_name = source_file_file_name(get_source_file_of_node(*d));
                file_name.ends_with("/a.ts") || file_name.ends_with("/b.ts")
            })
    }

    const STRICT: &str = r#""strict": true, "target": "es2020", "types": []"#;

    /// `declare global` adds a member to each of the 4 types. The filter
    /// holds them, so a plain object, a callable and a newable find them
    /// through the fallback.
    #[test]
    fn filter_keeps_global_augmentations() {
        let a = format!(
            r#"export {{}};
declare global {{
    interface Object {{ objAug(): void }}
    interface Function {{ fnAug: number }}
    interface CallableFunction {{ callAug: string }}
    interface NewableFunction {{ newAug: boolean }}
}}
declare const plain: {{ a: number }};
declare const call: () => void;
declare const ctor: new () => {{}};
declare const both: {{ (): void; new (): {{}} }};
declare class K {{ static s: number }}
declare const u: {{ a: number }} | {{ b: number }};
call.apply; ctor.bind; plain.toString;
if ("a" in u) {{}}
plain.objAug(); call.objAug(); call.fnAug; call.callAug;
ctor.newAug; ctor.fnAug; ctor.objAug(); both.callAug; K.newAug; K.fnAug;
plain.absentMember;
{ALIASES}"#
        );
        let (codes, rejected, found) = with_checked_a(&[("a.ts", a)], STRICT, |c, codes, types| {
            let found = [
                (types[0], "objAug"),
                (types[1], "objAug"),
                (types[1], "fnAug"),
                (types[1], "callAug"),
                (types[2], "newAug"),
                (types[2], "fnAug"),
                (types[4], "newAug"),
                (types[5], "objAug"),
                (types[9], "objAug"),
            ]
            .map(|(t, name)| found_in_test_file(c, t, name));
            let extra = ["objAug", "fnAug", "callAug", "newAug", "absentMember"];
            (codes, assert_lookups_match_go(c, &types, &extra), found)
        });
        // Go N gives only TS2339 for `absentMember`.
        assert_eq!(codes, [2339]);
        assert_eq!(found, [true; 9]);
        assert!(rejected > 128, "the filter rejected {rejected} names");
    }

    /// A script merges members into the global interfaces, also with late
    /// bound names (`[fnKey]`, `[objKey]`). The filter holds the merged
    /// tables.
    #[test]
    fn filter_keeps_merged_and_late_bound_members() {
        let b = r#"interface Object { scriptObj: number }
interface Function { scriptFn(): void }
declare const fnKey: unique symbol;
declare const objKey: unique symbol;
interface Function { [fnKey]: number }
interface Object { [objKey]: string }
"#;
        let a = format!(
            r#"export {{}};
declare const plain: {{ a: number }};
declare const call: () => void;
declare const ctor: new () => {{}};
declare class K {{ static s: number }}
call.apply; ctor.bind; plain.toString;
const n: number = call[fnKey];
const m: number = ctor[fnKey];
const s: string = plain[objKey];
const t: string = call[objKey];
plain.scriptObj; call.scriptFn(); call.scriptObj; K.scriptFn();
{ALIASES}"#
        );
        let (codes, rejected, found) = with_checked_a(
            &[("a.ts", a), ("b.ts", b.to_string())],
            STRICT,
            |c, codes, types| {
                let found = [
                    (types[0], "scriptObj"),
                    (types[1], "scriptFn"),
                    (types[1], "scriptObj"),
                    (types[2], "scriptFn"),
                ]
                .map(|(t, name)| found_in_test_file(c, t, name));
                let extra = ["scriptObj", "scriptFn"];
                (codes, assert_lookups_match_go(c, &types, &extra), found)
            },
        );
        assert_eq!(codes, Vec::<i32>::new());
        assert_eq!(found, [true; 4]);
        assert!(rejected > 128, "the filter rejected {rejected} names");
    }

    /// With `strictBindCallApply` off, CallableFunction and NewableFunction
    /// are the Function type, and the es5 lib has no `Symbol` members.
    #[test]
    fn filter_follows_lib_es5_without_strict_bind_call_apply() {
        let a = format!(
            r#"export {{}};
declare global {{
    interface Function {{ fnAug: number }}
}}
declare const plain: {{ a: number }};
declare const call: () => void;
declare const ctor: new () => {{}};
declare class K {{ static s: number }}
call.apply; ctor.bind; plain.toString;
call.fnAug; ctor.fnAug; K.fnAug; plain.fnAug;
{ALIASES}"#
        );
        let options = r#""strict": true, "strictBindCallApply": false, "target": "es2015", "lib": ["es5"], "types": []"#;
        let (codes, rejected, same) = with_checked_a(&[("a.ts", a)], options, |c, codes, types| {
            let same = c.global_callable_function_type == c.global_function_type
                && c.global_newable_function_type == c.global_function_type;
            (codes, assert_lookups_match_go(c, &types, &["fnAug"]), same)
        });
        // Go N gives only TS2339 for `plain.fnAug`.
        assert_eq!(codes, [2339]);
        assert!(same);
        assert!(rejected > 128, "the filter rejected {rejected} names");
    }

    /// With `noLib`, the globals come from a file of the project. There
    /// NewableFunction is a type alias, so Go `getGlobalType` gives the
    /// empty object type, which has no members.
    #[test]
    fn filter_follows_no_lib_globals() {
        let globals = r#"interface Object { o1: number }
interface Function { f1: number }
interface CallableFunction extends Function { c1: number }
interface Array<T> { length: number }
interface String {}
interface Boolean {}
interface Number {}
interface RegExp {}
interface IArguments {}
type NewableFunction = { n1: number }
"#;
        let a = format!(
            r#"export {{}};
declare const plain: {{ a: number }};
declare const call: () => void;
declare const ctor: new () => {{}};
declare class K {{ static s: number }}
call.c1; call.f1; call.o1; ctor.o1; plain.o1;
ctor.f1; ctor.n1;
{ALIASES}"#
        );
        let options = r#""strict": true, "noLib": true, "target": "es2020", "types": []"#;
        let (codes, rejected, empty) = with_checked_a(
            &[("a.ts", a), ("globals.d.ts", globals.to_string())],
            options,
            |c, codes, types| {
                let empty = c.global_newable_function_type == c.empty_object_type;
                (
                    codes,
                    assert_lookups_match_go(c, &types, &["o1", "f1", "c1", "n1"]),
                    empty,
                )
            },
        );
        // Go N gives TS2339 for `ctor.f1` and `ctor.n1` (and TS2316 in
        // globals.d.ts).
        assert_eq!(codes, [2339, 2339]);
        assert!(empty);
        assert!(rejected > 128, "the filter rejected {rejected} names");
    }

    /// When the members of Function are set again (the outer resolution
    /// of a nested one, here with a member added to the declared table),
    /// its filter is built again from the new table. The `get_base_types`
    /// reset drops the filter of its type.
    #[test]
    fn filter_follows_members_changes() {
        let a = format!(
            r#"export {{}};
declare class K {{ static s: number }}
{ALIASES}"#
        );
        let (added_found, reset_dropped) = with_checked_a(&[("a.ts", a)], STRICT, |c, _, types| {
            build_filter(c, &types);
            let function = c.global_function_type;
            // A name that the filters reject (ids, and so bits, depend on
            // intern order).
            let any_function = c.any_function_type;
            let added = (0..)
                .map(|i| Name::from(format!("addedLater{i}")))
                .find(|name| misses(c, any_function, name))
                .unwrap();
            let declared = c.resolve_declared_members(function);
            let table = declared.members().copy(&c.heap);
            let symbol = c.new_symbol(SymbolFlags::PROPERTY, &added);
            table.set(&c.heap, &added, symbol);
            declared.set_members(table);
            let flags = function
                .object_flags()
                .without(ObjectFlags::MEMBERS_RESOLVED);
            function.set_object_flags(flags);
            c.resolve_structured_type_members(function);
            assert!(all_filters_built(c));
            assert!(!misses(c, any_function, &added));
            let added_found =
                c.get_property_of_type_ex(any_function, &added, false, false) == symbol;

            build_filter(c, &types);
            let callable = c.global_callable_function_type;
            callable.resolved_base_types().init(List::NIL);
            c.get_base_types(callable);
            let reset_dropped = c.augment_filters.of[AUGMENT_CALLABLE].is_nil()
                && c.augment_filters.all.is_none()
                && !callable
                    .object_flags()
                    .intersects(ObjectFlags::MEMBERS_RESOLVED);
            assert_lookups_match_go(c, &types, &[added.as_str()]);
            (added_found, reset_dropped)
        });
        assert!(added_found);
        assert!(reset_dropped);
    }

    /// While NewableFunction is not resolved, misses on a callable and on
    /// a plain object use the filters of the resolved types, with no union,
    /// and build nothing again. A miss on a newable makes Go's lookups,
    /// which resolve NewableFunction and so build only its filter, and the
    /// union.
    #[test]
    fn filter_of_each_type_is_built_once() {
        let a = r#"export {};
type T0 = { a: number };
type T1 = () => void;
type T2 = new () => {};
"#;
        with_checked_a(&[("a.ts", a.to_string())], STRICT, |c, _, types| {
            let (plain, callable, newable) = (types[0], types[1], types[2]);
            let newable_function = c.global_newable_function_type;
            let resolved = || {
                newable_function
                    .object_flags()
                    .intersects(ObjectFlags::MEMBERS_RESOLVED)
            };
            assert!(!resolved(), "NewableFunction is resolved too early");
            let miss = Name::from("noSuchMember0");
            for t in [callable, plain] {
                c.get_property_of_type(t, "toString");
                assert!(c.get_property_of_type_ex(t, &miss, false, false).is_nil());
            }
            let of = c.augment_filters.of;
            assert_eq!(of[AUGMENT_CALLABLE], c.global_callable_function_type);
            assert_eq!(of[AUGMENT_OBJECT], c.global_object_type);
            assert!(of[AUGMENT_NEWABLE].is_nil());
            assert!(c.augment_filters.all.is_none());
            // A new build would write the real bits over these.
            for slot in [AUGMENT_CALLABLE, AUGMENT_OBJECT] {
                c.augment_filters.bits[slot] = [!0; 4];
            }
            for i in 0..64 {
                let miss = Name::from(format!("noSuchMember{i}"));
                for t in [plain, callable] {
                    assert!(c.get_property_of_type_ex(t, &miss, false, false).is_nil());
                }
            }
            assert!(!resolved());
            assert!(
                c.get_property_of_type_ex(newable, &miss, false, false)
                    .is_nil()
            );
            assert!(
                resolved(),
                "the newable miss did not resolve NewableFunction"
            );
            assert!(all_filters_built(c));
            for slot in [AUGMENT_CALLABLE, AUGMENT_OBJECT] {
                assert_eq!(
                    c.augment_filters.bits[slot], [!0; 4],
                    "slot {slot} was built again"
                );
            }
        });
    }

    /// The union waits for all 4 types.
    /// `initialize_checker` sets Object before Function, CallableFunction
    /// and NewableFunction (Go checker.go:1364-1367). A filter of Object
    /// built between them must not make a union of Object's names alone:
    /// once Function is set, the lookups of its names would skip it.
    #[test]
    fn union_waits_for_all_4_types() {
        let a = r#"export {};
type T0 = { a: number };
type T1 = () => void;
type T2 = new () => {};
"#;
        let (early_union, skipped) =
            with_checked_a(&[("a.ts", a.to_string())], STRICT, |c, _, types| {
                build_filter(c, &types);
                let globals = c.augment_globals();
                c.fixed.global_function_type = TypeId::NIL;
                c.fixed.global_callable_function_type = TypeId::NIL;
                c.fixed.global_newable_function_type = TypeId::NIL;
                c.augment_filters = AugmentFilters::default();
                let object = globals[AUGMENT_OBJECT];
                c.build_augment_filter(object, object.known_members());
                let early_union = c.augment_filters.all.is_some();
                c.fixed.global_function_type = globals[AUGMENT_FUNCTION];
                c.fixed.global_callable_function_type = globals[AUGMENT_CALLABLE];
                c.fixed.global_newable_function_type = globals[AUGMENT_NEWABLE];
                let function = globals[AUGMENT_FUNCTION].known_members();
                let function = function.layout_members();
                let names: Vec<Name> = function.iter().map(|(name, _)| name).collect();
                let any_function = c.any_function_type;
                let skipped: Vec<String> = names
                    .iter()
                    .filter(|name| misses(c, any_function, name))
                    .map(|name| name.as_str().to_string())
                    .collect();
                assert_lookups_match_go(c, &types, &[]);
                (early_union, skipped)
            });
        assert!(!early_union, "a union of Object's names alone");
        assert_eq!(skipped, Vec::<String>::new());
    }

    /// The source of 40 names `{prefix}0` to `{prefix}39` that a module
    /// augmentation adds to `iface`, and of an assignment of `value` to a
    /// type with each name, which needs the name on the apparent type of
    /// `value`.
    fn late_members(iface: &str, prefix: &str, value: &str) -> (String, String) {
        let decls = (0..40)
            .map(|i| format!("  interface {iface} {{ {prefix}{i}: number }}\n"))
            .collect();
        let uses = (0..40)
            .map(|i| format!("const s{i}: {{ {prefix}{i}: number }} = {value};\n"))
            .collect();
        (decls, uses)
    }

    /// Checks `a.ts` of `files` with `options` and the commonjs module.
    /// Gives the codes of `a.ts`, the types that the 4 slots hold, the 4
    /// types, and whether the union is built.
    fn check_augmentation(
        files: &[(&str, String)],
        options: &str,
    ) -> (Vec<i32>, [TypeId; 4], [TypeId; 4], bool) {
        let options = format!(r#"{options}, "module": "commonjs""#);
        with_checked_a(files, &options, |c, codes, _| {
            let filters = c.augment_filters;
            (
                codes,
                filters.of,
                c.augment_globals(),
                filters.all.is_some(),
            )
        })
    }

    /// `x.ts` with an `export=` whose check resolves Object (and with
    /// `calls`, the function types), so their filters are built in the
    /// module augmentation loop of `initialize_checker`.
    fn x_ts(calls: bool) -> (&'static str, String) {
        let text = if calls {
            r#"declare function f(): void;
declare class C {}
declare const p: { a: number };
const o = { r1: f.call, r2: C.apply, r3: p.toString, r4: p.missingX };
export = o.r1;
"#
        } else {
            r#"declare const p: { a: number };
const o = { r3: p.toString };
export = o.r3;
"#
        };
        ("x.ts", text.to_string())
    }

    fn g_ts() -> (&'static str, String) {
        ("g.ts", "export = globalThis;\n".to_string())
    }

    /// The augmentation of `./x` resolves Object, then the augmentation of
    /// `./g` (`export = globalThis`) adds 3 names to the members of the
    /// merged Object in place (Go `mergeSymbol`, checker.go:1487 and
    /// :14414). The filter is built again with them.
    #[test]
    fn filter_follows_augmentation_merged_into_object() {
        let a = r#"import "./x";
import "./g";
declare global { interface Object { a1: number } }
declare module "./x" { interface Q {} }
declare module "./g" { interface Object { late1: number; late2: number; late3: number } }
declare const p2: { b: number };
const s1: { late1: number } = p2;
const s2 = p2["late2"];
const s3: { late3: number } = p2;
"#;
        let files = [("a.ts", a.to_string()), x_ts(false), g_ts()];
        let (codes, of, globals, _) = check_augmentation(&files, STRICT);
        // Go N gives only TS2671 for `./x`.
        assert_eq!(codes, [2671]);
        assert_eq!(of[AUGMENT_OBJECT], globals[AUGMENT_OBJECT]);
    }

    /// As above with 40 names, after the check of `./x` resolved all 4
    /// types, so lookups test the union.
    #[test]
    fn union_follows_augmentation_merged_into_object() {
        let (decls, uses) = late_members("Object", "zq", "p2");
        let reads: Vec<String> = (0..40).map(|i| format!("p2[\"zq{i}\"]")).collect();
        let a = format!(
            r#"import "./x";
import "./g";
declare global {{
  interface Object {{ a1: number }}
  interface Function {{ f1: number }}
}}
declare module "./x" {{ interface Q {{ q: number }} }}
declare module "./g" {{
{decls}}}
declare const p2: {{ b: number }};
export const r = [{}];
{uses}"#,
            reads.join(", ")
        );
        let files = [("a.ts", a), x_ts(true), g_ts()];
        let (codes, of, globals, all) = check_augmentation(&files, STRICT);
        // Go N gives only TS2671 for `./x` (and TS2339 in `x.ts`).
        assert_eq!(codes, [2671]);
        assert_eq!(of, globals);
        assert!(all);
    }

    /// As above when only Object is resolved, so lookups test its filter
    /// alone.
    #[test]
    fn object_filter_follows_augmentation_merged_into_object() {
        let (decls, uses) = late_members("Object", "zq", "p2");
        let a = format!(
            r#"import "./x";
import "./g";
declare global {{ interface Object {{ a1: number }} }}
declare module "./x" {{ interface Q {{ q: number }} }}
declare module "./g" {{
{decls}}}
declare const p2: {{ b: number }};
{uses}"#
        );
        let files = [("a.ts", a), x_ts(false), g_ts()];
        let (codes, of, globals, all) = check_augmentation(&files, STRICT);
        // Go N gives only TS2671 for `./x`.
        assert_eq!(codes, [2671]);
        assert_eq!(of[AUGMENT_OBJECT], globals[AUGMENT_OBJECT]);
        assert!(!all);
    }

    /// The augmentation adds 40 names to Function. With the es5 lib and
    /// `strictBindCallApply` off, the 3 function slots are all Function.
    #[test]
    fn function_filter_follows_augmentation_merged_into_function() {
        let (decls, uses) = late_members("Function", "fq", "f2");
        let a = format!(
            r#"import "./x";
import "./g";
declare global {{ interface Function {{ f1: number }} }}
declare module "./x" {{ interface Q {{ q: number }} }}
declare module "./g" {{
{decls}}}
declare function f2(): void;
{uses}"#
        );
        let (_, x) = x_ts(true);
        let x = x.replace("export =", "const t1: { fx1: number } = f;\nexport =");
        let files = [("a.ts", a), ("x.ts", x), g_ts()];
        let options = r#""strict": true, "strictBindCallApply": false, "target": "es2015", "lib": ["es5"], "types": []"#;
        let (codes, of, globals, _) = check_augmentation(&files, options);
        // Go N gives only TS2671 for `./x` (and TS2322 and TS2339 in
        // `x.ts`).
        assert_eq!(codes, [2671]);
        assert_eq!(globals[..3], [globals[AUGMENT_FUNCTION]; 3]);
        assert_eq!(of[..3], globals[..3]);
    }

    /// The augmented module is ambient: `declare module "glob" { export =
    /// globalThis; }`.
    #[test]
    fn filter_follows_augmentation_of_ambient_module() {
        let (decls, uses) = late_members("Object", "zq", "p2");
        let a = format!(
            r#"import "./x";
import "glob";
declare global {{ interface Object {{ a1: number }} }}
declare module "./x" {{ interface Q {{ q: number }} }}
declare module "glob" {{
{decls}}}
declare const p2: {{ b: number }};
{uses}"#
        );
        let ambient = r#"declare module "glob" { export = globalThis; }"#;
        let files = [("amb.d.ts", ambient.to_string()), ("a.ts", a), x_ts(false)];
        let (codes, of, globals, _) = check_augmentation(&files, STRICT);
        // Go N gives only TS2671 for `./x`.
        assert_eq!(codes, [2671]);
        assert_eq!(of[AUGMENT_OBJECT], globals[AUGMENT_OBJECT]);
    }

    /// The merge of `./x` resolves Object (its `export=` reads
    /// `p.toString`), the merge of `./g` (`export = globalThis`) adds
    /// `late1` and `late2` to the members of Object in place, and the merge
    /// of `./y` then reads them. So the filter must be built again after
    /// each merge, not once after the loop (mutant M2).
    #[test]
    fn filter_follows_each_module_augmentation_merge() {
        let a = r#"import "./x";
import "./y";
import "./g";
declare global { interface Object { a1: number } }
declare module "./x" { interface Q {} }
declare module "./g" { interface Object { late1: number; late2: number } }
declare module "./y" { interface R {} }
export {};
"#;
        let x = r#"declare const p: { a: number };
const o = { s: p.toString };
export = o.s;
"#;
        let y = r#"declare const q: { a: number };
const o = { s: q["late1"], t: q satisfies { late2: number }, u: q["missingY"] };
export = o.s;
"#;
        let files = [
            ("a.ts", a.to_string()),
            ("x.ts", x.to_string()),
            ("y.ts", y.to_string()),
            g_ts(),
        ];
        let options = format!(r#"{STRICT}, "module": "commonjs""#);
        let (a_codes, y_codes) = with_checked_a(&files, &options, |c, codes, _| {
            let y = (c.program.source_files().map(|file| file.root))
                .find(|&file| source_file_file_name(file).ends_with("/y.ts"))
                .expect("y.ts is not in the program");
            let ctx = crate::gostd::context::background();
            let y_codes: Vec<i32> = c
                .get_diagnostics_exported(&ctx, y)
                .iter()
                .map(|d| d.code)
                .collect();
            (codes, y_codes)
        });
        // Go N (tsgo-oracle-673a5f17d713): TS2671 for `./x` and `./y`, and
        // in `y.ts` only TS7053 for `missingY`.
        assert_eq!(a_codes, [2671, 2671]);
        assert_eq!(y_codes, [7053]);
    }
}

#[cfg(test)]
mod object_literal_name_tests {
    use super::augment_filter_tests::with_checked_a;
    use super::*;

    /// Duplicate names in object literals (`check_grammar_object_literal_expression`
    /// keyed by `get_effective_property_name_key`): an identifier, a string,
    /// a numeric name, a computed literal, a computed const name and a
    /// unique symbol with one text are one key, with up to 8 names inline
    /// (o11) and after the ninth name (o12).
    #[test]
    fn object_literal_duplicate_names_are_one_key() {
        let a = r#"const K = "c";
const K2 = "k8";
declare const sym: unique symbol;
const h = 1;
export const o1 = { a: 1, "a": 2 };
export const o2 = { "b": 1, ["b"]: 2 };
export const o3 = { c: 1, [K]: 2 };
export const o4 = { 1: 0, "1": 0, [1]: 0 };
export const o5 = { get d() { return 1; }, set "d"(v: number) {} };
export const o6 = { get ["e"]() { return 1; }, get e() { return 2; } };
export const o7 = { f() {}, ["f"]() {} };
export const o8 = { g: 1, get "g"() { return 1; } };
export const o9 = { [sym]: 1, [sym]: 2 };
export const o10 = { h, h };
export const o11 = { m0: 0, m1: 0, m2: 0, m3: 0, m4: 0, m5: 0, m6: 0, m7: 0, "m0": 0 };
export const o12 = { k0: 0, k1: 0, k2: 0, k3: 0, k4: 0, k5: 0, k6: 0, k7: 0, k8: 0, k9: 0, "k2": 0, [K2]: 0 };
"#;
        let files = [("a.ts", a.to_string())];
        let options = r#""strict": true, "noEmit": true, "target": "es2022", "module": "commonjs""#;
        let lines = with_checked_a(&files, options, |c, _, _| {
            let file = (c.program.source_files().map(|file| file.root))
                .find(|&file| source_file_file_name(file).ends_with("/a.ts"))
                .expect("a.ts is not in the program");
            let ctx = crate::gostd::context::background();
            let diags = crate::program::get_semantic_diagnostics_with_checker(&ctx, c, file);
            crate::program::sort_and_deduplicate_diagnostics(diags)
                .iter()
                .map(|d| {
                    let text = crate::program::format_diagnostic(d);
                    text[text.find("a.ts(").expect("a.ts diagnostic")..]
                        .trim_end()
                        .to_string()
                })
                .collect::<Vec<_>>()
        });
        // Go: `tsgo-oracle-fed0bf24149f -p tsconfig.json --pretty false` on
        // a.ts with these options.
        let go = [
            "a.ts(5,27): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(6,29): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(7,27): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(8,27): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(8,35): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(10,25): error TS2300: Duplicate identifier '[\"e\"]'.",
            "a.ts(10,52): error TS1118: An object literal cannot have multiple get/set accessors with the same name.",
            "a.ts(10,52): error TS2300: Duplicate identifier 'e'.",
            "a.ts(11,21): error TS2300: Duplicate identifier 'f'.",
            "a.ts(11,29): error TS2300: Duplicate identifier '[\"f\"]'.",
            "a.ts(12,31): error TS1119: An object literal cannot have property and accessor with the same name.",
            "a.ts(13,31): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(14,25): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(15,78): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(16,92): error TS1117: An object literal cannot have multiple properties with the same name.",
            "a.ts(16,101): error TS1117: An object literal cannot have multiple properties with the same name.",
        ];
        assert_eq!(lines, go);
    }
}
