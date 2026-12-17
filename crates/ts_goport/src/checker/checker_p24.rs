//! Port of `checker/checker.go` lines 21264-22202: mixins, union and
//! intersection properties, apparent and reduced types, type arguments and
//! defaults, named members, and the core of type instantiation.

use super::checker_p32::as_strs;
use crate::checker::costs::is_time_to_count;
use crate::checker::utilities_p1::{NO_SORT_ORDER, SymbolSortKey};
use crate::prelude::*;
use goport_cell::once::OnceLock;
use goport_cell::small::SmallVec;

/// `GOPORT_FAST_NEVER_ORDER=1`, read once per process: the faster name order of
/// `some_property_reduces_to_never` (`some_property_reduces_to_never_fast`).
/// `Checker::new` stores it in `Checker::fast_never_order`. Off by default and
/// in fast mode (`crate::fast_mode`), so the output equals Go.
// PORT: not in Go. An environment variable, not a tsconfig option: the
// tsconfig is shared with Go, which reports an unknown option (TS5023), and
// the option table is output too (`--showConfig`, `--help --all`, the build
// info options, the API `parseCommandLine` result). The switch changes how
// much work the checker does, for every checker of the process (tsc, the LSP
// and the API server). That can also change the output near the TS2589 limit
// (5,000,000 instantiations in one statement or expression,
// `instantiate_type_with_alias`): with fewer instantiations, a TS2589 that Go
// reports can go away, and the types after it can change.
pub fn fast_never_order_from_env() -> bool {
    crate::read_once!(
        bool,
        crate::switch::var("GOPORT_FAST_NEVER_ORDER").as_deref() == Some("1")
    )
}

/// Go `temporaryPropertyCounts` (utilities.go:936): the declaration count of
/// each property name of an intersection in first-seen order, keyed by the
/// name id (`some_property_reduces_to_never`). The free maps are in the
/// `Checker` field `free_property_counts`.
pub(crate) type TemporaryPropertyCounts = FxIndexMap<u32, i32>;

/// Reusable buffers of `get_named_members` (the `Checker` field
/// `named_members_scratch`), so a call allocates only its result.
#[derive(Default)]
pub(crate) struct NamedMembersScratch {
    /// The named members, the input of `sort_named_members`.
    pub(crate) symbols: Vec<SymbolId>,
    /// Its result. Contained members come first when the container is a
    /// class or interface.
    pub(crate) keys: Vec<SymbolSortKey>,
    /// Sort keys of the members that are not contained.
    other_keys: Vec<SymbolSortKey>,
    /// Ranges of the container's declarations, read once per call.
    container_ranges: Vec<TextRange>,
}

impl Checker {
    // Go: checker/checker.go:21806 findMixins
    pub fn find_mixins(&mut self, types: &[TypeId]) -> (Vec<bool>, i32) {
        let mut mixin_flags: Vec<bool> = Vec::with_capacity(types.len());
        for &t in types {
            mixin_flags.push(self.is_mixin_constructor_type(t));
        }
        let mut constructor_type_count: i32 = 0;
        let mut mixin_count: i32 = 0;
        let mut first_mixin_index: i32 = -1;
        for (i, &t) in types.iter().enumerate() {
            if !self
                .get_signatures_of_type(t, SignatureKind::CONSTRUCT)
                .is_empty()
            {
                constructor_type_count += 1;
            }
            if mixin_flags[i] {
                if first_mixin_index < 0 {
                    first_mixin_index = i as i32;
                }
                mixin_count += 1;
            }
        }
        if constructor_type_count > 0 && constructor_type_count == mixin_count {
            mixin_flags[first_mixin_index as usize] = false;
            mixin_count -= 1;
        }
        (mixin_flags, mixin_count)
    }

    // Go: checker/checker.go:21828 includeMixinType
    pub fn include_mixin_type(
        &mut self,
        t: TypeId,
        types: &[TypeId],
        mixin_flags: &[bool],
        index: i32,
    ) -> TypeId {
        let mut mixed_types: Vec<TypeId> = Vec::new();
        for i in 0..types.len() {
            if i as i32 == index {
                mixed_types.push(t);
            } else if mixin_flags[i] {
                let sig = self.get_signatures_of_type(types[i], SignatureKind::CONSTRUCT)[0];
                let ret = self.get_return_type_of_signature(sig);
                mixed_types.push(ret);
            }
        }
        self.get_intersection_type(&mixed_types)
    }

    /**
     * If the given type is an object type and that type has a property by the given name,
     * return the symbol for that property. Otherwise return undefined.
     */
    // Go: checker/checker.go:21844 getPropertyOfObjectType
    // PORT: `name` is a `&str` or a `Name` (`TableKey`).
    pub fn get_property_of_object_type<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
    ) -> SymbolId {
        self.get_property_of_object_type_key(t, name.into())
    }

    /// `get_property_of_object_type` by `TableKey`. A `Name` key compares
    /// ids and hashes no text.
    pub fn get_property_of_object_type_key(&mut self, t: TypeId, name: TableKey<'_>) -> SymbolId {
        if t.flags().intersects(TypeFlags::OBJECT) {
            let resolved = self.resolve_structured_type_members(t);
            let symbol = self.get_member(resolved, name);
            if symbol.is_some() && self.symbol_is_value(symbol) {
                return symbol;
            }
        }
        // The global object type is nil while the checker is made, and an
        // error for an alias can look for a property by then.
        if t.is_nil() {
            crate::core::go_nil_dereference_at(0x0);
        }
        SymbolId::NIL
    }

    /// `get_property_of_object_type` as declared (`Properties::declared`).
    pub fn get_declared_property_of_object_type(&mut self, t: TypeId, name: Name) -> SymbolId {
        if t.flags().intersects(TypeFlags::OBJECT) {
            let resolved = self.resolve_structured_type_members(t);
            let symbol = resolved.layout_members().get(name);
            if symbol.is_some() && self.symbol_is_value(symbol) {
                return symbol;
            }
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:21855 getPropertyOfUnionOrIntersectionType
    // PORT: `name` is a `&str` or a `Name` (`TableKey`).
    pub fn get_property_of_union_or_intersection_type<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
        skip_object_function_property_augment: bool,
    ) -> SymbolId {
        self.get_property_of_union_or_intersection_type_key(
            t,
            name.into(),
            skip_object_function_property_augment,
        )
    }

    /// `get_property_of_union_or_intersection_type` by `TableKey`.
    pub fn get_property_of_union_or_intersection_type_key(
        &mut self,
        t: TypeId,
        name: TableKey<'_>,
        skip_object_function_property_augment: bool,
    ) -> SymbolId {
        let prop = self.get_union_or_intersection_property_key(
            t,
            name,
            skip_object_function_property_augment,
        );
        // We need to filter out partial properties in union types
        if prop.is_some() && prop.check_flags().intersects(CheckFlags::READ_PARTIAL) {
            return SymbolId::NIL;
        }
        prop
    }

    // Return the symbol for a given property in a union or intersection type, or undefined if the property
    // does not exist in any constituent type. Note that the returned property may only be present in some
    // constituents, in which case the isPartial flag is set when the containing type is union type. We need
    // these partial properties when identifying discriminant properties, but otherwise they are filtered out
    // and do not appear to be present in the union type.
    // Go: checker/checker.go:21869 getUnionOrIntersectionProperty
    // PORT: `name` is a `&str` or a `Name` (`TableKey`).
    pub fn get_union_or_intersection_property<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
        skip_object_function_property_augment: bool,
    ) -> SymbolId {
        self.get_union_or_intersection_property_key(
            t,
            name.into(),
            skip_object_function_property_augment,
        )
    }

    /// `get_union_or_intersection_property` by `TableKey`. The cache and the
    /// constituent lookups use the key; the stores use one `Name` (the key's
    /// own, or the text interned once).
    pub fn get_union_or_intersection_property_key(
        &mut self,
        t: TypeId,
        name: TableKey<'_>,
        skip_object_function_property_augment: bool,
    ) -> SymbolId {
        let u = t.as_union_or_intersection_type();
        let not_augmented = u.property_cache_without_function_property_augment();
        // One search of a text key is enough: nothing runs between the reads.
        let key = name.name();
        let find = |table: SymbolTable| key.map_or(SymbolId::NIL, |key| table.get(key));
        if skip_object_function_property_augment {
            let prop = find(not_augmented);
            if prop.is_some() {
                return prop;
            }
        } else {
            let prop = find(u.property_cache());
            if prop.is_some() {
                return prop;
            }
            // Complete non-augmented properties are also valid for augmented
            // lookup. Share the entry instead of retaining it in both tables
            // (ts#64789; Go at the pin fills both).
            let prop = find(not_augmented);
            if prop.is_some() && !prop.check_flags().intersects(CheckFlags::PARTIAL) {
                return prop;
            }
        }
        // The same caches in a store: they are not in the union. A text that
        // is no `Name` yet has no value there.
        let slot = |name, without_augment| UnionProperty {
            t,
            name,
            without_augment,
        };
        if let Some(key) = key.filter(|_| self.has_frames()) {
            let mut prop = self.get(slot(key, skip_object_function_property_augment));
            if prop.is_nil() && !skip_object_function_property_augment {
                prop = self.get(slot(key, true));
                if prop.check_flags().intersects(CheckFlags::PARTIAL) {
                    prop = SymbolId::NIL;
                }
            }
            if prop.is_some() {
                return prop;
            }
        }
        let slots = not_augmented.slots();
        let frame = if self.has_frames() {
            self.begin_fact(slot(
                key.unwrap_or_else(|| Name::from(name)),
                skip_object_function_property_augment,
            ))
        } else {
            self.begin()
        };
        let prop = self.create_union_or_intersection_property(
            t,
            name,
            skip_object_function_property_augment,
        );
        if prop.is_nil() {
            self.end(frame);
            return prop;
        }
        let name = Name::from(name);
        if skip_object_function_property_augment
            && (self.has_frames() || self.property_cache_table(t, true).slots() != slots)
        {
            // Go at the pin keeps the property of a nested lookup of the
            // same name for augmented lookups, also when `prop` replaces
            // it here.
            let nested = self.get(slot(name, true));
            if nested.is_some()
                && nested != prop
                && !nested.check_flags().intersects(CheckFlags::PARTIAL)
                && self.get(slot(name, false)).is_nil()
            {
                let _ = self.set(slot(name, false), nested);
            }
        }
        self.finish(
            frame,
            slot(name, skip_object_function_property_augment),
            prop,
        )
    }

    /// Go `ast.GetSymbolTable(&t.AsUnionOrIntersectionType().propertyCache)`,
    /// or of `propertyCacheWithoutFunctionPropertyAugment` when
    /// `without_augment`: the table, made when it is nil. Not in a store
    /// (`UnionProperty`).
    pub(super) fn property_cache_table(&self, t: TypeId, without_augment: bool) -> SymbolTable {
        let u = t.as_union_or_intersection_type();
        let table = if without_augment {
            u.property_cache_without_function_property_augment()
        } else {
            u.property_cache()
        };
        if table.is_some() {
            return table;
        }
        let table = SymbolTable::new(&self.heap);
        if without_augment {
            u.set_property_cache_without_function_property_augment(table);
        } else {
            u.set_property_cache(table);
        }
        table
    }

    // Go: checker/checker.go:21893 createUnionOrIntersectionProperty
    // PORT: `name` is a `TableKey`, so a `Name` key looks up each constituent
    // by id and names the new symbol without an intern.
    pub fn create_union_or_intersection_property(
        &mut self,
        containing_type: TypeId,
        name: TableKey<'_>,
        skip_object_function_property_augment: bool,
    ) -> SymbolId {
        let mut prop_flags = SymbolFlags::NONE;
        let mut single_prop = SymbolId::NIL;
        // PORT: Go `orderedSet[*ast.Symbol]` is a list here, kept free of
        // duplicates by `ordered_symbol_set_add`. Most sets hold a few symbols.
        // PERF: `prop_set`, `index_types` and `prop_types` are short, so they
        // live on the stack up to their inline size.
        let mut prop_set: SmallVec<[SymbolId; 8]> = SmallVec::new();
        let mut prop_set_index: FxHashSet<SymbolId> = FxHashSet::default();
        // Each property found, one time when neighbors have the same, and
        // whether it is read-only when that is known.
        let mut found: SmallVec<[(SymbolId, Option<bool>); 8]> = SmallVec::new();
        let mut index_types: SmallVec<[TypeId; 4]> = SmallVec::new();
        let is_union = containing_type.flags().intersects(TypeFlags::UNION);
        // Flags we want to propagate to the result if they exist in all source symbols
        let mut check_flags = CheckFlags::NONE;
        let mut optional_flag = SymbolFlags::NONE;
        if !is_union {
            check_flags = CheckFlags::READONLY;
            optional_flag = SymbolFlags::OPTIONAL;
        }
        let mut synthetic_flag = CheckFlags::SYNTHETIC_METHOD;
        let mut merged_instantiations = false;
        // PERF: Go `getApplicableIndexInfoForName(t, name)` tests
        // `isLateBoundName(name)` and makes or finds the string literal type
        // of `name` for each constituent that lacks the property. Here the
        // first such constituent does it, and later constituents use the type.
        let mut name_literal_type = TypeId::NIL;
        let key = name.name();
        for current in containing_type.types() {
            // PERF: most constituents of a large intersection do not have the
            // name (`packages/core/src/setup.ts` of xstate: 78% of 5.6 M).
            if !is_union && self.lacks_property(current, key, skip_object_function_property_augment)
            {
                continue;
            }
            let t = self.get_apparent_type(current);
            if !self.is_error_type(t) && !t.flags().intersects(TypeFlags::NEVER) {
                let prop = self.get_property_of_type_ex(
                    t,
                    name,
                    skip_object_function_property_augment,
                    false,
                );
                if prop.is_some() {
                    let prop_symbol_flags = prop.flags();
                    if single_prop.is_nil() {
                        single_prop = prop;
                        let accessor = prop_symbol_flags & SymbolFlags::ACCESSOR;
                        prop_flags = if accessor != SymbolFlags::NONE {
                            accessor
                        } else {
                            SymbolFlags::PROPERTY
                        };
                    } else if prop != single_prop {
                        let is_instantiation =
                            self.get_target_symbol(prop) == self.get_target_symbol(single_prop);
                        // If the symbols are instances of one another with identical types - consider the symbols
                        // equivalent and just use the first one, which thus allows us to avoid eliding private
                        // members when intersecting a (this-)instantiations of a class with its raw base or another instance
                        if is_instantiation
                            && self.compare_properties(
                                single_prop,
                                prop,
                                &mut |_c: &mut Checker, s: TypeId, t: TypeId| {
                                    compare_types_equal(s, t)
                                },
                            ) == Ternary::TRUE
                        {
                            // If we merged instantiations of a generic type, we replicate the symbol parent resetting behavior we used
                            // to do when we recorded multiple distinct symbols so that we still get, eg, `Array<T>.length` printed
                            // back and not `Array<string>.length` when we're looking at a `.length` access on a `string[] | number[]`
                            let single_parent = single_prop.parent();
                            merged_instantiations = single_parent.is_some()
                                && !self
                                    .get_local_type_parameters_of_class_or_interface_or_type_alias(
                                        single_parent,
                                    )
                                    .is_empty();
                        } else {
                            if prop_set.is_empty() {
                                ordered_symbol_set_add(
                                    &mut prop_set,
                                    &mut prop_set_index,
                                    single_prop,
                                );
                            }
                            ordered_symbol_set_add(&mut prop_set, &mut prop_set_index, prop);
                        }
                        // classes created by mixins are represented as intersections
                        // and overriding a property in a derived class redefines it completely at runtime
                        // so a get accessor can't be merged with a set accessor in a base class,
                        // for that reason the accessor flags are only used when they are the same in all constituents
                        if prop_flags.intersects(SymbolFlags::ACCESSOR)
                            && (prop_symbol_flags & SymbolFlags::ACCESSOR)
                                != (prop_flags & SymbolFlags::ACCESSOR)
                        {
                            prop_flags =
                                prop_flags.without(SymbolFlags::ACCESSOR) | SymbolFlags::PROPERTY;
                        }
                    }
                    if self.is_declared_by_call(prop) {
                        found.push((prop, Some(self.is_readonly_symbol(prop))));
                    } else if found.last() != Some(&(prop, None)) {
                        found.push((prop, None));
                    }
                } else if is_union {
                    let mut index_info = IndexInfoId::NIL;
                    if name_literal_type.is_some() || !is_late_bound_name(name.text()) {
                        if name_literal_type.is_nil() {
                            name_literal_type = self.get_literal_type_of_name(name);
                        }
                        index_info = self.get_applicable_index_info(t, name_literal_type);
                    }
                    if index_info.is_some() {
                        prop_flags =
                            prop_flags.without(SymbolFlags::ACCESSOR) | SymbolFlags::PROPERTY;
                        let readonly = if index_info.is_readonly() {
                            CheckFlags::READONLY
                        } else {
                            CheckFlags::NONE
                        };
                        check_flags |= CheckFlags::WRITE_PARTIAL | readonly;
                        if self.is_tuple_type(t) {
                            let mut index_type = self.get_rest_type_of_tuple_type(t);
                            if index_type.is_nil() {
                                index_type = self.undefined_type;
                            }
                            index_types.push(index_type);
                        } else {
                            index_types.push(index_info.value_type());
                        }
                    } else if self.is_object_literal_type(t)
                        && !t.object_flags().intersects(ObjectFlags::CONTAINS_SPREAD)
                    {
                        check_flags |= CheckFlags::WRITE_PARTIAL;
                        index_types.push(self.undefined_type);
                    } else {
                        check_flags |= CheckFlags::READ_PARTIAL;
                    }
                }
            }
        }
        if single_prop.is_nil() {
            // No property was found
            return SymbolId::NIL;
        }
        if prop_set.is_empty()
            && !check_flags.intersects(CheckFlags::READ_PARTIAL)
            && index_types.is_empty()
        {
            if !merged_instantiations {
                return single_prop;
            }
            // No symbol from a union/intersection should have a `.parent` set (since unions/intersections don't act as symbol parents)
            // Unless that parent is "reconstituted" from the "first value declaration" on the symbol (which is likely different than its instantiated parent!)
            // They also have a `.containingType` set, which affects some services endpoints behavior, like `getRootSymbol`
            let mut single_prop_type = TypeId::NIL;
            let mut single_prop_mapper = MapperId::NIL;
            if single_prop.flags().intersects(SymbolFlags::TRANSIENT) {
                let links = self.value_symbol_links(single_prop);
                single_prop_type = self.get(links.resolved_type());
                single_prop_mapper = links.mapper();
            }
            let clone = self.create_symbol_with_type(single_prop, single_prop_type);
            let value_declaration = single_prop.value_declaration();
            if value_declaration.is_some() {
                let parent = value_declaration.symbol().parent();
                clone.set_parent(parent);
            }
            // PORT: Go reads the links of `clone` before it gets the write
            // type of `single_prop` (checker.go:22041-22044). The order is
            // the same in effect: `create_symbol_with_type` gave `clone` its
            // id (Go's does too, checker.go:22170), so that read gives no
            // id, and the write type does not read `clone`. Go's order needs
            // a second read of the links here, which cost zod 0.012% more
            // --singleThreaded instructions.
            let write_type = self.get_write_type_of_symbol(single_prop);
            let links = self.value_symbol_links(clone);
            links.set_containing_type(&self.heap, containing_type);
            links.set_mapper(single_prop_mapper);
            links.new_write_type(&self.heap).init(write_type);
            return clone;
        }
        // PORT: Go reads the flags of each property in the loop above, and
        // makes the private test below before the return of a single property.
        // In a union that property is in all constituents, so the test is false.
        // PERF: most names have a single property, which needs no flags.
        for &(prop, is_readonly) in &found {
            let modifiers = self.get_declaration_modifier_flags_from_symbol(prop);
            let write_modifiers =
                self.get_declaration_modifier_flags_from_symbol_ex(prop, true /*isWrite*/);
            let prop_symbol_flags = prop.flags();
            if prop_symbol_flags.intersects(SymbolFlags::CLASS_MEMBER) {
                if is_union {
                    optional_flag |= prop_symbol_flags & SymbolFlags::OPTIONAL;
                } else {
                    optional_flag = optional_flag & prop_symbol_flags;
                }
            }
            let is_readonly = is_readonly.unwrap_or_else(|| self.is_readonly_symbol(prop));
            if is_union && is_readonly {
                check_flags |= CheckFlags::READONLY;
            } else if !is_union && !is_readonly {
                check_flags = check_flags.without(CheckFlags::READONLY);
            }
            if modifiers.intersects(ModifierFlags::PROTECTED)
                && !modifiers.intersects(ModifierFlags::PUBLIC)
            {
                check_flags |= CheckFlags::CONTAINS_PROTECTED;
            } else if modifiers.intersects(ModifierFlags::PRIVATE)
                && !modifiers.intersects(ModifierFlags::PUBLIC)
            {
                check_flags |= CheckFlags::CONTAINS_PRIVATE;
            } else {
                check_flags |= CheckFlags::CONTAINS_PUBLIC;
            }
            if write_modifiers.intersects(ModifierFlags::PROTECTED)
                && !write_modifiers.intersects(ModifierFlags::PUBLIC)
            {
                check_flags |= CheckFlags::CONTAINS_WRITE_PROTECTED;
            } else if write_modifiers.intersects(ModifierFlags::PRIVATE)
                && !write_modifiers.intersects(ModifierFlags::PUBLIC)
            {
                check_flags |= CheckFlags::CONTAINS_WRITE_PRIVATE;
            } else {
                check_flags |= CheckFlags::CONTAINS_WRITE_PUBLIC;
            }
            if modifiers.intersects(ModifierFlags::STATIC) {
                check_flags |= CheckFlags::CONTAINS_STATIC;
            }
            if !self.is_prototype_property(prop) {
                synthetic_flag = CheckFlags::SYNTHETIC_PROPERTY;
            }
        }
        if is_union
            && (!prop_set.is_empty() || check_flags.intersects(CheckFlags::PARTIAL))
            && check_flags.intersects(
                CheckFlags::CONTAINS_PRIVATE
                    | CheckFlags::CONTAINS_PROTECTED
                    | CheckFlags::CONTAINS_WRITE_PRIVATE
                    | CheckFlags::CONTAINS_WRITE_PROTECTED,
            )
            && !(!prop_set.is_empty() && self.has_common_declaration(&prop_set))
        {
            // A property in a union has a private or protected declaration in one constituent, but is missing
            // or has a different declaration in another constituent. If the private or protected declaration is
            // for reading, we don't create a property.
            if check_flags.intersects(CheckFlags::CONTAINS_PRIVATE | CheckFlags::CONTAINS_PROTECTED)
            {
                return SymbolId::NIL;
            }
            // Otherwise, if the private or protected declaration is for writing, reduce accessibility to that of
            // the most restricted constituent.
            if check_flags.intersects(CheckFlags::CONTAINS_WRITE_PRIVATE) {
                check_flags = check_flags.without(
                    CheckFlags::CONTAINS_WRITE_PUBLIC | CheckFlags::CONTAINS_WRITE_PROTECTED,
                );
            } else if check_flags.intersects(CheckFlags::CONTAINS_WRITE_PROTECTED) {
                check_flags = check_flags.without(CheckFlags::CONTAINS_WRITE_PUBLIC);
            }
        }
        if prop_set.is_empty() {
            prop_set.push(single_prop);
        }
        let declaration_count = prop_set.iter().map(|&prop| prop.declarations().len()).sum();
        // PERF: the declarations are collected on the stack, then copied into
        // the list of the symbol.
        let mut declarations: SmallVec<[Node; 4]> = SmallVec::with_capacity(declaration_count);
        // PERF: Go `core.AppendIfUnique` scans the list for each declaration,
        // which is quadratic in a long list (blueprint: 43k calls with 181
        // declarations, 178 of them distinct; the scans were about half of
        // its check). A long list keeps a set of its nodes beside it
        // (`DeclarationSet`); the list and its order stay Go's.
        let mut declaration_set = DeclarationSet::default();
        let mut first_type = TypeId::NIL;
        let mut name_type = TypeId::NIL;
        let mut prop_types: SmallVec<[TypeId; 4]> =
            SmallVec::with_capacity(prop_set.len() + index_types.len());
        // PORT: Go nil slice `writeTypes` is `None`.
        let mut write_types: Option<Vec<TypeId>> = None;
        let mut first_value_declaration = Node::NIL;
        let mut has_non_uniform_value_declaration = false;
        for &prop in &prop_set {
            let prop_value_declaration = prop.value_declaration();
            if first_value_declaration.is_nil() {
                first_value_declaration = prop_value_declaration;
            } else if prop_value_declaration.is_some()
                && prop_value_declaration != first_value_declaration
            {
                has_non_uniform_value_declaration = true;
            }
            for declaration in prop.declarations() {
                // Go: core.AppendIfUnique
                declaration_set.add(&mut declarations, declaration, declaration_count);
            }
            let t = self.get_type_of_symbol(prop);
            if first_type.is_nil() {
                first_type = t;
                name_type = self.value_symbol_links(prop).name_type();
            }
            let write_type = self.get_write_type_of_symbol(prop);
            if write_types.is_some() || write_type != t {
                if write_types.is_none() {
                    write_types = Some(prop_types.to_vec());
                }
                write_types.as_mut().unwrap().push(write_type);
            }
            if t != first_type {
                check_flags |= CheckFlags::HAS_NON_UNIFORM_TYPE;
            }
            if self.is_literal_type(t) || self.is_pattern_literal_type(t) {
                check_flags |= CheckFlags::HAS_LITERAL_TYPE;
            }
            if t.flags().intersects(TypeFlags::NEVER) && t != self.unique_literal_type {
                check_flags |= CheckFlags::HAS_NEVER_TYPE;
            }
            prop_types.push(t);
        }
        prop_types.extend(index_types.iter().copied());
        let result = self.new_symbol_ex(
            prop_flags | optional_flag,
            Name::from(name),
            check_flags | synthetic_flag,
        );
        result.set_declarations(self.list(&declarations));
        if !has_non_uniform_value_declaration && first_value_declaration.is_some() {
            result.set_value_declaration(&self.heap, first_value_declaration);
            // Inherit information about parent type.
            let parent = first_value_declaration.symbol().parent();
            result.set_parent(parent);
        }
        let links = self.new_value_symbol_links(result);
        links.set_containing_type(&self.heap, containing_type);
        links.set_name_type(&self.heap, name_type);
        if prop_types.len() > 2 {
            // When `propTypes` has the potential to explode in size when normalized, defer normalization until absolutely needed
            result.set_check_flags(result.check_flags() | CheckFlags::DEFERRED_TYPE);
            let deferred = self.deferred_symbol_links(result);
            deferred.set_parent(containing_type);
            deferred.set_constituents(self.list(&prop_types));
            deferred.set_write_constituents(self.list(&write_types.unwrap_or_default()));
            return result;
        }
        let resolved_type = if is_union {
            self.get_union_type(&prop_types)
        } else {
            self.get_intersection_type(&prop_types)
        };
        links.resolved_type().init(resolved_type);
        if let Some(write_types) = write_types {
            let write_type = if is_union {
                self.get_union_type(&write_types)
            } else {
                self.get_intersection_type(&write_types)
            };
            links.new_write_type(&self.heap).init(write_type);
        }
        result
    }

    // Go: checker/checker.go:22124 getTargetSymbol
    pub fn get_target_symbol(&mut self, s: SymbolId) -> SymbolId {
        // if symbol is instantiated its flags are not copied from the 'target'
        // so we'll need to get back original 'target' symbol to work with correct set of flags
        if s.is_some() && s.check_flags().intersects(CheckFlags::INSTANTIATED) {
            return self.value_symbol_links(s).target();
        }
        s
    }

    /// True when `is_readonly_symbol(prop)` has an effect: it checks the
    /// `Object.defineProperty` call in a JS file that declares `prop`.
    pub fn is_declared_by_call(&self, prop: SymbolId) -> bool {
        self.has_js_files && prop.declarations().iter().any(|&d| is_call_expression(d))
    }

    /**
     * Return whether this symbol is a member of a prototype somewhere
     * Note that this is not tracked well within the compiler, so the answer may be incorrect.
     */
    // Go: checker/checker.go:22137 isPrototypeProperty
    pub fn is_prototype_property(&self, symbol: SymbolId) -> bool {
        symbol.flags().intersects(SymbolFlags::METHOD)
            || symbol
                .check_flags()
                .intersects(CheckFlags::SYNTHETIC_METHOD)
    }

    // Go: checker/checker.go:22141 hasCommonDeclaration
    pub fn has_common_declaration(&self, symbols: &[SymbolId]) -> bool {
        // PORT: Go `collections.Set[*ast.Node]`; only its size is observed, so
        // iteration order does not matter.
        let mut common_declarations: FxHashSet<Node> = FxHashSet::default();
        for &symbol in symbols {
            let decls = symbol.declarations();
            if decls.is_empty() {
                return false;
            }
            if common_declarations.is_empty() {
                common_declarations.extend(decls);
                continue;
            }
            common_declarations.retain(|d| decls.contains(d));
            if common_declarations.is_empty() {
                return false;
            }
        }
        !common_declarations.is_empty()
    }

    // Go: checker/checker.go:22165 createSymbolWithType
    pub fn create_symbol_with_type(&mut self, source: SymbolId, t: TypeId) -> SymbolId {
        let symbol = self.new_symbol_ex(
            source.flags(),
            source.name(),
            source.check_flags() & CheckFlags::READONLY,
        );
        symbol.set_declarations(source.declarations());
        symbol.set_parent(source.parent());
        symbol.set_value_declaration(&self.heap, source.value_declaration());
        // Go reads the links of `symbol` before those of `source`.
        let links = self.new_value_symbol_links(symbol);
        links.resolved_type().init(t);
        links.set_target(source);
        let source_name_type = self.value_symbol_links(source).name_type();
        links.set_name_type(&self.heap, source_name_type);
        symbol
    }

    // Go: checker/checker.go:22177 isMappedTypeGenericIndexedAccess
    pub fn is_mapped_type_generic_indexed_access(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::INDEXED_ACCESS) {
            let object_type = t.as_indexed_access_type().object_type();
            let index_type = t.as_indexed_access_type().index_type();
            return object_type.object_flags().intersects(ObjectFlags::MAPPED)
                && !self.is_generic_mapped_type(object_type)
                && self.is_generic_index_type(index_type)
                && !self
                    .get_mapped_type_modifiers(object_type)
                    .intersects(MappedTypeModifiers::EXCLUDE_OPTIONAL)
                && object_type
                    .as_mapped_type()
                    .declaration()
                    .name_type()
                    .is_nil();
        }
        false
    }

    /**
     * For a type parameter, return the base constraint of the type parameter. For the string, number,
     * boolean, and symbol primitive types, return the corresponding object types. Otherwise return the
     * type itself.
     */
    // Go: checker/checker.go:22191 getApparentType
    // PERF (ts#65043): an object type that is not mapped is its own apparent
    // type. This test answers most calls without a call.
    #[inline]
    pub fn get_apparent_type(&mut self, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::OBJECT)
            && !t.object_flags().intersects(ObjectFlags::MAPPED)
        {
            return t;
        }
        self.get_apparent_type_worker(t)
    }

    /// `get_apparent_type` where Go reads the answer at `offset` next (`TypeId::go_read`): only the
    /// slow path gives a global type, which can be nil.
    #[inline]
    #[track_caller]
    pub fn get_apparent_type_read(&mut self, t: TypeId, offset: u64) -> TypeId {
        if t.flags().intersects(TypeFlags::OBJECT)
            && !t.object_flags().intersects(ObjectFlags::MAPPED)
        {
            return t;
        }
        self.get_apparent_type_worker(t).go_read(offset)
    }

    #[inline(never)]
    fn get_apparent_type_worker(&mut self, mut t: TypeId) -> TypeId {
        let original_type = t;
        if t.flags().intersects(TypeFlags::INSTANTIABLE) {
            t = self.get_base_constraint_of_type(t);
            if t.is_nil() {
                t = self.unknown_type;
            }
        }
        let flags = t.flags();
        let object_flags = t.object_flags();
        if object_flags.intersects(ObjectFlags::MAPPED) {
            // PERF: the cached apparent type of a mapped type returns here,
            // without the call that would read it.
            if let Some(cached) = t.as_mapped_type().resolved_apparent_type().ready() {
                return cached;
            }
            return self.get_apparent_type_of_mapped_type(t);
        } else if object_flags.intersects(ObjectFlags::REFERENCE) && t != original_type {
            return self.get_type_with_this_argument(
                t,
                original_type,
                false, /*needsApparentType*/
            );
        } else if flags.intersects(TypeFlags::OBJECT) {
            // PERF: the most frequent type, and no test below is true for it.
            return t;
        } else if flags.intersects(TypeFlags::INTERSECTION) {
            return self.get_apparent_type_of_intersection_type(t, original_type);
        } else if flags.intersects(TypeFlags::STRING_LIKE) {
            return self.global_string_type;
        } else if flags.intersects(TypeFlags::NUMBER_LIKE) {
            return self.global_number_type;
        } else if flags.intersects(TypeFlags::BIG_INT_LIKE) {
            return self.get_global_big_int_type();
        } else if flags.intersects(TypeFlags::BOOLEAN_LIKE) {
            return self.global_boolean_type;
        } else if flags.intersects(TypeFlags::ES_SYMBOL_LIKE) {
            return self.get_global_es_symbol_type();
        } else if flags.intersects(TypeFlags::NON_PRIMITIVE) {
            return self.empty_object_type;
        } else if flags.intersects(TypeFlags::INDEX) {
            return self.string_number_symbol_type;
        } else if flags.intersects(TypeFlags::UNKNOWN) && !self.strict_null_checks {
            return self.empty_object_type;
        }
        t
    }

    // Go: checker/checker.go:22226 getApparentTypeOfMappedType
    pub fn get_apparent_type_of_mapped_type(&mut self, t: TypeId) -> TypeId {
        let slot = t.as_mapped_type().resolved_apparent_type();
        let mut resolved = self.get(slot);
        if resolved.is_nil() {
            let frame = self.begin_fact(slot);
            resolved = self.get_resolved_apparent_type_of_mapped_type(t);
            resolved = self.finish(frame, slot, resolved);
        }
        resolved
    }

    // Go: checker/checker.go:22234 getResolvedApparentTypeOfMappedType
    pub fn get_resolved_apparent_type_of_mapped_type(&mut self, t: TypeId) -> TypeId {
        let mapped_target = t.as_mapped_type().target();
        let target = if mapped_target.is_some() {
            mapped_target
        } else {
            t
        };
        let type_variable = self.get_homomorphic_type_variable(target);
        if type_variable.is_some() && target.as_mapped_type().declaration().name_type().is_nil() {
            // We have a homomorphic mapped type or an instantiation of a homomorphic mapped type, i.e. a type
            // of the form { [P in keyof T]: X }. Obtain the modifiers type (the T of the keyof T), and if it is
            // another generic mapped type, recursively obtain its apparent type. Otherwise, obtain its base
            // constraint. Then, if every constituent of the base constraint is an array or tuple type, apply
            // this mapped type to the base constraint. It is safe to recurse when the modifiers type is a
            // mapped type because we protect again circular constraints in getTypeFromMappedTypeNode.
            let modifiers_type = self.get_modifiers_type_from_mapped_type(t);
            let base_constraint = if self.is_generic_mapped_type(modifiers_type) {
                self.get_apparent_type_of_mapped_type(modifiers_type)
            } else {
                self.get_base_constraint_of_type(modifiers_type)
            };
            if base_constraint.is_some()
                && self.every_type(base_constraint, &mut |c: &mut Checker, t: TypeId| {
                    c.is_array_or_tuple_type(t) || c.is_array_or_tuple_or_intersection(t)
                })
            {
                let mapper = t.as_mapped_type().mapper();
                let m = self.prepend_type_mapping(type_variable, base_constraint, mapper);
                return self.instantiate_type(target, m);
            }
        }
        t
    }

    // Go: checker/checker.go:22258 getApparentTypeOfIntersectionType
    pub fn get_apparent_type_of_intersection_type(
        &mut self,
        t: TypeId,
        this_argument: TypeId,
    ) -> TypeId {
        if t == this_argument {
            let slot = t.as_intersection_type().resolved_apparent_type();
            let mut resolved = self.get(slot);
            if resolved.is_nil() {
                let frame = self.begin_fact(slot);
                resolved = self.get_type_with_this_argument(
                    t,
                    this_argument,
                    true, /*needApparentType*/
                );
                resolved = self.finish(frame, slot, resolved);
            }
            return resolved;
        }
        let slot = CachedType(CachedTypeKey {
            kind: CachedTypeKind::APPARENT_TYPE,
            type_id: this_argument,
        });
        let mut result = self.get(slot);
        if result.is_nil() {
            let frame = self.begin_fact(slot);
            if self.has_frames() {
                // The key does not have `t`, so the computation itself must
                // read it.
                self.get_base_constraint_of_type(this_argument);
            }
            result =
                self.get_type_with_this_argument(t, this_argument, true /*needApparentType*/);
            result = self.finish(frame, slot, result);
        }
        result
    }

    /**
     * Return the reduced form of the given type. For a union type, it is a union of the normalized constituent types.
     * For an intersection of types containing one or more mututally exclusive discriminant properties, it is 'never'.
     * For all other types, it is simply the type itself. Discriminant properties are considered mutually exclusive when
     * no constituent property has type 'never', but the intersection of the constituent property types is 'never'.
     */
    // Go: checker/checker.go:22281 getReducedType
    // PORT: split in two. This part has the answers that need no work and no
    // frame. The slow part repeats the same tests.
    #[inline]
    pub fn get_reduced_type(&mut self, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::UNION) {
            if !t
                .object_flags()
                .intersects(ObjectFlags::CONTAINS_INTERSECTIONS)
            {
                return t;
            }
            if let Some(reduced) = t.as_union_type().resolved_reduced_type().ready() {
                return reduced;
            }
        } else if !t.flags().intersects(TypeFlags::INTERSECTION)
            || t.object_flags()
                & (ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED | ObjectFlags::IS_NEVER_INTERSECTION)
                == ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED
        {
            return t;
        }
        self.get_reduced_type_slow(t)
    }

    /// The full `get_reduced_type` body. Only `get_reduced_type` calls it.
    #[inline(never)]
    fn get_reduced_type_slow(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::UNION) {
            if t.object_flags()
                .intersects(ObjectFlags::CONTAINS_INTERSECTIONS)
            {
                let reduced_type = self.get(t.as_union_type().resolved_reduced_type());
                if reduced_type.is_some() {
                    return reduced_type;
                }
                let slot = t.as_union_type().resolved_reduced_type();
                let frame = self.begin_fact(slot);
                let reduced_type = self.get_reduced_union_type(t);
                return self.finish(frame, slot, reduced_type);
            }
        } else if flags.intersects(TypeFlags::INTERSECTION) {
            let mut reduced = self.get(ReducedIntersection(t));
            if reduced.is_nil() {
                let frame = self.begin();
                // The flag can be seen before the answer.
                self.show_part(ReducedIntersection(t), t);
                let reads = self.open_reads();
                let is_never = !self.is_mapping_of_same_object_type(&t.types())
                    && self.some_property_reduces_to_never(t);
                if is_never && self.open_reads() != reads {
                    // Who has seen the flag has another answer.
                    self.never_final();
                }
                reduced = if is_never { self.never_type } else { t };
                reduced = self.settle_part(frame, ReducedIntersection(t), reduced);
            }
            return reduced;
        }
        t
    }

    // Go: checker/checker.go:22306 isMappingOfSameObjectType
    pub fn is_mapping_of_same_object_type(&mut self, types: &[TypeId]) -> bool {
        if !types.is_empty() && types[0].object_flags().intersects(ObjectFlags::MAPPED) {
            let first_type = self.get_modifiers_type_from_mapped_type(types[0]);
            if first_type.flags().intersects(TypeFlags::OBJECT) {
                for &t in &types[1..] {
                    if !t.object_flags().intersects(ObjectFlags::MAPPED)
                        || self.get_modifiers_type_from_mapped_type(t) != first_type
                    {
                        return false;
                    }
                }
                return true;
            }
        }
        false
    }

    // Go: checker/checker.go:22320 somePropertyReducesToNever
    // ts#64521, Go checker.go:22320: Go counts the names in a
    // `collections.OrderedMap` and tests them in first-seen order
    // (constituent order, then property order), so it makes the combined
    // properties in the same order every time. Every order gives the same
    // answer, but each name tested before the first match makes a synthetic
    // property (a Symbol, and Types and Instantiations when a constituent
    // property type is new), and `--extendedDiagnostics` prints those
    // counts. So the port tests the names in Go's order too.
    // With `GOPORT_FAST_NEVER_ORDER=1` the port uses its own faster order
    // (`some_property_reduces_to_never_fast`).
    // PERF: the counts are keyed by the name id with FxHash, and each lookup
    // passes the `Name`, so no name text is hashed, compared or copied (Go
    // hashes the text).
    // ts#64804: the count map comes from the free list
    // (`get_temporary_property_counts`) and goes back to it at the end, as
    // in Go.
    pub fn some_property_reduces_to_never(&mut self, t: TypeId) -> bool {
        if self.fast_never_order {
            return self.some_property_reduces_to_never_fast(t);
        }
        // PORT: Go `defer c.releaseTemporaryPropertyCounts(counts)`. The two
        // loops are in `some_counted_property_reduces_to_never`, so the map
        // is released in one place after its early return.
        let mut counts = self.get_temporary_property_counts();
        let reduces = self.some_counted_property_reduces_to_never(t, &mut counts);
        self.release_temporary_property_counts(counts);
        reduces
    }

    /// The two loops of Go `somePropertyReducesToNever` (checker.go:22320),
    /// with the count map `counts` that the caller took from the free list.
    /// Both loops can reduce a nested intersection again (through
    /// `get_properties_of_type` and the property lookup), and that call takes
    /// its own map.
    fn some_counted_property_reduces_to_never(
        &mut self,
        t: TypeId,
        counts: &mut TemporaryPropertyCounts,
    ) -> bool {
        // Collect declaration counts for each property across all constituent types of the intersection.
        for u in t.types() {
            for name in self.lazy_properties_of_type(u).names() {
                *counts.entry(name.id()).or_insert(0) += 1;
            }
        }
        // Check if any property appears in more than one constituent type and reduces to 'never'.
        // Go in the order the properties were found so the combined properties are created in the same order every time.
        for (&id, &count) in counts.iter() {
            if count > 1 {
                let prop = self.get_property_of_union_or_intersection_type_key(
                    t,
                    TableKey::Name(Name::from_id(id)),
                    true, /*skipObjectFunctionPropertyAugment*/
                );
                if prop.is_some() && self.is_never_reduced_property(prop) {
                    return true;
                }
            }
        }
        false
    }

    /// An empty count map for `some_property_reduces_to_never`: the last map
    /// released to the free list, or a new one. Give it back with
    /// `release_temporary_property_counts`.
    // PORT: Go keeps the free maps in a linked list (`next`). The port keeps
    // them in a `Vec` used as a stack, so the last map released is the first
    // one taken, as in Go.
    // Go: checker/utilities.go:941 getTemporaryPropertyCounts
    pub(crate) fn get_temporary_property_counts(&mut self) -> TemporaryPropertyCounts {
        self.free_property_counts.pop().unwrap_or_default()
    }

    /// Clears `counts` and puts it on the free list, unless it held more than
    /// 4,096 names: then it is dropped.
    // Go: checker/utilities.go:951 releaseTemporaryPropertyCounts
    pub(crate) fn release_temporary_property_counts(
        &mut self,
        mut counts: TemporaryPropertyCounts,
    ) {
        let size = counts.len();
        counts.clear();
        // Recursive reductions borrow separate maps. Do not retain unusually
        // large property tables or references to their names in the free list.
        if size > 4096 {
            return;
        }
        self.free_property_counts.push(counts);
    }

    /// `some_property_reduces_to_never` in a faster order, used when
    /// `GOPORT_FAST_NEVER_ORDER=1` (`Checker::fast_never_order`). The answer
    /// is the same. It makes fewer synthetic properties, so the
    /// `--extendedDiagnostics` Symbols, Types and Instantiations (and the
    /// `--generateTrace` type ids) can be lower than Go's. Diagnostics and
    /// emit equal Go, except near the TS2589 limit of 5,000,000
    /// instantiations: there the lower count can remove a TS2589 that Go
    /// reports, and change the types after it.
    // PORT: not in Go. First the names that are not a public method in some
    // constituent, then the names that are a public method in every
    // constituent, each group in the order in which the names are first seen,
    // and stop at the first name that reduces to never. A method's type is a
    // function type, never a literal type, so a method is no discriminant. A
    // method reduces to never only as a conflicting private member, so a
    // method that can be private stays in the first group. The type of a
    // method is made without a look at another type, and the names of the
    // first group keep Go's order, so a circular type gets the same errors. In
    // first-seen order, the `length` of a tuple intersection
    // (`[] & [a: A] & ...`) comes after the array methods: the mongodb test
    // check makes 6.9 times the symbols and takes 5.7 times as long.
    fn some_property_reduces_to_never_fast(&mut self, t: TypeId) -> bool {
        // PORT: with each count, whether every declaration of the name is a
        // public method (`is_public_method`), and the value declaration of
        // the first property of the name.
        // PERF: a name seen again with that value declaration is not tested
        // again. That is almost always an instantiation of the same method.
        // It can be a union or intersection property of such methods
        // (`tests::fast_never_order_can_skip_a_union_property`): then only the
        // order changes, because both groups are tested.
        let mut counts: FxIndexMap<u32, (i32, bool, Node)> = FxIndexMap::default();
        for u in t.types() {
            for prop in self.lazy_properties_of_type(u).declared() {
                match counts.entry(prop.name().id()) {
                    goport_cell::index_map::Entry::Occupied(entry) => {
                        let entry = entry.into_mut();
                        entry.0 += 1;
                        if entry.1 && prop.value_declaration() != entry.2 {
                            entry.1 = self.is_public_method(prop);
                        }
                    }
                    goport_cell::index_map::Entry::Vacant(entry) => {
                        entry.insert((1, self.is_public_method(prop), prop.value_declaration()));
                    }
                }
            }
        }
        for public_methods in [false, true] {
            for (&id, &(count, all_public_methods, _)) in &counts {
                if count > 1 && all_public_methods == public_methods {
                    let prop = self.get_property_of_union_or_intersection_type_key(
                        t,
                        TableKey::Name(Name::from_id(id)),
                        true, /*skipObjectFunctionPropertyAugment*/
                    );
                    if prop.is_some() && self.is_never_reduced_property(prop) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Whether `prop` is a method that cannot be private, for the name order
    /// of `some_property_reduces_to_never_fast`.
    // PORT: no Go counterpart. A method is never synthetic, and Go
    // `getDeclarationModifierFlagsFromSymbol` drops the accessibility
    // modifiers of a member whose parent is no class, so only a class method
    // needs the modifier test. A method that is also a property takes the
    // property's type, so it does not count as a method.
    fn is_public_method(&self, prop: SymbolId) -> bool {
        prop.flags() & (SymbolFlags::METHOD | SymbolFlags::PROPERTY) == SymbolFlags::METHOD
            && !(prop.parent().flags().intersects(SymbolFlags::CLASS)
                && self
                    .get_declaration_modifier_flags_from_symbol(prop)
                    .intersects(ModifierFlags::PRIVATE))
    }

    // Go: checker/checker.go:22341 getReducedUnionType
    pub fn get_reduced_union_type(&mut self, union_type: TypeId) -> TypeId {
        let mut reduced_types = SmallVec::new();
        if !self.map_types_if_changed(
            &union_type.types(),
            &mut reduced_types,
            Checker::get_reduced_type,
        ) {
            return union_type;
        }
        let mut reduced = self.get_union_type(&reduced_types);
        if reduced.flags().intersects(TypeFlags::UNION) {
            reduced = self.set(reduced.as_union_type().resolved_reduced_type(), reduced);
        }
        reduced
    }

    // Go: checker/checker.go:22353 isNeverReducedProperty
    pub fn is_never_reduced_property(&mut self, prop: SymbolId) -> bool {
        self.is_discriminant_with_never_type(prop) || self.is_conflicting_private_property(prop)
    }

    // Go: checker/checker.go:22357 getReducedApparentType
    // PERF (ts#65043): as `get_apparent_type`. An object type is its own
    // reduced type.
    #[inline]
    pub fn get_reduced_apparent_type(&mut self, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::OBJECT)
            && !t.object_flags().intersects(ObjectFlags::MAPPED)
        {
            return t;
        }
        self.get_reduced_apparent_type_worker(t)
    }

    #[inline(never)]
    fn get_reduced_apparent_type_worker(&mut self, t: TypeId) -> TypeId {
        // PERF: the apparent type of a mapped type is cached, and this reads
        // it with no effect (`get_apparent_type`). So it returns without the
        // calls (property lookups in the constituents of large unions).
        if t.flags().intersects(TypeFlags::OBJECT) {
            if let Some(cached) = t.as_mapped_type().resolved_apparent_type().ready() {
                return self.get_reduced_type(cached);
            }
        }
        // PERF: an intersection whose never test is done and
        // false is its own reduced type, and its apparent type is its cached
        // one (an intersection is not instantiable, so getApparentType reads
        // getApparentTypeOfIntersectionType). Both reads change no state, so
        // this returns without the calls (property lookups in the
        // intersection constituents of large unions).
        if t.flags().intersects(TypeFlags::INTERSECTION)
            && (t.object_flags()
                & (ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED
                    | ObjectFlags::IS_NEVER_INTERSECTION
                    | ObjectFlags::MAPPED))
                == ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED
            && let Some(cached) = t.as_intersection_type().resolved_apparent_type().ready()
        {
            if cached == t {
                return t;
            }
            return self.get_reduced_type(cached);
        }
        // Since getApparentType may return a non-reduced union or intersection type, we need to perform
        // type reduction both before and after obtaining the apparent type. For example, given a type parameter
        // 'T extends A | B', the type 'T & X' becomes 'A & X | B & X' after obtaining the apparent type, and
        // that type may need further reduction to remove empty intersections.
        let reduced = self.get_reduced_type(t);
        let apparent = self.get_apparent_type(reduced);
        // A global type is nil while the checker is made, and import
        // attributes in a global augmentation can be checked by then.
        if apparent.is_nil() {
            crate::core::go_nil_dereference_at(0x0);
        }
        self.get_reduced_type(apparent)
    }

    // Go: checker/checker.go:22365 elaborateNeverIntersection
    pub fn elaborate_never_intersection(
        &mut self,
        chain: Option<Diagnostic>,
        node: Node,
        t: TypeId,
    ) -> Option<Diagnostic> {
        if t.flags().intersects(TypeFlags::INTERSECTION)
            && self.get(ReducedIntersection(t)) == self.never_type
        {
            let never_prop = self
                .get_properties_of_union_or_intersection_type(t)
                .into_iter()
                .find(|&p| self.is_discriminant_with_never_type(p));
            if let Some(never_prop) = never_prop {
                let type_string =
                    self.type_to_string_ex(t, Node::NIL, TypeFormatFlags::NO_TYPE_REDUCTION, None);
                let prop_string = self.symbol_to_string(never_prop);
                return Some(new_diagnostic_chain_for_node(
                    chain,
                    node,
                    diag::The_intersection_0_was_reduced_to_never_because_property_1_has_conflicting_types_in_some_constituents,
                    args![type_string, prop_string],
                ));
            }
            let private_prop = self
                .get_properties_of_union_or_intersection_type(t)
                .into_iter()
                .find(|&p| self.is_conflicting_private_property(p));
            if let Some(private_prop) = private_prop {
                let type_string =
                    self.type_to_string_ex(t, Node::NIL, TypeFormatFlags::NO_TYPE_REDUCTION, None);
                let prop_string = self.symbol_to_string(private_prop);
                return Some(new_diagnostic_chain_for_node(
                    chain,
                    node,
                    diag::The_intersection_0_was_reduced_to_never_because_property_1_exists_in_multiple_constituents_and_is_private_in_some,
                    args![type_string, prop_string],
                ));
            }
        }
        chain
    }

    // Go: checker/checker.go:22379 isDiscriminantWithNeverType
    pub fn is_discriminant_with_never_type(&mut self, prop: SymbolId) -> bool {
        // Return true for a synthetic non-optional property with non-uniform types, where at least one is
        // a literal type and none is never, that reduces to never.
        !prop.flags().intersects(SymbolFlags::OPTIONAL)
            && prop.check_flags()
                & (CheckFlags::NON_UNIFORM_AND_LITERAL | CheckFlags::HAS_NEVER_TYPE)
                == CheckFlags::NON_UNIFORM_AND_LITERAL
            && self
                .get_type_of_symbol(prop)
                .flags()
                .intersects(TypeFlags::NEVER)
    }

    // Go: checker/checker.go:22385 isConflictingPrivateProperty
    pub fn is_conflicting_private_property(&self, prop: SymbolId) -> bool {
        // Return true for a synthetic property with multiple declarations, at least one of which is private.
        prop.value_declaration().is_nil()
            && prop.check_flags().intersects(CheckFlags::CONTAINS_PRIVATE)
    }

    /// Go `core.SameMap` + `core.Same` over a type list: each element is
    /// mapped once, in order. False means no element changed; else `out`,
    /// which is empty before, has the new list.
    // PERF: `out` and not the return value, as in `map_type_parameters`.
    fn map_types_if_changed(
        &mut self,
        types: &[TypeId],
        out: &mut SmallVec<[TypeId; 8]>,
        mut map: impl FnMut(&mut Checker, TypeId) -> TypeId,
    ) -> bool {
        for (i, &t) in types.iter().enumerate() {
            let mapped = map(self, t);
            if mapped != t {
                // PERF: not `extend_from_slice`: the prefix is short, and
                // that one calls memmove and memcpy.
                out.reserve(types.len());
                for &t in &types[..i] {
                    out.push(t);
                }
                out.push(mapped);
                for &t in &types[i + 1..] {
                    out.push(map(self, t));
                }
                return true;
            }
        }
        false
    }

    /// `map_types_if_changed` with `instantiate_type`.
    pub fn instantiate_types_if_changed(
        &mut self,
        types: &[TypeId],
        m: MapperId,
        out: &mut SmallVec<[TypeId; 8]>,
    ) -> bool {
        self.map_types_if_changed(types, out, |c, t| c.instantiate_type(t, m))
    }

    // Go: checker/checker.go:22390 getTypeArguments
    // PORT: Go tests `resolvedTypeArguments == nil`. The port stores a list
    // that is not nil also for an empty result, where Go stores nil and so
    // resolves again on each call. The result is the same: an empty result
    // has no node (a deferred reference has at least one type argument: see
    // `getTypeFromClassOrInterfaceReference` and
    // `getTypeFromArrayOrTupleTypeNode`), so nothing runs between the push
    // and the pop, and the push finds no cycle.
    pub fn get_type_arguments(&mut self, t: TypeId) -> List<TypeId> {
        let type_arguments = self.get(t.as_type_reference().resolved_type_arguments());
        if type_arguments.is_nil() {
            return self.resolve_type_arguments(t);
        }
        type_arguments
    }

    /// The rest of Go `getTypeArguments`: resolves the list and stores it on
    /// `t`. When the type arguments circularly reference themselves while
    /// they resolve, the result is a list of error types and nothing is
    /// stored. Not inline, so that `get_type_arguments` stays small.
    #[inline(never)]
    fn resolve_type_arguments(&mut self, t: TypeId) -> List<TypeId> {
        let d = t.as_type_reference();
        let slot = d.resolved_type_arguments();
        let target = d.target().as_interface_type();
        let type_parameter_count = target.type_parameters().len();
        let frame = self.begin_fact(slot);
        if !self.push_type_resolution(
            TypeSystemEntity::Type(t),
            TypeSystemPropertyName::RESOLVED_TYPE_ARGUMENTS,
        ) {
            self.end(frame);
            return List::build(&self.heap, type_parameter_count, |_| self.error_type);
        }
        let mut type_arguments: Vec<TypeId> = Vec::new();
        let node = d.node();
        if node.is_some() {
            match node.kind() {
                SyntaxKind::TypeReference => {
                    type_arguments = target.outer_type_parameters().to_vec();
                    let effective =
                        self.get_effective_type_arguments(node, &target.local_type_parameters());
                    type_arguments.extend(&effective);
                }
                SyntaxKind::ArrayType => {
                    type_arguments = vec![self.get_type_from_type_node(node.element_type())];
                }
                SyntaxKind::TupleType => {
                    for e in node.elements() {
                        let et = self.get_type_from_type_node(e);
                        type_arguments.push(et);
                    }
                }
                _ => panic!("Unhandled case in getTypeArguments"),
            }
        }
        let mut resolved = List::NIL;
        if self.pop_type_resolution() {
            if self.get(slot).is_nil() {
                // The instantiation can ask for the type arguments of `t`. As
                // in Go, its answer goes away.
                let instantiated = self.instantiate_types(&type_arguments, d.mapper());
                return self.finish(frame, slot, self.list_non_nil(&instantiated));
            }
        } else {
            resolved = List::build(&self.heap, type_parameter_count, |_| self.error_type);
            if self.get(slot).is_nil() {
                // The text of the error can ask for them.
                let _ = self.set(slot, resolved);
            }
            let error_node = if node.is_some() {
                node
            } else {
                self.reach_limit();
                self.current_node
            };
            let target_symbol = target.symbol();
            if target_symbol.is_some() {
                let symbol_string = self.symbol_to_string(target_symbol);
                self.error(
                    error_node,
                    diag::Type_arguments_for_0_circularly_reference_themselves,
                    args![symbol_string],
                );
            } else {
                self.error(
                    error_node,
                    diag::Tuple_type_arguments_circularly_reference_themselves,
                    args![],
                );
            }
        }
        self.finish_first(frame, slot, resolved)
    }

    // Go: checker/checker.go:22430 getEffectiveTypeArguments
    pub fn get_effective_type_arguments(
        &mut self,
        node: Node,
        type_parameters: &[TypeId],
    ) -> Vec<TypeId> {
        let mut type_arguments: Vec<TypeId> = Vec::new();
        for a in node.type_arguments() {
            let at = self.get_type_from_type_node(a);
            type_arguments.push(at);
        }
        let min_type_argument_count = self.get_min_type_argument_count(type_parameters);
        self.fill_missing_type_arguments(
            &type_arguments,
            type_parameters,
            min_type_argument_count,
            is_in_js_file(node),
        )
    }

    // Gets the minimum number of type arguments needed to satisfy all non-optional type parameters.
    // Go: checker/checker.go:22435 getMinTypeArgumentCount
    pub fn get_min_type_argument_count(&mut self, type_parameters: &[TypeId]) -> i32 {
        let mut min_type_argument_count: i32 = 0;
        for (i, &type_parameter) in type_parameters.iter().enumerate() {
            if !self.has_type_parameter_default(type_parameter) {
                min_type_argument_count = i as i32 + 1;
            }
        }
        min_type_argument_count
    }

    // Go: checker/checker.go:22445 hasTypeParameterDefault
    pub fn has_type_parameter_default(&self, t: TypeId) -> bool {
        let symbol = t.symbol();
        symbol.is_some()
            && symbol
                .declarations()
                .iter()
                .any(|&d| is_type_parameter_declaration(d) && d.default_type().is_some())
    }

    // Go: checker/checker.go:22451 fillMissingTypeArguments
    pub fn fill_missing_type_arguments(
        &mut self,
        type_arguments: &[TypeId],
        type_parameters: &[TypeId],
        min_type_argument_count: i32,
        is_java_script_implicit_any: bool,
    ) -> Vec<TypeId> {
        let num_type_parameters = type_parameters.len();
        if num_type_parameters == 0 {
            return Vec::new();
        }
        let num_type_arguments = type_arguments.len();
        if is_java_script_implicit_any || num_type_arguments < num_type_parameters {
            // Invalid forward references in default types map to the error type.
            let mut result = vec![self.error_type; num_type_parameters];
            // PORT: Go `copy` copies min(len(dst), len(src)) elements.
            let copied = num_type_arguments.min(num_type_parameters);
            result[..copied].copy_from_slice(&type_arguments[..copied]);
            // PORT: Go makes a mapper for each default. All of them share two
            // lists and see each new argument, so one is enough. In a store
            // another thread can read it already, so there each default has its
            // own mapper, with a copy of the arguments so far.
            let mut shared = (!self.has_frames()).then(|| {
                let targets: Grow<TypeId> = Grow::new(&self.heap, &result[..copied]);
                let mapper = self.new_defaults_type_mapper(type_parameters, targets);
                (mapper, targets)
            });
            let base_default_type =
                self.get_default_type_argument_type(is_java_script_implicit_any);
            for i in num_type_arguments..num_type_parameters {
                let mut default_type = self.get_default_from_type_parameter(type_parameters[i]);

                if is_java_script_implicit_any
                    && default_type.is_some()
                    && (self.is_type_identical_to(default_type, self.unknown_type)
                        || self.is_type_identical_to(default_type, self.empty_object_type))
                {
                    default_type = self.any_type;
                }

                result[i] = if default_type.is_some() {
                    let mapper = match shared {
                        Some((mapper, _)) => mapper,
                        None => self.new_type_mapper(type_parameters, &result),
                    };
                    self.instantiate_type(default_type, mapper)
                } else {
                    base_default_type
                };
                if let Some((mapper, targets)) = &mut shared {
                    *targets = targets.push(&self.heap, result[i]);
                    mapper.set_default_targets(*targets);
                }
            }
            return result;
        }
        type_arguments.to_vec()
    }

    // Go: checker/checker.go:22483 getDefaultTypeArgumentType
    pub fn get_default_type_argument_type(&self, is_in_java_script_file: bool) -> TypeId {
        if is_in_java_script_file {
            return self.any_type;
        }
        self.unknown_type
    }

    // Gets the default type for a type parameter. If the type parameter is the result of an instantiation,
    // this gets the instantiated default type of its target. If the type parameter has no default type or
    // the default is circular, `undefined` is returned.
    // Go: checker/checker.go:22493 getDefaultFromTypeParameter
    pub fn get_default_from_type_parameter(&mut self, t: TypeId) -> TypeId {
        if !t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
            return TypeId::NIL;
        }
        let default_type = self.get_resolved_type_parameter_default(t);
        if default_type != self.no_constraint_type && default_type != self.circular_constraint_type
        {
            return default_type;
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:22504 getResolvedTypeParameterDefault
    pub fn get_resolved_type_parameter_default(&mut self, t: TypeId) -> TypeId {
        let d = t.as_type_parameter();
        let slot = d.resolved_default_type();
        let default_type = self.get(slot);
        if default_type.is_nil() {
            if d.target().is_some() {
                let frame = self.begin_fact(slot);
                let target_default = self.get_resolved_type_parameter_default(d.target());
                let instantiated = if target_default.is_some() {
                    self.instantiate_type(target_default, d.mapper())
                } else {
                    self.no_constraint_type
                };
                return self.finish(frame, slot, instantiated);
            } else {
                let frame = self.begin();
                // To block recursion, set the initial value to the resolvingDefaultType.
                // In a circle of defaults the first question decides which one is circular.
                self.set_unfinished_cycle(slot, self.resolving_default_type);
                let mut default_type = self.no_constraint_type;
                let default_declaration = t
                    .symbol()
                    .declarations()
                    .into_iter()
                    .filter(|&decl| is_type_parameter_declaration(decl))
                    .map(|decl| decl.default_type())
                    .find(|node| node.is_some());
                if let Some(default_declaration) = default_declaration {
                    default_type = self.get_type_from_type_node(default_declaration);
                }
                if self.get_result(slot) == self.resolving_default_type {
                    // If we have not been called recursively, set the correct default type.
                    return self.settle(frame, slot, default_type);
                }
                self.end(frame);
            }
        } else if default_type == self.resolving_default_type {
            self.cycle_decides();
            // If we are called recursively for this type parameter, mark the default as circular.
            return self.set(slot, self.circular_constraint_type);
        }
        self.get(slot)
    }

    // Go: checker/checker.go:22541 getDefaultOrUnknownFromTypeParameter
    pub fn get_default_or_unknown_from_type_parameter(&mut self, t: TypeId) -> TypeId {
        let result = self.get_default_from_type_parameter(t);
        if result.is_some() {
            result
        } else {
            self.unknown_type
        }
    }

    // Go: checker/checker.go:22546 getNamedMembers
    // PORT: returns the list that `set_structured_type_members` stores (Go
    // stores the returned slice). Go returns nil for an empty table, and the
    // empty list is nil.
    pub fn get_named_members(
        &mut self,
        members: SymbolTable,
        container: SymbolId,
    ) -> List<SymbolId> {
        if members.is_empty() {
            return List::NIL;
        }
        let scratch = self.find_named_members(members, container);
        let result = self.list(&scratch.symbols);
        self.named_members_scratch = scratch;
        result
    }

    /// `get_named_members` for a list that no type keeps.
    pub fn get_named_members_vec(
        &mut self,
        members: SymbolTable,
        container: SymbolId,
    ) -> Vec<SymbolId> {
        let scratch = self.find_named_members(members, container);
        let result = scratch.symbols.clone();
        self.named_members_scratch = scratch;
        result
    }

    /// The buffers of `get_named_members` with the result in `symbols`. The
    /// caller puts them back into the checker.
    fn find_named_members(
        &mut self,
        members: SymbolTable,
        container: SymbolId,
    ) -> NamedMembersScratch {
        // The buffers are reused across calls. They are taken out of the
        // checker so `symbol_is_value` can take it; a nested call (through
        // alias resolution) finds them empty and uses its own.
        let mut scratch = std::mem::take(&mut self.named_members_scratch);
        scratch.symbols.clear();
        // PORT: `is_named_member` is `!is_reserved_member_name(id)` and then
        // `symbol_is_value`. The second one only calls something for an
        // alias, and runs then on the finished list, in table order as in
        // Go. Go calls both again in its second loop, with the same answers.
        let mut has_alias = false;
        for (id, symbol) in members {
            let flags = symbol.flags();
            if flags.intersects(SymbolFlags::VALUE | SymbolFlags::ALIAS)
                && !is_reserved_member_name(&id)
            {
                scratch.symbols.push(symbol);
                has_alias |= flags.intersects(SymbolFlags::ALIAS);
            }
        }
        if has_alias {
            scratch.symbols.retain(|&s| self.symbol_is_value(s));
        }
        if scratch.symbols.len() > 1 {
            self.sort_named_members(container, &mut scratch);
            let NamedMembersScratch { symbols, keys, .. } = &mut scratch;
            symbols.clear();
            symbols.extend(keys.iter().map(|key| key.symbol));
        }
        scratch
    }

    /// The order of Go `getNamedMembers` for `scratch.symbols`, which are
    /// all named members: sets `scratch.keys`.
    pub(crate) fn sort_named_members(
        &self,
        container: SymbolId,
        scratch: &mut NamedMembersScratch,
    ) {
        let NamedMembersScratch {
            symbols,
            keys,
            other_keys,
            container_ranges,
        } = scratch;
        keys.clear();
        other_keys.clear();
        container_ranges.clear();
        // For classes and interfaces, we store explicitly declared members ahead of inherited members. This ensures we process
        // explicitly declared members first in type relations, which is beneficial because explicitly declared members are more
        // likely to contain discriminating differences. See for example https://github.com/microsoft/typescript-go/issues/1968.
        let is_class_or_interface_container = container.is_some()
            && container
                .flags()
                .intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE);
        // Go `isDeclarationContainedBy` reads the ranges of the container's
        // declarations for each member. They do not change during the loop, so
        // they are read once here.
        if is_class_or_interface_container {
            container_ranges.extend(container.declarations().iter().map(|d| d.loc()));
        }
        let mut last_file = (Node::NIL, 0);
        for (index, &symbol) in symbols.iter().enumerate() {
            let mut key = self.symbol_sort_key(symbol, &mut last_file);
            key.index = index as u32;
            if is_class_or_interface_container
                && !self.is_declaration_contained_in(symbol, container_ranges)
            {
                other_keys.push(key);
            } else {
                keys.push(key);
            }
        }
        // PORT: both lists have table order and get the stable sort and the
        // comparator of `sort_symbols`, so the lazy `get_symbol_id` calls in
        // the comparisons happen in the same order.
        self.sort_symbol_sort_keys(keys);
        self.sort_symbol_sort_keys(other_keys);
        keys.append(other_keys);
    }

    /// True when the properties of `t` have the order that
    /// `get_named_members` gives to a type that is no class or interface. So
    /// this is also the order for a type with the same members. A module can
    /// have members that a type made from it leaves out, such as those of an
    /// `export type *`.
    pub(crate) fn has_plain_property_order(&self, t: TypeId) -> bool {
        let others = SymbolFlags::CLASS
            | SymbolFlags::INTERFACE
            | SymbolFlags::VALUE_MODULE
            | SymbolFlags::NAMESPACE_MODULE;
        t.flags().intersects(TypeFlags::OBJECT) && !t.symbol().flags().intersects(others)
    }

    /// Go `isDeclarationContainedBy`, with the ranges of the container's
    /// declarations (`get_named_members`).
    fn is_declaration_contained_in(
        &self,
        symbol: SymbolId,
        container_ranges: &[TextRange],
    ) -> bool {
        let declaration = symbol.value_declaration();
        if declaration.is_some() {
            let range = declaration.loc();
            return container_ranges.iter().any(|&d| range.contained_by(d));
        }
        false
    }

    // Go: checker/checker.go:22584 isNamedMember
    pub fn is_named_member(&mut self, symbol: SymbolId, id: &Name) -> bool {
        !is_reserved_member_name(id) && self.symbol_is_value(symbol)
    }

    // Go: checker/checker.go:22588 symbolIsValue
    pub fn symbol_is_value(&mut self, symbol: SymbolId) -> bool {
        self.symbol_is_value_ex(symbol, false /*includeTypeOnlyMembers*/)
    }

    // Go: checker/checker.go:22592 symbolIsValueEx
    pub fn symbol_is_value_ex(
        &mut self,
        symbol: SymbolId,
        include_type_only_members: bool,
    ) -> bool {
        let flags = symbol.flags();
        flags.intersects(SymbolFlags::VALUE)
            || flags.intersects(SymbolFlags::ALIAS)
                && self
                    .get_symbol_flags_ex(
                        symbol,
                        !include_type_only_members,
                        false, /*excludeLocalMeanings*/
                    )
                    .intersects(SymbolFlags::VALUE)
    }

    // Go: checker/checker.go:22597 instantiateType
    // PERF: a copy of `instantiate_type_with_alias` with no
    // alias (all but a few hundred calls on T3 server), so it has no alias
    // tests.
    #[inline(never)]
    pub fn instantiate_type(&mut self, t: TypeId, m: MapperId) -> TypeId {
        if t.flags().intersects(TypeFlags::TYPE_PARAMETER) && m.is_plain() {
            return self.instantiate_type_parameter(t, m);
        }
        self.instantiate_type_with_alias_impl(t, m, TypeAliasId::NIL /*alias*/)
    }

    /// `instantiate_type` of a type parameter, for a plain mapper
    /// (`MapperId::is_plain`).
    // PERF: about half of all instantiations. Go puts the mapper and the type
    // on the stacks and the result in the cache of the mapper. Nothing can
    // read the stacks here, and the cache only tells whether the call counts.
    // In a store the result reads nothing that can change, so the cache keeps
    // its `low`.
    #[inline(never)]
    fn instantiate_type_parameter(&mut self, t: TypeId, m: MapperId) -> TypeId {
        // As in `instantiate_type_with_alias_impl`.
        if (self.instantiation_stack.len() >= self.deepest_instantiation
            || is_time_to_count(self.instantiation_count))
            && !self.instantiate_deeper()
        {
            return self.instantiation_depth_limit(t);
        }
        let source = self.get_non_distributed_type_parameter(t);
        let (place, result) = m.map_plain(source);
        let index = self.find_active_mapper(m);
        if index != -1 {
            let cache = &mut self.active_type_mappers_caches[index as usize];
            let is_cached = if place < 64 && source == t {
                let bit = 1 << place;
                let is_cached = cache.sources & bit != 0;
                cache.sources |= bit;
                is_cached
            } else if cache.plain.get(&t).is_some() {
                true
            } else {
                cache.plain.insert(t, result);
                false
            };
            if is_cached {
                // The cache ends with the mapper: a later call counts.
                lazy::touch();
                return result;
            }
        }
        self.total_instantiation_count += 1;
        self.instantiation_count += 1;
        result
    }

    // Go: checker/checker.go:22601 instantiateTypeWithAlias
    #[inline(never)]
    pub fn instantiate_type_with_alias(
        &mut self,
        t: TypeId,
        m: MapperId,
        alias: TypeAliasId,
    ) -> TypeId {
        if alias.is_nil() {
            return self.instantiate_type(t, m);
        }
        self.instantiate_type_with_alias_impl(t, m, alias)
    }

    /// The body of `instantiate_type` and `instantiate_type_with_alias`.
    #[inline(always)]
    fn instantiate_type_with_alias_impl(
        &mut self,
        t: TypeId,
        m: MapperId,
        alias: TypeAliasId,
    ) -> TypeId {
        // Check for type variables in the alias, so things like `type Brand<T> = number & {}` can potentially be copied with new alias type args, despite them being unreferenced.
        // This is the behavior most people using aliases expect, and prevents the cache from leaking type parameters outside their scope of validity.
        // tests/cases/compiler/declarationEmitArrowFunctionNoRenaming.ts contains an example of this, which previously only worked in strada via some input node reuse logic instead.
        if t.is_nil() || m.is_nil() {
            return t;
        }
        // PERF: read before the `could_contain_type_variables` call, so the
        // type parameter test below needs no second read (a type's flags
        // never change).
        let is_type_parameter = t.flags().intersects(TypeFlags::TYPE_PARAMETER);
        if !(self.could_contain_type_variables(t)
            || t.alias().is_some()
                && t.alias()
                    .type_arguments()
                    .into_iter()
                    .any(|a| self.could_contain_type_variables(a)))
        {
            // In Go `t` has type variables for the one who asks first. Then it
            // gets the new alias. A reference with no node has no alias.
            let has_mark = |t: TypeId| t.object_flags().intersects(ObjectFlags::OF_GENERIC_MAPPED);
            if alias.is_some()
                && (has_mark(t) && !t.object_flags().intersects(ObjectFlags::REFERENCE)
                    || t.alias().type_arguments().into_iter().any(has_mark))
            {
                self.first_decides();
            }
            return t;
        }
        // PORT: Go tests for a depth of 100 here, which is the greatest
        // `deepest_instantiation`, and for a count of 5,000,000. The count
        // stays there, and `is_time_to_count` says yes.
        if (self.instantiation_stack.len() >= self.deepest_instantiation
            || is_time_to_count(self.instantiation_count))
            && !self.instantiate_deeper()
        {
            return self.instantiation_depth_limit(t);
        }
        let index = self.find_active_mapper(m);
        if index == -1 {
            self.push_active_mapper(m);
        }
        // PERF: a key with no alias is `t` itself, in the `plain` map
        // (`ActiveMapperCache`). `None` here means that key. A key with an
        // alias is made in Go's place even when no lookup follows: it gives
        // the alias symbol its id (`get_symbol_id`).
        let alias_key = alias.is_some().then(|| {
            let mut b = KeyBuilder::default();
            b.write_type(t);
            b.write_alias(alias);
            b.hash()
        });
        // PERF: a mapper that was not active got a new cache at
        // the top, and the caches past the active length are always empty
        // (`pop_active_mapper`), so Go's lookup in it always misses and is
        // skipped. Only an active mapper's cache gets the result.
        let mut cache_key: Option<(usize, Option<CacheHashKey>)> = None;
        if index == -1 {
            debug_assert!(
                self.active_type_mappers_caches[self.active_mappers.len() - 1].is_empty()
            );
        } else {
            let cache_index = index as usize;
            let cache = &self.active_type_mappers_caches[cache_index];
            let cached = match &alias_key {
                None => cache.plain.get(&t),
                Some(key) => cache.aliased.get(key),
            };
            if let Some(cached_type) = cached {
                // The cache ends with the mapper: a later call counts.
                lazy::touch();
                if cache.low == FINAL || self.hears_mapper_cache(cache_index) {
                    return cached_type;
                }
            }
            cache_key = Some((cache_index, alias_key));
        }
        self.total_instantiation_count += 1;
        self.instantiation_count += 1;
        self.instantiation_stack.push(t);
        // PERF: a type parameter (about 43% of the misses on T3
        // server) is the first case of `instantiate_type_worker`, done here
        // without its frame. The alias is not used there either.
        let result = if is_type_parameter {
            self.get_mapped_type(t, m)
        } else {
            self.instantiate_type_worker(t, m, alias)
        };
        match cache_key {
            None => self.pop_active_mapper(),
            Some((cache_index, alias_key)) => {
                let low = self.low_for_cache();
                if low != FINAL {
                    self.lower_mapper_cache(cache_index, low);
                }
                let cache = &mut self.active_type_mappers_caches[cache_index];
                match alias_key {
                    None => cache.plain.insert(t, result),
                    Some(key) => cache.aliased.insert(key, result),
                }
            }
        }
        self.instantiation_stack.pop();
        result
    }

    /// The depth and count limit of Go `instantiateTypeWithAlias`: reports
    /// the circular types (or the depth) and gives the error type.
    // PERF: out of line, so `instantiate_type_with_alias` keeps a small
    // frame.
    #[cold]
    #[inline(never)]
    fn instantiation_depth_limit(&mut self, t: TypeId) -> TypeId {
        // We have reached 100 recursive type instantiations, or 5M type instantiations caused by the same statement
        // or expression. There is a very high likelihood we're dealing with a combination of infinite generic types
        // that perpetually generate new type identities, so we stop the recursion here by yielding the error type.
        lazy::touch();
        if let Some(tr) = self.tracer {
            tr.instant(
                crate::tracing::Phase::CheckTypes,
                "instantiateType_DepthLimit",
                vec![
                    ("typeId", t.into()),
                    (
                        "instantiationDepth",
                        (self.instantiation_stack.len() as u32).into(),
                    ),
                    ("instantiationCount", self.instantiation_count.into()),
                ],
            );
        }
        let circular_type_names = self.get_circular_type_names();
        if circular_type_names.len() == 1 {
            self.error_at_current_node(
                diag::Instantiations_of_type_0_appear_infinitely_circular,
                args![circular_type_names[0].clone()],
            );
        } else if circular_type_names.len() > 1 {
            self.error_at_current_node(
                diag::Instantiations_of_the_following_types_appear_infinitely_circular_Colon_0,
                args![quoted_and_comma_separated(&circular_type_names)],
            );
        } else {
            self.error_at_current_node(
                diag::Type_instantiation_is_excessively_deep_and_possibly_infinite,
                args![],
            );
        }
        self.error_type
    }

    // Go: checker/checker.go:22652 getCircularTypeNames
    pub fn get_circular_type_names(&mut self) -> Vec<String> {
        let mut type_counts: FxHashMap<TypeId, i32> = FxHashMap::default();
        let mut circular_type_names: Vec<String> = Vec::new();
        let instantiation_stack = self.instantiation_stack.clone();
        for t in instantiation_stack {
            let count = type_counts.entry(t).or_insert(0);
            *count += 1;
            if *count == 3 {
                let symbol = if t.alias().is_some() {
                    t.alias().symbol()
                } else {
                    t.symbol()
                };
                if symbol.is_some()
                    && !symbol.name().is_empty()
                    && !symbol.name().starts_with(INTERNAL_SYMBOL_NAME_PREFIX)
                {
                    let name = self.symbol_to_string_exported(symbol);
                    if !circular_type_names.contains(&name) {
                        circular_type_names.push(name);
                    }
                }
            }
        }
        circular_type_names
    }

    // Go: checker/checker.go:22672 pushActiveMapper
    // PORT: like Go, cleared maps stay in `active_type_mappers_caches` past
    // the active length for reuse. The active length is
    // `active_mappers.len()`; maps past it are always empty.
    pub fn push_active_mapper(&mut self, mapper: MapperId) {
        let last_index = self.active_mappers.len();
        self.active_mappers.push(mapper);
        if last_index >= self.active_type_mappers_caches.len() {
            self.active_type_mappers_caches
                .push(ActiveMapperCache::new());
        }
    }

    /// The cache of the active mapper at `index` gets a value with this
    /// `low_for_cache`.
    #[inline(never)]
    fn lower_mapper_cache(&mut self, index: usize, low: Time) {
        let asked = self.asks_until(low);
        let cache = &mut self.active_type_mappers_caches[index];
        cache.asked = if cache.low == FINAL {
            asked
        } else {
            cache.asked.min(asked)
        };
        cache.low = cache.low.min(low);
    }

    /// The running computation takes a value from the cache of the active mapper
    /// at `index`. False when it began after a value there has asked for
    /// something: its own value would not say that. Then the cache is empty now,
    /// and it computes the value itself.
    #[cold]
    #[inline(never)]
    fn hears_mapper_cache(&mut self, index: usize) -> bool {
        let cache = &self.active_type_mappers_caches[index];
        if self.is_unheard(cache.asked) {
            self.active_type_mappers_caches[index].clear();
            return false;
        }
        self.depends_on(cache.low);
        true
    }

    // Go: checker/checker.go:22687 popActiveMapper
    pub fn pop_active_mapper(&mut self) {
        self.active_mappers.pop();
        // Clear the map, but leave it in the list for later reuse.
        self.active_type_mappers_caches[self.active_mappers.len()].clear();
    }

    // Go: checker/checker.go:22697 findActiveMapper
    pub fn find_active_mapper(&self, mapper: MapperId) -> i32 {
        match self.active_mappers.iter().rposition(|&m| m == mapper) {
            Some(i) => i as i32,
            None => -1,
        }
    }

    // Go: checker/checker.go:22701 clearActiveMapperCaches
    // PORT: Go `popActiveMapper` reslices `activeTypeMappersCaches` to the
    // active length, so Go clears only the active caches. Here the caches
    // past `active_mappers.len()` stay in the list for reuse and are always
    // empty (`pop_active_mapper` clears them), so they are skipped too.
    pub fn clear_active_mapper_caches(&mut self) {
        let active = self.active_mappers.len();
        debug_assert!(
            self.active_type_mappers_caches[active..]
                .iter()
                .all(ActiveMapperCache::is_empty)
        );
        for cache in &mut self.active_type_mappers_caches[..active] {
            cache.clear();
        }
    }

    // Return true if the given type could possibly reference a type parameter for which
    // we perform type inference (i.e. a type parameter of a generic function). We cache
    // results for union and intersection types for performance reasons.
    // Go: checker/checker.go:22710 couldContainTypeVariablesWorker
    pub fn could_contain_type_variables_worker(&mut self, t: TypeId) -> bool {
        let flags = t.flags();
        if !flags.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) {
            return false;
        }
        let object_flags = t.object_flags();
        if object_flags.intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED) {
            return object_flags.intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES);
        }
        let result = flags.intersects(TypeFlags::INSTANTIABLE)
            || flags.intersects(TypeFlags::OBJECT)
                && !self.is_non_generic_top_level_type(t)
                && (object_flags.intersects(ObjectFlags::REFERENCE)
                    && (t.as_type_reference().node().is_some()
                        || self
                            .get_type_arguments(t)
                            .into_iter()
                            .any(|a| self.could_contain_type_variables(a)))
                    || object_flags.intersects(ObjectFlags::ANONYMOUS) && {
                        let symbol = t.symbol();
                        // PORT: Go `t.symbol.Declarations != nil`; a nil
                        // declaration list is empty here.
                        symbol.is_some()
                            && symbol.flags().intersects(
                                SymbolFlags::FUNCTION
                                    | SymbolFlags::METHOD
                                    | SymbolFlags::CLASS
                                    | SymbolFlags::TYPE_LITERAL
                                    | SymbolFlags::OBJECT_LITERAL,
                            )
                            && !symbol.declarations().is_empty()
                    }
                    || object_flags.intersects(
                        ObjectFlags::MAPPED
                            | ObjectFlags::REVERSE_MAPPED
                            | ObjectFlags::OBJECT_REST_TYPE
                            | ObjectFlags::INSTANTIATION_EXPRESSION_TYPE,
                    ))
            || flags.intersects(TypeFlags::UNION_OR_INTERSECTION)
                && !flags.intersects(TypeFlags::ENUM_LITERAL)
                && !self.is_non_generic_top_level_type(t)
                && t.types()
                    .into_iter()
                    .any(|u| self.could_contain_type_variables(u));
        let mut known = ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED;
        if result {
            known |= ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES;
        }
        t.add_object_flags(known, self.has_frames());
        result
    }

    // Go: checker/checker.go:22727 isNonGenericTopLevelType
    pub fn is_non_generic_top_level_type(&self, t: TypeId) -> bool {
        let alias = t.alias();
        if alias.is_some() && alias.type_arguments().is_empty() {
            let mut declaration =
                get_declaration_of_kind(alias.symbol(), SyntaxKind::TypeAliasDeclaration);
            if declaration.is_nil() {
                declaration =
                    get_declaration_of_kind(alias.symbol(), SyntaxKind::JsTypeAliasDeclaration);
            }
            return declaration.is_some()
                && find_ancestor_or_quit(declaration.parent(), |n: Node| match n.kind() {
                    SyntaxKind::SourceFile => FindAncestorResult::FIND_ANCESTOR_TRUE,
                    SyntaxKind::ModuleDeclaration => FindAncestorResult::FIND_ANCESTOR_FALSE,
                    _ => FindAncestorResult::FIND_ANCESTOR_QUIT,
                })
                .is_some();
        }
        false
    }

    // Go: checker/checker.go:22746 instantiateTypeWorker
    pub fn instantiate_type_worker(
        &mut self,
        t: TypeId,
        m: MapperId,
        mut alias: TypeAliasId,
    ) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::TYPE_PARAMETER) {
            return self.get_mapped_type(t, m);
        } else if flags.intersects(TypeFlags::OBJECT) {
            let object_flags = t.object_flags();
            if object_flags
                .intersects(ObjectFlags::REFERENCE | ObjectFlags::ANONYMOUS | ObjectFlags::MAPPED)
            {
                if object_flags.intersects(ObjectFlags::REFERENCE)
                    && t.as_type_reference().node().is_nil()
                {
                    let type_arguments = self.get(t.as_type_reference().resolved_type_arguments());
                    let mut new_type_arguments = SmallVec::new();
                    if !self.instantiate_types_if_changed(
                        &type_arguments,
                        m,
                        &mut new_type_arguments,
                    ) {
                        return t;
                    }
                    return self.create_normalized_type_reference(t.target(), &new_type_arguments);
                }
                if object_flags.intersects(ObjectFlags::REVERSE_MAPPED) {
                    return self.instantiate_reverse_mapped_type(t, m);
                }
                return self.get_object_type_instantiation(t, m, alias);
            }
            return t;
        } else if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let mut source = t;
            if t.flags().intersects(TypeFlags::UNION) {
                let origin = t.origin();
                if origin.is_some() && origin.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
                    source = origin;
                }
            }
            let types = source.types();
            let mut new_types = SmallVec::new();
            let changed = self.instantiate_types_if_changed(&types, m, &mut new_types);
            if !changed && alias.symbol() == t.alias().symbol() {
                return t;
            }
            let new_types: &[TypeId] = if changed { &new_types } else { &types };
            if alias.is_nil() {
                alias = self.instantiate_type_alias(t.alias(), m);
            }
            if source.flags().intersects(TypeFlags::INTERSECTION) {
                return self.get_intersection_type_ex(new_types, IntersectionFlags::NONE, alias);
            }
            return self.get_union_type_ex(
                new_types,
                UnionReduction::LITERAL,
                alias,
                TypeId::NIL, /*origin*/
            );
        } else if flags.intersects(TypeFlags::INDEX) {
            let instantiated = self.instantiate_type(t.target(), m);
            return self.get_index_type(instantiated);
        } else if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            if alias.is_nil() {
                alias = self.instantiate_type_alias(t.alias(), m);
            }
            let new_object_type = self.instantiate_type(t.object_type(), m);
            let new_index_type = self.instantiate_type(t.index_type(), m);
            return self.get_indexed_access_type_ex(
                new_object_type,
                new_index_type,
                t.access_flags(),
                Node::NIL, /*accessNode*/
                alias,
            );
        } else if flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
            let d = t.as_template_literal_type();
            let new_types = self.instantiate_types(&d.types(), m);
            return self.get_template_literal_type(&as_strs(&d.texts()), &new_types);
        } else if flags.intersects(TypeFlags::STRING_MAPPING) {
            let instantiated = self.instantiate_type(t.as_string_mapping_type().target(), m);
            return self.get_string_mapping_type(t.symbol(), instantiated);
        } else if flags.intersects(TypeFlags::CONDITIONAL) {
            return self.get_conditional_type_instantiation_combined(
                t,
                t.as_conditional_type().mapper(),
                m,
                false, /*forConstraint*/
                alias,
            );
        } else if flags.intersects(TypeFlags::SUBSTITUTION) {
            let d = t.as_substitution_type();
            let new_base_type = self.instantiate_type(d.base_type(), m);
            if self.is_no_infer_type(t) {
                return self.get_no_infer_type(new_base_type);
            }
            let new_constraint = self.instantiate_type(d.constraint(), m);
            // A substitution type originates in the true branch of a conditional type and can be resolved
            // to just the base type in the same cases as the conditional type resolves to its true branch
            // (because the base type is then known to satisfy the constraint).
            if new_base_type.flags().intersects(TypeFlags::TYPE_VARIABLE)
                && self.is_generic_type(new_constraint)
            {
                return self.get_substitution_type(new_base_type, new_constraint);
            }
            if new_constraint.flags().intersects(TypeFlags::ANY_OR_UNKNOWN) || {
                let restrictive_base = self.get_restrictive_instantiation(new_base_type);
                let restrictive_constraint = self.get_restrictive_instantiation(new_constraint);
                self.is_type_assignable_to(restrictive_base, restrictive_constraint)
            } {
                return new_base_type;
            }
            if new_base_type.flags().intersects(TypeFlags::TYPE_VARIABLE) {
                return self.get_substitution_type(new_base_type, new_constraint);
            }
            return self.get_intersection_type(&[new_constraint, new_base_type]);
        }
        t
    }
}

/// Go `core.AppendIfUnique` for the declarations list of
/// `create_union_or_intersection_property`, which can grow long. While the
/// list is short, an add scans it. From `SCAN` nodes on, an open-addressing
/// table of the listed nodes answers instead. A node is pushed only when it
/// is new, so the list keeps Go's order.
// Go: core/core.go:380 AppendIfUnique
#[derive(Default)]
struct DeclarationSet {
    /// Empty until the list reaches `SCAN` nodes, then a power-of-two table
    /// at most half full. `Node::NIL` marks a free slot.
    slots: Vec<Node>,
}

impl DeclarationSet {
    /// The list length from which the table answers. Lists are mostly
    /// shorter than 8 or longer than 32; blueprint runs fastest from 8 to 16.
    const SCAN: usize = 16;

    /// Pushes `node` to `list` unless the list has it. `len_hint` is the
    /// expected final list length, which sizes the table. The table doubles
    /// before it is more than half full, so a longer list is also correct.
    /// `Node::NIL` cannot go in the table and takes the scan.
    fn add(&mut self, list: &mut SmallVec<[Node; 4]>, node: Node, len_hint: usize) {
        if list.len() < Self::SCAN || node.is_nil() {
            if !list.contains(&node) {
                list.push(node);
                if list.len() == Self::SCAN {
                    self.fill(list, (len_hint.max(Self::SCAN) * 2).next_power_of_two());
                }
            }
            return;
        }
        if list.len() * 2 >= self.slots.len() {
            self.fill(list, self.slots.len() * 2);
        }
        if self.insert(node) {
            list.push(node);
        }
    }

    /// Makes a table of `len` slots (a power of two) that has each listed
    /// node.
    fn fill(&mut self, list: &[Node], len: usize) {
        self.slots = vec![Node::NIL; len];
        for &listed in list {
            self.insert(listed);
        }
    }

    /// Puts `node` in the table. False when the table has it.
    fn insert(&mut self, node: Node) -> bool {
        let mask = self.slots.len() - 1;
        // Fibonacci hashing: the top bits of the product pick the first slot.
        let shift = 32 - self.slots.len().trailing_zeros();
        let mut i = (node.bits().wrapping_mul(0x9E37_79B9) >> shift) as usize;
        loop {
            let slot = self.slots[i];
            if slot.is_nil() {
                self.slots[i] = node;
                return true;
            }
            if slot == node {
                return false;
            }
            i = (i + 1) & mask;
        }
    }
}

/// Go `orderedSet.Add` for a small symbol set kept as a list. Lookups scan the
/// list while it is short; from `ORDERED_SYMBOL_SET_SCAN` symbols on, `index`
/// holds every member and answers them instead.
fn ordered_symbol_set_add(
    list: &mut SmallVec<[SymbolId; 8]>,
    index: &mut FxHashSet<SymbolId>,
    s: SymbolId,
) {
    const ORDERED_SYMBOL_SET_SCAN: usize = 32;
    if list.len() < ORDERED_SYMBOL_SET_SCAN {
        if !list.contains(&s) {
            list.push(s);
            if list.len() == ORDERED_SYMBOL_SET_SCAN {
                index.extend(list.iter().copied());
            }
        }
    } else if index.insert(s) {
        list.push(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::utilities_p1::union_sort_tests::with_alias_types;

    /// An empty type argument list and an empty intersection property list
    /// are resolved once: the resolver stores a non-nil empty list, so the
    /// next call does not resolve again (Go `resolvedTypeArguments` and
    /// `resolvedProperties` are `== nil` tests).
    #[test]
    fn empty_resolved_lists_are_not_nil() {
        const SOURCE: &str = r#"
type E = [];
type I<T, U> = T & U;
"#;
        let got = with_alias_types(SOURCE, |c, types| {
            let (e, i) = (types[0], types[1]);
            let nil = || {
                [
                    e.as_type_reference()
                        .resolved_type_arguments()
                        .published()
                        .is_nil(),
                    i.as_union_or_intersection_type()
                        .resolved_properties()
                        .published()
                        .is_nil(),
                ]
            };
            let before = nil();
            let lens = [
                c.get_type_arguments(e).len(),
                c.get_properties_of_union_or_intersection_type(i).len(),
            ];
            (before, lens, nil())
        });
        assert_eq!(got, ([true, true], [0, 0], [false, false]));
    }

    /// `some_property_reduces_to_never` tests the shared names in first-seen
    /// order, as Go N' does (ts#64521, checker.go:22283). In `A & B` the
    /// method `m` is seen first, so its synthetic property is made before
    /// `kind` (`"a" & "b"` is never, a discriminant, Go
    /// `isDiscriminantWithNeverType`, checker.go:22341) ends the test. In
    /// `C & D` `kind` is seen first, so the test ends before `m` is tested,
    /// and the property cache of the intersection has no `m`. The test
    /// turns `fast_never_order` off itself, so it holds when the test run
    /// sets `GOPORT_FAST_NEVER_ORDER=1`.
    #[test]
    fn never_reduction_tests_names_in_first_seen_order() {
        const SOURCE: &str = r#"
interface A { m(): string; kind: "a" }
interface B { m(): number; kind: "b" }
interface C { kind: "c"; m(): string }
interface D { kind: "d"; m(): number }
type MK = A & B;
type KM = C & D;
"#;
        let got = with_alias_types(SOURCE, |c, types| {
            c.fixed.fast_never_order = false;
            types[..2]
                .iter()
                .map(|&i| {
                    let reduces = c.some_property_reduces_to_never(i);
                    let cache = i
                        .as_union_or_intersection_type()
                        .property_cache_without_function_property_augment();
                    (reduces, ["kind", "m"].map(|name| cache.get(name).is_some()))
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(got, vec![(true, [true, true]), (true, [true, false])]);
    }

    /// With `GOPORT_FAST_NEVER_ORDER=1`, `some_property_reduces_to_never`
    /// tests the public methods last: in `A & B` and in `C & D` `kind` ends
    /// the test before `m` is tested, so neither property cache has `m`.
    #[test]
    fn fast_never_order_tests_public_methods_last() {
        const SOURCE: &str = r#"
interface A { m(): string; kind: "a" }
interface B { m(): number; kind: "b" }
interface C { kind: "c"; m(): string }
interface D { kind: "d"; m(): number }
type MK = A & B;
type KM = C & D;
"#;
        let got = with_alias_types(SOURCE, |c, types| {
            c.fixed.fast_never_order = true;
            types[..2]
                .iter()
                .map(|&i| {
                    let reduces = c.some_property_reduces_to_never(i);
                    let cache = i
                        .as_union_or_intersection_type()
                        .property_cache_without_function_property_augment();
                    (reduces, ["kind", "m"].map(|name| cache.get(name).is_some()))
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(got, vec![(true, [true, false]), (true, [true, false])]);
    }

    /// With `GOPORT_FAST_NEVER_ORDER=1`: in `A<string> & T & { kind: "b" }`,
    /// where `T extends A<string> | A<number>`, the first `m` is the public
    /// method of `A<string>`. The `m` of `T` comes next: the union property
    /// of `A<string> | A<number>`, a property with the same value
    /// declaration (Go `createUnionOrIntersectionProperty`, checker.go:21888
    /// and :22055). So it is skipped, and `m` stays with the public methods:
    /// `kind` (`"a" & "a" & "b"` is never) is tested first, though `m` is
    /// seen first, and the test returns there. The property cache of the
    /// intersection then has no `m`. Go keeps the order of an intersection
    /// (`addTypeToIntersection`, checker.go:26792), and distributes an
    /// intersection over a union (checker.go:26577), so
    /// `A<string> & (A<string> | B)` is a union.
    #[test]
    fn fast_never_order_can_skip_a_union_property() {
        const SOURCE: &str = r#"
interface A<X> { m(): X; kind: "a" }
interface B { m: number }
type D = A<string> & (A<string> | B);
type I<T extends A<string> | A<number>> = A<string> & T & { kind: "b" };
"#;
        let got = with_alias_types(SOURCE, |c, types| {
            c.fixed.fast_never_order = true;
            let (d, i) = (types[0], types[1]);
            let constituents = i.types();
            let props: Vec<SymbolId> = constituents[..2]
                .iter()
                .map(|&u| {
                    let props = c.get_properties_of_type(u);
                    props
                        .iter()
                        .copied()
                        .find(|&p| p.name() == "m")
                        .expect("A<string> and T have m")
                })
                .collect();
            let public_methods: Vec<bool> = props.iter().map(|&p| c.is_public_method(p)).collect();
            let reduces = c.some_property_reduces_to_never(i);
            let cache = i
                .as_union_or_intersection_type()
                .property_cache_without_function_property_augment();
            (
                d.flags().intersects(TypeFlags::UNION),
                i.flags().intersects(TypeFlags::INTERSECTION),
                constituents.len(),
                props[0].value_declaration().is_some()
                    && props[0].value_declaration() == props[1].value_declaration(),
                public_methods,
                reduces,
                ["kind", "m"].map(|name| cache.get(name).is_some()),
            )
        });
        assert_eq!(
            got,
            (true, true, 3, true, vec![true, false], true, [true, false])
        );
    }

    /// The free list of the property count maps, as Go
    /// TestTemporaryPropertyCounts (types_test.go:307). A map keeps the
    /// first-seen order of its keys. A map taken while another is out is a
    /// separate map. A released map is empty and is the next map taken (a new
    /// map has no capacity). A map that held more than 4,096 names is
    /// dropped; a map that held 4,096 is kept.
    #[test]
    fn temporary_property_counts() {
        let got = with_alias_types("type T = {};", |c, _| {
            c.free_property_counts.clear();
            let (first, second) = (10, 20);
            let mut outer = c.get_temporary_property_counts();
            *outer.entry(second).or_insert(0) += 1;
            *outer.entry(first).or_insert(0) += 1;
            *outer.entry(second).or_insert(0) += 1;
            let outer_keys: Vec<u32> = outer.keys().copied().collect();
            let mut inner = c.get_temporary_property_counts();
            let inner_was_new = inner.capacity() == 0;
            inner.insert(first, 4);
            let outer_counts = (outer[&first], outer[&second]);
            c.release_temporary_property_counts(inner);
            let free = &c.free_property_counts;
            let released = free.len() == 1 && free[0].is_empty() && !free[0].contains_key(&first);
            let mut reused = c.get_temporary_property_counts();
            let reused_inner = reused.capacity() > 0 && c.free_property_counts.is_empty();
            reused.insert(second, 3);
            reused.insert(first, 5);
            let reused_keys: Vec<u32> = reused.keys().copied().collect();
            let outer_first = outer[&first];
            c.release_temporary_property_counts(reused);
            c.release_temporary_property_counts(outer);
            let mut reused = c.get_temporary_property_counts();
            let reused_outer = reused.capacity() > 0 && reused.is_empty();
            reused.extend((0..4097).map(|i| (i, i as i32)));
            c.release_temporary_property_counts(reused);
            let free = &c.free_property_counts;
            let large_dropped = free.len() == 1 && free.iter().all(|m| m.capacity() < 4097);
            let mut kept = c.get_temporary_property_counts();
            kept.extend((0..4096).map(|i| (i, i as i32)));
            c.release_temporary_property_counts(kept);
            let free = &c.free_property_counts;
            let limit_kept = free.len() == 1 && free[0].is_empty() && free[0].capacity() >= 4096;
            (
                outer_keys,
                inner_was_new,
                outer_counts,
                released,
                reused_inner,
                reused_keys,
                outer_first,
                reused_outer,
                large_dropped,
                limit_kept,
            )
        });
        assert_eq!(
            got,
            (
                vec![20, 10],
                true,
                (1, 2),
                true,
                true,
                vec![20, 10],
                1,
                true,
                true,
                true
            )
        );
    }

    /// A nested intersection reduction takes its own count map, as Go
    /// TestIntersectionReductionReentrancy (types_test.go:348). In
    /// `(object & object) & object` the reduction of the outer intersection
    /// reduces the inner one in its first loop (`get_properties_of_type`),
    /// while the outer map is out, so two maps end on the free list. Then a
    /// conflicting private `value` in the outer property cache makes the
    /// reduction return early. It takes the last map and gives it back
    /// empty: the free list is the same.
    #[test]
    fn intersection_reduction_reentrancy() {
        let got = with_alias_types("type T = {};", |c, _| {
            c.fixed.fast_never_order = false;
            c.free_property_counts.clear();
            let property = c.new_symbol(SymbolFlags::PROPERTY, "value");
            let members = c.create_symbol_table(&[property]);
            let object = c.new_anonymous_type(SymbolId::NIL, members, &[], &[], &[]);
            let inner = c.new_intersection_type(ObjectFlags::NONE, &[object, object]);
            let outer = c.new_intersection_type(ObjectFlags::NONE, &[inner, object]);
            let reduced = (
                c.get_reduced_type(outer) == outer,
                c.get_reduced_type(inner) == inner,
            );
            let found =
                c.get_property_of_union_or_intersection_type(outer, "value", true) == property;
            let capacities = |c: &Checker| -> Vec<usize> {
                c.free_property_counts
                    .iter()
                    .map(|m| m.capacity())
                    .collect()
            };
            let workspace = capacities(c);
            let conflicting =
                c.new_symbol_ex(SymbolFlags::PROPERTY, "value", CheckFlags::CONTAINS_PRIVATE);
            let cache = outer
                .as_union_or_intersection_type()
                .property_cache_without_function_property_augment();
            cache.set(&c.heap, "value", conflicting);
            let reduces = c.some_property_reduces_to_never(outer);
            let value = property.name().id();
            let all_empty = c
                .free_property_counts
                .iter()
                .all(|m| m.is_empty() && !m.contains_key(&value));
            (
                reduced,
                found,
                workspace.len(),
                workspace.iter().all(|&n| n > 0),
                reduces,
                capacities(c) == workspace,
                all_empty,
            )
        });
        assert_eq!(got, ((true, true), true, 2, true, true, true, true));
    }

    /// The lookups with and without the `Object` and `Function` members share
    /// one entry for a complete property (ts#64789
    /// `TestUnionIntersectionPropertyCacheSharing`).
    #[test]
    fn property_cache_shares_complete_entries() {
        let got = with_alias_types("type T = {};", |c, _| {
            let mut symbols: Vec<SymbolId> = (0..300)
                .map(|i| c.new_symbol(SymbolFlags::PROPERTY, i.to_string().as_str()))
                .collect();
            symbols.push(c.new_symbol(SymbolFlags::PROPERTY, ""));
            let members = c.create_symbol_table(&symbols);
            let object = c.new_anonymous_type(SymbolId::NIL, members, &[], &[], &[]);
            let mut results = Vec::new();
            for (intersection, augmented_first) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                let t = if intersection {
                    c.new_intersection_type(ObjectFlags::NONE, &[object, object])
                } else {
                    c.new_union_type(ObjectFlags::NONE, &[object, object])
                };
                let mut found = true;
                for skip in [!augmented_first, augmented_first, true, false] {
                    found &= symbols
                        .iter()
                        .all(|&s| c.get_union_or_intersection_property(t, s.name(), skip) == s);
                }
                let u = t.as_union_or_intersection_type();
                results.push((
                    found,
                    u.property_cache_without_function_property_augment().len(),
                    u.property_cache().is_nil(),
                ));
            }
            results
        });
        let (shared, two) = ((true, 301, true), (true, 301, false));
        assert_eq!(got, [shared, two, shared, two]);
    }

    /// A lookup with the `Object` and `Function` members does not take a
    /// partial entry of the other table, and different entries of the two
    /// tables stay different (ts#64789
    /// `TestUnionIntersectionPropertyCacheModes`).
    #[test]
    fn property_cache_keeps_partial_entries_apart() {
        with_alias_types("type T = {};", |c, _| {
            for t in [
                c.new_union_type(ObjectFlags::NONE, &[]),
                c.new_intersection_type(ObjectFlags::NONE, &[]),
            ] {
                let nil = SymbolId::NIL;
                let u = t.as_union_or_intersection_type();
                for skip in [true, false] {
                    let missing = c.get_union_or_intersection_property(t, "missing", skip);
                    assert_eq!(missing, nil);
                }
                assert!(u.property_cache().is_nil());
                assert!(
                    u.property_cache_without_function_property_augment()
                        .is_nil()
                );
                for (name, flags) in [
                    ("read", CheckFlags::READ_PARTIAL),
                    ("write", CheckFlags::WRITE_PARTIAL),
                    ("other", CheckFlags::NONE),
                ] {
                    let first = c.new_symbol_ex(SymbolFlags::PROPERTY, name, flags);
                    let second = c.new_symbol(SymbolFlags::PROPERTY, name);
                    let cache = c.property_cache_table(t, true);
                    cache.set(&c.heap, name, first);
                    let mut get = |skip| c.get_union_or_intersection_property(t, name, skip);
                    let is_partial = flags != CheckFlags::NONE;
                    assert_eq!(get(true), first);
                    assert_eq!(get(false), if is_partial { nil } else { first });
                    let read = c.get_property_of_union_or_intersection_type(t, name, true);
                    assert_eq!(read.is_nil(), flags == CheckFlags::READ_PARTIAL);
                    let cache = c.property_cache_table(t, false);
                    cache.set(&c.heap, name, second);
                    let mut get = |skip| c.get_union_or_intersection_property(t, name, skip);
                    assert_eq!((get(true), get(false)), (first, second));
                }
            }
        });
    }

    /// `get_reduced_apparent_type` returns early for object types (plain,
    /// mapped, homomorphic mapped over an array) with the type that Go's
    /// `getReducedType(getApparentType(getReducedType(t)))` gives
    /// (checker.go:22319). A union property takes the value type of the
    /// index signature of each member that lacks the property and has one
    /// for the name's literal type (`a${string}` holds `"a"`, `x${string}`
    /// does not), with the literal type made once (Go
    /// `getApplicableIndexInfoForName`, checker.go:19419, per member).
    #[test]
    fn reduced_apparent_types_and_index_members_of_union_properties() {
        const SOURCE: &str = r#"
interface A { a: string }
interface B { [k: string]: number }
interface C { [k: string]: boolean }
interface D { [k: `x${string}`]: null }
interface E { [k: `a${string}`]: bigint }
type U = A | B | C | D | E;
type M = Record<"a" | "b", 1>;
type H<T> = { [K in keyof T]: T[K] };
type HA = H<string[]>;
type I = A & M;
"#;
        let got = with_alias_types(SOURCE, |c, types| {
            let same: Vec<bool> = types
                .iter()
                .map(|&t| {
                    let fast = c.get_reduced_apparent_type(t);
                    let reduced = c.get_reduced_type(t);
                    let apparent = c.get_apparent_type(reduced);
                    fast == c.get_reduced_type(apparent)
                })
                .collect();
            let u = types[0];
            let a = c.get_union_or_intersection_property(u, "a", false);
            let partial = a.check_flags() & CheckFlags::PARTIAL;
            let a_type = c.get_type_of_symbol(a);
            (same, partial, c.type_to_string(a_type))
        });
        assert_eq!(
            got,
            (
                vec![true; got.0.len()],
                CheckFlags::READ_PARTIAL | CheckFlags::WRITE_PARTIAL,
                "string | number | bigint | boolean".to_string(),
            )
        );
        assert!(got.0.len() >= 4);
    }

    /// `DeclarationSet::add` gives the list of Go `core.AppendIfUnique`
    /// (a scan per add), before and after the table takes over.
    #[test]
    fn declaration_set_keeps_the_append_if_unique_list() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut cases: Vec<Vec<Node>> = Vec::new();
        for (adds, distinct) in [
            (10, 4),
            (16, 16),
            (40, 16),
            (17, 17),
            (700, 300),
            (2000, 2000),
        ] {
            let nodes = (0..adds)
                .map(|_| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    let k = (seed >> 33) % distinct;
                    Node::of((k * 7 + 1) as u32)
                })
                .collect();
            cases.push(nodes);
        }
        // Every node distinct: the table is filled to its bound.
        cases.push((1..=64).map(Node::of).collect());
        for nodes in cases {
            let mut want: Vec<Node> = Vec::new();
            for &node in &nodes {
                if !want.contains(&node) {
                    want.push(node);
                }
            }
            let mut set = DeclarationSet::default();
            let mut got: SmallVec<[Node; 4]> = SmallVec::new();
            for &node in &nodes {
                set.add(&mut got, node, nodes.len());
            }
            assert_eq!(got.as_slice(), want.as_slice());
        }
    }

    /// `DeclarationSet::add` gives the `core.AppendIfUnique` list when the
    /// list grows past `len_hint`: the table doubles before it is more than
    /// half full (a full table would loop forever). `Node::NIL`, which marks
    /// a free slot, takes the scan and is listed once.
    #[test]
    fn declaration_set_grows_past_its_hint() {
        let mut nodes: Vec<Node> = (1..=300).map(Node::of).collect();
        nodes.extend((1..=300).step_by(7).map(Node::of));
        nodes.insert(40, Node::NIL);
        nodes.push(Node::NIL);
        let mut want: Vec<Node> = Vec::new();
        for &node in &nodes {
            if !want.contains(&node) {
                want.push(node);
            }
        }
        for len_hint in [0, 16, 40] {
            let mut set = DeclarationSet::default();
            let mut got: SmallVec<[Node; 4]> = SmallVec::new();
            for &node in &nodes {
                set.add(&mut got, node, len_hint);
                let used = set.slots.iter().filter(|slot| slot.is_some()).count();
                assert!(
                    used * 2 <= set.slots.len(),
                    "len_hint {len_hint}: {used} used"
                );
            }
            assert_eq!(got.as_slice(), want.as_slice(), "len_hint {len_hint}");
        }
    }

    /// `Node::NIL` added while the list is scanned, before the table takes
    /// over: the fill puts each other listed node in
    /// the table, NIL stays listed once, and the later adds of NIL and of
    /// listed nodes (the first 20 again) push nothing. NIL as the add that fills the table
    /// (the 16th node) too. Go `core.AppendIfUnique` (core.go:380) lists a
    /// nil element like any other.
    #[test]
    fn declaration_set_lists_nil_added_before_the_table() {
        for nil_at in [0, 3, DeclarationSet::SCAN - 1] {
            let mut nodes: Vec<Node> = (1..=100).map(Node::of).collect();
            nodes.insert(nil_at, Node::NIL);
            nodes.extend([Node::NIL, Node::of(50), Node::NIL, Node::of(100)]);
            nodes.extend((1..=20).map(Node::of));
            let mut want: Vec<Node> = Vec::new();
            for &node in &nodes {
                if !want.contains(&node) {
                    want.push(node);
                }
            }
            for len_hint in [0, 16, 200] {
                let mut set = DeclarationSet::default();
                let mut got: SmallVec<[Node; 4]> = SmallVec::new();
                for (i, &node) in nodes.iter().enumerate() {
                    set.add(&mut got, node, len_hint);
                    if i == DeclarationSet::SCAN {
                        assert!(!set.slots.is_empty(), "nil at {nil_at}: no table");
                    }
                }
                assert_eq!(
                    got.as_slice(),
                    want.as_slice(),
                    "nil at {nil_at}, len_hint {len_hint}"
                );
                let listed = got.iter().filter(|node| node.is_some()).count();
                let used = set.slots.iter().filter(|slot| slot.is_some()).count();
                assert_eq!(used, listed, "nil at {nil_at}, len_hint {len_hint}");
            }
        }
    }
}
