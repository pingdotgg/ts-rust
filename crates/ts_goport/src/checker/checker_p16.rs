//! Port of typescript-go `internal/checker/checker.go` lines 13929-14828.
//!
//! PORT: Go `c.error(...)` returns the `*ast.Diagnostic` it already added, and
//! some Go callers mutate it afterwards (`AddRelatedInfo`). Our `Diagnostic`
//! is owned, so most of those callers build the diagnostic with
//! `new_diagnostic_for_node`, finish it, then call `add_diagnostic`. Functions
//! that return the Go `*ast.Diagnostic` return a clone of the stored one.
//! Since tsgo#4825, `add` returns an equal stored diagnostic when there is one,
//! and Go compares the diagnostic before the caller changes it. The functions
//! that #4825 changed, and the helpers here whose change depends on a caller
//! value, add first and then change the stored diagnostic that `add` returns.

use crate::diagnostics::Message;
use crate::prelude::*;
use goport_cell::map::HSet;

/// The symbols of `merge_symbol` whose list of declarations no other symbol
/// has, so it can grow in place.
#[derive(Default)]
pub struct OwnDeclarations {
    symbols: HSet<SymbolId>,
    /// `Checker::symbol_count` after the last merge. A symbol that was made
    /// since then can have one of the lists, and in Go it does not see what
    /// `append` adds later.
    symbol_count: u32,
}

impl Checker {
    // Go: checker/checker.go:14316 errorSkippedOnNoEmit
    // PORT: Go sets the flag on the diagnostic that `c.error` returns: the stored
    // one (#4825: it can be an equal one added before). It returns that
    // diagnostic, but no caller uses it.
    pub fn error_skipped_on_no_emit(
        &mut self,
        location: Node,
        message: &'static Message,
        args: Vec<String>,
    ) {
        let diagnostic = new_diagnostic_for_node(location, message, args);
        if let Some(stored) = self.add_diagnostic(diagnostic) {
            stored.set_skipped_on_no_emit();
        }
    }

    // Go: checker/checker.go:14322 errorOrSuggestion
    pub fn error_or_suggestion(
        &mut self,
        is_error: bool,
        location: Node,
        message: &'static Message,
        args: Vec<String>,
    ) {
        self.add_error_or_suggestion(is_error, new_diagnostic_for_node(location, message, args));
    }

    // Go: checker/checker.go:14326 errorAndMaybeSuggestAwait
    // PORT: Go adds the related info to the diagnostic that `c.error` returns:
    // the stored one (#4825: it can be an equal one added before). `c.error` is
    // inlined so the related info goes on the stored diagnostic. The result is a
    // clone of it.
    pub fn error_and_maybe_suggest_await(
        &mut self,
        location: Node,
        maybe_missing_await: bool,
        message: &'static Message,
        args: Vec<String>,
    ) -> Diagnostic {
        let mut diagnostic = new_diagnostic_for_node(location, message, args);
        let related = maybe_missing_await.then(|| {
            create_diagnostic_for_node(location, diag::Did_you_forget_to_use_await, args![])
        });
        if self.keeps_error(&diagnostic) {
            let stored = self.add_error(diagnostic);
            stored.add_related_info(related);
            return stored.clone();
        }
        diagnostic.add_related_info(related);
        diagnostic
    }

    // Go: checker/checker.go:14334 addErrorOrSuggestion
    pub fn add_error_or_suggestion(&mut self, is_error: bool, diagnostic: Diagnostic) {
        if is_error {
            self.add_diagnostic(diagnostic);
        } else {
            let mut suggestion = diagnostic;
            suggestion.set_category(crate::diagnostics::Category::Suggestion);
            self.add_suggestion_diagnostic(suggestion);
        }
    }

    // Go: checker/checker.go:14344 IsDeprecatedDeclaration
    pub fn is_deprecated_declaration(&mut self, declaration: Node) -> bool {
        let flags = self.get_combined_node_flags_cached(declaration);
        is_deprecated_declaration_with_cached_flags(declaration, flags)
    }

    // Go: checker/checker.go:14348 addDeprecatedSuggestion
    pub fn add_deprecated_suggestion(
        &mut self,
        location: Node,
        declarations: &[Node],
        deprecated_entity: &str,
    ) -> Diagnostic {
        let diagnostic =
            new_diagnostic_for_node(location, diag::X_0_is_deprecated, args![deprecated_entity]);
        self.add_deprecated_suggestion_worker(declarations, diagnostic)
    }

    // Go: checker/checker.go:14353 addDeprecatedSuggestionWorker
    // PORT: takes the diagnostic by value. Go (#4825) returns
    // `c.addSuggestionDiagnostic(diagnostic)`, the stored diagnostic or the
    // discarded one. Here the result is a clone of it.
    pub fn add_deprecated_suggestion_worker(
        &mut self,
        declarations: &[Node],
        mut diagnostic: Diagnostic,
    ) -> Diagnostic {
        for &declaration in declarations {
            let deprecated_tag = get_js_doc_deprecated_tag(declaration);
            if deprecated_tag.is_some() {
                diagnostic.add_related_info(Some(new_diagnostic_for_node(
                    deprecated_tag,
                    diag::The_declaration_was_marked_as_deprecated_here,
                    args![],
                )));
                break;
            }
        }
        // Inlined `c.addSuggestionDiagnostic`, so the discarded diagnostic can be returned.
        if self.keeps_error(&diagnostic) {
            return self.add_suggestion(diagnostic).clone();
        }
        diagnostic
    }

    // Go: checker/checker.go:14364 isDeprecatedSymbol
    #[inline]
    pub fn is_deprecated_symbol(&mut self, symbol: SymbolId) -> bool {
        // This gives the parent an id, also when nobody needs it.
        let parent_symbol = self.get_parent_of_symbol(symbol);
        // PERF: nearly all symbols end here.
        !symbol.check_flags().intersects(CheckFlags::NO_DEPRECATION)
            && self.has_deprecated_declarations(symbol, parent_symbol)
    }

    fn has_deprecated_declarations(&mut self, symbol: SymbolId, parent_symbol: SymbolId) -> bool {
        let declarations = symbol.declarations();
        if parent_symbol.is_some() && declarations.len() > 1 {
            if parent_symbol.flags().intersects(SymbolFlags::INTERFACE) {
                for &d in &declarations {
                    if self.is_deprecated_declaration(d) {
                        return true;
                    }
                }
                return false;
            } else {
                for &d in &declarations {
                    if !self.is_deprecated_declaration(d) {
                        return false;
                    }
                }
                return true;
            }
        }
        let value_declaration = symbol.value_declaration();
        if value_declaration.is_some() && self.is_deprecated_declaration(value_declaration) {
            return true;
        }
        if declarations.is_empty() {
            return false;
        }
        for &d in &declarations {
            if !self.is_deprecated_declaration(d) {
                return false;
            }
        }
        true
    }

    // Go: checker/checker.go:14376 hasParseDiagnostics
    pub fn has_parse_diagnostics(&self, source_file: Node) -> bool {
        !source_file_info(source_file).diagnostics.is_empty()
    }

    // Go: checker/checker.go:14380 newSymbol
    pub fn new_symbol(&mut self, flags: SymbolFlags, name: impl Into<Name>) -> SymbolId {
        self.symbol_count += 1;
        let result = SymbolId::new(&self.heap, flags | SymbolFlags::TRANSIENT, name);
        self.own_symbol(result);
        result
    }

    // Go: checker/checker.go:14396 newSymbolEx
    pub fn new_symbol_ex(
        &mut self,
        flags: SymbolFlags,
        name: impl Into<Name>,
        check_flags: CheckFlags,
    ) -> SymbolId {
        let result = self.new_symbol(flags, name);
        result.set_check_flags(check_flags);
        result
    }

    // Go: checker/checker.go:14402 newParameter
    pub fn new_parameter(&mut self, name: &str, t: TypeId) -> SymbolId {
        let symbol = self.new_symbol(SymbolFlags::FUNCTION_SCOPED_VARIABLE, name);
        self.value_symbol_links(symbol).resolved_type().init(t);
        symbol
    }

    // Go: checker/checker.go:14408 newProperty
    pub fn new_property(&mut self, name: &str, t: TypeId) -> SymbolId {
        let symbol = self.new_symbol(SymbolFlags::PROPERTY, name);
        self.value_symbol_links(symbol).resolved_type().init(t);
        symbol
    }

    // Go: checker/checker.go:14414 combineSymbolTables
    pub fn combine_symbol_tables(
        &mut self,
        first: SymbolTable,
        second: SymbolTable,
    ) -> SymbolTable {
        if first.len() == 0 {
            return second;
        }
        if second.len() == 0 {
            return first;
        }
        let combined = SymbolTable::new(&self.heap);
        self.merge_symbol_table(combined, first, false, SymbolId::NIL);
        self.merge_symbol_table(combined, second, false, SymbolId::NIL);
        combined
    }

    // Go: checker/checker.go:14427 mergeSymbolTable
    pub fn merge_symbol_table(
        &mut self,
        target: SymbolTable,
        source: SymbolTable,
        unidirectional: bool,
        merged_parent: SymbolId,
    ) {
        for (id, source_symbol) in source {
            let target_symbol = target.get(id);
            let merged = if target_symbol.is_some() {
                self.merge_symbol(target_symbol, source_symbol, unidirectional)
            } else {
                self.get_merged_symbol(source_symbol)
            };
            if merged_parent.is_some() && target_symbol.is_some() {
                // If a merge was performed on the target symbol, set its parent to the merged parent that initiated the merge
                // of its exports. Otherwise, `merged` came only from `sourceSymbol` and can keep its parent:
                //
                // // a.ts
                // export interface A { x: number; }
                //
                // // b.ts
                // declare module "./a" {
                //   interface A { y: number; }
                //   interface B {}
                // }
                //
                // When merging the module augmentation into a.ts, the symbol for `A` will itself be merged, so its parent
                // should be the merged module symbol. But the symbol for `B` has only one declaration, so its parent should
                // be the module augmentation symbol, which contains its only declaration.
                if merged.flags().intersects(SymbolFlags::TRANSIENT) {
                    merged.set_parent(merged_parent);
                }
            }
            target.set(&self.heap, id, merged);
        }
    }

    // Go: checker/checker.go:14464 mergeSymbol
    /**
     * Note: if target is transient, then it is mutable, and mergeSymbol with both mutate and return it.
     * If target is not transient, mergeSymbol will produce a transient clone, mutate that and return it.
     */
    pub fn merge_symbol(
        &mut self,
        mut target: SymbolId,
        source: SymbolId,
        unidirectional: bool,
    ) -> SymbolId {
        self.merge_version += 1;
        let source_flags = source.flags();
        let target_flags = target.flags();
        if !target_flags.intersects(get_excluded_symbol_flags(source_flags))
            || (source_flags | target_flags).intersects(SymbolFlags::ASSIGNMENT)
        {
            if source == target {
                // This can happen when an export assigned namespace exports something also erroneously exported at the top level
                // See `declarationFileNoCrashOnExtraExportModifier` for an example
                return target;
            }
            // A transient target is changed in place (no clone).
            let in_place = target_flags.intersects(SymbolFlags::TRANSIENT);
            if !in_place {
                let resolved_target = self.resolve_symbol(target);
                if resolved_target == self.unknown_symbol {
                    return source;
                }
                let resolved_flags = resolved_target.flags();
                if !resolved_flags.intersects(get_excluded_symbol_flags(source_flags))
                    || (source_flags | resolved_flags).intersects(SymbolFlags::ASSIGNMENT)
                {
                    target = self.clone_symbol(resolved_target);
                    // The clone has the list of `resolved_target`.
                    self.own_declarations.symbols.remove(resolved_target);
                    self.own_declarations.symbol_count += 1;
                } else {
                    self.report_merge_symbol_error(target, source);
                    return source;
                }
            }
            // Javascript static-property-assignment declarations always merge, even though they are also values
            let target_flags = target.flags();
            if source_flags.intersects(SymbolFlags::VALUE_MODULE)
                && target_flags.intersects(SymbolFlags::VALUE_MODULE)
                && target_flags.intersects(SymbolFlags::CONST_ENUM_ONLY_MODULE)
                && !source_flags.intersects(SymbolFlags::CONST_ENUM_ONLY_MODULE)
            {
                // reset flag when merging instantiated module into value module that has only const enums
                target.set_flags(target_flags.without(SymbolFlags::CONST_ENUM_ONLY_MODULE));
            }
            let mut merged_flags = source_flags;
            if !target
                .flags()
                .intersects(SymbolFlags::CONST_ENUM_ONLY_MODULE)
            {
                merged_flags = merged_flags.without(SymbolFlags::CONST_ENUM_ONLY_MODULE);
            }
            // An in-place merge (a transient target: the
            // global and module augmentation merges of `initialize_checker`,
            // and `combine_symbol_tables` at check time) can make a property
            // in a resolved `properties` list optional, and then a stored
            // weak bit can be wrong. Rare: turn the weak bits off for the
            // rest of this checker (`weak_bits_off`).
            if in_place
                && merged_flags.intersects(SymbolFlags::OPTIONAL)
                && !target.flags().intersects(SymbolFlags::OPTIONAL)
            {
                self.weak_bits_off = true;
            }
            // Each worker of a store binds late names for itself, and `target`
            // can be a symbol of the start, which all have.
            let shared = in_place && self.foreign_nodes.is_some();
            // What the binder knows of the declarations of both.
            target.unmark(CheckFlags::PLAIN_DECLARATIONS.without(source.check_flags()));
            if shared {
                target.add_shared_declarations(&self.heap, merged_flags, source.declarations());
            } else {
                target.set_flags(target.flags() | merged_flags);
            }
            if source.value_declaration().is_some() {
                set_value_declaration(&self.heap, target, source.value_declaration());
            }
            if !shared {
                self.add_declarations(target, source.declarations());
            }
            if source.members().is_some() {
                let table = get_members(&self.heap, target);
                self.merge_symbol_table(table, source.members(), unidirectional, SymbolId::NIL);
                if unidirectional {
                    // `source` stays in use too.
                    self.mark_shared_members(source);
                    self.mark_shared_members(target);
                }
            }
            if source.exports().is_some() {
                let table = get_exports(&self.heap, target);
                self.merge_symbol_table(table, source.exports(), unidirectional, target);
            }
            // In a store the instances can be of other threads, and the program
            // is checked again (`get_resolved_members_or_exports_of_symbol`).
            if in_place && !shared {
                self.share_data_with_instances(target);
            }
            if !unidirectional {
                self.record_merged_symbol(target, source);
            }
        } else if target_flags.intersects(SymbolFlags::NAMESPACE_MODULE) {
            // Do not report an error when merging `var globalThis` with the built-in `globalThis`,
            // as we will already report a "Declaration name conflicts..." error, and this error
            // won't make much sense.
            if target != self.global_this_symbol {
                let first_declaration = get_first_declaration(source);
                let symbol_string = self.symbol_to_string(target);
                self.error(
                    get_name_of_declaration(first_declaration),
                    diag::Cannot_augment_module_0_with_value_exports_because_it_resolves_to_a_non_module_entity,
                    args![symbol_string],
                );
            }
        } else {
            self.report_merge_symbol_error(target, source);
        }
        target
    }

    /// Go `target.Declarations = append(target.Declarations, declarations...)`.
    // PERF: a list for each merge is n * n / 2 nodes for n augmentations of
    // one interface. So the list of a merged symbol grows in place.
    fn add_declarations(&mut self, target: SymbolId, declarations: Grow<Node>) {
        if self.own_declarations.symbol_count != self.symbol_count {
            self.own_declarations = OwnDeclarations {
                symbols: HSet::new(),
                symbol_count: self.symbol_count,
            };
        }
        let mut list = target.declarations();
        if self.own_declarations.symbols.contains(target) {
            for declaration in declarations {
                list = list.push(&self.heap, declaration);
            }
        } else {
            if !list.is_empty() && !declarations.is_empty() {
                self.own_declarations.symbols.insert(target);
            }
            list = self.concat_lists(list, declarations);
        }
        target.set_declarations(list);
    }

    // Go: checker/checker.go:14519 reportMergeSymbolError
    pub fn report_merge_symbol_error(&mut self, target: SymbolId, source: SymbolId) {
        let target_flags = target.flags();
        let source_flags = source.flags();
        let is_either_enum = target_flags.intersects(SymbolFlags::ENUM)
            || source_flags.intersects(SymbolFlags::ENUM);
        let is_either_block_scoped = target_flags.intersects(SymbolFlags::BLOCK_SCOPED_VARIABLE)
            || source_flags.intersects(SymbolFlags::BLOCK_SCOPED_VARIABLE);
        let message: &'static Message = if is_either_enum {
            diag::Enum_declarations_can_only_merge_with_namespace_or_other_enum_declarations
        } else if is_either_block_scoped {
            diag::Cannot_redeclare_block_scoped_variable_0
        } else {
            diag::Duplicate_identifier_0
        };
        // PORT: Go `ast.GetSourceFileOfNode(nil)` returns nil.
        let source_first = get_first_declaration(source);
        let target_first = get_first_declaration(target);
        let source_symbol_file = if source_first.is_some() {
            get_source_file_of_node(source_first)
        } else {
            Node::NIL
        };
        let target_symbol_file = if target_first.is_some() {
            get_source_file_of_node(target_first)
        } else {
            Node::NIL
        };
        let is_source_plain_js =
            is_plain_js_file(source_symbol_file, self.compiler_options.check_js);
        let is_target_plain_js =
            is_plain_js_file(target_symbol_file, self.compiler_options.check_js);
        let symbol_name = self.symbol_to_string(source);
        if !is_source_plain_js {
            self.add_duplicate_declaration_errors_for_symbols(
                source,
                message,
                &symbol_name,
                target,
            );
        }
        if !is_target_plain_js {
            self.add_duplicate_declaration_errors_for_symbols(
                target,
                message,
                &symbol_name,
                source,
            );
        }
    }

    // Go: checker/checker.go:14544 addDuplicateDeclarationErrorsForSymbols
    pub fn add_duplicate_declaration_errors_for_symbols(
        &mut self,
        target: SymbolId,
        message: &'static Message,
        symbol_name: &str,
        source: SymbolId,
    ) {
        for node in target.declarations() {
            self.add_duplicate_declaration_error(
                node,
                message,
                symbol_name,
                &source.declarations(),
            );
        }
    }

    // Go: checker/checker.go:14550 addDuplicateDeclarationError
    // PORT: Go changes the diagnostic that `lookupOrIssueError` returns. Since
    // #4825 that is the stored one: an equal diagnostic added before, or the new
    // one. Here the call is inlined so the loop changes the stored entry in
    // `c.diagnostics`. When the diagnostic is discarded, Go changes a diagnostic
    // that is not stored, so nothing is done here.
    pub fn add_duplicate_declaration_error(
        &mut self,
        node: Node,
        message: &'static Message,
        symbol_name: &str,
        related_nodes: &[Node],
    ) {
        let mut error_node = get_adjusted_node_for_error(node);
        if error_node.is_nil() {
            error_node = node;
        }
        // Inlined `c.lookupOrIssueError(errorNode, message, symbolName)`.
        let diagnostic = new_diagnostic_for_node(error_node, message, args![symbol_name]);
        if let Some(err) = self.add_diagnostic(diagnostic) {
            add_duplicate_declaration_related_info(err, error_node, symbol_name, related_nodes);
        }
    }
}

// PORT: loop body of Go `addDuplicateDeclarationError`, split out so it can
// run on either the stored or the new diagnostic.
fn add_duplicate_declaration_related_info(
    err: &mut Diagnostic,
    error_node: Node,
    symbol_name: &str,
    related_nodes: &[Node],
) {
    for &related_node in related_nodes {
        let adjusted_node = get_adjusted_node_for_error(related_node);
        if adjusted_node == error_node {
            continue;
        }
        let leading_message = create_diagnostic_for_node(
            adjusted_node,
            diag::X_0_was_also_declared_here,
            args![symbol_name],
        );
        let follow_on_message =
            create_diagnostic_for_node(adjusted_node, diag::X_and_here, args![]);
        if err.related_information().len() >= 5
            || err.related_information().iter().any(|d| {
                compare_diagnostics(d, &follow_on_message) == 0
                    || compare_diagnostics(d, &leading_message) == 0
            })
        {
            continue;
        }
        if err.related_information().is_empty() {
            err.add_related_info(Some(leading_message));
        } else {
            err.add_related_info(Some(follow_on_message));
        }
    }
}

// Go: checker/checker.go:14576 createDiagnosticForNode
pub fn create_diagnostic_for_node(
    node: Node,
    message: &'static Message,
    args: Vec<String>,
) -> Diagnostic {
    new_diagnostic_for_node(node, message, args)
}

// Go: checker/checker.go:14580 getAdjustedNodeForError
pub fn get_adjusted_node_for_error(node: Node) -> Node {
    let name = get_name_of_declaration(node);
    if name.is_some() {
        return name;
    }
    node
}

// Go: checker/checker.go:14592 getFirstDeclaration
fn get_first_declaration(symbol: SymbolId) -> Node {
    let declarations = symbol.declarations();
    if !declarations.is_empty() {
        return declarations[0];
    }
    Node::NIL
}

// Go: checker/checker.go:14599 getExcludedSymbolFlags
pub fn get_excluded_symbol_flags(flags: SymbolFlags) -> SymbolFlags {
    let mut result = SymbolFlags::NONE;
    if flags.intersects(SymbolFlags::BLOCK_SCOPED_VARIABLE) {
        result |= SymbolFlags::BLOCK_SCOPED_VARIABLE_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::FUNCTION_SCOPED_VARIABLE) {
        result |= SymbolFlags::FUNCTION_SCOPED_VARIABLE_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::PROPERTY) {
        result |= SymbolFlags::PROPERTY_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::ENUM_MEMBER) {
        result |= SymbolFlags::ENUM_MEMBER_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::FUNCTION) {
        result |= SymbolFlags::FUNCTION_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::CLASS) {
        result |= SymbolFlags::CLASS_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::INTERFACE) {
        result |= SymbolFlags::INTERFACE_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::REGULAR_ENUM) {
        result |= SymbolFlags::REGULAR_ENUM_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::CONST_ENUM) {
        result |= SymbolFlags::CONST_ENUM_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::VALUE_MODULE) {
        result |= SymbolFlags::VALUE_MODULE_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::METHOD) {
        result |= SymbolFlags::METHOD_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::GET_ACCESSOR) {
        result |= SymbolFlags::GET_ACCESSOR_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::SET_ACCESSOR) {
        result |= SymbolFlags::SET_ACCESSOR_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::TYPE_PARAMETER) {
        result |= SymbolFlags::TYPE_PARAMETER_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::TYPE_ALIAS) {
        result |= SymbolFlags::TYPE_ALIAS_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::ALIAS) {
        result |= SymbolFlags::ALIAS_EXCLUDES;
    }
    if flags.intersects(SymbolFlags::REPLACEABLE_BY_METHOD) {
        result = result.without(SymbolFlags::METHOD);
    }
    result
}

impl Checker {
    // Go: checker/checker.go:14655 cloneSymbol
    pub fn clone_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        let result = self.new_symbol_ex(
            symbol.flags(),
            symbol.name(),
            symbol.check_flags() & CheckFlags::PLAIN_DECLARATIONS,
        );
        // Force reallocation if anything is ever appended to declarations
        // PORT: `result` is not in `own_declarations`, so `merge_symbol`
        // gives it a new list, as the Go capacity-limited slice does.
        result.set_declarations(symbol.declarations());
        result.set_parent(symbol.parent());
        result.set_value_declaration(&self.heap, symbol.value_declaration());
        result.set_members(&self.heap, symbol.members().copy(&self.heap));
        result.set_exports(&self.heap, symbol.exports().copy(&self.heap));
        self.record_merged_symbol(result, symbol);
        result
    }

    // Go: checker/checker.go:14667 getMergedSymbol
    /// Go keys `mergedSymbols` by the id of the symbol, as `value_symbol_links`
    /// does, so a symbol that has no id gets a block id here. After that only
    /// a private name (the bind) gives a symbol of a file a global id.
    // PERF: this runs for each use of a name, and few symbols are merged. The
    // marks are in the symbol, so most calls ask no map. `MAYBE_MERGED` is the
    // sign of the flags: one test for both marks.
    #[inline]
    pub fn get_merged_symbol(&self, symbol: SymbolId) -> SymbolId {
        if symbol.check_flags().0.cast_signed() >= CheckFlags::HAS_ID.0.cast_signed() {
            return symbol;
        }
        self.get_merged_symbol_slow(symbol)
    }

    #[inline(never)]
    fn get_merged_symbol_slow(&self, symbol: SymbolId) -> SymbolId {
        if symbol.is_some() && !symbol.check_flags().intersects(CheckFlags::HAS_ID) {
            self.links.merged_ids.give_id(symbol);
            symbol.mark(CheckFlags::HAS_ID);
        }
        self.get_merged_symbol_without_id(symbol)
    }

    /// `get_merged_symbol` that gives no id: for a read that Go does not make.
    #[inline]
    pub(super) fn get_merged_symbol_without_id(&self, symbol: SymbolId) -> SymbolId {
        if !symbol.check_flags().intersects(CheckFlags::MAYBE_MERGED) {
            return symbol;
        }
        match self.get(Merged(symbol)) {
            SymbolId::NIL => symbol,
            merged => merged,
        }
    }

    // Go: checker/checker.go:14676 getParentOfSymbol
    pub fn get_parent_of_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        let parent = symbol.parent();
        if parent.is_some() {
            let late = self.get_late_bound_symbol(parent);
            return self.get_merged_symbol(late);
        }
        SymbolId::NIL
    }

    /// PERF: not in Go. False while the start of the checker fills the globals,
    /// and after a later merge: then a name can get another symbol. An answer
    /// about names is kept and used only while this is true.
    pub(crate) fn names_are_final(&self) -> bool {
        self.merge_version == self.merges_at_start
    }

    // Go: checker/checker.go:14683 recordMergedSymbol
    pub fn record_merged_symbol(&mut self, target: SymbolId, source: SymbolId) {
        self.merge_version += 1;
        lazy::change();
        let before = self.get(Merged(source));
        if self.foreign_nodes.is_some() {
            let _ = self.set(Merged(source), target);
        } else {
            // Go keeps the last target. At the start a pattern module can get
            // two, also in a store.
            Merged(source).store(self, target);
        }
        self.links.merged_ids.give_id(source);
        source.mark(CheckFlags::HAS_ID | CheckFlags::MAYBE_MERGED);
        if source
            .flags()
            .intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE)
        {
            // `source` gave its members to `before` too. Or `target` gave its
            // members to another symbol before this merge.
            let is_second = before.is_some() && before != target;
            if is_second {
                self.mark_shared_members(before);
            }
            if is_second || self.shares_members(target) {
                self.mark_shared_members(target);
            }
        }
    }

    /// No Go counterpart. Marks the last symbol that got the members of
    /// `symbol`: another symbol has the same members, and declarations that
    /// this one does not have. The late binding of the other one can then
    /// change members of types of this one (`merge_can_follow`).
    fn mark_shared_members(&mut self, mut symbol: SymbolId) {
        // A merge goes to a symbol that this checker made later, so this ends.
        loop {
            let merged = self.get_merged_symbol_without_id(symbol);
            if merged == symbol {
                break;
            }
            symbol = merged;
        }
        self.member_layouts.shared_members.insert(symbol);
        symbol.mark(CheckFlags::MAYBE_MERGED);
    }

    /// Can another symbol change the members of `symbol`? It was merged into
    /// the other one, or it has the mark of `mark_shared_members`.
    #[inline]
    pub(super) fn shares_members(&self, symbol: SymbolId) -> bool {
        symbol.check_flags().intersects(CheckFlags::MAYBE_MERGED)
            && (self.member_layouts.shared_members.contains(&symbol)
                || self.get(Merged(symbol)).is_some())
    }

    // Go: checker/checker.go:14687 getResolvedTarget (ts#64469)
    pub fn get_resolved_target(&mut self, symbol: SymbolId) -> SymbolId {
        let merged = self.get_merged_symbol(symbol);
        let resolved = self.resolve_symbol(merged);
        self.get_merged_symbol(resolved)
    }

    // Go: checker/checker.go:14691 getSymbolIfSameReference
    pub fn get_symbol_if_same_reference(&mut self, s1: SymbolId, s2: SymbolId) -> SymbolId {
        // ts#64469, Go N' checker.go:14646
        if self.get_resolved_target(s1) == self.get_resolved_target(s2) {
            return s1;
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:14698 getExportSymbolOfValueSymbolIfExported
    pub fn get_export_symbol_of_value_symbol_if_exported(&self, mut symbol: SymbolId) -> SymbolId {
        if symbol.is_some()
            && symbol.flags().intersects(SymbolFlags::EXPORT_VALUE)
            && symbol.export_symbol().is_some()
        {
            symbol = symbol.export_symbol();
        }
        self.get_merged_symbol(symbol)
    }

    // Go: checker/checker.go:14705 getSymbolOfDeclaration
    pub fn get_symbol_of_declaration(&mut self, node: Node) -> SymbolId {
        let symbol = node.symbol();
        if symbol.is_some() {
            let late = self.get_late_bound_symbol(symbol);
            return self.get_merged_symbol(late);
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:14715 getSymbolOfNode
    // Get the merged symbol for a node. If you know the node is a `Declaration`, it is more type safe to
    // use use `getSymbolOfDeclaration` instead.
    // PORT: Go reads `node.DeclarationData().Symbol`; `node.symbol()` is the
    // binder symbol stored for declaration nodes (nil for other nodes), the
    // same value Go `node.Symbol()` reads from `DeclarationData`.
    pub fn get_symbol_of_node(&mut self, node: Node) -> SymbolId {
        let symbol = node.symbol();
        if symbol.is_some() {
            let late = self.get_late_bound_symbol(symbol);
            return self.get_merged_symbol(late);
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:14723 getLateBoundSymbol
    // PERF: most calls take the early exit. It is inlined, and the rest is
    // out of line (`get_late_bound_symbol_slow`), so the exit saves and
    // restores no registers.
    #[inline]
    pub fn get_late_bound_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        if !symbol.flags().intersects(SymbolFlags::CLASS_MEMBER)
            || symbol.name() != INTERNAL_SYMBOL_NAME_COMPUTED
        {
            return symbol;
        }
        self.get_late_bound_symbol_slow(symbol)
    }

    /// `get_late_bound_symbol` after the early exit: `symbol` is a class
    /// member named `INTERNAL_SYMBOL_NAME_COMPUTED`.
    #[inline(never)]
    fn get_late_bound_symbol_slow(&mut self, symbol: SymbolId) -> SymbolId {
        let slot = self.late_bound_links(symbol).late_symbol();
        let mut late_symbol = self.get(slot);
        if late_symbol.is_nil() {
            let frame = self.begin();
            let declarations = symbol.declarations();
            let mut has_late_bindable = false;
            for &d in &declarations {
                if self.has_late_bindable_name(d) {
                    has_late_bindable = true;
                    break;
                }
            }
            if has_late_bindable {
                // force late binding of members/exports. This will set the late-bound symbol
                let parent = self.get_merged_symbol(symbol.parent());
                if parent.is_nil() {
                    // An expando member of an unknown target. Go reads
                    // `parent.flags`.
                    crate::core::go_nil_dereference_at(0x0);
                }
                if declarations.iter().any(|&d| has_static_modifier(d)) {
                    self.get_exports_of_symbol(parent);
                } else {
                    self.get_members_of_symbol(parent);
                }
                late_symbol = self.get(slot);
            }
            if late_symbol.is_nil() {
                late_symbol = self.set(slot, symbol);
            }
            self.end(frame);
        }
        late_symbol
    }

    // Go: checker/checker.go:14743 resolveSymbol
    pub fn resolve_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        self.resolve_symbol_ex(symbol, false /*dontResolveAlias*/)
    }

    // Go: checker/checker.go:14747 resolveSymbolEx
    pub fn resolve_symbol_ex(&mut self, symbol: SymbolId, dont_resolve_alias: bool) -> SymbolId {
        if !dont_resolve_alias
            && is_non_local_alias(
                symbol,
                SymbolFlags::VALUE | SymbolFlags::TYPE | SymbolFlags::NAMESPACE,
            )
        {
            return self.resolve_alias(symbol);
        }
        symbol
    }

    // Go: checker/checker.go:14754 getTargetOfImportEqualsDeclaration
    pub fn get_target_of_import_equals_declaration(&mut self, node: Node) -> SymbolId {
        // Node is ImportEqualsDeclaration | VariableDeclaration
        if is_variable_declaration(node)
            || node.module_reference().kind() == SyntaxKind::ExternalModuleReference
        {
            let mut module_reference = get_external_module_require_argument(node);
            if module_reference.is_nil() {
                module_reference = get_external_module_import_equals_declaration_expression(node);
            }
            let immediate = self.resolve_external_module_name(
                node,
                module_reference,
                false,       /*ignoreErrors*/
                TypeId::NIL, /*importAttributesType*/
            );
            let resolved =
                self.resolve_external_module_symbol(immediate, true /*dontResolveAlias*/);
            if resolved.is_some()
                && ModuleKind::NODE20 <= self.module_kind
                && self.module_kind <= ModuleKind::NODE_NEXT
            {
                let module_exports = self.get_export_of_module(
                    resolved,
                    INTERNAL_SYMBOL_NAME_MODULE_EXPORTS,
                    node,
                    true, /*dontResolveAlias*/
                );
                if module_exports.is_some() {
                    return module_exports;
                }
            }
            self.mark_symbol_of_alias_declaration_if_type_only(node, Node::NIL);
            return resolved;
        }
        let resolved =
            self.get_symbol_of_part_of_right_hand_side_of_import_equals(node.module_reference());
        self.check_and_report_error_for_resolving_import_alias_to_type_only_symbol(node, resolved);
        resolved
    }

    // Go: checker/checker.go:14777 resolveExternalModuleTypeByLiteral
    pub fn resolve_external_module_type_by_literal(&mut self, name: Node) -> TypeId {
        let module_sym = self.resolve_external_module_name(
            name,
            name,
            false,       /*ignoreErrors*/
            TypeId::NIL, /*importAttributesType*/
        );
        if module_sym.is_some() {
            let resolved_module_symbol =
                self.resolve_external_module_symbol(module_sym, false /*dontResolveAlias*/);
            if resolved_module_symbol.is_some() {
                return self.get_type_of_symbol(resolved_module_symbol);
            }
        }
        self.any_type
    }

    // Go: checker/checker.go:14789 getSymbolOfPartOfRightHandSideOfImportEquals
    // This function is only for imports with entity names
    pub fn get_symbol_of_part_of_right_hand_side_of_import_equals(
        &mut self,
        mut entity_name: Node,
    ) -> SymbolId {
        // There are three things we might try to look for. In the following examples,
        // the search term is enclosed in |...|:
        //
        //     import a = |b|; // Namespace
        //     import a = |b.c|; // Value, type, namespace
        //     import a = |b.c|.d; // Namespace
        if entity_name.kind() == SyntaxKind::Identifier
            && is_right_side_of_qualified_name_or_property_access(entity_name)
        {
            entity_name = entity_name.parent(); // QualifiedName
        }
        // Check for case 1 and 3 in the above example
        if entity_name.kind() == SyntaxKind::Identifier
            || entity_name.parent().kind() == SyntaxKind::QualifiedName
        {
            return self.resolve_entity_name(
                entity_name,
                SymbolFlags::NAMESPACE,
                false,     /*ignoreErrors*/
                true,      /*dontResolveAlias*/
                Node::NIL, /*location*/
            );
        }
        // Case 2 in above example
        // entityName.kind could be a QualifiedName or a Missing identifier
        go_assert!(entity_name.parent().kind() == SyntaxKind::ImportEqualsDeclaration);
        self.resolve_entity_name(
            entity_name,
            SymbolFlags::VALUE | SymbolFlags::TYPE | SymbolFlags::NAMESPACE,
            false,     /*ignoreErrors*/
            true,      /*dontResolveAlias*/
            Node::NIL, /*location*/
        )
    }

    // Go: checker/checker.go:14809 checkAndReportErrorForResolvingImportAliasToTypeOnlySymbol
    pub fn check_and_report_error_for_resolving_import_alias_to_type_only_symbol(
        &mut self,
        node: Node,
        resolved: SymbolId,
    ) {
        let module_reference = node.module_reference();
        let mut name = module_reference;
        loop {
            let type_only_declaration = self.get_type_only_declaration_of_entity_name(name);
            if type_only_declaration.is_some() {
                let is_export = node_kind_is(
                    type_only_declaration,
                    &[SyntaxKind::ExportSpecifier, SyntaxKind::ExportDeclaration],
                );
                let message: &'static Message = if is_export {
                    diag::An_import_alias_cannot_reference_a_declaration_that_was_exported_using_export_type
                } else {
                    diag::An_import_alias_cannot_reference_a_declaration_that_was_imported_using_import_type
                };
                let related_message: &'static Message = if is_export {
                    diag::X_0_was_exported_here
                } else {
                    diag::X_0_was_imported_here
                };
                // TODO: how to get name for export *?
                let mut name_text = "*".to_string();
                if !is_export_declaration(type_only_declaration) {
                    name_text = type_only_declaration.name().text().to_string();
                }
                // PORT: Go adds related info to the diagnostic returned by
                // `c.error`. Build, annotate, then add (see the file comment).
                let mut diagnostic = new_diagnostic_for_node(module_reference, message, args![]);
                diagnostic.add_related_info(Some(create_diagnostic_for_node(
                    type_only_declaration,
                    related_message,
                    args![name_text],
                )));
                self.add_diagnostic_then_related(diagnostic);
                break;
            }
            if is_identifier(name) {
                break;
            }
            name = name.left();
        }
    }

    // Go: checker/checker.go:14836 getTypeOnlyDeclarationOfEntityName
    pub fn get_type_only_declaration_of_entity_name(&mut self, name: Node) -> Node {
        let symbol = self.resolve_entity_name(
            name,
            SymbolFlags::VALUE | SymbolFlags::TYPE | SymbolFlags::NAMESPACE,
            true,      /*ignoreErrors*/
            true,      /*dontResolveAlias*/
            Node::NIL, /*location*/
        );
        if symbol.is_some() {
            return self.get_type_only_alias_declaration(symbol);
        }
        Node::NIL
    }

    // Go: checker/checker.go:14843 getTargetOfImportClause
    pub fn get_target_of_import_clause(&mut self, node: Node) -> SymbolId {
        // ts#63915, Go N' checker.go:14798: `import source x from "m"` binds
        // x to a variable of type AbstractModuleSource.
        if node.phase_modifier() == SyntaxKind::SourceKeyword {
            let alias = self.get_symbol_of_declaration(node);
            let alias_links = self.alias_symbol_links(alias);
            let mut symbol = self.get(alias_links.immediate_target());
            if symbol.is_nil() {
                symbol = self.new_symbol(SymbolFlags::FUNCTION_SCOPED_VARIABLE, node.name().text());
                symbol.set_declarations(alias.declarations());
                // Go reads the links (and gives the id) before the right side.
                let links = self.value_symbol_links(symbol);
                let resolved_type = self.get_global_abstract_module_source_type();
                links.resolved_type().init(resolved_type);
                symbol = self.set(alias_links.immediate_target(), symbol);
            }
            return symbol;
        }
        let module_specifier = get_module_specifier_from_node(node.parent());
        let import_attributes_type =
            self.get_type_from_import_attributes(get_import_attributes(node.parent()));
        let module_symbol = self.resolve_external_module_name(
            node,
            module_specifier,
            false, /*ignoreErrors*/
            import_attributes_type,
        );
        if module_symbol.is_some() {
            return self.get_target_of_module_default(
                module_symbol,
                node,
                true, /*dontResolveAlias*/
            );
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:14862 getTargetOfModuleDefault
    pub fn get_target_of_module_default(
        &mut self,
        module_symbol: SymbolId,
        node: Node,
        dont_resolve_alias: bool,
    ) -> SymbolId {
        let file = module_symbol
            .declarations()
            .iter()
            .copied()
            .find(|&d| is_source_file(d))
            .unwrap_or(Node::NIL);
        let specifier = self.get_module_specifier_for_import_or_export(node);
        let mut export_default_symbol: SymbolId;
        let mut export_module_dot_exports_symbol = SymbolId::NIL;
        if self.is_shorthand_ambient_module_symbol(module_symbol) {
            // !!! exportDefaultSymbol = moduleSymbol
            // Does nothing?
        } else if file.is_some()
            && specifier.is_some()
            && ModuleKind::NODE20 <= self.module_kind
            && self.module_kind <= ModuleKind::NODE_NEXT
            && self.get_emit_syntax_for_module_specifier_expression(specifier)
                == ModuleKind::COMMON_JS
            && get_implied_node_format_for_emit(file) == ModuleKind::ES_NEXT
        {
            export_module_dot_exports_symbol = self.resolve_export_by_name(
                module_symbol,
                INTERNAL_SYMBOL_NAME_MODULE_EXPORTS.as_str(),
                node,
                dont_resolve_alias,
            );
        }
        if export_module_dot_exports_symbol.is_some() {
            // We have a transpiled default import where the `require` resolves to an ES module with a `module.exports` named
            // export. With `esModuleInterop` (always enabled), this will work:
            //
            // const dep_1 = __importDefault(require("./dep.mjs")); // wraps like { default: require("./dep.mjs") }
            // dep_1.default; // require("./dep.mjs") -> the `module.exports` export value
            self.mark_symbol_of_alias_declaration_if_type_only(node, Node::NIL);
            return export_module_dot_exports_symbol;
        } else {
            export_default_symbol = self.resolve_export_by_name(
                module_symbol,
                INTERNAL_SYMBOL_NAME_DEFAULT.as_str(),
                node,
                dont_resolve_alias,
            );
        }
        if specifier.is_nil() {
            return export_default_symbol;
        }
        // node is ImportClause | ImportSpecifier | ExportSpecifier
        let mut attributes = Node::NIL;
        if is_import_clause(node) {
            attributes = get_import_attributes(node.parent());
        } else if is_import_specifier(node) {
            attributes = get_import_attributes(node.parent().parent().parent());
        } else if is_export_specifier(node) {
            attributes = get_import_attributes(node.parent().parent());
        }
        let import_attributes_type = self.get_type_from_import_attributes(attributes);
        let has_default_only =
            self.is_only_importable_as_default(specifier, module_symbol, import_attributes_type);
        let has_synthetic_default =
            self.can_have_synthetic_default(file, module_symbol, dont_resolve_alias, specifier);
        if export_default_symbol.is_nil() && !has_synthetic_default && !has_default_only {
            if is_import_clause(node) {
                self.report_non_default_export(module_symbol, node);
            } else {
                let name = if is_import_or_export_specifier(node) {
                    node.property_name_or_name()
                } else {
                    node.name()
                };
                self.error_no_module_member_symbol(module_symbol, module_symbol, node, name);
            }
        } else if has_synthetic_default || has_default_only {
            // per emit behavior, a synthetic default overrides a "real" .default member if `__esModule` is not present
            let mut resolved =
                self.resolve_external_module_symbol(module_symbol, dont_resolve_alias);
            if resolved.is_nil() {
                resolved = self.resolve_symbol_ex(module_symbol, dont_resolve_alias);
            }
            self.mark_symbol_of_alias_declaration_if_type_only(node, Node::NIL);
            return resolved;
        }
        self.mark_symbol_of_alias_declaration_if_type_only(node, Node::NIL);
        export_default_symbol
    }

    // Go: checker/checker.go:14926 reportNonDefaultExport
    pub fn report_non_default_export(&mut self, module_symbol: SymbolId, node: Node) {
        let exports = module_symbol.exports();
        let node_symbol = node.symbol();
        if exports.is_some() && exports.get(node_symbol.name()).is_some() {
            let module_string = self.symbol_to_string(module_symbol);
            let node_symbol_string = self.symbol_to_string(node_symbol);
            self.error(
                node,
                diag::Module_0_has_no_default_export_Did_you_mean_to_use_import_1_from_0_instead,
                args![module_string, node_symbol_string],
            );
        } else {
            // PORT: Go adds related info to the diagnostic returned by
            // `c.error`. Build, annotate, then add (see the file comment).
            let module_string = self.symbol_to_string(module_symbol);
            let mut diagnostic = new_diagnostic_for_node(
                node.name(),
                diag::Module_0_has_no_default_export,
                args![module_string],
            );
            let mut export_star = SymbolId::NIL;
            if exports.is_some() {
                export_star = exports.get(INTERNAL_SYMBOL_NAME_EXPORT_STAR);
            }
            if export_star.is_some() {
                let mut default_export = Node::NIL;
                for decl in export_star.declarations() {
                    let found =
                        if !(is_export_declaration(decl) && decl.module_specifier().is_some()) {
                            false
                        } else {
                            let import_attributes_type =
                                self.get_type_from_import_attributes(get_import_attributes(decl));
                            let resolved_external_module_name = self.resolve_external_module_name(
                                decl,
                                decl.module_specifier(),
                                false, /*ignoreErrors*/
                                import_attributes_type,
                            );
                            resolved_external_module_name.is_some()
                                && resolved_external_module_name
                                    .exports()
                                    .get(INTERNAL_SYMBOL_NAME_DEFAULT)
                                    .is_some()
                        };
                    if found {
                        default_export = decl;
                        break;
                    }
                }
                if default_export.is_some() {
                    diagnostic.add_related_info(Some(create_diagnostic_for_node(
                        default_export,
                        diag::X_export_Asterisk_does_not_re_export_a_default,
                        args![],
                    )));
                }
            }
            self.add_diagnostic_then_related(diagnostic);
        }
    }

    // Go: checker/checker.go:14950 resolveExportByName
    pub fn resolve_export_by_name(
        &mut self,
        module_symbol: SymbolId,
        name: &str,
        source_node: Node,
        dont_resolve_alias: bool,
    ) -> SymbolId {
        let exports = module_symbol.exports();
        let export_value = exports.get(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS);
        let export_symbol = if export_value.is_some() {
            let t = self.get_type_of_symbol(export_value);
            self.get_property_of_type_ex(
                t, name, true,  /*skipObjectFunctionPropertyAugment*/
                false, /*includeTypeOnlyMembers*/
            )
        } else {
            exports.get(name)
        };
        let resolved = self.resolve_symbol_ex(export_symbol, dont_resolve_alias);
        self.mark_symbol_of_alias_declaration_if_type_only(source_node, Node::NIL);
        resolved
    }

    // Go: checker/checker.go:14963 getTargetOfNamespaceImport
    pub fn get_target_of_namespace_import(
        &mut self,
        node: Node,
        dont_recursively_resolve: bool,
    ) -> SymbolId {
        let module_specifier = self.get_module_specifier_for_import_or_export(node);
        let import_attributes_type =
            self.get_type_from_import_attributes(get_import_attributes(node.parent().parent()));
        let immediate = self.resolve_external_module_name(
            node,
            module_specifier,
            false, /*ignoreErrors*/
            import_attributes_type,
        );
        let resolved = self.resolve_es_module_symbol(
            immediate,
            node,
            module_specifier,
            dont_recursively_resolve,
        );
        self.mark_symbol_of_alias_declaration_if_type_only(node, Node::NIL);
        resolved
    }

    // Go: checker/checker.go:14971 getTargetOfNamespaceExport
    pub fn get_target_of_namespace_export(
        &mut self,
        node: Node,
        dont_recursively_resolve: bool,
    ) -> SymbolId {
        let module_specifier = self.get_module_specifier_for_import_or_export(node);
        if module_specifier.is_some() {
            let import_attributes_type =
                self.get_type_from_import_attributes(get_import_attributes(node.parent()));
            let immediate = self.resolve_external_module_name(
                node,
                module_specifier,
                false, /*ignoreErrors*/
                import_attributes_type,
            );
            let resolved = self.resolve_es_module_symbol(
                immediate,
                node,
                module_specifier,
                dont_recursively_resolve,
            );
            self.mark_symbol_of_alias_declaration_if_type_only(node, Node::NIL);
            return resolved;
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:14982 getTargetOfImportSpecifier
    pub fn get_target_of_import_specifier(&mut self, node: Node) -> SymbolId {
        let name = node.property_name_or_name();
        if is_import_specifier(node) && module_export_name_is_default(name) {
            let specifier = self.get_module_specifier_for_import_or_export(node);
            if specifier.is_some() {
                let import_attributes_type = self.get_type_from_import_attributes(
                    get_import_attributes(node.parent().parent().parent()),
                );
                let module_symbol = self.resolve_external_module_name(
                    node,
                    specifier,
                    false, /*ignoreErrors*/
                    import_attributes_type,
                );
                if module_symbol.is_some() {
                    return self.get_target_of_module_default(
                        module_symbol,
                        node,
                        true, /*dontResolveAlias*/
                    );
                }
            }
        }
        let mut root = node.parent().parent().parent(); // ImportDeclaration
        if is_binding_element(node) {
            root = get_root_declaration(node);
        }
        let resolved = self.get_external_module_member(root, node, true /*dontResolveAlias*/);
        self.mark_symbol_of_alias_declaration_if_type_only(node, Node::NIL);
        resolved
    }

    // Go: checker/checker.go:15002 getExternalModuleMember
    pub fn get_external_module_member(
        &mut self,
        node: Node,
        specifier: Node,
        dont_resolve_alias: bool,
    ) -> SymbolId {
        // node is ImportDeclaration | ExportDeclaration | VariableDeclaration
        // specifier is ImportSpecifier | ExportSpecifier | BindingElement | PropertyAccessExpression
        let mut module_specifier = get_external_module_require_argument(node);
        if module_specifier.is_nil() {
            module_specifier = get_external_module_name(node);
        }
        let mut attributes = Node::NIL;
        if has_import_attributes(node) {
            attributes = get_import_attributes(node);
        }
        let import_attributes_type = self.get_type_from_import_attributes(attributes);
        let module_symbol = self.resolve_external_module_name(
            node,
            module_specifier,
            false, /*ignoreErrors*/
            import_attributes_type,
        );
        let name = if !is_property_access_expression(specifier) {
            specifier.property_name_or_name()
        } else {
            specifier.name()
        };
        if !is_identifier(name) && !is_string_literal(name) {
            return SymbolId::NIL;
        }
        let name_text = name.text();
        // PERF: the export lookups below take the name's `Name`
        // (`text_name`), so they compare name ids.
        let name_key = name.text_name();
        let target_symbol = self.resolve_es_module_symbol(
            module_symbol,
            specifier,
            module_specifier,
            false, /*dontRecursivelyResolve*/
        );
        if target_symbol.is_some() {
            // Note: The empty string is a valid module export name:
            //
            //   import { "" as foo } from "./foo";
            //   export { foo as "" };
            //
            if !name_text.is_empty() || name.kind() == SyntaxKind::StringLiteral {
                if self.is_shorthand_ambient_module_symbol(module_symbol) {
                    return module_symbol;
                }
                // PORT: Go `moduleSymbol.Exports[...]` with a nil `moduleSymbol`
                // is guarded by `moduleSymbol != nil`.
                let has_export_equals = module_symbol.is_some()
                    && module_symbol
                        .exports()
                        .get(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS)
                        .is_some();
                let mut symbol_from_variable;
                // First check if module was specified with "export=". If so, get the member from the resolved type
                if has_export_equals {
                    let t = self.get_type_of_symbol(target_symbol);
                    symbol_from_variable = self.get_property_of_type_ex(
                        t, name_key, true,  /*skipObjectFunctionPropertyAugment*/
                        false, /*includeTypeOnlyMembers*/
                    );
                } else {
                    symbol_from_variable = self.get_property_of_variable(target_symbol, name_key);
                }
                // if symbolFromVariable is export - get its final target
                symbol_from_variable =
                    self.resolve_symbol_ex(symbol_from_variable, dont_resolve_alias);
                let mut export_container = target_symbol;
                // Only the binder gives a module its `export=`.
                if has_export_equals {
                    // For `export =` modules, supplemental type/namespace exports live on the original module symbol.
                    export_container = module_symbol;
                }
                let mut symbol_from_module = self.get_export_of_module(
                    export_container,
                    name_key,
                    specifier,
                    dont_resolve_alias,
                );
                if symbol_from_module.is_nil() && name_text == INTERNAL_SYMBOL_NAME_DEFAULT.as_str()
                {
                    let file = module_symbol
                        .declarations()
                        .iter()
                        .copied()
                        .find(|&d| is_source_file(d))
                        .unwrap_or(Node::NIL);
                    if self.is_only_importable_as_default(
                        module_specifier,
                        module_symbol,
                        import_attributes_type,
                    ) || self.can_have_synthetic_default(
                        file,
                        module_symbol,
                        dont_resolve_alias,
                        module_specifier,
                    ) {
                        symbol_from_module =
                            self.resolve_external_module_symbol(module_symbol, dont_resolve_alias);
                        if symbol_from_module.is_nil() {
                            symbol_from_module =
                                self.resolve_symbol_ex(module_symbol, dont_resolve_alias);
                        }
                    }
                }
                let mut symbol = symbol_from_variable;
                if symbol_from_module.is_some() {
                    symbol = symbol_from_module;
                    if symbol_from_variable.is_some() {
                        symbol = self.combine_value_and_type_symbols(
                            symbol_from_variable,
                            symbol_from_module,
                        );
                    }
                }
                if is_import_or_export_specifier(specifier)
                    && name_text != INTERNAL_SYMBOL_NAME_DEFAULT.as_str()
                    && self.is_only_importable_as_default(
                        module_specifier,
                        module_symbol,
                        import_attributes_type,
                    )
                {
                    let module_kind_string = self.module_kind.string();
                    self.error(
                        name,
                        diag::Named_imports_from_a_JSON_file_into_an_ECMAScript_module_are_not_allowed_when_module_is_set_to_0,
                        args![module_kind_string],
                    );
                } else if symbol.is_nil() {
                    self.error_no_module_member_symbol(module_symbol, target_symbol, node, name);
                }
                return symbol;
            }
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:15078 getPropertyOfVariable
    // PORT: `name` is a `&str` or a `&Name` (`TableKey`).
    pub fn get_property_of_variable<'a>(
        &mut self,
        symbol: SymbolId,
        name: impl Into<TableKey<'a>>,
    ) -> SymbolId {
        if symbol.flags().intersects(SymbolFlags::VARIABLE) {
            let type_annotation = symbol.value_declaration().type_();
            if type_annotation.is_some() {
                let t = self.get_type_from_type_node(type_annotation);
                let prop = self.get_property_of_type(t, name);
                return self.resolve_symbol(prop);
            }
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:15106 combineValueAndTypeSymbols
    // This function creates a synthetic symbol that combines the value side of one symbol with the
    // type/namespace side of another symbol. Consider this example:
    //
    //	declare module graphics {
    //	    interface Point {
    //	        x: number;
    //	        y: number;
    //	    }
    //	}
    //	declare var graphics: {
    //	    Point: new (x: number, y: number) => graphics.Point;
    //	}
    //	declare module "graphics" {
    //	    export = graphics;
    //	}
    //
    // An 'import { Point } from "graphics"' needs to create a symbol that combines the value side 'Point'
    // property with the type/namespace side interface 'Point'.
    pub fn combine_value_and_type_symbols(
        &mut self,
        value_symbol: SymbolId,
        type_symbol: SymbolId,
    ) -> SymbolId {
        if value_symbol == self.unknown_symbol && type_symbol == self.unknown_symbol {
            return self.unknown_symbol;
        }
        if type_symbol.flags().intersects(SymbolFlags::VALUE) {
            return type_symbol;
        }
        if value_symbol
            .flags()
            .intersects(SymbolFlags::TYPE | SymbolFlags::NAMESPACE)
        {
            return value_symbol;
        }
        let result = self.new_symbol(
            value_symbol.flags() | type_symbol.flags(),
            value_symbol.name(),
        );
        go_assert!(
            !value_symbol.declarations().is_empty() || !type_symbol.declarations().is_empty()
        );
        // Go: slices.Compact(slices.Concat(...)) removes consecutive duplicates.
        let mut declarations: Vec<Node> = value_symbol.declarations().to_vec();
        declarations.extend(type_symbol.declarations().iter().copied());
        declarations.dedup();
        let mut parent = value_symbol.parent();
        if parent.is_nil() {
            parent = type_symbol.parent();
        }
        result.set_declarations(self.list(&declarations));
        result.set_parent(parent);
        result.set_value_declaration(&self.heap, value_symbol.value_declaration());
        result.set_members(&self.heap, type_symbol.members().copy(&self.heap));
        result.set_exports(&self.heap, value_symbol.exports().copy(&self.heap));
        result
    }

    // Go: checker/checker.go:15129 getExportOfModule
    // PORT: `name` is a `&str` or a `&Name` (`TableKey`). With a `Name`,
    // the exports lookup compares name ids.
    pub fn get_export_of_module<'a>(
        &mut self,
        symbol: SymbolId,
        name: impl Into<TableKey<'a>>,
        specifier: Node,
        dont_resolve_alias: bool,
    ) -> SymbolId {
        if symbol.flags().intersects(SymbolFlags::MODULE) {
            let name: TableKey<'a> = name.into();
            let exports = self.get_exports_of_symbol(symbol);
            let export_symbol = exports.get(name);
            let resolved = self.resolve_symbol_ex(export_symbol, dont_resolve_alias);
            let export_star_declaration = self.type_only_export_star(symbol, name);
            self.mark_symbol_of_alias_declaration_if_type_only(specifier, export_star_declaration);
            return resolved;
        }
        SymbolId::NIL
    }

    // Go: checker/checker.go:15140 isOnlyImportableAsDefault
    pub fn is_only_importable_as_default(
        &mut self,
        usage: Node,
        mut resolved_module: SymbolId,
        import_attributes_type: TypeId,
    ) -> bool {
        // In Node.js, JSON modules don't get named exports
        if !(ModuleKind::NODE16 <= self.module_kind && self.module_kind <= ModuleKind::NODE_NEXT) {
            return false;
        }
        // PERF: Go reads the mode of `usage` first. It is a lookup in the program, and few modules are JSON.
        if resolved_module.is_some() && !is_json_module(resolved_module)
            || self.get_emit_syntax_for_module_specifier_expression(usage) != ModuleKind::ES_NEXT
        {
            return false;
        }
        if resolved_module.is_nil() {
            resolved_module = self.resolve_external_module_name(
                usage,
                usage,
                true, /*ignoreErrors*/
                import_attributes_type,
            );
        }
        resolved_module.is_some() && is_json_module(resolved_module)
    }

    // Go: checker/checker.go:15158 canHaveSyntheticDefault
    pub fn can_have_synthetic_default(
        &mut self,
        file: Node,
        module_symbol: SymbolId,
        dont_resolve_alias: bool,
        usage: Node,
    ) -> bool {
        let mut usage_mode: ResolutionMode = ModuleKind::NONE;
        if file.is_some() {
            usage_mode = self.get_emit_syntax_for_module_specifier_expression(usage);
        }
        self.can_have_synthetic_default_in(usage_mode, file, module_symbol, dont_resolve_alias)
    }

    /// The rest of `can_have_synthetic_default`, for a usage of the kind
    /// `usage_mode`.
    pub fn can_have_synthetic_default_in(
        &mut self,
        usage_mode: ResolutionMode,
        file: Node,
        module_symbol: SymbolId,
        dont_resolve_alias: bool,
    ) -> bool {
        if file.is_some() && usage_mode != ModuleKind::NONE {
            let target_mode = get_implied_node_format_for_emit(file);
            if usage_mode == ModuleKind::ES_NEXT
                && target_mode == ModuleKind::COMMON_JS
                && ModuleKind::NODE16 <= self.module_kind
                && self.module_kind <= ModuleKind::NODE_NEXT
            {
                // In Node.js, CommonJS modules always have a synthetic default when imported into ESM
                return true;
            }
            if usage_mode == ModuleKind::ES_NEXT && target_mode == ModuleKind::ES_NEXT {
                // No matter what the `module` setting is, if we're confident that both files
                // are ESM, there cannot be a synthetic default.
                return false;
            }
            // For other files (not node16/nodenext with impliedNodeFormat), check if we can determine
            // the module format from project references
            if target_mode == ModuleKind::NONE
                && with_source_file_info(file, |info| info.is_declaration_file)
            {
                // Try to get the project reference - try both source file mapping and output file mapping
                // since declaration files can be mapped either way depending on how they're resolved
                // PORT: Go `c.program.GetRedirectForResolution(file)` and
                // `c.program.GetProjectReferenceFromOutputDts(file.Path())` are
                // Program methods, ported as free functions returning `Option`.
                if get_redirect_for_resolution(file).is_some()
                    || get_project_reference_from_output_dts(&source_file_info(file).path())
                        .is_some()
                {
                    // This is a declaration file from a project reference, so we can determine
                    // its module format from the referenced project's options
                    let target_module_kind = get_emit_module_format_of_file(file);
                    if usage_mode == ModuleKind::ES_NEXT
                        && ModuleKind::ES2015 <= target_module_kind
                        && target_module_kind <= ModuleKind::ES_NEXT
                    {
                        return false;
                    }
                }
            }
        }
        // Declaration files (and ambient modules)
        if file.is_nil() || with_source_file_info(file, |info| info.is_declaration_file) {
            // Definitely cannot have a synthetic default if they have a syntactic default member specified
            // PORT: Go passes `(moduleSymbol, Default, nil /*sourceNode*/, true /*dontResolveAlias*/)`
            // (its inline comments are misplaced); ported literally.
            let default_export_symbol = self.resolve_export_by_name(
                module_symbol,
                INTERNAL_SYMBOL_NAME_DEFAULT.as_str(),
                Node::NIL,
                true,
            ); // Dont resolve alias because we want the immediately exported symbol's declaration
            if default_export_symbol.is_some()
                && default_export_symbol
                    .declarations()
                    .iter()
                    .any(|&d| is_syntactic_default(d))
            {
                return false;
            }
            // It _might_ still be incorrect to assume there is no __esModule marker on the import at runtime, even if there is no `default` member
            // So we check a bit more,
            if self
                .resolve_export_by_name(
                    module_symbol,
                    "__esModule",
                    Node::NIL, /*sourceNode*/
                    dont_resolve_alias,
                )
                .is_some()
            {
                // If there is an `__esModule` specified in the declaration (meaning someone explicitly added it or wrote it in their code),
                // it definitely is a module and does not have a synthetic default
                return false;
            }
            // There are _many_ declaration files not written with esmodules in mind that still get compiled into a format with __esModule set
            // Meaning there may be no default at runtime - however to be on the permissive side, we allow access to a synthetic default member
            // as there is no marker to indicate if the accompanying JS has `__esModule` or not, or is even native esm
            return true;
        }
        // TypeScript files never have a synthetic default (as they are always emitted with an __esModule marker) _unless_ they contain an export= statement
        if !is_in_js_file(file) {
            return self.has_export_assignment_symbol(module_symbol);
        }

        // JS files have a synthetic default if they do not contain ES2015+ module syntax (export = is not valid in js) _and_ do not have an __esModule marker
        let external_module_indicator =
            with_source_file_info(file, |info| info.external_module_indicator);
        (external_module_indicator.is_nil() || external_module_indicator == file)
            && self
                .resolve_export_by_name(
                    module_symbol,
                    "__esModule",
                    Node::NIL, /*sourceNode*/
                    dont_resolve_alias,
                )
                .is_nil()
    }

    // Go: checker/checker.go:15217 getEmitSyntaxForModuleSpecifierExpression
    pub fn get_emit_syntax_for_module_specifier_expression(
        &mut self,
        usage: Node,
    ) -> ResolutionMode {
        if is_string_literal_like(usage) {
            return get_emit_syntax_for_usage_location(get_source_file_of_node(usage), usage);
        }
        ModuleKind::NONE
    }

    // Go: checker/checker.go:15224 errorNoModuleMemberSymbol
    pub fn error_no_module_member_symbol(
        &mut self,
        module_symbol: SymbolId,
        target_symbol: SymbolId,
        node: Node,
        name: Node,
    ) {
        if self.compiler_options.no_check.is_true() {
            return;
        }
        let module_name = self.get_fully_qualified_name(module_symbol, node);
        let declaration_name = declaration_name_to_string(name);
        let mut suggestion = SymbolId::NIL;
        if is_identifier(name) {
            suggestion = self.get_suggested_symbol_for_nonexistent_module(name, target_symbol);
        }
        if suggestion.is_some() {
            let suggestion_name = self.symbol_to_string(suggestion);
            // PORT: Go adds related info to the diagnostic returned by
            // `c.error`. Build, annotate, then add (see the file comment).
            let mut diagnostic = new_diagnostic_for_node(
                name,
                diag::X_0_has_no_exported_member_named_1_Did_you_mean_2,
                args![module_name, declaration_name, &suggestion_name],
            );
            let value_declaration = suggestion.value_declaration();
            if value_declaration.is_some() {
                diagnostic.add_related_info(Some(create_diagnostic_for_node(
                    value_declaration,
                    diag::X_0_is_declared_here,
                    args![suggestion_name],
                )));
            }
            self.add_diagnostic_then_related(diagnostic);
        } else {
            if module_symbol
                .exports()
                .get(INTERNAL_SYMBOL_NAME_DEFAULT)
                .is_some()
            {
                self.error(
                    name,
                    diag::Module_0_has_no_exported_member_1_Did_you_mean_to_use_import_1_from_0_instead,
                    args![module_name, declaration_name],
                );
            } else {
                self.report_non_exported_member(
                    name,
                    &declaration_name,
                    module_symbol,
                    &module_name,
                );
            }
        }
    }
}

// PORT: Go `tspath.GetDeclarationFileExtension`. The tspath package is not
// ported as a shared module (options.rs keeps a private copy), so this file
// keeps its own private copy with the same logic.
// Go: tspath/extension.go:121 GetDeclarationFileExtension
// PERF: Returns a slice of `file_name` or a constant, as Go does,
// not a `String`. The ".d." search finds each '.' with `memchr`: `str::find`
// built a `StrSearcher` on every call (about 70 M cycles of VS Code check,
// one call per ES import through `is_only_importable_as_default`).
fn tspath_get_declaration_file_extension(file_name: &str) -> &str {
    let base = tspath_get_base_file_name(file_name);
    // Go: tspath.SupportedDeclarationExtensions
    for ext in [".d.ts", ".d.cts", ".d.mts"] {
        if base.ends_with(ext) {
            return ext;
        }
    }
    if base.ends_with(".ts") {
        let bytes = base.as_bytes();
        // Go: strings.Index(base, ".d.")
        if let Some(index) =
            memchr::memchr_iter(b'.', bytes).find(|&i| bytes[i + 1..].starts_with(b"d."))
        {
            return &base[index..];
        }
    }
    ""
}

// PORT: Go `tspath.GetBaseFileName` for the absolute, normalized file names
// the program stores: the text after the last `/`, ignoring a trailing `/`.
fn tspath_get_base_file_name(path: &str) -> &str {
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    match trimmed.rfind('/') {
        Some(i) => &trimmed[i + 1..],
        None => trimmed,
    }
}

fn is_json_module(module: SymbolId) -> bool {
    let file = get_source_file_of_module(module);
    // PERF: the flags of the file answer for all but declaration files.
    is_in_json_file(file)
        || file.flags().intersects(NodeFlags::AMBIENT)
            && with_source_file_info(file, |info| {
                let name = info.file_name();
                name.ends_with(".d.json.ts")
                    && tspath_get_declaration_file_extension(name) == ".d.json.ts"
            })
}
