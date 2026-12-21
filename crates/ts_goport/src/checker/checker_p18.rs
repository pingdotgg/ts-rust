//! Port of Go `checker/checker.go` lines 15735-16703: qualified name
//! resolution, module exports and late binding, alias resolution, symbol
//! flags, and the type of a symbol (`getTypeOfSymbol` and its helpers,
//! `getTypeForVariableLikeDeclaration`).

use crate::prelude::*;
use goport_cell::map::HMap;
use goport_cell::table::NameMap;

// PORT: the state of the Go closure `visit` in `getExportsOfModuleWorker`.
// PERF: Go makes a table for each module that a walk visits, with the exports
// of all modules under it. So a chain of `export *` copies each name for each
// module above it. Here one list has the exports of all modules, in the order
// of the visits. What a visit adds to the list is the table of its module: of
// the exports with one name there, the first counts.
#[derive(Default)]
struct ExportWalk {
    /// The modules. 1 for one that a path without `export type *` reaches.
    visited: HMap<SymbolId, u32>,
    found: Vec<FoundExport>,
    /// The number of the last export with each name. The key is the bits of
    /// the name plus 1: the bits of the empty name are 0, which is no key.
    last: HMap<u32, u32>,
    /// The numbers of the exports whose name has an earlier export. A visit
    /// takes out each one that no table above its module can have.
    repeats: Vec<u32>,
    type_only_export_star_map: NameMap<StarExport>,
}

/// An export in the list of an `ExportWalk`. The first one has the number 1.
struct FoundExport {
    name: Name,
    symbol: SymbolId,
    /// The number of an earlier export with this name, or 0.
    before: u32,
}

// Go: checker/utilities.go:217 entityNameToString
// PORT: the checker wrapper `entityNameToString(name)` has the same snake
// name as the ast function `EntityNameToString(name, getTextOfNode)` that is
// already ported as `entity_name_to_string(name, Option<..>)`. To avoid the
// glob-import clash, this file calls the ast function with
// `scanner.GetTextOfNode`, which is exactly what the checker wrapper does.
fn checker_entity_name_to_string(name: Node) -> String {
    entity_name_to_string(name, Some(&get_text_of_node))
}

/// The error of `node`, an `export *` with an export `name` that `star`, one
/// before it in the module, has, too.
pub(crate) fn repeated_export_error(node: Node, star: Node, name: Name) -> Diagnostic {
    create_diagnostic_for_node(
        node,
        diag::Module_0_has_already_exported_a_member_named_1_Consider_explicitly_re_exporting_to_resolve_the_ambiguity,
        args![&get_text_of_node(star.module_specifier()), name],
    )
}

impl ExportWalk {
    fn add(&mut self, name: Name, symbol: SymbolId) {
        let number = self.found.len() as u32 + 1;
        let before = self.last.insert(name.0.bits() + 1, number).unwrap_or(0);
        if before != 0 {
            self.repeats.push(number);
        }
        self.found.push(FoundExport {
            name,
            symbol,
            before,
        });
    }

    fn export(&self, number: u32) -> &FoundExport {
        &self.found[number as usize - 1]
    }
}

// Go: checker/checker.go:16591 isNotReplacableByMethod
fn is_not_replacable_by_method(decl: Node) -> bool {
    !decl
        .symbol()
        .flags()
        .intersects(SymbolFlags::REPLACEABLE_BY_METHOD)
}

/// True when a type can give the name of a member of `symbol`: a question about
/// the syntax, the first part of `is_late_bindable_name`.
fn has_late_names(symbol: SymbolId, is_static: bool) -> bool {
    let is_late = |declaration| {
        let name = get_name_of_declaration(declaration);
        name.is_some() && is_late_bindable_ast(name)
    };
    let has_member = symbol.declarations().into_iter().any(|declaration| {
        get_members_of_declaration(declaration)
            .into_iter()
            .any(|member| is_static == has_static_modifier(member) && is_late(member))
    });
    has_member
        || is_static
            && symbol
                .exports()
                .get(INTERNAL_SYMBOL_NAME_ASSIGNMENT_DECLARATION)
                .declarations()
                .into_iter()
                .any(is_late)
}

impl Checker {
    // Go: checker/checker.go:16330 resolveQualifiedName
    pub fn resolve_qualified_name(
        &mut self,
        name: Node,
        left: Node,
        right: Node,
        meaning: SymbolFlags,
        ignore_errors: bool,
        location: Node,
    ) -> SymbolId {
        let mut namespace = self.resolve_entity_name(
            left,
            SymbolFlags::NAMESPACE,
            ignore_errors,
            false, /*dontResolveAlias*/
            location,
        );
        if namespace.is_nil() || node_is_missing(right) {
            return SymbolId::NIL;
        }
        if namespace == self.unknown_symbol {
            return namespace;
        }
        let value_declaration = namespace.value_declaration();
        if value_declaration.is_some()
            && is_in_js_file(value_declaration)
            && self.compiler_options.get_module_resolution_kind() != ModuleResolutionKind::BUNDLER
            && is_variable_declaration(value_declaration)
            && value_declaration.initializer().is_some()
            && self.is_common_js_require(value_declaration.initializer())
        {
            let module_name = value_declaration.initializer().arguments().get(0);
            let module_sym = self.resolve_external_module_name(
                module_name,
                module_name,
                false, /*ignoreErrors*/
                TypeId::NIL,
            );
            if module_sym.is_some() {
                let resolved_module_symbol = self
                    .resolve_external_module_symbol(module_sym, false /*dontResolveAlias*/);
                if resolved_module_symbol.is_some() {
                    namespace = resolved_module_symbol;
                }
            }
        }
        // PERF: The export lookups by the identifier's `Name`
        // compare ids; the text is read only for a diagnostic.
        let right_name = right.text_name();
        let exports = self.get_exports_of_symbol(namespace);
        let s = self.get_symbol(exports, right_name, meaning);
        let mut symbol = self.get_merged_symbol(s);
        if symbol.is_nil() && namespace.flags().intersects(SymbolFlags::ALIAS) {
            // `namespace` can be resolved further if there was a symbol merge with a re-export
            let resolved = self.resolve_alias(namespace);
            let exports = self.get_exports_of_symbol(resolved);
            let s = self.get_symbol(exports, right_name, meaning);
            symbol = self.get_merged_symbol(s);
        }
        if symbol.is_nil() {
            if !ignore_errors {
                let namespace_name =
                    self.get_fully_qualified_name(namespace, Node::NIL /*containingLocation*/);
                let declaration_name = declaration_name_to_string(right);
                let suggestion_for_nonexistent_module =
                    self.get_suggested_symbol_for_nonexistent_module(right, namespace);
                if suggestion_for_nonexistent_module.is_some() {
                    let suggestion = self.symbol_to_string(suggestion_for_nonexistent_module);
                    self.error(
                        right,
                        diag::X_0_has_no_exported_member_named_1_Did_you_mean_2,
                        args![namespace_name, declaration_name, suggestion],
                    );
                    return SymbolId::NIL;
                }
                let mut containing_qualified_name = Node::NIL;
                if is_qualified_name(name) {
                    containing_qualified_name = get_containing_qualified_name_node(name);
                }
                let can_suggest_typeof = self.global_object_type.is_some()
                    && meaning.intersects(SymbolFlags::TYPE)
                    && containing_qualified_name.is_some()
                    && !is_type_of_expression(containing_qualified_name.parent())
                    && self
                        .try_get_qualified_name_as_value(containing_qualified_name)
                        .is_some();
                if can_suggest_typeof {
                    self.error(
                        containing_qualified_name,
                        diag::X_0_refers_to_a_value_but_is_being_used_as_a_type_here_Did_you_mean_typeof_0,
                        args![checker_entity_name_to_string(containing_qualified_name)],
                    );
                    return SymbolId::NIL;
                }
                if meaning.intersects(SymbolFlags::NAMESPACE) {
                    if is_qualified_name(name.parent()) {
                        let exports = self.get_exports_of_symbol(namespace);
                        let s = self.get_symbol(exports, right_name, SymbolFlags::TYPE);
                        let exported_type_symbol = self.get_merged_symbol(s);
                        if exported_type_symbol.is_some() {
                            let qualified_right = name.parent().right();
                            let type_symbol_text = self.symbol_to_string(exported_type_symbol);
                            self.error(
                                qualified_right,
                                diag::Cannot_access_0_1_because_0_is_a_type_but_not_a_namespace_Did_you_mean_to_retrieve_the_type_of_the_property_1_in_0_with_0_1,
                                args![type_symbol_text, qualified_right.text()],
                            );
                            return SymbolId::NIL;
                        }
                    }
                }
                self.error(
                    right,
                    diag::Namespace_0_has_no_exported_member_1,
                    args![namespace_name, declaration_name],
                );
            }
        }
        symbol
    }

    // Go: checker/checker.go:16393 tryGetQualifiedNameAsValue
    pub fn try_get_qualified_name_as_value(&mut self, node: Node) -> SymbolId {
        let id = get_first_identifier(node);
        let mut symbol = self.resolve_name(
            id,
            id.text_name(),
            SymbolFlags::VALUE,
            None,  /*nameNotFoundMessage*/
            true,  /*isUse*/
            false, /*excludeGlobals*/
        );
        if symbol.is_nil() {
            return SymbolId::NIL;
        }
        let mut n = id;
        while is_qualified_name(n.parent()) {
            let t = self.get_type_of_symbol(symbol);
            symbol = self.get_property_of_type(t, n.parent().right().text());
            if symbol.is_nil() {
                return SymbolId::NIL;
            }
            n = n.parent();
        }
        symbol
    }

    // Go: checker/checker.go:16411 getSuggestedSymbolForNonexistentModule
    pub fn get_suggested_symbol_for_nonexistent_module(
        &mut self,
        name: Node,
        target_module: SymbolId,
    ) -> SymbolId {
        let exports = self.get_exports_of_module(target_module);
        let symbols: Vec<SymbolId> = exports.values().collect();
        self.get_spelling_suggestion_for_name(name.text(), &symbols, SymbolFlags::MODULE_MEMBER)
    }

    // Go: checker/checker.go:16415 getFullyQualifiedName
    pub fn get_fully_qualified_name(
        &mut self,
        symbol: SymbolId,
        containing_location: Node,
    ) -> String {
        let parent = symbol.parent();
        if parent.is_some() {
            let parent_name = self.get_fully_qualified_name(parent, containing_location);
            return parent_name + "." + &self.symbol_to_string(symbol);
        }
        self.symbol_to_string_ex(
            symbol,
            containing_location,
            SymbolFlags::ALL,
            SymbolFormatFlags::DO_NOT_INCLUDE_SYMBOL_CHAIN | SymbolFormatFlags::ALLOW_ANY_NODE_KIND,
        )
    }

    // Go: checker/checker.go:16422 getExportsOfSymbol
    pub fn get_exports_of_symbol(&mut self, symbol: SymbolId) -> SymbolTable {
        let flags = symbol.flags();
        if flags.intersects(SymbolFlags::LATE_BINDING_CONTAINER) {
            return self.get_resolved_members_or_exports_of_symbol(
                symbol,
                MembersOrExportsResolutionKind::RESOLVED_EXPORTS,
            );
        }
        if flags.intersects(SymbolFlags::MODULE) {
            return self.get_exports_of_module(symbol);
        }
        symbol.exports()
    }

    /// Not in Go. Some of the late members have the name of an early one, so
    /// this has more declarations than before. Its errors depend on who has
    /// asked for the table before the declarations are checked, and the check
    /// backwards does not show it. Properties of an interface with one type and
    /// the same modifiers have no such error.
    // PERF: in tanstack-router, `[GLOBAL_TSR]` and `$_TSR` of `Window` have the
    // same type. Without this test the program is checked two times.
    fn note_merged_members(&mut self, early: SymbolTable, late: SymbolTable, merged: SymbolTable) {
        if !self.is_fast() {
            return;
        }
        let is_typed_property = |node: Node| {
            is_property_signature_declaration(node)
                && is_interface_declaration(node.parent())
                && node.type_().is_some()
        };
        for (name, _) in late {
            if early.get(name).is_nil() {
                continue;
            }
            let member = merged.get(name);
            let declarations = member.declarations();
            let have_types = declarations.iter().all(|&node| is_typed_property(node));
            // The `prototype` of a class has no declaration.
            if declarations.is_empty() || !have_types || self.job.is_in_callback() {
                self.reach_limit();
                continue;
            }
            // It reports no error, so it belongs to no file.
            let test = move |c: &mut Checker| {
                if !c.has_equal_declarations(member) {
                    c.reach_limit();
                }
            };
            self.add_deferred_diagnostic(Node::NIL, Rc::new(test));
        }
    }

    /// True when the declarations of a property have one type and the same
    /// modifiers.
    fn has_equal_declarations(&mut self, property: SymbolId) -> bool {
        let declarations = property.declarations();
        let first = declarations[0];
        let t = self.get_widened_type_for_variable_like_declaration(first, false);
        declarations.iter().skip(1).all(|&node| {
            self.are_declaration_flags_identical(first, node) && {
                let other = self.get_widened_type_for_variable_like_declaration(node, false);
                self.is_type_identical_to(t, other)
            }
        })
    }

    // Go: checker/checker.go:16432 getResolvedMembersOrExportsOfSymbol
    pub fn get_resolved_members_or_exports_of_symbol(
        &mut self,
        symbol: SymbolId,
        resolution_kind: MembersOrExportsResolutionKind,
    ) -> SymbolTable {
        let is_static = resolution_kind == MembersOrExportsResolutionKind::RESOLVED_EXPORTS;
        let table = self
            .members_and_exports_links(symbol)
            .table(resolution_kind);
        let mut resolved = self.get_final(table);
        if resolved.is_some() {
            return resolved;
        }
        resolved = self.get(table);
        if resolved.is_some() && self.is_unfinished(table) {
            // The type of a late name asks for the table that shall have it.
            // Who starts with the type gets another answer. No silent sign, as
            // in `get_enum_member_value`.
            self.reach_limit();
        }
        if resolved.is_nil() {
            let mut early_symbols = symbol.exports();
            if !is_static {
                early_symbols = symbol.members();
            }
            let is_module = is_static && symbol.flags().intersects(SymbolFlags::MODULE);
            // PERF: nearly all symbols. The syntax alone gives this table.
            if !is_module && !has_late_names(symbol, is_static) {
                if early_symbols.len() == 0 {
                    return SymbolTable::NIL;
                }
                return self.set_final(table, early_symbols);
            }
            let frame = self.begin();
            if is_module {
                early_symbols = self.get_exports_of_module_worker(symbol).0;
            }
            // The early symbols can be seen while this runs.
            self.show_part(table, early_symbols);
            self.open_tables.push((symbol, resolution_kind));
            // fill in any as-yet-unresolved late-bound members.
            let mut late_symbols = SymbolTable::NIL;
            for decl in symbol.declarations() {
                for member in get_members_of_declaration(decl) {
                    if is_static == has_static_modifier(member) {
                        if self.has_late_bindable_name(member) {
                            self.begin_late_symbols(&mut late_symbols);
                            self.late_bind_member(symbol, early_symbols, late_symbols, member);
                        } else if self.has_late_bindable_index_signature(member) {
                            self.begin_late_symbols(&mut late_symbols);
                            self.late_bind_index_signature(symbol, early_symbols, late_symbols, member /* as LateBoundDeclaration | LateBoundBinaryExpressionDeclaration */);
                        }
                    }
                }
            }
            if is_static {
                let assignment_symbol = symbol
                    .exports()
                    .get(INTERNAL_SYMBOL_NAME_ASSIGNMENT_DECLARATION);
                if assignment_symbol.is_some() {
                    for member in assignment_symbol.declarations() {
                        if self.has_late_bindable_name(member) {
                            self.begin_late_symbols(&mut late_symbols);
                            self.late_bind_member(symbol, early_symbols, late_symbols, member);
                        }
                    }
                }
            }
            resolved = self.combine_symbol_tables(early_symbols, late_symbols);
            self.open_tables.pop();
            if late_symbols.is_some() && resolved.len() < early_symbols.len() + late_symbols.len() {
                self.note_merged_members(early_symbols, late_symbols, resolved);
            }
            resolved = self.settle_part(frame, table, resolved);
        } else if !self.open_tables.is_empty()
            && self.open_tables.contains(&(symbol, resolution_kind))
        {
            self.cycle_decides();
        }
        resolved
    }

    /// Makes the table of the late symbols before the first one of them.
    fn begin_late_symbols(&self, late_symbols: &mut SymbolTable) {
        if late_symbols.is_nil() {
            *late_symbols = SymbolTable::new(&self.heap);
            if self.has_frames() {
                // The late symbols, the links to them and the merged symbols
                // go out together with the table that has them.
                self.depends_on(self.now());
            }
        }
    }

    // Go: checker/checker.go:16507 lateBindMember
    // Performs late-binding of a dynamic member. This performs the same function for
    // late-bound members that `declareSymbol` in binder.ts performs for early-bound
    // members.
    //
    // If a symbol is a dynamic name from a computed property, we perform an additional "late"
    // binding phase to attempt to resolve the name for the symbol from the type of the computed
    // property's expression. If the type of the expression is a string-literal, numeric-literal,
    // or unique symbol type, we can use that type as the name of the symbol.
    //
    // For example, given:
    //
    //	const x = Symbol();
    //
    //	interface I {
    //	  [x]: number;
    //	}
    //
    // The binder gives the property `[x]: number` a special symbol with the name "__computed".
    // In the late-binding phase we can type-check the expression `x` and see that it has a
    // unique symbol type which we can then use as the name of the member. This allows users
    // to define custom symbols that can be used in the members of an object type.
    //
    // @param parent The containing symbol for the member.
    // @param earlySymbols The early-bound symbols of the parent.
    // @param lateSymbols The late-bound symbols of the parent.
    // @param decl The member to bind.
    pub fn late_bind_member(
        &mut self,
        parent: SymbolId,
        early_symbols: SymbolTable,
        late_symbols: SymbolTable,
        decl: Node,
    ) -> SymbolId {
        debug_assert!(
            decl.symbol().is_some(),
            "The member is expected to have a symbol."
        );
        let mut linked = self.linked_symbol(decl);
        if linked.check_flags().intersects(CheckFlags::LATE) && linked.parent() != parent {
            // A merge gave the declaration to two symbols. In Go only the one
            // that is asked first has the member.
            self.reach_limit();
        }
        if linked.is_nil() {
            // In the event we attempt to resolve the late-bound name of this member recursively,
            // fall back to the early-bound name of this member.
            linked = decl.symbol();
            self.set_unfinished_cycle(NodeSymbol(decl), linked);
            let decl_name = if is_binary_expression(decl) {
                decl.left()
            } else {
                decl.name()
            };
            let t = if is_element_access_expression(decl_name) {
                self.check_expression_cached(decl_name.argument_expression())
            } else {
                self.check_computed_property_name(decl_name)
            };
            if self.is_type_usable_as_property_name(t) {
                let member_name = self.get_property_name_from_type_as_name(t);
                let symbol_flags = decl.symbol().flags();
                // Get or add a late-bound symbol for the member. This allows us to merge late-bound accessor declarations.
                let mut late_symbol = late_symbols.get(&member_name);
                if late_symbol.is_nil() {
                    late_symbol =
                        self.new_symbol_ex(SymbolFlags::NONE, &member_name, CheckFlags::LATE);
                    late_symbols.set(&self.heap, &member_name, late_symbol);
                }
                // Report an error if there's a symbol declaration with the same name and conflicting flags.
                let early_symbol = early_symbols.get(&member_name);
                if late_symbol
                    .flags()
                    .intersects(get_excluded_symbol_flags(symbol_flags))
                {
                    // If we have an existing early-bound member, combine its declarations so that we can
                    // report an error at each declaration.
                    let declarations =
                        self.concat_lists(early_symbol.declarations(), late_symbol.declarations());
                    let mut name = self.go_name(member_name).into_owned();
                    if t.flags().intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
                        name = declaration_name_to_string(decl_name);
                    }
                    for d in declarations {
                        let name_of_declaration = get_name_of_declaration(d);
                        let location = if name_of_declaration.is_some() {
                            name_of_declaration
                        } else {
                            d
                        };
                        self.error(location, diag::Duplicate_identifier_0, args![&name]);
                    }
                    let location = if decl_name.is_some() { decl_name } else { decl };
                    self.error(location, diag::Duplicate_identifier_0, args![name]);
                    let late_flags = late_symbol.flags();
                    if late_flags.intersects(SymbolFlags::ACCESSOR)
                        && (late_flags & SymbolFlags::ACCESSOR)
                            != (symbol_flags & SymbolFlags::ACCESSOR)
                    {
                        late_symbol.add_flags(SymbolFlags::ACCESSOR);
                    }
                    late_symbol =
                        self.new_symbol_ex(SymbolFlags::NONE, &member_name, CheckFlags::LATE);
                }
                self.value_symbol_links(late_symbol)
                    .set_name_type(&self.heap, t);
                self.add_declaration_to_late_bound_symbol(late_symbol, decl, symbol_flags);
                if late_symbol.parent().is_nil() {
                    late_symbol.set_parent(parent);
                }
                linked = late_symbol;
            }
            linked = lazy::settle(|| self.link_symbol(decl, linked));
        }
        linked
    }

    // Go: checker/checker.go:16570 lateBindIndexSignature
    pub fn late_bind_index_signature(
        &mut self,
        parent: SymbolId,
        early_symbols: SymbolTable,
        late_symbols: SymbolTable,
        decl: Node,
    ) {
        // First, late bind the index symbol itself, if needed
        let mut index_symbol = late_symbols.get(INTERNAL_SYMBOL_NAME_INDEX);
        if index_symbol.is_nil() {
            let early = early_symbols.get(INTERNAL_SYMBOL_NAME_INDEX);
            if early.is_nil() {
                index_symbol = self.new_symbol_ex(
                    SymbolFlags::NONE,
                    INTERNAL_SYMBOL_NAME_INDEX,
                    CheckFlags::LATE,
                );
            } else {
                index_symbol = self.clone_symbol(early);
                // Without the marks of the binder, which has not seen `decl`.
                index_symbol.set_check_flags(CheckFlags::LATE);
                // `push` must not write into the list of `early`.
                index_symbol.set_declarations(self.list(&early.declarations()));
            }
            late_symbols.set(&self.heap, INTERNAL_SYMBOL_NAME_INDEX, index_symbol);
        }
        // Then just add the computed name as a late bound declaration
        // (note: unlike `addDeclarationToLateBoundSymbol` we do not set up a `.lateSymbol` on `decl`'s links,
        // since that would point at an index symbol and not a single property symbol, like most consumers would expect)
        if index_symbol.declarations().is_empty()
            || !decl
                .symbol()
                .flags()
                .intersects(SymbolFlags::REPLACEABLE_BY_METHOD)
        {
            index_symbol.set_declarations(index_symbol.declarations().push(&self.heap, decl));
        }
    }

    // Go: checker/checker.go:16598 addDeclarationToLateBoundSymbol
    // Adds a declaration to a late-bound dynamic member. This performs the same function for
    // late-bound members that `addDeclarationToSymbol` in binder.ts performs for early-bound
    // members.
    pub fn add_declaration_to_late_bound_symbol(
        &mut self,
        symbol: SymbolId,
        member: Node,
        symbol_flags: SymbolFlags,
    ) {
        debug_assert!(
            symbol.check_flags().intersects(CheckFlags::LATE),
            "Expected a late-bound symbol."
        );
        let late_symbol = self.late_bound_links(member.symbol()).late_symbol();
        let _ = self.set(late_symbol, symbol);
        let member_symbol_flags = member.symbol().flags();
        if symbol.declarations().is_empty()
            || !member_symbol_flags.intersects(SymbolFlags::REPLACEABLE_BY_METHOD)
        {
            symbol.add_flags(symbol_flags);
            symbol.set_declarations(symbol.declarations().push(&self.heap, member));
        } else if symbol
            .flags()
            .intersects(SymbolFlags::REPLACEABLE_BY_METHOD)
            && member_symbol_flags.intersects(SymbolFlags::METHOD)
        {
            // Remove all replacable-by-method members, along with their flags.
            let mut declarations: Vec<Node> = symbol
                .declarations()
                .into_iter()
                .filter(|&d| is_not_replacable_by_method(d))
                .collect();
            declarations.push(member);
            let old_flags = symbol.flags();
            // ts#64518 (Go N' checker.go:16492): the late-bound symbol stays transient.
            let mut flags = SymbolFlags::TRANSIENT;
            for &d in &declarations {
                flags |= d.symbol().flags();
            }
            if old_flags.intersects(SymbolFlags::ACCESSOR) {
                flags |= SymbolFlags::ACCESSOR;
            }
            symbol.set_declarations(self.list(&declarations));
            symbol.set_flags(flags);
        }
        if symbol_flags.intersects(SymbolFlags::VALUE) {
            set_value_declaration(&self.heap, symbol, member);
        }
    }

    // Go: checker/checker.go:16626 getMembersOfSymbol
    // Gets a SymbolTable containing both the early- and late-bound members of a symbol.
    //
    // For a description of late-binding, see `lateBindMember`.
    pub fn get_members_of_symbol(&mut self, symbol: SymbolId) -> SymbolTable {
        if symbol
            .flags()
            .intersects(SymbolFlags::LATE_BINDING_CONTAINER)
        {
            return self.get_resolved_members_or_exports_of_symbol(
                symbol,
                MembersOrExportsResolutionKind::RESOLVED_MEMBERS,
            );
        }
        symbol.members()
    }

    /// Go `links.typeOnlyExportStarMap[name]` of a module.
    pub fn type_only_export_star(&self, module: SymbolId, name: TableKey<'_>) -> Node {
        let links = self.find_module_symbol_links(module);
        // Nil for nearly all modules, also when their exports are known.
        let export_stars = self.get_optional(links.type_only_export_star_map());
        match name.name() {
            // Few modules have one.
            Some(name) if export_stars.is_some() => export_stars.get(name.0).declaration(),
            _ => Node::NIL,
        }
    }

    // Go: checker/checker.go:16633 getExportsOfModule
    pub fn get_exports_of_module(&mut self, module_symbol: SymbolId) -> SymbolTable {
        let links = self.module_symbol_links(module_symbol);
        // A circle of aliases in the search counts in `resolve_alias`.
        let mut exports = self.get_optional(links.resolved_exports());
        if exports.is_nil() {
            let frame = self.begin_fact(links.resolved_exports());
            let type_only_export_star_map;
            (exports, type_only_export_star_map) = self.get_exports_of_module_worker(module_symbol);
            if type_only_export_star_map.is_some() {
                let _ = self.set(links.type_only_export_star_map(), type_only_export_star_map);
            }
            exports = self.finish(frame, links.resolved_exports(), exports);
        }
        exports
    }

    /// True when the exports of the module are known, each has its id, and none
    /// was merged into another symbol.
    pub fn has_only_unmerged_exports(&self, module_symbol: SymbolId) -> bool {
        let links = self.find_module_symbol_links(module_symbol);
        let exports = self.get(links.resolved_exports());
        exports.is_some()
            && exports.values().all(|export| {
                export.check_flags().intersects(CheckFlags::HAS_ID)
                    && self.get_merged_symbol_without_id(export) == export
            })
    }

    // Go: checker/checker.go:16650 getExportsOfModuleWorker
    pub fn get_exports_of_module_worker(
        &mut self,
        mut module_symbol: SymbolId,
    ) -> (SymbolTable, NameMap<StarExport>) {
        let mut walk = ExportWalk::default();
        let mut original_module = SymbolId::NIL;
        if module_symbol.is_some() {
            let export_equals = module_symbol
                .exports()
                .get(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS);
            if self
                .resolve_symbol_ex(export_equals, false /*dontResolveAlias*/)
                .is_some()
            {
                original_module = module_symbol;
            }
        }
        // A module defined by an 'export=' consists of one export that needs to be resolved
        module_symbol =
            self.resolve_external_module_symbol(module_symbol, false /*dontResolveAlias*/);
        self.get_exports_of_module_worker_visit(&mut walk, module_symbol, Node::NIL, false);
        let first_exports = || walk.found.iter().filter(|export| export.before == 0);
        let exports = SymbolTable::with_capacity(&self.heap, first_exports().count());
        for export in first_exports() {
            exports.add(&self.heap, export.name, export.symbol);
        }
        // A CommonJS module defined by an 'export=' might also export typedefs, stored on the original module
        if original_module.is_some() && original_module.exports().len() > 1 {
            for symbol in original_module.exports().values() {
                let symbol_name = symbol.name();
                if symbol_name == INTERNAL_SYMBOL_NAME_EXPORT_EQUALS
                    || symbol_name == INTERNAL_SYMBOL_NAME_EXPORT_STAR
                {
                    continue;
                }
                let flags = self.get_symbol_flags(symbol);
                if flags.intersects(SymbolFlags::TYPE | SymbolFlags::NAMESPACE)
                    && !flags.intersects(SymbolFlags::VALUE)
                    && exports.get(symbol_name).is_nil()
                {
                    exports.set(&self.heap, symbol_name, symbol);
                }
            }
        }
        let mut stars = walk.type_only_export_star_map;
        if stars.is_some() {
            // Go `nonTypeOnlyNames`.
            let mut by_value: FxHashSet<Name> = FxHashSet::default();
            for (module, _) in walk.visited.iter().filter(|&(_, by_value)| by_value != 0) {
                by_value.extend(module.exports().iter().map(|(name, _)| name));
            }
            if stars.iter().any(|(name, _)| by_value.contains(&Name(name))) {
                // PERF: `NameMap::remove` is slow for many names.
                let all = stars;
                stars = NameMap::new(&self.heap, 0);
                for (name, star) in all {
                    if !by_value.contains(&Name(name)) {
                        stars.set(&self.heap, name, star);
                    }
                }
            }
        }
        (exports, stars)
    }

    // Go: checker/checker.go:16657 getExportsOfModuleWorker.visit
    // Go: checker/checker.go:16738 extendExportSymbols
    // The ES6 spec permits export * declarations in a module to circularly reference the module itself. For example,
    // module 'a' can 'export * from "b"' and 'b' can 'export * from "a"' without error.
    fn get_exports_of_module_worker_visit(
        &mut self,
        walk: &mut ExportWalk,
        symbol: SymbolId,
        export_star: Node,
        under_type_only: bool,
    ) {
        let exports = symbol.exports();
        if exports.is_nil() {
            return;
        }
        let is_type_only_star = export_star.is_some() && export_star.is_type_only();
        let is_type_only = under_type_only || is_type_only_star;
        // We might have visited this module via an 'export type *', and visiting
        // again with 'export *' will override the type-onlyness of its exports.
        let visited = walk.visited.get(symbol);
        if visited.is_none() || !is_type_only {
            walk.visited.insert(symbol, u32::from(!is_type_only));
        }
        if visited.is_some() {
            return;
        }
        let start = walk.found.len() as u32;
        for (name, export) in exports {
            // An `export *` does not take the default export.
            if export_star.is_nil() || !name.is_default_symbol_name() {
                walk.add(name, export);
            }
        }
        // All export * declarations are collected in an __export symbol by the binder
        let export_stars = exports.get(INTERNAL_SYMBOL_NAME_EXPORT_STAR).declarations();
        let nested = walk.found.len() as u32;
        // For each star, the length of the list before it.
        let mut star_starts: Vec<u32> = Vec::new();
        // Each star with a name that an earlier one has, and the earlier one.
        let mut conflicts: Vec<(Node, Node, Name)> = Vec::new();
        for node in export_stars {
            // PORT: Go `node.ModuleSpecifier()` panics for other kinds,
            // and the port `module_specifier()` returns nil. An export
            // specifier named with the byte 0xFE + "export" declares this
            // symbol too, and Go panics on it, so the port does too.
            if !matches!(
                node.kind(),
                SyntaxKind::ImportDeclaration
                    | SyntaxKind::JsImportDeclaration
                    | SyntaxKind::ExportDeclaration
                    | SyntaxKind::JsDocImportTag
            ) {
                go_panic(format!(
                    "Unhandled case in Node.ModuleSpecifier: {}",
                    crate::gostd::debug::kind_string(node.kind())
                ));
            }
            let import_attributes_type =
                self.get_type_from_import_attributes(get_import_attributes(node));
            let resolve = |c: &mut Self| {
                c.resolve_external_module_name(
                    node,
                    node.module_specifier(),
                    false, /*ignoreErrors*/
                    import_attributes_type,
                )
            };
            let resolved_module = if self.has_frames() && is_misplaced_alias(node) {
                self.report_to_reader(resolve)
            } else {
                resolve(self)
            };
            star_starts.push(walk.found.len() as u32);
            let mut kept = walk.repeats.len();
            self.get_exports_of_module_worker_visit(walk, resolved_module, node, is_type_only);
            // The repeats that the visit left are in the table of this star.
            for i in kept..walk.repeats.len() {
                let number = walk.repeats[i];
                let mut first = walk.export(number).before;
                if first <= nested {
                    // No earlier star has the name. It is in the table of
                    // this module when the module itself does not export it.
                    if first <= start {
                        walk.repeats[kept] = number;
                        kept += 1;
                    }
                    continue;
                }
                while walk.export(first).before > nested {
                    first = walk.export(first).before;
                }
                walk.found[number as usize - 1].before = first;
                let (target, source) = (walk.export(first).symbol, walk.export(number).symbol);
                let is_same = self.resolve_symbol(target) == self.resolve_symbol(source);
                let FoundExport { name, before, .. } = *walk.export(first);
                // It's not an error if the file with multiple `export *`s with duplicate names exports a member with that name itself
                if is_same || name == INTERNAL_SYMBOL_NAME_EXPORT_EQUALS || before > start {
                    continue;
                }
                let star = export_stars[star_starts.partition_point(|&at| at < first) - 1];
                conflicts.push((node, star, name));
            }
            walk.repeats.truncate(kept);
        }
        // Go reports after the last star, in the random order of its map
        // (diagnostics are sorted later). In a store the time counts: what the
        // later stars have read decides who needs the errors.
        for (node, star, name) in conflicts {
            // The check of a file asks only for the exports of the file. A walk
            // that had some of the modules before finds other errors here. It
            // comes from another module, or from the copy of this module for an
            // `import * as` (`clone_type_as_module_type`), in a circle.
            let file = node.parent();
            let is_own = export_star.is_nil()
                && is_source_file(file)
                && symbol == self.get_symbol_of_declaration(file);
            if is_own || !self.leave_repeated_export(node, star, name) {
                self.add_diagnostic(repeated_export_error(node, star, name));
            }
        }
        if is_type_only_star {
            let star = StarExport::alloc(&self.heap);
            star.set_declaration(export_star);
            if walk.type_only_export_star_map.is_nil() {
                walk.type_only_export_star_map = NameMap::new(&self.heap, 0);
            }
            let stars = walk.type_only_export_star_map;
            // An outer `export type *` sets all of these names again, but not the default export.
            if !under_type_only {
                for export in &walk.found[start as usize..] {
                    stars.set(&self.heap, export.name.0, star);
                }
            }
            if exports.contains(INTERNAL_SYMBOL_NAME_DEFAULT) {
                stars.set(&self.heap, Name::from(INTERNAL_SYMBOL_NAME_DEFAULT).0, star);
            }
        }
    }

    // Go: checker/checker.go:16758 ResolveAlias
    pub fn resolve_alias_exported(&mut self, symbol: SymbolId) -> (SymbolId, bool) {
        if symbol.is_nil() {
            return (SymbolId::NIL, false);
        }
        let resolved = self.resolve_alias(symbol);
        (resolved, resolved != self.unknown_symbol)
    }

    // Go: checker/checker.go:16769 resolveAlias
    // Resolve an alias symbol to the first target symbol in the resolution chain that includes some other
    // meaning. Pure aliases are eagerly resolved and any type-only markers are back-propagated to the original
    // symbol. The function panics if the argument is not a symbol with an alias meaning.
    // PERF: as `get_type_of_symbol`.
    pub fn resolve_alias(&mut self, symbol: SymbolId) -> SymbolId {
        if let Some(target) = self.known_alias_target(symbol) {
            return target;
        }
        self.resolve_alias_slow(symbol)
    }

    #[inline(never)]
    fn resolve_alias_slow(&mut self, symbol: SymbolId) -> SymbolId {
        if !symbol.flags().intersects(SymbolFlags::ALIAS) {
            panic!("Should only get alias here");
        }
        let links = self.alias_symbol_links(symbol);
        // Not a value that can still change, unless the alias is in a circle.
        let mut alias_target = self.get_optional(links.alias_target());
        if alias_target.is_nil() {
            let frame = self.begin_fact(links.alias_target());
            if !self.push_type_resolution(
                TypeSystemEntity::Symbol(symbol),
                TypeSystemPropertyName::ALIAS_TARGET,
            ) {
                lazy::touch();
                self.end(frame);
                return self.unknown_symbol;
            }
            let start = self.now();
            let node = self.get_declaration_of_alias_symbol(symbol);
            if node.is_nil() {
                panic!(
                    "Unexpected nil in resolveAlias for symbol: {}",
                    self.symbol_to_string(symbol)
                );
            }
            let effects = self.lasting_effects() + self.asks();
            let immediate_target =
                self.get_target_of_alias_declaration(node, false /*dontRecursivelyResolve*/);
            // PERF: Go searches for the target again in
            // `getImmediateAliasedSymbol` and `getTypeOfAlias`. A search that
            // changed nothing and saw no half made members gives the same
            // answer again (`kept_alias_target`).
            let repeats = effects == self.lasting_effects() + self.asks()
                && !self.shows_part()
                && self.serialization_level < MAX_SERIALIZATION_LEVEL;
            let mut target = immediate_target;
            if is_non_local_alias(
                target,
                SymbolFlags::VALUE | SymbolFlags::TYPE | SymbolFlags::NAMESPACE,
            ) {
                // When the target is a pure alias, we transitively resolve and propagate any typeOnlyDeclaration
                target = self.resolve_indirection_alias(symbol, target);
            }
            alias_target = if target.is_some() {
                target
            } else {
                self.unknown_symbol
            };
            if self.pop_type_resolution() {
                if repeats && immediate_target.is_some() && self.names_are_final() {
                    let kept = links.kept_target();
                    let _ = kept.put(immediate_target, self.has_frames());
                }
                if self.waits_for_older(start) {
                    // The members of a module are computed now, and they ask
                    // for this alias. For who starts here the alias is in a
                    // circle, and Go reports that.
                    self.first_decides();
                }
                alias_target = self.finish(frame, links.alias_target(), alias_target);
            } else {
                // The text of the error can ask for the target.
                let _ = self.set(links.alias_target(), alias_target);
                let symbol_text = self.symbol_to_string(symbol);
                self.error(
                    node,
                    diag::Circular_definition_of_import_alias_0,
                    args![symbol_text],
                );
                alias_target = self.finish(frame, links.alias_target(), self.unknown_symbol);
            }
        }
        alias_target
    }

    /// PERF: not in Go. The target that `resolve_alias` found for `symbol`, or
    /// nil when a new search can give another answer or an error.
    pub(crate) fn kept_alias_target(&self, symbol: SymbolId) -> SymbolId {
        if !self.names_are_final() {
            return SymbolId::NIL;
        }
        self.find_alias_symbol_links(symbol).kept_target().plain()
    }

    // Go: checker/checker.go:16796 resolveIndirectionAlias
    pub fn resolve_indirection_alias(&mut self, source: SymbolId, target: SymbolId) -> SymbolId {
        let resolved = self.resolve_alias(target);
        let result = self.get_merged_symbol(resolved);
        let target_type_only_declaration =
            self.get_optional(self.find_alias_symbol_links(target).type_only_declaration());
        if target_type_only_declaration.is_some() {
            let source_declaration = self.alias_symbol_links(source).type_only_declaration();
            if self.get_optional(source_declaration).is_nil() {
                let _ = self.set(source_declaration, target_type_only_declaration);
            }
        }
        result
    }

    // Go: checker/checker.go:16806 tryResolveAlias
    pub fn try_resolve_alias(&mut self, symbol: SymbolId) -> SymbolId {
        let alias_target = self.find_alias_symbol_links(symbol).alias_target();
        if self.get(alias_target).is_some()
            || self.find_resolution_cycle_start_index(
                TypeSystemEntity::Symbol(symbol),
                TypeSystemPropertyName::ALIAS_TARGET,
            ) < 0
        {
            return self.resolve_alias(symbol);
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:16814 resolveAliasWithDeprecationCheck
    #[inline]
    pub fn resolve_alias_with_deprecation_check(
        &mut self,
        symbol: SymbolId,
        location: Node,
    ) -> SymbolId {
        if !symbol.flags().intersects(SymbolFlags::ALIAS) {
            return symbol;
        }
        self.resolve_used_alias(symbol, location)
    }

    fn resolve_used_alias(&mut self, mut symbol: SymbolId, location: Node) -> SymbolId {
        if self.is_deprecated_symbol(symbol)
            || self.get_declaration_of_alias_symbol(symbol).is_nil()
        {
            return symbol;
        }
        let target_symbol = self.resolve_alias(symbol);
        if target_symbol == self.unknown_symbol {
            return target_symbol;
        }
        while symbol.flags().intersects(SymbolFlags::ALIAS) {
            let target = self.get_immediate_aliased_symbol(symbol);
            if target.is_some() {
                if target == target_symbol {
                    break;
                }
                if !target.declarations().is_empty() {
                    if self.is_deprecated_symbol(target) {
                        self.add_deprecated_suggestion(
                            location,
                            &target.declarations(),
                            &target.name(),
                        );
                        break;
                    } else {
                        if symbol == target_symbol {
                            break;
                        }
                        symbol = target;
                    }
                }
            } else {
                break;
            }
        }
        target_symbol
    }

    // Go: checker/checker.go:16866 getSymbolFlags
    // Gets combined flags of a `symbol` and all alias targets it resolves to. `resolveAlias`
    // is typically recursive over chains of aliases, but stops mid-chain if an alias is merged
    // with another exported symbol, e.g.
    // ```ts
    // // a.ts
    // export const a = 0;
    // // b.ts
    // export { a } from "./a";
    // export type a = number;
    // // c.ts
    // import { a } from "./b";
    // ```
    // Calling `resolveAlias` on the `a` in c.ts would stop at the merged symbol exported
    // from b.ts, even though there is still more alias to resolve. Consequently, if we were
    // trying to determine if the `a` in c.ts has a value meaning, looking at the flags on
    // the local symbol and on the symbol returned by `resolveAlias` is not enough.
    // @returns SymbolFlags.All if `symbol` is an alias that ultimately resolves to `unknown`;
    // combined flags of all alias targets otherwise.
    pub fn get_symbol_flags(&mut self, symbol: SymbolId) -> SymbolFlags {
        self.get_symbol_flags_ex(
            symbol, false, /*excludeTypeOnlyMeanings*/
            false, /*excludeLocalMeanings*/
        )
    }

    // Go: checker/checker.go:16870 getSymbolFlagsEx
    pub fn get_symbol_flags_ex(
        &mut self,
        mut symbol: SymbolId,
        exclude_type_only_meanings: bool,
        exclude_local_meanings: bool,
    ) -> SymbolFlags {
        let mut seen_symbols: FxHashSet<SymbolId> = FxHashSet::default();
        let mut flags = SymbolFlags::NONE;
        if !exclude_local_meanings {
            flags = symbol.flags();
        }
        while symbol.flags().intersects(SymbolFlags::ALIAS) {
            if exclude_type_only_meanings && self.get_type_only_alias_declaration(symbol).is_some()
            {
                break;
            }
            let resolved = self.resolve_alias(symbol);
            let target = self.get_export_symbol_of_value_symbol_if_exported(resolved);
            if target == self.unknown_symbol {
                return SymbolFlags::ALL;
            }
            if target.flags().intersects(SymbolFlags::ALIAS) {
                // Optimization - try to avoid creating or adding to `seenSymbols` if possible
                if target == symbol || seen_symbols.contains(&target) {
                    break;
                }
                if seen_symbols.is_empty() {
                    seen_symbols.insert(symbol);
                }
                seen_symbols.insert(target);
            }
            flags |= target.flags();
            symbol = target;
        }
        flags
    }

    // Go: checker/checker.go:16900 getDeclarationOfAliasSymbol
    pub fn get_declaration_of_alias_symbol(&self, symbol: SymbolId) -> Node {
        symbol
            .declarations()
            .iter()
            .rev()
            .copied()
            .find(|&d| is_alias_symbol_declaration(d))
            .unwrap_or(Node::NIL)
    }

    // Go: checker/checker.go:16904 getTypeOfSymbolWithDeferredType
    pub fn get_type_of_symbol_with_deferred_type(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let cached = self.get(links.resolved_type());
        if cached.is_some() {
            return cached;
        }
        let frame = self.begin_fact(links.resolved_type());
        let deferred = self.find_deferred_symbol_links(symbol);
        let parent = deferred.parent();
        if parent.is_nil() {
            // Go reads `deferred.parent.flags`: a symbol of another checker
            // has no links here.
            // Go loads `parent.flags` (offset 0): addr=0x0 (checker.go:16813).
            crate::core::go_nil_dereference_at(0x0);
        }
        let constituents = deferred.constituents();
        let resolved_type = if parent.flags().intersects(TypeFlags::UNION) {
            self.get_union_type(&constituents)
        } else {
            self.get_intersection_type(&constituents)
        };
        self.finish(frame, links.resolved_type(), resolved_type)
    }

    // Go: checker/checker.go:16917 getWriteTypeOfSymbolWithDeferredType
    pub fn get_write_type_of_symbol_with_deferred_type(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let mut write_type = self.get(links.write_type());
        if write_type.is_nil() {
            let slot = links.new_write_type(&self.heap);
            let frame = self.begin_fact(slot);
            let deferred = self.find_deferred_symbol_links(symbol);
            let parent = deferred.parent();
            let write_constituents = deferred.write_constituents();
            write_type = if !write_constituents.is_empty() {
                if parent.flags().intersects(TypeFlags::UNION) {
                    self.get_union_type(&write_constituents)
                } else {
                    self.get_intersection_type(&write_constituents)
                }
            } else {
                self.get_type_of_symbol_with_deferred_type(symbol)
            };
            write_type = self.finish(frame, slot, write_type);
        }
        write_type
    }

    // Go: checker/checker.go:16937 getWriteTypeOfSymbol
    // Distinct write types come only from set accessors, but synthetic union and intersection
    // properties deriving from set accessors will either pre-compute or defer the union or
    // intersection of the writeTypes of their constituents.
    pub fn get_write_type_of_symbol(&mut self, symbol: SymbolId) -> TypeId {
        if symbol.is_nil() {
            // Go reads `symbol.CheckFlags` and panics on nil, for example
            // on the target of an instantiated symbol of another checker,
            // which has no links here.
            // Go loads `symbol.CheckFlags` (offset 4): addr=0x4 (checker.go:16843).
            crate::core::go_nil_dereference_at(0x4);
        }
        let check_flags = symbol.check_flags();
        let flags = symbol.flags();
        if check_flags.intersects(CheckFlags::SYNTHETIC_PROPERTY) {
            if check_flags.intersects(CheckFlags::DEFERRED_TYPE) {
                return self.get_write_type_of_symbol_with_deferred_type(symbol);
            }
            let links = self.value_symbol_links(symbol);
            let write_type = self.get(links.write_type());
            return if write_type.is_some() {
                write_type
            } else {
                self.get(links.resolved_type())
            };
        }
        if flags.intersects(SymbolFlags::PROPERTY) {
            let t = self.get_type_of_symbol(symbol);
            return self.remove_missing_type(t, flags.intersects(SymbolFlags::OPTIONAL));
        }
        if flags.intersects(SymbolFlags::ACCESSOR) {
            if check_flags.intersects(CheckFlags::INSTANTIATED) {
                return self.get_write_type_of_instantiated_symbol(symbol);
            }
            return self.get_write_type_of_accessors(symbol);
        }
        self.get_type_of_symbol(symbol)
    }

    // Go: checker/checker.go:16957 GetTypeOfSymbolAtLocation
    pub fn get_type_of_symbol_at_location(
        &mut self,
        symbol: SymbolId,
        mut location: Node,
    ) -> TypeId {
        let symbol = self.get_export_symbol_of_value_symbol_if_exported(symbol);
        if location.is_some() {
            // If we have an identifier or a property access at the given location, if the location is
            // an dotted name expression, and if the location is not an assignment target, obtain the type
            // of the expression (which will reflect control flow analysis). If the expression indeed
            // resolved to the given symbol, return the narrowed type.
            if (is_identifier(location) || is_private_identifier(location))
                && !(is_jsx_tag_name(location)
                    || is_jsx_attribute(location.parent())
                    || is_jsx_namespaced_name(location.parent()))
            {
                if is_right_side_of_qualified_name_or_property_access(location) {
                    location = location.parent();
                }
                if is_expression_node(location)
                    && (!is_assignment_target(location) || is_write_access(location))
                {
                    let t = if is_write_access(location)
                        && location.kind() == SyntaxKind::PropertyAccessExpression
                    {
                        self.check_property_access_expression(
                            location,
                            CheckMode::NORMAL,
                            true, /*writeOnly*/
                        )
                    } else {
                        self.get_type_of_expression(location)
                    };
                    let resolved_symbol = self.linked_symbol(location);
                    if self.get_export_symbol_of_value_symbol_if_exported(resolved_symbol) == symbol
                    {
                        return self.remove_optional_type_marker(t);
                    }
                }
            }
            if is_declaration_name(location)
                && is_set_accessor_declaration(location.parent())
                && self
                    .get_annotated_accessor_type_node(location.parent())
                    .is_some()
            {
                return self.get_write_type_of_accessors(location.parent().symbol());
            }
            // The location isn't a reference to the given symbol, meaning we're being asked
            // a hypothetical question of what type the symbol would have if there was a reference
            // to it at the given location. Since we have no control flow information for the
            // hypothetical reference (control flow information is created and attached by the
            // binder), we simply return the declared type of the symbol.
            if is_right_side_of_access_expression(location) && is_write_access(location.parent()) {
                return self.get_write_type_of_symbol(symbol);
            }
        }
        self.get_non_missing_type_of_symbol(symbol)
    }

    // Go: checker/checker.go:16996 getTypeOfSymbol
    // PERF: most calls end in this part, which needs no stack frame.
    pub fn get_type_of_symbol(&mut self, symbol: SymbolId) -> TypeId {
        // Each branch of the slow part starts with this read. A symbol of
        // another kind has the error type, also when its links have a type.
        const TYPED: SymbolFlags = SymbolFlags(
            (SymbolFlags::VALUE.0 | SymbolFlags::ALIAS.0) & !SymbolFlags::OBJECT_LITERAL.0,
        );
        if symbol.flags().intersects(TYPED)
            && let Some(t) = self.known_type_of_symbol(symbol)
        {
            return t;
        }
        self.get_type_of_symbol_slow(symbol)
    }

    #[inline(never)]
    fn get_type_of_symbol_slow(&mut self, symbol: SymbolId) -> TypeId {
        if symbol.is_nil() {
            // Go reads `symbol.CheckFlags` and panics on nil, for example
            // on the target of an instantiated symbol of another checker,
            // which has no links here.
            // Go loads `symbol.CheckFlags` (offset 4): addr=0x4 (checker.go:16902).
            crate::core::go_nil_dereference_at(0x4);
        }
        let (check_flags, flags) = (symbol.check_flags(), symbol.flags());
        if check_flags.intersects(CheckFlags::DEFERRED_TYPE) {
            return self.get_type_of_symbol_with_deferred_type(symbol);
        }
        if check_flags.intersects(CheckFlags::INSTANTIATED) {
            return self.get_type_of_instantiated_symbol(symbol);
        }
        if check_flags.intersects(CheckFlags::MAPPED) {
            return self.get_type_of_mapped_symbol(symbol);
        }
        if check_flags.intersects(CheckFlags::REVERSE_MAPPED) {
            return self.get_type_of_reverse_mapped_symbol(symbol);
        }
        if flags.intersects(SymbolFlags::ACCESSOR) {
            return self.get_type_of_accessors(symbol);
        }
        if flags.intersects(SymbolFlags::VARIABLE | SymbolFlags::PROPERTY) {
            return self.get_type_of_variable_or_parameter_or_property(symbol);
        }
        if flags.intersects(
            SymbolFlags::FUNCTION
                | SymbolFlags::METHOD
                | SymbolFlags::CLASS
                | SymbolFlags::ENUM
                | SymbolFlags::VALUE_MODULE,
        ) {
            return self.get_type_of_func_class_enum_module(symbol);
        }
        if flags.intersects(SymbolFlags::ENUM_MEMBER) {
            return self.get_type_of_enum_member(symbol);
        }
        if flags.intersects(SymbolFlags::ALIAS) {
            return self.get_type_of_alias(symbol);
        }
        self.error_type
    }

    // Go: checker/checker.go:17027 getNonMissingTypeOfSymbol
    pub fn get_non_missing_type_of_symbol(&mut self, symbol: SymbolId) -> TypeId {
        let t = self.get_type_of_symbol(symbol);
        let is_optional = symbol.flags().intersects(SymbolFlags::OPTIONAL);
        self.remove_missing_type(t, is_optional)
    }

    // Go: checker/checker.go:17031 getTypeOfInstantiatedSymbol
    pub fn get_type_of_instantiated_symbol(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let cached = self.get(links.resolved_type());
        if cached.is_some() {
            return cached;
        }
        let light = self.begin_light();
        let (target, mapper) = (links.target(), links.mapper());
        let t = self.get_type_of_symbol(target);
        let resolved_type = if self.has_variables_in_alias_only(t) {
            self.type_with_alias(t, mapper, target.value_declaration())
        } else {
            self.instantiate_type(t, mapper)
        };
        let resolved_type = self.set(links.resolved_type(), resolved_type);
        self.end_light(light);
        resolved_type
    }

    /// True for `A<T>` of `type A<T> = 1 | 2`. An instantiation changes only
    /// the arguments of the alias (`read_alias`).
    #[inline]
    pub(crate) fn has_variables_in_alias_only(&mut self, t: TypeId) -> bool {
        let alias = t.alias();
        alias.is_some()
            && !alias.type_arguments().is_empty()
            && !self.could_contain_type_variables(t)
            && self.has_variables(alias)
    }

    #[inline(never)]
    fn has_variables(&mut self, alias: TypeAliasId) -> bool {
        let mut arguments = alias.type_arguments().into_iter();
        arguments.any(|t| self.could_contain_type_variables(t))
    }

    // Go: checker/checker.go:17039 getWriteTypeOfInstantiatedSymbol
    pub fn get_write_type_of_instantiated_symbol(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let cached = self.get(links.write_type());
        if cached.is_some() {
            return cached;
        }
        let slot = links.new_write_type(&self.heap);
        let frame = self.begin_fact(slot);
        let (target, mapper) = (links.target(), links.mapper());
        let t = self.get_write_type_of_symbol(target);
        let write_type = self.instantiate_type(t, mapper);
        self.finish(frame, slot, write_type)
    }

    // Go: checker/checker.go:17047 getTypeOfVariableOrParameterOrProperty
    pub fn get_type_of_variable_or_parameter_or_property(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let cached = self.get(links.resolved_type());
        if cached.is_some() {
            return cached;
        }
        let frame = self.begin_fact(links.resolved_type());
        let t = self.get_type_of_variable_or_parameter_or_property_worker(symbol);
        if t.is_nil() {
            panic!("Unexpected nil type");
        }
        // For a contextually typed parameter it is possible that a type has already
        // been assigned (in assignTypeToParameterAndFixTypeParameters), and we want
        // to preserve this type. In fact, we need to _prefer_ that type, but it won't
        // be assigned until contextual typing is complete, so we need to defer in
        // cases where contextual typing may take place.
        // The worker can set resolved_type.
        if self.get(links.resolved_type()).is_nil()
            && !self.is_parameter_of_context_sensitive_signature(symbol)
        {
            return self.finish(frame, links.resolved_type(), t);
        }
        let winner = self.end_known(frame, links.resolved_type());
        if self.has_frames() && !self.is_parameter_of_context_sensitive_signature(symbol) {
            if winner.is_some() {
                return winner;
            }
            if self.get(links.resolved_type()) != t {
                // The value needs itself, and a call hides that from the
                // resolution stack. Go gives `t` to who asks first, and the
                // value of the computation inside of this one to all others.
                // Both are private, so each file that asks comes here.
                self.first_decides();
            }
        }
        t
    }

    // Go: checker/checker.go:17067 isParameterOfContextSensitiveSignature
    pub fn is_parameter_of_context_sensitive_signature(&mut self, symbol: SymbolId) -> bool {
        let mut decl = symbol.value_declaration();
        if decl.is_nil() {
            return false;
        }
        if is_binding_element(decl) {
            decl = walk_up_binding_elements_and_patterns(decl);
        }
        if is_parameter_declaration(decl) {
            return self.is_context_sensitive_function_or_object_literal_method(decl.parent());
        }
        false
    }

    // Go: checker/checker.go:17081 getTypeOfVariableOrParameterOrPropertyWorker
    pub fn get_type_of_variable_or_parameter_or_property_worker(
        &mut self,
        symbol: SymbolId,
    ) -> TypeId {
        // Handle prototype property
        if symbol.flags().intersects(SymbolFlags::PROTOTYPE) {
            return self.get_type_of_prototype_property(symbol);
        }
        // CommonsJS require and module both have type any.
        if symbol == self.require_symbol {
            return self.any_type;
        }
        let declaration = symbol.value_declaration();
        go_assert!(declaration.is_some());
        if is_source_file(declaration) && is_json_source_file(declaration) {
            let statements = declaration.statements();
            if statements.is_empty() {
                return self.empty_object_type;
            }
            let t = self.check_expression(statements.get(0).expression());
            let t = self.get_widened_literal_type(t);
            return self.get_widened_type(t);
        }
        // Handle variable, parameter or property
        if !self.push_type_resolution(
            TypeSystemEntity::Symbol(symbol),
            TypeSystemPropertyName::TYPE,
        ) {
            return self.report_circularity_error(symbol);
        }
        if symbol.flags().intersects(SymbolFlags::MODULE_EXPORTS) {
            if self.has_frames() {
                self.job.asks_for_exports(symbol);
            }
            if symbol.name() == "exports" {
                let value_declaration_symbol = symbol.value_declaration().symbol();
                let module_symbol = self.resolve_external_module_symbol(
                    value_declaration_symbol,
                    false, /*dontResolveAlias*/
                );
                return self.get_type_of_symbol(module_symbol);
            }
            return self.new_anonymous_type(symbol, symbol.members(), &[], &[], &[]);
        }
        let result = match declaration.kind() {
            SyntaxKind::Parameter
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::PropertySignature
            | SyntaxKind::VariableDeclaration
            | SyntaxKind::BindingElement => {
                // only report diagnostics for context-insensitive parameters - context-sensitive ones may have their type fixed to something else
                let report_errors = !self.is_parameter_of_context_sensitive_signature(symbol);
                self.get_widened_type_for_variable_like_declaration(declaration, report_errors)
            }
            SyntaxKind::PropertyAssignment => {
                self.check_property_assignment(declaration, CheckMode::NORMAL)
            }
            SyntaxKind::ShorthandPropertyAssignment => {
                self.check_shorthand_property_assignment(
                    declaration,
                    true, /*inDestructuringPattern*/
                    CheckMode::NORMAL,
                )
            }
            SyntaxKind::MethodDeclaration => {
                self.check_object_literal_method(declaration, CheckMode::NORMAL)
            }
            SyntaxKind::ExportAssignment => {
                if declaration.type_().is_some() {
                    self.get_type_from_type_node(declaration.type_())
                } else {
                    let t = self.check_expression_cached(declaration.expression());
                    self.widen_type_for_variable_like_declaration(
                        t,
                        declaration,
                        false, /*reportErrors*/
                    )
                }
            }
            SyntaxKind::BinaryExpression | SyntaxKind::CallExpression => {
                self.get_widened_type_for_assignment_declaration(symbol)
            }
            SyntaxKind::JsxAttribute => self.check_jsx_attribute(declaration, CheckMode::NORMAL),
            SyntaxKind::EnumMember => self.get_type_of_enum_member(symbol),
            kind => panic!(
                "Unhandled case in getTypeOfVariableOrParameterOrPropertyWorker: Kind{:?}",
                kind
            ),
        };
        if !self.pop_type_resolution() {
            return self.report_circularity_error(symbol);
        }
        result
    }

    // Go: checker/checker.go:17150 getWidenedTypeForVariableLikeDeclaration
    // Return the type associated with a variable, parameter, or property declaration. In the simple case this is the type
    // specified in a type annotation or inferred from an initializer. However, in the case of a destructuring declaration it
    // is a bit more involved. For example:
    //
    //	var [x, s = ""] = [1, "one"];
    //
    // Here, the array literal [1, "one"] is contextually typed by the type [any, string], which is the implied type of the
    // binding pattern [x, s = ""]. Because the contextual type is a tuple type, the resulting type of [1, "one"] is the
    // tuple type [number, string]. Thus, the type inferred for 'x' is number and the type inferred for 's' is string.
    pub fn get_widened_type_for_variable_like_declaration(
        &mut self,
        declaration: Node,
        report_errors: bool,
    ) -> TypeId {
        let t = self.get_type_for_variable_like_declaration(
            declaration,
            true, /*includeOptionality*/
            CheckMode::NORMAL,
        );
        self.widen_type_for_variable_like_declaration(t, declaration, report_errors)
    }

    // Go: checker/checker.go:17155 getTypeForVariableLikeDeclaration
    // Return the inferred type for a variable, parameter, or property declaration
    pub fn get_type_for_variable_like_declaration(
        &mut self,
        declaration: Node,
        include_optionality: bool,
        check_mode: CheckMode,
    ) -> TypeId {
        // A variable declared in a for..in statement is of type string, or of type keyof T when the
        // right hand expression is of a type parameter type.
        if is_variable_declaration(declaration) {
            let grand_parent = declaration.parent().parent();
            match grand_parent.kind() {
                SyntaxKind::ForInStatement => {
                    let t = self.check_expression_ex(
                        grand_parent.expression(),
                        check_mode, /*checkMode*/
                    );
                    let t = self.get_non_nullable_type_if_needed(t);
                    let index_type = self.get_index_type(t);
                    if index_type
                        .flags()
                        .intersects(TypeFlags::TYPE_PARAMETER | TypeFlags::INDEX)
                    {
                        return self.get_extract_string_type(index_type);
                    }
                    return self.string_type;
                }
                SyntaxKind::ForOfStatement => {
                    // checkRightHandSideOfForOf will return undefined if the for-of expression type was
                    // missing properties/signatures required to get its iteratedType (like
                    // [Symbol.iterator] or next). This may be because we accessed properties from anyType,
                    // or it may have led to an error inside getElementTypeOfIterable.
                    return self.check_right_hand_side_of_for_of(grand_parent);
                }
                _ => {}
            }
        } else if is_binding_element(declaration) {
            return self.get_type_for_binding_element(declaration);
        }
        let is_property = is_property_declaration(declaration)
            && !has_accessor_modifier(declaration)
            || is_property_signature_declaration(declaration);
        let is_optional = include_optionality && is_optional_declaration(declaration);
        // Use type from type annotation if one is present
        let declared_type = self.try_get_type_from_type_node(declaration);
        if is_catch_clause_variable_declaration_or_binding_element(declaration) {
            if declared_type.is_some() {
                // If the catch clause is explicitly annotated with any or unknown, accept it, otherwise error.
                if declared_type.flags().intersects(TypeFlags::ANY_OR_UNKNOWN) {
                    return declared_type;
                }
                return self.error_type;
            }
            // If the catch clause is not explicitly annotated, treat it as though it were explicitly
            // annotated with unknown or any, depending on useUnknownInCatchVariables.
            if self.use_unknown_in_catch_variables {
                return self.unknown_type;
            } else {
                return self.any_type;
            }
        }
        if declared_type.is_some() {
            return self.add_optionality_ex(declared_type, is_property, is_optional);
        }
        if self.no_implicit_any
            && is_variable_declaration(declaration)
            && !is_binding_pattern(declaration.name())
            && !self
                .get_combined_modifier_flags_cached(declaration)
                .intersects(ModifierFlags::EXPORT)
            && !declaration.flags().intersects(NodeFlags::AMBIENT)
        {
            // If --noImplicitAny is on or the declaration is in a Javascript file,
            // use control flow tracked 'any' type for non-ambient, non-exported var or let variables with no
            // initializer or a 'null' or 'undefined' initializer.
            let initializer = declaration.initializer();
            if !self
                .get_combined_node_flags_cached(declaration)
                .intersects(NodeFlags::CONSTANT)
                && (initializer.is_nil() || self.is_null_or_undefined(initializer))
            {
                return self.auto_type;
            }
            // Use control flow tracked 'any[]' type for non-ambient, non-exported variables with an empty array
            // literal initializer.
            if initializer.is_some() && is_empty_array_literal(initializer) {
                return self.auto_array_type;
            }
        }
        if is_parameter_declaration(declaration) {
            if declaration.symbol().is_nil() {
                // parameters of function types defined in JSDoc in TS files don't have symbols
                return TypeId::NIL;
            }
            let fn_ = declaration.parent();
            // For a parameter of a set accessor, use the type of the get accessor if one is present
            if is_set_accessor_declaration(fn_) && self.has_bindable_name(fn_) {
                let accessor_symbol = self.get_symbol_of_declaration(declaration.parent());
                let getter = get_declaration_of_kind(accessor_symbol, SyntaxKind::GetAccessor);
                if getter.is_some() {
                    let getter_signature = self.get_signature_from_declaration(getter);
                    let this_parameter = self.get_accessor_this_parameter(fn_);
                    if this_parameter.is_some() && declaration == this_parameter {
                        // Use the type from the *getter*
                        debug_assert!(this_parameter.type_().is_nil());
                        return self.get_type_of_symbol(getter_signature.this_parameter());
                    }
                    return self.get_return_type_of_signature(getter_signature);
                }
            }
            let t = self.get_parameter_type_of_full_signature(fn_, declaration);
            if t.is_some() {
                return t;
            }
            // Use contextual parameter type if one is available
            let t = if declaration.symbol().name() == INTERNAL_SYMBOL_NAME_THIS {
                self.get_contextual_this_parameter_type(fn_)
            } else {
                self.get_contextually_typed_parameter_type(declaration)
            };
            if t.is_some() {
                return self.add_optionality_ex(t, false /*isProperty*/, is_optional);
            }
        }
        // Use the type of the initializer expression if one is present and the declaration is
        // not a parameter of a contextually typed function
        if declaration.initializer().is_some() {
            let initializer_type = self.check_declaration_initializer(
                declaration,
                check_mode,
                TypeId::NIL, /*contextualType*/
            );
            let t = self.widen_type_inferred_from_initializer(declaration, initializer_type);
            return self.add_optionality_ex(t, is_property, is_optional);
        }
        if self.no_implicit_any && is_property_declaration(declaration) {
            // We have a property declaration with no type annotation or initializer, in noImplicitAny mode or a .js file.
            // Use control flow analysis of this.xxx assignments in the constructor or static block to determine the type of the property.
            if !has_static_modifier(declaration) {
                let constructor = find_constructor_declaration(declaration.parent());
                let t = if constructor.is_some() {
                    self.get_flow_type_in_constructor(declaration.symbol(), constructor)
                } else if declaration
                    .modifier_flags()
                    .intersects(ModifierFlags::AMBIENT)
                {
                    self.get_type_of_property_in_base_class(declaration.symbol())
                } else {
                    TypeId::NIL
                };
                if t.is_nil() {
                    return TypeId::NIL;
                }
                return self.add_optionality_ex(t, true /*isProperty*/, is_optional);
            } else {
                let static_blocks: Vec<Node> = declaration
                    .parent()
                    .members()
                    .iter()
                    .filter(|&m| is_class_static_block_declaration(m))
                    .collect();
                let t = if !static_blocks.is_empty() {
                    self.get_flow_type_in_static_blocks(declaration.symbol(), &static_blocks)
                } else if declaration
                    .modifier_flags()
                    .intersects(ModifierFlags::AMBIENT)
                {
                    self.get_type_of_property_in_base_class(declaration.symbol())
                } else {
                    TypeId::NIL
                };
                if t.is_nil() {
                    return TypeId::NIL;
                }
                return self.add_optionality_ex(t, true /*isProperty*/, is_optional);
            }
        }
        if is_jsx_attribute(declaration) {
            // if JSX attribute doesn't have initializer, by default the attribute will have boolean value of true.
            // I.e <Elem attr /> is sugar for <Elem attr={true} />
            return self.true_type;
        }
        // If the declaration specifies a binding pattern and is not a parameter of a contextually
        // typed function, use the type implied by the binding pattern
        if is_binding_pattern(declaration.name()) {
            return self.get_type_from_binding_pattern(
                declaration.name(),
                false, /*includePatternInType*/
                true,  /*reportErrors*/
            );
        }
        // No type specified and nothing can be inferred
        TypeId::NIL
    }
}
