//! Port of typescript-go `internal/checker/utilities.go` lines 1-903.
//!
//! PORT: Several Go `checker` package functions in this range have the same
//! snake name as an exported `ast` function that is already ported
//! (`ast.IsBinaryOperator`, `ast.IsEmptyObjectLiteral`,
//! `ast.EntityNameToString`, ...). Both modules are glob-exported through the
//! prelude, so a second `pub fn` with the same name would make every use
//! ambiguous. Those checker functions get a `checker_` prefix here (the same
//! choice `checker_p18.rs` made for `entityNameToString`).

use crate::prelude::*;
use goport_cell::small::SmallVec;
use std::cmp::Ordering;

// Go: checker/utilities.go:22 NewDiagnosticForNode
pub fn new_diagnostic_for_node(
    node: Node,
    message: &'static crate::diagnostics::Message,
    args: Vec<String>,
) -> Diagnostic {
    let mut file = Node::NIL;
    let mut loc = TextRange::new(0, 0);
    if node.is_some() {
        file = get_source_file_of_node(node);
        loc = get_error_range_for_node(file, node);
    }
    new_diagnostic(file, loc, message, args)
}

// Go: checker/utilities.go:32 NewDiagnosticChainForNode
pub fn new_diagnostic_chain_for_node(
    chain: Option<Diagnostic>,
    node: Node,
    message: &'static crate::diagnostics::Message,
    args: Vec<String>,
) -> Diagnostic {
    if chain.is_some() {
        return new_diagnostic_chain(chain, message, args);
    }
    new_diagnostic_for_node(node, message, args)
}

// Go: checker/utilities.go:48 tokenIsIdentifierOrKeyword
pub fn token_is_identifier_or_keyword(token: SyntaxKind) -> bool {
    token >= SyntaxKind::Identifier
}

// Go: checker/utilities.go:52 tokenIsIdentifierOrKeywordOrGreaterThan
pub fn token_is_identifier_or_keyword_or_greater_than(token: SyntaxKind) -> bool {
    token == SyntaxKind::GreaterThanToken || token_is_identifier_or_keyword(token)
}

// Go: checker/utilities.go:56 hasOverrideModifier
pub fn has_override_modifier(node: Node) -> bool {
    has_syntactic_modifier(node, ModifierFlags::OVERRIDE)
}

// Go: checker/utilities.go:60 hasAsyncModifier
pub fn has_async_modifier(node: Node) -> bool {
    has_syntactic_modifier(node, ModifierFlags::ASYNC)
}

// Go: checker/utilities.go:64 getSelectedModifierFlags
pub fn get_selected_modifier_flags(node: Node, flags: ModifierFlags) -> ModifierFlags {
    node.modifier_flags() & flags
}

// Go: checker/utilities.go:68 hasReadonlyModifier
pub fn has_readonly_modifier(node: Node) -> bool {
    has_modifier(node, ModifierFlags::READONLY)
}

impl Checker {
    // Go: checker/utilities.go:72 isStaticPrivateIdentifierProperty
    pub fn is_static_private_identifier_property(&self, s: SymbolId) -> bool {
        // PERF: the binder looked for a private name.
        if s.check_flags().intersects(CheckFlags::NO_MODIFIERS) {
            return false;
        }
        let value_declaration = s.value_declaration();
        is_private_identifier_class_element_declaration(value_declaration)
            && is_static(value_declaration)
    }
}

// PORT: Go `type AssignmentKind int32` with its consts is `flags::AssignmentKind`
// (`AssignmentKind::NONE`, `DEFINITE`, `COMPOUND`). Go `AssignmentTarget` is a
// `*ast.Node` alias, so it is `Node`.

// Go: checker/utilities.go:90 getAssignmentTargetKind
// PERF: Inline with the first step of `get_assignment_target`:
// most calls end there with no target, with no call. The kind of a target
// is read out of line.
#[inline(always)]
pub fn get_assignment_target_kind(node: Node) -> AssignmentKind {
    let target = get_assignment_target(node);
    if target.is_nil() {
        return AssignmentKind::NONE;
    }
    assignment_kind_of_target(target)
}

/// `getAssignmentTargetKind` of a non-nil assignment target.
#[inline(never)]
fn assignment_kind_of_target(target: Node) -> AssignmentKind {
    match target.kind() {
        SyntaxKind::BinaryExpression => {
            let binary_operator = target.operator_token().kind();
            if binary_operator == SyntaxKind::EqualsToken
                || is_logical_or_coalescing_assignment_operator(binary_operator)
            {
                return AssignmentKind::DEFINITE;
            }
            return AssignmentKind::COMPOUND;
        }
        SyntaxKind::PrefixUnaryExpression | SyntaxKind::PostfixUnaryExpression => {
            return AssignmentKind::COMPOUND;
        }
        SyntaxKind::ForInStatement | SyntaxKind::ForOfStatement => {
            return AssignmentKind::DEFINITE;
        }
        _ => {}
    }
    panic!("Unhandled case in getAssignmentTargetKind")
}

// Go: checker/utilities.go:110 isDeleteTarget
pub fn is_delete_target(node: Node) -> bool {
    if !is_access_expression(node) {
        return false;
    }
    let node = walk_up_parenthesized_expressions(node.parent());
    node.is_some() && node.kind() == SyntaxKind::DeleteExpression
}

// Go: checker/utilities.go:118 isInCompoundLikeAssignment
pub fn is_in_compound_like_assignment(node: Node) -> bool {
    let target = get_assignment_target(node);
    target.is_some()
        && is_assignment_expression(target, true /*excludeCompoundAssignment*/)
        && is_compound_like_assignment(target)
}

// Go: checker/utilities.go:123 isCompoundLikeAssignment
pub fn is_compound_like_assignment(assignment: Node) -> bool {
    let right = skip_parentheses(assignment.right());
    right.kind() == SyntaxKind::BinaryExpression
        && checker_is_shift_operator_or_higher(right.operator_token().kind())
}

// Go: checker/utilities.go:134 isConstTypeReferenceName
// isConstTypeReferenceName reports whether node is the `const` type name of a `const`
// assertion (`x as const` / `<const>x`), which must not be resolved as a real name.
pub fn is_const_type_reference_name(node: Node) -> bool {
    node.is_some()
        && is_identifier(node)
        && node.parent().is_some()
        && is_const_type_reference(node.parent())
        && node.parent().parent().is_some()
        && is_assertion_expression(node.parent().parent())
}

// Go: checker/utilities.go:144 isExportAssignmentExpressionName
// isExportAssignmentExpressionName reports whether node is (the root entity name of) the
// expression of an `export =` / `export default` assignment. Referencing a namespace or
// type-only name there is legal, and checkExportAssignment decides whether it is an error,
// so checkIdentifier must not report a value-usage error for it.
pub fn is_export_assignment_expression_name(node: Node) -> bool {
    if node.is_nil() {
        return false;
    }
    let mut current = node;
    while current.parent().is_some() && is_property_access_or_qualified_name(current.parent()) {
        current = current.parent();
    }
    current.parent().is_some()
        && is_export_assignment(current.parent())
        && current.parent().expression() == current
}

// Go: checker/utilities.go:162 isTypeReferenceIdentifier
pub fn is_type_reference_identifier(mut node: Node) -> bool {
    while node.parent().kind() == SyntaxKind::QualifiedName {
        node = node.parent();
    }
    is_type_reference_node(node.parent())
}

// Go: checker/utilities.go:169 IsInTypeQuery
pub fn is_in_type_query(node: Node) -> bool {
    // TypeScript 1.0 spec (April 2014): 3.6.3
    // A type query consists of the keyword typeof followed by an expression.
    // The expression is restricted to a single identifier or a sequence of identifiers separated by periods
    find_ancestor_or_quit(node, |n: Node| match n.kind() {
        SyntaxKind::TypeQuery => FindAncestorResult::FIND_ANCESTOR_TRUE,
        SyntaxKind::Identifier | SyntaxKind::QualifiedName => {
            FindAncestorResult::FIND_ANCESTOR_FALSE
        }
        _ => FindAncestorResult::FIND_ANCESTOR_QUIT,
    })
    .is_some()
}

// Go: checker/utilities.go:184 canHaveLocals
pub fn can_have_locals(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::ArrowFunction
            | SyntaxKind::Block
            | SyntaxKind::CallSignature
            | SyntaxKind::CaseBlock
            | SyntaxKind::CatchClause
            | SyntaxKind::ClassStaticBlockDeclaration
            | SyntaxKind::ConditionalType
            | SyntaxKind::Constructor
            | SyntaxKind::ConstructorType
            | SyntaxKind::ConstructSignature
            | SyntaxKind::ForStatement
            | SyntaxKind::ForInStatement
            | SyntaxKind::ForOfStatement
            | SyntaxKind::FunctionDeclaration
            | SyntaxKind::FunctionExpression
            | SyntaxKind::FunctionType
            | SyntaxKind::GetAccessor
            | SyntaxKind::IndexSignature
            | SyntaxKind::JsDocSignature
            | SyntaxKind::MappedType
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::MethodSignature
            | SyntaxKind::ModuleDeclaration
            | SyntaxKind::SetAccessor
            | SyntaxKind::SourceFile
            | SyntaxKind::TypeAliasDeclaration
            | SyntaxKind::JsTypeAliasDeclaration
    )
}

impl Checker {
    // Go: checker/utilities.go:198 isShorthandAmbientModuleSymbol
    pub fn is_shorthand_ambient_module_symbol(&self, module_symbol: SymbolId) -> bool {
        is_shorthand_ambient_module(module_symbol.value_declaration())
    }
}

// Go: checker/utilities.go:202 isShorthandAmbientModule
pub fn is_shorthand_ambient_module(node: Node) -> bool {
    // The only kind of module that can be missing a body is a shorthand ambient module.
    node.is_some() && node.kind() == SyntaxKind::ModuleDeclaration && node.body().is_nil()
}

// Go: checker/utilities.go:207 getAliasDeclarationFromName
pub fn get_alias_declaration_from_name(node: Node) -> Node {
    match node.parent().kind() {
        SyntaxKind::ImportClause
        | SyntaxKind::ImportSpecifier
        | SyntaxKind::NamespaceImport
        | SyntaxKind::ExportSpecifier
        | SyntaxKind::ExportAssignment
        | SyntaxKind::ImportEqualsDeclaration
        | SyntaxKind::NamespaceExport => node.parent(),
        SyntaxKind::QualifiedName => get_alias_declaration_from_name(node.parent()),
        _ => Node::NIL,
    }
}

// Go: checker/utilities.go:218 entityNameToString
// PORT: renamed; `entity_name_to_string` is `ast.EntityNameToString(name, getTextOfNode)`.
pub fn checker_entity_name_to_string(name: Node) -> String {
    entity_name_to_string(name, Some(&get_text_of_node))
}

// Go: checker/utilities.go:222 getContainingQualifiedNameNode
pub fn get_containing_qualified_name_node(mut node: Node) -> Node {
    while is_qualified_name(node.parent()) {
        node = node.parent();
    }
    node
}

// Go: checker/utilities.go:229 isSideEffectImport
pub fn is_side_effect_import(node: Node) -> bool {
    let ancestor = find_ancestor(node, is_import_declaration);
    ancestor.is_some() && ancestor.import_clause().is_nil()
}

// Go: checker/utilities.go:234 getExternalModuleRequireArgument
pub fn get_external_module_require_argument(node: Node) -> Node {
    if is_variable_declaration_initialized_to_require(node) {
        return node.initializer().arguments().get(0);
    }
    Node::NIL
}

// Go: checker/utilities.go:241 isRightSideOfAccessExpression
pub fn is_right_side_of_access_expression(node: Node) -> bool {
    node.parent().is_some()
        && (is_property_access_expression(node.parent()) && node.parent().name() == node
            || is_element_access_expression(node.parent())
                && node.parent().argument_expression() == node)
}

// Go: checker/utilities.go:246 isTopLevelInExternalModuleAugmentation
pub fn is_top_level_in_external_module_augmentation(node: Node) -> bool {
    node.is_some()
        && node.parent().is_some()
        && is_module_block(node.parent())
        && is_external_module_augmentation(node.parent().parent())
}

// Go: checker/utilities.go:250 isSyntacticDefault
pub fn is_syntactic_default(node: Node) -> bool {
    (is_export_assignment(node) && !node.is_export_equals())
        || has_syntactic_modifier(node, ModifierFlags::DEFAULT)
        || is_export_specifier(node)
        || is_namespace_export(node)
}

impl Checker {
    // Go: checker/utilities.go:257 hasExportAssignmentSymbol
    pub fn has_export_assignment_symbol(&self, module_symbol: SymbolId) -> bool {
        module_symbol
            .exports()
            .get(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS)
            .is_some()
    }
}

// Go: checker/utilities.go:261 isTypeAlias
pub fn is_type_alias(node: Node) -> bool {
    is_type_or_js_type_alias_declaration(node)
}

// Go: checker/utilities.go:265 hasOnlyExpressionInitializer
pub fn has_only_expression_initializer(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::VariableDeclaration
            | SyntaxKind::Parameter
            | SyntaxKind::BindingElement
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::PropertyAssignment
            | SyntaxKind::EnumMember
    )
}

// Go: checker/utilities.go:273 hasDotDotDotToken
pub fn has_dot_dot_dot_token(node: Node) -> bool {
    match node.kind() {
        SyntaxKind::Parameter => node.dot_dot_dot_token().is_some(),
        SyntaxKind::BindingElement => node.dot_dot_dot_token().is_some(),
        SyntaxKind::NamedTupleMember => node.dot_dot_dot_token().is_some(),
        SyntaxKind::JsxExpression => node.dot_dot_dot_token().is_some(),
        _ => false,
    }
}

impl Checker {
    // Go: checker/utilities.go:287 IsTypeAny
    pub fn is_type_any(&self, t: TypeId) -> bool {
        t.is_some() && t.flags().intersects(TypeFlags::ANY)
    }
}

// Go: checker/utilities.go:295 isExclamationToken
pub fn is_exclamation_token(node: Node) -> bool {
    node.is_some() && node.kind() == SyntaxKind::ExclamationToken
}

// Go: checker/utilities.go:299 isOptionalDeclaration
pub fn is_optional_declaration(declaration: Node) -> bool {
    has_question_token(declaration)
}

impl Checker {
    // Go: checker/utilities.go:303 isOptionalParameter
    pub fn is_optional_parameter(&mut self, node: Node) -> bool {
        // !!! TODO: JSDoc support
        if is_parameter_declaration(node) && node.question_token().is_some() {
            return true;
        }
        if !is_parameter_declaration(node) {
            return false;
        }
        if node.initializer().is_some() {
            let signature = self.get_signature_from_declaration(node.parent());
            let parameter_index = find_parameter_index(node);
            debug_assert!(parameter_index >= 0);
            // Only consider syntactic or instantiated parameters as optional, not `void` parameters as this function is used
            // in grammar checks and checking for `void` too early results in parameter types widening too early
            // and causes some noImplicitAny errors to be lost.
            return parameter_index
                >= self.get_min_argument_count_ex(
                    signature,
                    MinArgumentCountFlags::STRONG_ARITY_FOR_UNTYPED_JS
                        | MinArgumentCountFlags::VOID_IS_NON_OPTIONAL,
                );
        }
        let iife = get_immediately_invoked_function_expression(node.parent());
        if iife.is_some() {
            let parameter_index = find_parameter_index(node);
            return node.type_().is_nil()
                && node.dot_dot_dot_token().is_nil()
                && parameter_index >= self.get_effective_call_arguments(iife).len() as i32;
        }
        false
    }
}

// PORT: Go `core.FindIndex(node.Parent.Parameters(), func(p) bool { return p == node })`
// used twice in isOptionalParameter. Returns -1 when not found, like Go.
fn find_parameter_index(node: Node) -> i32 {
    let parameters = node.parent().parameters();
    for i in 0..parameters.len() {
        if parameters.get(i) == node {
            return i as i32;
        }
    }
    -1
}

// Go: checker/utilities.go:334 declarationBelongsToPrivateAmbientMember
// PORT: Go also has a `Checker` method with this name (checker.go:18465,
// ported in checker_p20.rs); methods and free functions do not clash in Rust.
pub fn declaration_belongs_to_private_ambient_member(declaration: Node) -> bool {
    let root = get_root_declaration(declaration);
    let mut member_declaration = root;
    if root.kind() == SyntaxKind::Parameter {
        member_declaration = root.parent();
    }
    is_private_within_ambient(member_declaration)
}

// Go: checker/utilities.go:343 isPrivateWithinAmbient
pub fn is_private_within_ambient(node: Node) -> bool {
    (has_modifier(node, ModifierFlags::PRIVATE)
        || is_private_identifier_class_element_declaration(node))
        && node.flags().intersects(NodeFlags::AMBIENT)
}

// Go: checker/utilities.go:347 isTypeAssertion
// PORT: renamed; `is_type_assertion` is `ast.IsTypeAssertion`, which only
// checks for `KindTypeAssertionExpression`. This checker function differs:
// it skips parentheses and accepts any assertion expression.
pub fn checker_is_type_assertion(node: Node) -> bool {
    is_assertion_expression(skip_parentheses(node))
}

impl Checker {
    // Go: checker/utilities.go:351 createSymbolTable
    pub fn create_symbol_table(&self, symbols: &[SymbolId]) -> SymbolTable {
        if symbols.is_empty() {
            return SymbolTable::NIL;
        }
        let result = SymbolTable::with_capacity(&self.heap, symbols.len());
        for &symbol in symbols {
            result.set(&self.heap, symbol.name(), symbol);
        }
        result
    }

    // Go: checker/utilities.go:362 sortSymbols
    // PORT: Go sorts with `c.compareSymbols`, which is always
    // `c.compareSymbolsWorker` ("closure optimization"), so this needs only
    // `&self`.
    pub fn sort_symbols(&self, symbols: &mut [SymbolId]) {
        // Consecutive symbols mostly come from one file, so the last file
        // index lookup is reused.
        let mut last_file = (Node::NIL, 0);
        let mut keys: Vec<SymbolSortKey> = symbols
            .iter()
            .map(|&s| self.symbol_sort_key(s, &mut last_file))
            .collect();
        self.sort_symbol_sort_keys(&mut keys);
        for (slot, key) in symbols.iter_mut().zip(&keys) {
            *slot = key.symbol;
        }
    }

    /// `sort_symbols` on keys that are already built.
    // Go: checker/utilities.go:363 slices.SortFunc(symbols, c.compareSymbols)
    // PERF: when each symbol has an order, `compareSymbolsWorker` is a strict
    // total order, and there is one sorted list. So a list that is sorted
    // already stays as it is, and the fast sort of Rust sorts the others. If
    // a compare needs a symbol id (see `TypeOrder::merging`), Go's sort runs,
    // so the ids come in Go's order. It also runs for a symbol without an
    // order: a file that is not in `file_index_map` reads as index 0, as in
    // Go, so it ties with the file at index 0, and that order is not
    // transitive (the auto-import registry checks package files that are not
    // in the program). The sort of Rust can panic on it.
    pub(crate) fn sort_symbol_sort_keys(&self, keys: &mut [SymbolSortKey]) {
        let compare = |a: &SymbolSortKey, b: &SymbolSortKey| {
            a.order
                .cmp(&b.order)
                .then_with(|| self.compare_symbols_worker(a.symbol, b.symbol).cmp(&0))
        };
        if keys.iter().all(|key| key.order != NO_SORT_ORDER) {
            self.type_order.merging.set(true);
            let mut sorted: SmallVec<[SymbolSortKey; 32]> = SmallVec::new();
            let is_less = |a: &SymbolSortKey, b: &SymbolSortKey| compare(a, b).is_lt();
            let mut middle = 1;
            while middle < keys.len() && is_less(&keys[middle - 1], &keys[middle]) {
                middle += 1;
            }
            if middle < keys.len() {
                let (mut a, mut b) = keys.split_at(middle);
                if b.is_sorted_by(is_less) {
                    // PERF: a spread type has the members of one side, and
                    // then those of the other.
                    while let (&[x, ref rest_a @ ..], &[y, ref rest_b @ ..]) = (a, b) {
                        if is_less(&y, &x) {
                            sorted.push(y);
                            b = rest_b;
                        } else {
                            sorted.push(x);
                            a = rest_a;
                        }
                    }
                    sorted.extend_from_slice(a);
                    sorted.extend_from_slice(b);
                } else {
                    sorted.extend_from_slice(keys);
                    sorted.sort_unstable_by(compare);
                }
            }
            self.type_order.merging.set(false);
            if !self.type_order.needs_id.replace(false) {
                if !sorted.is_empty() {
                    keys.copy_from_slice(&sorted);
                }
                return;
            }
        }
        crate::gostd::slices::sort_func(keys, |a, b| {
            self.compare_symbols_worker(a.symbol, b.symbol)
        });
    }

    /// `last_file` caches the last `(file, file_index_map[file])` lookup,
    /// with -1 for a file that is not in the map.
    #[inline]
    pub(crate) fn symbol_sort_key(
        &self,
        symbol: SymbolId,
        last_file: &mut (Node, i32),
    ) -> SymbolSortKey {
        let mut key = SymbolSortKey {
            order: NO_SORT_ORDER,
            symbol,
            index: 0,
        };
        if symbol.is_nil() {
            return key;
        }
        let Some(&declaration) = symbol.declarations().first() else {
            key.order = NO_DECLARATION_ORDER | go_bytes_prefix(&self.go_name(symbol.name())) >> 1;
            return key;
        };
        if declaration.is_nil() {
            return key;
        }
        let file = get_source_file_of_node(declaration);
        if file != last_file.0 || file.is_nil() {
            *last_file = (file, self.file_index_map.get(file).unwrap_or(-1));
        }
        if last_file.1 >= 0 {
            // The sign bit flip maps `i32` order onto `u32` order.
            let pos = declaration.pos() as u32 ^ 0x8000_0000;
            key.order = u64::from(last_file.1 as u32) << 32 | u64::from(pos);
        }
        key
    }

    // Go: checker/utilities.go:366 compareSymbolsWorker
    pub fn compare_symbols_worker(&self, s1: SymbolId, s2: SymbolId) -> i32 {
        self.compare_symbols_ex::<false>(s1, s2)
    }

    /// `compare_symbols_worker` of two symbols that are parts of what the
    /// caller compares. With `SharedRules::symbol_order` it is 0 for two
    /// symbols that have one declaration, or none, and one name: the caller
    /// goes on with the other parts, before an arbitrary answer.
    fn compare_symbol_parts(&self, s1: SymbolId, s2: SymbolId) -> i32 {
        self.compare_symbols_ex::<true>(s1, s2)
    }

    // PERF: two copies, because one more test in each call shows in the cost
    // of the union sorts.
    #[inline(always)]
    fn compare_symbols_ex<const IS_PART: bool>(&self, s1: SymbolId, s2: SymbolId) -> i32 {
        if s1 == s2 {
            return 0;
        }
        if s1.is_nil() {
            return 1;
        }
        if s2.is_nil() {
            return -1;
        }
        if !s1.declarations().is_empty() && !s2.declarations().is_empty() {
            let r = self.compare_nodes(s1.declarations()[0], s2.declarations()[0]);
            if r != 0 {
                return r;
            }
        } else if !s1.declarations().is_empty() {
            return -1;
        } else if !s2.declarations().is_empty() {
            return 1;
        }
        if self.shared_rules.symbol_order {
            return self.compare_symbol_names(s1, s2, IS_PART);
        }
        let r = self.compare_names(s1.name(), s2.name());
        if r != 0 {
            return r;
        }
        // Fall back to symbol IDs. This is a last resort that should happen only when symbols have
        // no declaration and duplicate names.
        // PERF: a run merge must not give an id (see `union_runs`).
        if self.type_order.merging.get() && (s1.go_id() == 0 || s2.go_id() == 0) {
            self.type_order.needs_id.set(true);
            return 1;
        }
        symbol_number(s1).cmp(&symbol_number(s2)) as i32
    }

    /// The steps of `compareSymbolsWorker` after the declarations, without
    /// symbol ids.
    #[cold]
    #[inline(never)]
    fn compare_symbol_names(&self, s1: SymbolId, s2: SymbolId, is_part: bool) -> i32 {
        let (name1, name2) = (s1.name(), s2.name());
        let r = if name1 != name2 && name1.is_internal() {
            self.compare_internal_names(s1, s2)
        } else {
            compare_strings(&name1, &name2)
        };
        if r != 0 {
            return r;
        }
        // The symbol that an exported declaration has in its module, and the
        // one in the scope, which an import can have, too. In Go the id of a
        // symbol whose type somebody has asked for is larger than all others.
        let is_local = |s: SymbolId| s.export_symbol().is_some();
        if is_local(s1) != is_local(s2) {
            let exported = if is_local(s1) { s2 } else { s1 };
            let is_first = is_local(s1) == exported.flags().intersects(SymbolFlags::VALUE);
            return if is_first { -1 } else { 1 };
        }
        // A member and the late bound member that Go makes from it and from
        // others with its name (checker.go:16438).
        let count = |s: SymbolId| s.declarations().len();
        let r = count(s1).cmp(&count(s2)) as i32;
        if r != 0 || is_part {
            return r;
        }
        // Go compares the ids of the two symbols (utilities.go:390). They
        // have one text, so their order cannot be seen.
        let place = |s: SymbolId| self.shared_rules.place(s.bits());
        place(s1).cmp(&place(s2)) as i32
    }

    /// Go `strings.Compare` of two names (utilities.go:385).
    // PERF: the text after the internal prefix decides only between two names
    // that have it.
    #[inline]
    fn compare_names(&self, name1: Name, name2: Name) -> i32 {
        if name1 != name2 && name1.is_internal() && name2.is_internal() {
            return compare_strings(&self.go_name(name1), &self.go_name(name2));
        }
        compare_strings(&name1, &name2)
    }

    /// Go `strings.Compare` of two names (utilities.go:385), without the
    /// symbol ids in them. The name of a member with a unique symbol as its
    /// name is `__@<name>@<id>` (checker.go:23519). When all before the id
    /// is equal, Go compares the digits of the ids
    /// (`Checker::compare_symbols_of`).
    fn compare_internal_names(&self, s1: SymbolId, s2: SymbolId) -> i32 {
        let (name1, name2) = (s1.name(), s2.name());
        let type1 = self.value_symbol_links_without_id(s1).name_type();
        let type2 = self.value_symbol_links_without_id(s2).name_type();
        if !(type1.flags() & type2.flags()).intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
            return self.compare_names(name1, name2);
        }
        let before_id = |name: Name| {
            let name = name.as_str();
            &name[..=name.rfind('@').unwrap_or(0)]
        };
        let r = compare_strings(before_id(name1), before_id(name2));
        if r != 0 {
            return r;
        }
        let order = self.compare_symbols_of(type1, type2);
        order.unwrap_or_else(|| self.compare_symbol_parts(type1.symbol(), type2.symbol()))
    }

    // Go: checker/utilities.go:393 compareNodes
    pub fn compare_nodes(&self, n1: Node, n2: Node) -> i32 {
        if n1 == n2 {
            return 0;
        }
        if n1.is_nil() {
            return 1;
        }
        if n2.is_nil() {
            return -1;
        }
        let parent = n1.parent();
        if parent.is_some() && parent == n2.parent() {
            return n1.pos() - n2.pos();
        }
        let s1 = get_source_file_of_node(n1);
        let s2 = get_source_file_of_node(n2);
        if s1 != s2 {
            let f1 = self.file_index_map.get(s1).unwrap_or(0);
            let f2 = self.file_index_map.get(s2).unwrap_or(0);
            if f1 == f2 {
                self.type_order.not_transitive.set(true);
            }
            // Order by index of file in the containing program
            return f1 - f2;
        }
        // In the same file, order by source position
        n1.pos() - n2.pos()
    }
}

/// A symbol of `sort_symbols`, with a number for its place.
#[derive(Clone, Copy)]
pub(crate) struct SymbolSortKey {
    /// Two different numbers have the order of `compareSymbolsWorker`. Equal
    /// numbers say nothing (one declaration, one position, or names with one
    /// prefix).
    /// - A declaration in a file of `file_index_map`: the file index and the
    ///   position (`compareNodes`), below 2^63. Two files have two indexes.
    /// - No declaration: these symbols come after the others, by name. So
    ///   `NO_DECLARATION_ORDER` and the first 63 bits of the name
    ///   (`go_bytes_prefix`).
    /// - `NO_SORT_ORDER` for a nil symbol, a nil first declaration or a file
    ///   that is not in `file_index_map`.
    pub(crate) order: u64,
    pub(crate) symbol: SymbolId,
    /// The place in the input of `sort_named_members`.
    pub(crate) index: u32,
}

/// `SymbolSortKey::order` of a symbol that only `compareSymbolsWorker` can
/// place (`go_bytes_prefix` never gives all one bits).
pub(crate) const NO_SORT_ORDER: u64 = u64::MAX;

/// The bit of `SymbolSortKey::order` that marks a symbol without a
/// declaration.
const NO_DECLARATION_ORDER: u64 = 1 << 63;

// PORT: Go `strings.Compare` (byte order, returns -1/0/1). It compares the
// Go bytes, so lone surrogates and the internal symbol name prefix sort as in
// Go (see `compare_go_strings`).
fn compare_strings(a: &str, b: &str) -> i32 {
    match crate::scanner_util::compare_go_strings(a, b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

// PORT: Go computes these differences as 64-bit `int`. Callers only use the
// sign, so a difference that does not fit in `i32` is clamped (sign kept).
fn clamp_compare(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

// PORT: Go `cmp.Compare` on `jsnum.Number` (a float64): NaN is less than any
// other value and equal to NaN; -0 equals +0.
fn compare_numbers(a: crate::jsnum::Number, b: crate::jsnum::Number) -> i32 {
    let (x, y) = (a.0, b.0);
    let x_nan = x.is_nan();
    let y_nan = y.is_nan();
    if x_nan {
        if y_nan {
            return 0;
        }
        return -1;
    }
    if y_nan {
        return 1;
    }
    if x < y {
        return -1;
    }
    if x > y {
        return 1;
    }
    0
}

impl Checker {
    // Go: checker/utilities.go:418 CompareTypes
    // PORT: Go panics when the types come from different checkers. A type has
    // no checker field here, so that check is dropped. Go calls
    // `t1.checker.compareSymbols`, which is always `compareSymbolsWorker`, so
    // this calls the worker directly and needs only `&self`.
    // PERF: split in two, because the flags tell most answers.
    #[inline(always)]
    pub fn compare_types(&self, t1: TypeId, t2: TypeId) -> i32 {
        self.compare_types_ex::<false>(t1, t2)
    }

    /// `compare_types` of two types that are parts of others. With
    /// `SharedRules::type_order` it is 0 when no difference is known. Then the
    /// caller still compares the other parts, before an arbitrary answer.
    #[inline(always)]
    fn compare_type_parts(&self, t1: TypeId, t2: TypeId) -> i32 {
        self.compare_types_ex::<true>(t1, t2)
    }

    // PERF: two copies, as for `compare_symbols_ex`.
    #[inline(always)]
    fn compare_types_ex<const IS_PART: bool>(&self, t1: TypeId, t2: TypeId) -> i32 {
        if t1 == t2 {
            return 0;
        }
        // First sort in order of increasing type flags values. A nil type has
        // no flags, so it is before all types, as in Go.
        let (f1, f2) = (get_sort_order_flags(t1), get_sort_order_flags(t2));
        if f1 != f2 {
            return if f1 < f2 { -1 } else { 1 };
        }
        self.compare_types_with_equal_flags::<IS_PART>(t1, t2)
    }

    /// The rest of `compare_types`.
    fn compare_types_with_equal_flags<const IS_PART: bool>(&self, t1: TypeId, t2: TypeId) -> i32 {
        // Order named types by name and, in the case of aliased types, by alias type arguments.
        let c = self.compare_type_names(t1, t2);
        if c != 0 {
            return c;
        }
        // We have unnamed types or types with identical names. Now sort by data specific to the type.
        if t1.flags().intersects(
            TypeFlags::ANY
                | TypeFlags::UNKNOWN
                | TypeFlags::STRING
                | TypeFlags::NUMBER
                | TypeFlags::BOOLEAN
                | TypeFlags::BIG_INT
                | TypeFlags::ES_SYMBOL
                | TypeFlags::VOID
                | TypeFlags::UNDEFINED
                | TypeFlags::NULL
                | TypeFlags::NEVER
                | TypeFlags::NON_PRIMITIVE,
        ) {
            // Only distinguished by type IDs, handled below.
        } else if t1.flags().intersects(TypeFlags::OBJECT) {
            // Order instantiation expression types without relying on lazy symbol IDs.
            // Order other unnamed or identically named object types by symbol.
            if t1
                .object_flags()
                .intersects(ObjectFlags::INSTANTIATION_EXPRESSION_TYPE)
                && t2
                    .object_flags()
                    .intersects(ObjectFlags::INSTANTIATION_EXPRESSION_TYPE)
            {
                let mut declaration1 = Node::NIL;
                let mut declaration2 = Node::NIL;
                if t1.symbol().is_some() && !t1.symbol().declarations().is_empty() {
                    declaration1 = t1.symbol().declarations()[0];
                }
                if t2.symbol().is_some() && !t2.symbol().declarations().is_empty() {
                    declaration2 = t2.symbol().declarations()[0];
                }
                // A single instantiation expression can produce multiple types for union constituents,
                // so compare their source declarations before comparing the shared expression node.
                let c = self.compare_nodes(declaration1, declaration2);
                if c != 0 {
                    return c;
                }
                let c = self.compare_nodes(
                    t1.as_instantiation_expression_type().node(),
                    t2.as_instantiation_expression_type().node(),
                );
                if c != 0 {
                    return c;
                }
            } else {
                // One of them is an instantiation expression type. Its order to
                // the other one is by symbol: declaration, name, id. Its order to
                // its own kind is by declaration, then by expression. All of its
                // kind have one symbol name, so the two orders only disagree
                // when the other type has that name too (see `union_runs`).
                if (t1.object_flags().0 ^ t2.object_flags().0)
                    & ObjectFlags::INSTANTIATION_EXPRESSION_TYPE.0
                    != 0
                    && t1.symbol().name() == t2.symbol().name()
                {
                    self.type_order.not_transitive.set(true);
                }
                let c = self.compare_symbol_parts(t1.symbol(), t2.symbol());
                if c != 0 {
                    return c;
                }
            }
            // When object types have the same or no symbol, order by kind. We order type references before other kinds.
            if t1.object_flags().intersects(ObjectFlags::REFERENCE)
                && t2.object_flags().intersects(ObjectFlags::REFERENCE)
            {
                if t1.target().object_flags().intersects(ObjectFlags::TUPLE)
                    && t2.target().object_flags().intersects(ObjectFlags::TUPLE)
                {
                    // Tuple types have no associated symbol, instead we order by tuple element information.
                    let c = compare_tuple_types(
                        t1.target().as_tuple_type(),
                        t2.target().as_tuple_type(),
                    );
                    if c != 0 {
                        return c;
                    }
                }
                // Here we know we have references to instantiations of the same type because we have matching targets.
                if t1.node().is_nil() && t2.node().is_nil() {
                    // Non-deferred type references with the same target are sorted by their type argument lists.
                    let c = self.compare_type_lists(
                        &self.get(t1.resolved_type_arguments()),
                        &self.get(t2.resolved_type_arguments()),
                    );
                    if c != 0 {
                        return c;
                    }
                } else {
                    // Deferred type references with the same target are ordered by the source location of the reference.
                    let c = self.compare_nodes(t1.node(), t2.node());
                    if c != 0 {
                        return c;
                    }
                    // Instantiations of the same deferred type reference are ordered by their associated type mappers
                    // (which reflect the mapping of in-scope type parameters to type arguments).
                    let c = self.compare_type_mappers(t1.mapper(), t2.mapper());
                    if c != 0 {
                        return c;
                    }
                }
            } else if t1.object_flags().intersects(ObjectFlags::REFERENCE) {
                return -1;
            } else if t2.object_flags().intersects(ObjectFlags::REFERENCE) {
                return 1;
            } else {
                // Order unnamed non-reference object types by kind and instantiation data.
                let k1 = i64::from((t1.object_flags() & ObjectFlags::OBJECT_TYPE_KIND_MASK).0);
                let k2 = i64::from((t2.object_flags() & ObjectFlags::OBJECT_TYPE_KIND_MASK).0);
                let c = clamp_compare(k1 - k2);
                if c != 0 {
                    return c;
                }
                if t1.object_flags().intersects(ObjectFlags::REVERSE_MAPPED) {
                    let r1 = t1.as_reverse_mapped_type();
                    let r2 = t2.as_reverse_mapped_type();
                    let c = self.compare_type_parts(r1.source(), r2.source());
                    if c != 0 {
                        return c;
                    }
                    let c = self.compare_type_parts(r1.mapped_type(), r2.mapped_type());
                    if c != 0 {
                        return c;
                    }
                    let c = self.compare_type_parts(r1.constraint_type(), r2.constraint_type());
                    if c != 0 {
                        return c;
                    }
                }
                let mut m1 = t1.mapper();
                let mut m2 = t2.mapper();
                if t1.object_flags().intersects(ObjectFlags::MAPPED) {
                    // instantiateAnonymousType prepends a fresh type parameter mapping.
                    // Compare the effective instantiation, not the identity of that fresh parameter.
                    // PORT: Go `m.data.(*CompositeTypeMapper).m2` panics for any other mapper.
                    let composite_m2 = |m: MapperId| {
                        assert!(
                            m.data() == MapperData::Composite,
                            "interface conversion: not *checker.CompositeTypeMapper"
                        );
                        m.m2()
                    };
                    if m1.is_some() {
                        m1 = composite_m2(m1);
                    }
                    if m2.is_some() {
                        m2 = composite_m2(m2);
                    }
                }
                let c = self.compare_type_mappers(m1, m2);
                if c != 0 {
                    return c;
                }
            }
        } else if t1.flags().intersects(TypeFlags::UNION) {
            // Unions are ordered by origin and then constituent type lists.
            let o1 = t1.origin();
            let o2 = t2.origin();
            if o1.is_nil() && o2.is_nil() {
                let c = self.compare_type_lists(&t1.types(), &t2.types());
                if c != 0 {
                    return c;
                }
            } else if o1.is_nil() {
                return 1;
            } else if o2.is_nil() {
                return -1;
            } else {
                let c = self.compare_type_parts(o1, o2);
                if c != 0 {
                    return c;
                }
            }
        } else if t1.flags().intersects(TypeFlags::INTERSECTION) {
            // Intersections are ordered by their constituent type lists.
            let c = self.compare_type_lists(&t1.types(), &t2.types());
            if c != 0 {
                return c;
            }
        } else if t1
            .flags()
            .intersects(TypeFlags::ENUM | TypeFlags::ENUM_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL)
        {
            // Enum members are ordered by their symbol (and thus their declaration order).
            let c = self.compare_symbol_parts(t1.symbol(), t2.symbol());
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::STRING_LITERAL) {
            // String literal types are ordered by their values.
            let c = compare_strings(&literal_string_value(t1), &literal_string_value(t2));
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::NUMBER_LITERAL) {
            // Numeric literal types are ordered by their values.
            let c = compare_numbers(literal_number_value(t1), literal_number_value(t2));
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::BIG_INT_LITERAL) {
            let c = self
                .get_big_int_literal_value(t1)
                .compare(&self.get_big_int_literal_value(t2));
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::BOOLEAN_LITERAL) {
            let b1 = literal_bool_value(t1);
            let b2 = literal_bool_value(t2);
            if b1 != b2 {
                if b1 {
                    return 1;
                }
                return -1;
            }
        } else if t1.flags().intersects(TypeFlags::TYPE_PARAMETER) {
            let c = self.compare_symbol_parts(t1.symbol(), t2.symbol());
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::INDEX) {
            let c =
                self.compare_type_parts(t1.as_index_type().target(), t2.as_index_type().target());
            if c != 0 {
                return c;
            }
            let c = clamp_compare(
                i64::from(t1.as_index_type().index_flags().0)
                    - i64::from(t2.as_index_type().index_flags().0),
            );
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::INDEXED_ACCESS) {
            let c = self.compare_type_parts(
                t1.as_indexed_access_type().object_type(),
                t2.as_indexed_access_type().object_type(),
            );
            if c != 0 {
                return c;
            }
            let c = self.compare_type_parts(
                t1.as_indexed_access_type().index_type(),
                t2.as_indexed_access_type().index_type(),
            );
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::CONDITIONAL) {
            let n1 = t1.as_conditional_type().root().node();
            let n2 = t2.as_conditional_type().root().node();
            let c = self.compare_nodes(n1, n2);
            if c != 0 {
                return c;
            }
            let c = self.compare_type_mappers(
                t1.as_conditional_type().mapper(),
                t2.as_conditional_type().mapper(),
            );
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::SUBSTITUTION) {
            let c = self.compare_type_parts(
                t1.as_substitution_type().base_type(),
                t2.as_substitution_type().base_type(),
            );
            if c != 0 {
                return c;
            }
            let c = self.compare_type_parts(
                t1.as_substitution_type().constraint(),
                t2.as_substitution_type().constraint(),
            );
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::TEMPLATE_LITERAL) {
            let c = compare_string_slices(
                &t1.as_template_literal_type().texts(),
                &t2.as_template_literal_type().texts(),
            );
            if c != 0 {
                return c;
            }
            let c = self.compare_type_lists(
                &t1.as_template_literal_type().types(),
                &t2.as_template_literal_type().types(),
            );
            if c != 0 {
                return c;
            }
        } else if t1.flags().intersects(TypeFlags::STRING_MAPPING) {
            let c = self.compare_type_parts(
                t1.as_string_mapping_type().target(),
                t2.as_string_mapping_type().target(),
            );
            if c != 0 {
                return c;
            }
        }
        // Fall back to type IDs. This results in type creation order for built-in types.
        if self.shared_rules.type_order {
            return self.compare_types_without_ids(t1, t2, IS_PART);
        }
        clamp_compare(i64::from(t1.number()) - i64::from(t2.number()))
    }

    /// The last step of `CompareTypes` when types have no creation numbers.
    /// Go: checker/utilities.go:625 `t1.id - t2.id`
    #[cold]
    #[inline(never)]
    fn compare_types_without_ids(&self, t1: TypeId, t2: TypeId, is_part: bool) -> i32 {
        let parts = &self.type_order.compared_parts;
        parts.set(parts.get().wrapping_add(1));
        let c = self.compare_type_structure(t1, t2);
        if c != 0 || is_part {
            return c;
        }
        // All that the constructors of the two types set is equal, so their
        // order is arbitrary.
        let place = |t: TypeId| self.shared_rules.place(t.bits());
        place(t1).cmp(&place(t2)) as i32
    }

    /// The structure of two different types for which all that Go compares is
    /// equal. This reads only what the constructor of a type has set. A lazy
    /// value is not there at each time, so with it the order could change, and
    /// the binary search in unions needs one order. 0 when all of it is equal.
    fn compare_type_structure(&self, t1: TypeId, t2: TypeId) -> i32 {
        // Each run makes the types of the start in Go's order, before all
        // others.
        let start = |t: TypeId| self.start_number(t).unwrap_or(u32::MAX);
        let c = start(t1).cmp(&start(t2)) as i32;
        if c != 0 {
            return c;
        }
        // Most pairs are type parameters that have no parts.
        if t1.kind() == TypeKind::TypeParameter && t1.target().is_nil() {
            return self.compare_given_parts(t1, t2);
        }
        // PERF: equal parts do not change, and two types can meet the same
        // parts many times.
        let pair = (t1.bits().min(t2.bits()), t1.bits().max(t2.bits()));
        if self.type_order.equal_parts.borrow().contains(&pair) {
            return 0;
        }
        let c = self.compare_given_parts(t1, t2);
        if c == 0 {
            self.type_order.equal_parts.borrow_mut().insert(pair);
        }
        c
    }

    /// The number of `t` if the start of the checker made it.
    fn start_number(&self, t: TypeId) -> Option<u32> {
        let number = t.number();
        let is_start = number <= self.start_type_count;
        (is_start || self.start_type_count == 0).then_some(number)
    }

    /// The parts of two types that their constructors set and that Go
    /// `CompareTypes` does not read.
    fn compare_given_parts(&self, t1: TypeId, t2: TypeId) -> i32 {
        if t1.kind() != t2.kind() {
            return t1.kind() as i32 - t2.kind() as i32;
        }
        match t1.kind() {
            // Go makes a fresh literal after its regular type, and from it.
            TypeKind::Literal => {
                let is_fresh = |t: TypeId| t.regular_type() != t;
                is_fresh(t1).cmp(&is_fresh(t2)) as i32
            }
            TypeKind::TypeParameter => self.compare_type_parameters(t1, t2),
            TypeKind::IndexedAccess => t1.access_flags().0.cmp(&t2.access_flags().0) as i32,
            TypeKind::Conditional => {
                let c = self.compare_type_parts(t1.check_type(), t2.check_type());
                if c != 0 {
                    return c;
                }
                let c = self.compare_type_parts(t1.extends_type(), t2.extends_type());
                if c != 0 {
                    return c;
                }
                self.compare_mapper_parts(t1.combined_mapper(), t2.combined_mapper())
            }
            TypeKind::EvolvingArray => {
                self.compare_type_parts(t1.element_type(), t2.element_type())
            }
            TypeKind::TypeReference => {
                // Go makes the type of an array literal from the plain
                // reference (`createArrayLiteralType`, checker.go:8301).
                let of_literal =
                    |t: TypeId| t.object_flags().intersects(ObjectFlags::ARRAY_LITERAL);
                let c = of_literal(t1).cmp(&of_literal(t2)) as i32;
                if c != 0 {
                    return c;
                }
                // Two tuple targets can differ only in the nodes of their labels.
                if self.is_tuple_type(t1) && self.is_tuple_type(t2) {
                    let (e1, e2) = (t1.target().element_infos(), t2.target().element_infos());
                    for (e1, e2) in e1.into_iter().zip(e2) {
                        let c =
                            self.compare_nodes(e1.labeled_declaration(), e2.labeled_declaration());
                        if c != 0 {
                            return c;
                        }
                    }
                }
                self.compare_mapper_parts(t1.mapper(), t2.mapper())
            }
            kind if kind.is_object() => {
                // `f<string>` and `f<number>`: Go makes them when it checks them.
                if kind == TypeKind::InstantiationExpression && t1.node() != t2.node() {
                    return self.compare_nodes(t1.node(), t2.node());
                }
                if t1.has_given_members() && t2.has_given_members() {
                    return match kind {
                        TypeKind::Object => self.compare_made_types(t1, t2),
                        _ => self.compare_given_members(t1, t2),
                    };
                }
                let given = |t: TypeId| i32::from(t.has_given_members());
                let c = given(t1) - given(t2);
                if c != 0 {
                    return c;
                }
                let c = self.compare_mapper_parts(t1.mapper(), t2.mapper());
                if c != 0 {
                    return c;
                }
                // A generic class is its own target. Two of them have one symbol
                // when two files made the type of a class before one was final.
                if t1.target() == t1 && t2.target() == t2 {
                    return 0;
                }
                // Go instantiates the members of a union in their order.
                self.compare_type_parts(t1.target(), t2.target())
            }
            _ => 0,
        }
    }

    /// Type parameters with one symbol: the declared one, then its copies.
    fn compare_type_parameters(&self, t1: TypeId, t2: TypeId) -> i32 {
        let order = |t: TypeId| (t.is_distributed(), t.is_restrictive(), t.target().is_some());
        let c = order(t1).cmp(&order(t2)) as i32;
        if c != 0 {
            return c;
        }
        let c = self.compare_type_parts(t1.target(), t2.target());
        if c != 0 {
            return c;
        }
        if t1.is_distributed() {
            return self.compare_type_parts(t1.constraint(), t2.constraint());
        }
        // The first half of the mapper maps to the type parameter itself.
        let outer = |t: TypeId| {
            if t.mapper().data() == MapperData::Composite {
                t.mapper().m2()
            } else {
                MapperId::NIL
            }
        };
        self.compare_mapper_parts(outer(t1), outer(t2))
    }

    /// `compare_type_mappers`, and also the mappers that it takes as equal.
    fn compare_mapper_parts(&self, m1: MapperId, m2: MapperId) -> i32 {
        if m1 == m2 {
            return 0;
        }
        if m1.data() != m2.data() {
            return m1.data() as i32 - m2.data() as i32;
        }
        match m1.data() {
            MapperData::Composite | MapperData::Merged => {
                let c = self.compare_mapper_parts(m1.m1(), m2.m1());
                if c != 0 {
                    return c;
                }
                self.compare_mapper_parts(m1.m2(), m2.m2())
            }
            MapperData::ArrayToSingle => {
                let c = self.compare_type_lists(&m1.sources(), &m2.sources());
                if c != 0 {
                    return c;
                }
                self.compare_type_parts(m1.target(), m2.target())
            }
            _ => self.compare_type_mappers(m1, m2),
        }
    }

    /// Two object types of one symbol whose members the checker made: object
    /// literals, spreads, and what is made from them.
    ///
    /// Such types are in Go's unions in the order in which Go made them, and
    /// messages, declaration files and inference show that order. Go makes
    /// them when it walks the members of a union (`mapType` in
    /// `getSpreadType`, checker.go:13654 and 13663, and in `getRestType`,
    /// 18230; `SameMap` in `getWidenedTypeWithContext`, 18813). One thread
    /// makes all walks for one literal, so a type can keep its number in them.
    /// A type comes after the types that it is made from. Types that are not of
    /// one walk are in the order of their source types.
    fn compare_made_types(&self, t1: TypeId, t2: TypeId) -> i32 {
        /// How often `t` has a type of an earlier check of its literal in it, how
        /// often it was copied since then (widened, made regular), and the type
        /// before that.
        fn origin(t: TypeId) -> (u32, u32, TypeId) {
            let from = t.made_from();
            if from.is_nil() {
                return (0, 0, t);
            }
            let own = |s: TypeId| {
                s.kind() == TypeKind::Object && s.symbol() == t.symbol() && s.has_given_members()
            };
            let left = own(from.left()).then(|| origin(from.left()));
            if from.place() == 0 {
                return left.map_or((0, 0, t), |(checks, copies, t)| (checks, copies + 1, t));
            }
            let right = own(from.right()).then(|| origin(from.right()).0 + 1);
            let left = left.map(|left| left.0);
            (left.max(right).unwrap_or(0), 0, t)
        }
        let (origin1, origin2) = (origin(t1), origin(t2));
        let c = (origin1.0, origin1.1).cmp(&(origin2.0, origin2.1)) as i32;
        if c != 0 {
            return c;
        }
        let (from1, from2) = (origin1.2.made_from(), origin2.2.made_from());
        if from1.is_some() && from2.is_some() {
            let c = self.compare_nodes(from1.pattern(), from2.pattern());
            if c != 0 {
                return c;
            }
            let c = from1.place().cmp(&from2.place()) as i32;
            if c != 0 {
                return c;
            }
            let c = self.compare_type_parts(from1.left(), from2.left());
            if c != 0 {
                return c;
            }
            let c = self.compare_type_parts(from1.right(), from2.right());
            if c != 0 {
                return c;
            }
        } else if from1.is_some() != from2.is_some() {
            return if from1.is_some() { 1 } else { -1 };
        }
        let c = self.compare_given_members(t1, t2);
        if c != 0 {
            return c;
        }
        let flags = |t: TypeId| (t.object_flags() & GIVEN_OBJECT_FLAGS).0;
        flags(t1).cmp(&flags(t2)) as i32
    }

    /// The members of two types that got them from their constructors.
    fn compare_given_members(&self, t1: TypeId, t2: TypeId) -> i32 {
        let (t1, t2) = (
            ResolvedMembers::of(t1.bits()),
            ResolvedMembers::of(t2.bits()),
        );
        let (p1, p2) = (t1.layout_properties(), t2.layout_properties());
        let c = p1.len().cmp(&p2.len()) as i32;
        if c != 0 {
            return c;
        }
        for (s1, s2) in p1.declared().zip(p2.declared()) {
            let c = self.compare_given_properties(s1, s2);
            if c != 0 {
                return c;
            }
        }
        let c = t1.call_signature_count() - t2.call_signature_count();
        if c != 0 {
            return c;
        }
        let c = self.compare_signature_lists(&t1.signatures(), &t2.signatures());
        if c != 0 {
            return c;
        }
        let (i1, i2) = (t1.index_infos(), t2.index_infos());
        let c = i1.len().cmp(&i2.len()) as i32;
        if c != 0 {
            return c;
        }
        for (i1, i2) in i1.into_iter().zip(i2) {
            let c = self.compare_type_parts(i1.key_type(), i2.key_type());
            if c != 0 {
                return c;
            }
            let c = self.compare_type_parts(i1.value_type(), i2.value_type());
            if c != 0 {
                return c;
            }
        }
        0
    }

    fn compare_given_properties(&self, s1: SymbolId, s2: SymbolId) -> i32 {
        if s1 == s2 {
            return 0;
        }
        let c = self.compare_symbol_parts(s1, s2);
        if c != 0 {
            return c;
        }
        let c = s1.flags().0.cmp(&s2.flags().0) as i32;
        if c != 0 {
            return c;
        }
        // Other check flags can come later (`isDiscriminantProperty`).
        let is_readonly = |s: SymbolId| s.check_flags().intersects(CheckFlags::READONLY);
        let c = is_readonly(s1).cmp(&is_readonly(s2)) as i32;
        if c != 0 {
            return c;
        }
        self.compare_type_parts(
            self.given_type_of_property(s1),
            self.given_type_of_property(s2),
        )
    }

    /// The type of a property that the checker made with its type, or nil
    /// when the type is lazy. A symbol that is merged from the symbols of
    /// several files is also transient, but it has declarations and no
    /// `target`.
    pub(crate) fn given_type_of_property(&self, s: SymbolId) -> TypeId {
        let lazy = CheckFlags::INSTANTIATED
            | CheckFlags::MAPPED
            | CheckFlags::REVERSE_MAPPED
            | CheckFlags::DEFERRED_TYPE
            | CheckFlags::LATE;
        if !s.flags().intersects(SymbolFlags::TRANSIENT) || s.check_flags().intersects(lazy) {
            return TypeId::NIL;
        }
        let links = self.value_symbol_links_without_id(s);
        if links.target().is_some() || s.declarations().is_empty() {
            links.resolved_type().plain()
        } else {
            TypeId::NIL
        }
    }

    fn compare_signature_lists(&self, s1: &[SignatureId], s2: &[SignatureId]) -> i32 {
        let c = s1.len().cmp(&s2.len()) as i32;
        if c != 0 {
            return c;
        }
        for (&s1, &s2) in s1.iter().zip(s2) {
            let c = self.compare_signature_parts(s1, s2);
            if c != 0 {
                return c;
            }
        }
        0
    }

    fn compare_signature_parts(&self, s1: SignatureId, s2: SignatureId) -> i32 {
        if s1 == s2 {
            return 0;
        }
        if s1.is_nil() || s2.is_nil() {
            return if s1.is_nil() { -1 } else { 1 };
        }
        let c = self.compare_nodes(s1.declaration(), s2.declaration());
        if c != 0 {
            return c;
        }
        let c = s1.flags().0.cmp(&s2.flags().0) as i32;
        if c != 0 {
            return c;
        }
        let c = self.compare_signature_parts(s1.target(), s2.target());
        if c != 0 {
            return c;
        }
        let c = self.compare_mapper_parts(s1.mapper(), s2.mapper());
        if c != 0 {
            return c;
        }
        self.compare_signature_lists(&s1.composite().signatures(), &s2.composite().signatures())
    }
}

/// The object flags that the constructor of an object type sets and that no
/// lazy step changes.
pub(crate) const GIVEN_OBJECT_FLAGS: ObjectFlags = ObjectFlags(
    ObjectFlags::OBJECT_LITERAL.0
        | ObjectFlags::ARRAY_LITERAL.0
        | ObjectFlags::FRESH_LITERAL.0
        | ObjectFlags::JSX_ATTRIBUTES.0
        | ObjectFlags::INSTANTIATED.0
        | ObjectFlags::CONTAINS_SPREAD.0
        | ObjectFlags::OBJECT_REST_TYPE.0
        | ObjectFlags::PROPAGATING_FLAGS.0,
);

/// The first 8 Go bytes of `s` as a big-endian number, in an order that
/// never contradicts Go `strings.Compare`. ASCII bytes are their own Go
/// bytes, and every non-ASCII unit has Go bytes of 0x80 or more (see
/// `compare_go_strings`). So the prefix keeps the leading ASCII bytes,
/// writes 0x80 at the first non-ASCII byte and zeros after it, and pads a
/// short string with zeros. Equal prefixes say nothing.
#[inline]
fn go_bytes_prefix(s: &str) -> u64 {
    let b = s.as_bytes();
    let mut buf = [0u8; 8];
    let n = b.len().min(8);
    buf[..n].copy_from_slice(&b[..n]);
    let x = u64::from_be_bytes(buf);
    let high = x & 0x8080_8080_8080_8080;
    if high == 0 {
        return x;
    }
    // Byte `i` (from the left) is the first byte of 0x80 or more.
    let i = high.leading_zeros() / 8;
    (x & !(u64::MAX >> (8 * i))) | (0x80 << (56 - 8 * i))
}

impl Checker {
    /// Go `slices.BinarySearchFunc(types, t, CompareTypes)`: the index where
    /// `t` is or would be, and whether it is there. This is Go's search, not
    /// Rust's `binary_search_by`, which looks at other elements: it made 4%
    /// more comparisons on realworld repos, and a comparison can
    /// assign lazy symbol ids.
    // Go: slices/sort.go:152 BinarySearchFunc
    pub(crate) fn search_union_types(&self, types: &[TypeId], t: TypeId) -> (usize, bool) {
        crate::gostd::slices::binary_search_func(types, t, |&probe, &t| {
            self.compare_types(probe, t)
        })
    }
}

// PORT: Go `t.AsLiteralType().value.(string)`; panics like the Go type assertion.
#[inline]
pub(super) fn literal_string_value(t: TypeId) -> Name {
    // Only a literal type has a literal kind, so the cast can come last.
    if t.literal_kind() == LiteralKind::String {
        return t.literal_text();
    }
    let _ = t.as_literal_type();
    panic!("interface conversion: interface {{}} is not string")
}

// PORT: Go `t.AsLiteralType().value.(jsnum.Number)`.
fn literal_number_value(t: TypeId) -> crate::jsnum::Number {
    match t.as_literal_type().literal_kind() {
        LiteralKind::Number => t.literal_number(),
        _ => panic!("interface conversion: interface {{}} is not jsnum.Number"),
    }
}

// PORT: Go `t.AsLiteralType().value.(bool)`.
fn literal_bool_value(t: TypeId) -> bool {
    match t.as_literal_type().literal_kind() {
        LiteralKind::True => true,
        LiteralKind::False => false,
        _ => panic!("interface conversion: interface {{}} is not bool"),
    }
}

// PORT: Go `slices.Compare` on `[]string`: element-wise `strings.Compare`,
// then the shorter slice is less.
fn compare_string_slices(s1: &[Name], s2: &[Name]) -> i32 {
    for (a, b) in s1.iter().zip(s2.iter()) {
        let c = compare_strings(a, b);
        if c != 0 {
            return c;
        }
    }
    if s1.len() < s2.len() {
        return -1;
    }
    if s1.len() > s2.len() {
        return 1;
    }
    0
}

// Go: checker/utilities.go:628 getSortOrderFlags
// PORT: returns Go `int` as `i64`.
pub fn get_sort_order_flags(t: TypeId) -> i64 {
    // Return TypeFlagsEnum for all enum-like unit types (they'll be sorted by their symbols)
    if t.flags()
        .intersects(TypeFlags::ENUM_LITERAL | TypeFlags::ENUM)
        && !t.flags().intersects(TypeFlags::UNION)
    {
        return i64::from(TypeFlags::ENUM.0);
    }
    i64::from(t.flags().0)
}

impl Checker {
    // Go: checker/utilities.go:636 compareTypeNames
    // PERF: Inlined into `compare_types`, its one caller.
    #[inline(always)]
    pub fn compare_type_names(&self, t1: TypeId, t2: TypeId) -> i32 {
        let s1 = get_type_name_symbol(t1);
        let s2 = get_type_name_symbol(t2);
        if s1 == s2 {
            let (a1, a2) = (t1.alias().type_arguments(), t2.alias().type_arguments());
            // PERF: Two empty lists compare as 0 (`compare_type_lists`).
            // Unnamed types (both symbols nil) take this branch, so skip the call.
            if a1.is_empty() && a2.is_empty() {
                return 0;
            }
            return self.compare_type_lists(&a1, &a2);
        }
        if s1.is_nil() {
            return 1;
        }
        if s2.is_nil() {
            return -1;
        }
        // Equal names compare as 0.
        if s1.name() != s2.name() {
            let c = compare_strings(&s1.name(), &s2.name());
            if c != 0 {
                return c;
            }
        }
        // Keep distinct same-named declarations together before comparing alias arguments or structure.
        // PORT: Go `t1.checker.compareSymbols` is always the worker (see `compare_types`).
        let c = self.compare_symbol_parts(s1, s2);
        if c != 0 {
            return c;
        }
        // Two names without a declaration, as `A.B` and `B`.
        if s1.check_flags().intersects(CheckFlags::UNRESOLVED)
            && let Some(order) = self.compare_symbols_of(t1, t2)
        {
            return order;
        }
        self.compare_type_lists(&t1.alias().type_arguments(), &t2.alias().type_arguments())
    }
}

// Go: checker/utilities.go:655 getTypeNameSymbol
pub fn get_type_name_symbol(t: TypeId) -> SymbolId {
    if t.alias().is_some() {
        return t.alias().symbol();
    }
    if t.flags()
        .intersects(TypeFlags::TYPE_PARAMETER | TypeFlags::STRING_MAPPING)
        || t.object_flags()
            .intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::REFERENCE)
    {
        return t.symbol();
    }
    SymbolId::NIL
}

// Go: checker/utilities.go:672 compareTupleTypes
pub fn compare_tuple_types(t1: TypeId, t2: TypeId) -> i32 {
    if t1 == t2 {
        return 0;
    }
    if t1.readonly() != t2.readonly() {
        return if t1.readonly() { 1 } else { -1 };
    }
    let infos1 = t1.element_infos();
    let infos2 = t2.element_infos();
    if infos1.len() != infos2.len() {
        return infos1.len() as i32 - infos2.len() as i32;
    }
    for i in 0..infos1.len() {
        let c = clamp_compare(i64::from(infos1[i].flags().0) - i64::from(infos2[i].flags().0));
        if c != 0 {
            return c;
        }
    }
    for i in 0..infos1.len() {
        let c = compare_element_labels(
            infos1[i].labeled_declaration(),
            infos2[i].labeled_declaration(),
        );
        if c != 0 {
            return c;
        }
    }
    0
}

// Go: checker/utilities.go:695 compareElementLabels
pub fn compare_element_labels(n1: Node, n2: Node) -> i32 {
    if n1 == n2 {
        return 0;
    }
    if n1.is_nil() {
        return -1;
    }
    if n2.is_nil() {
        return 1;
    }
    compare_strings(n1.name().text(), n2.name().text())
}

impl Checker {
    // Go: checker/utilities.go:708 compareTypeLists
    pub fn compare_type_lists(&self, s1: &[TypeId], s2: &[TypeId]) -> i32 {
        if s1.len() != s2.len() {
            return s1.len() as i32 - s2.len() as i32;
        }
        for (&t1, &t2) in s1.iter().zip(s2) {
            // PERF: `compare_types` of a type and itself is 0.
            if t1 == t2 {
                continue;
            }
            let c = self.compare_type_parts(t1, t2);
            if c != 0 {
                return c;
            }
        }
        0
    }

    // Go: checker/utilities.go:720 compareTypeMappers
    pub fn compare_type_mappers(&self, m1: MapperId, m2: MapperId) -> i32 {
        if m1 == m2 {
            return 0;
        }
        if m1.is_nil() {
            return 1;
        }
        if m2.is_nil() {
            return -1;
        }
        let kind1 = m1.kind();
        let kind2 = m2.kind();
        if kind1 != kind2 {
            return kind1 as i32 - kind2 as i32;
        }
        match kind1 {
            TypeMapperKind::Simple => {
                let c = self.compare_type_parts(m1.source(), m2.source());
                if c != 0 {
                    return c;
                }
                self.compare_type_parts(m1.target(), m2.target())
            }
            TypeMapperKind::Array => {
                let c = self.compare_type_lists(&m1.sources(), &m2.sources());
                if c != 0 {
                    return c;
                }
                self.compare_type_lists(&m1.targets(), &m2.targets())
            }
            TypeMapperKind::Merged => {
                let c = self.compare_type_mappers(m1.m1(), m2.m1());
                if c != 0 {
                    return c;
                }
                self.compare_type_mappers(m1.m2(), m2.m2())
            }
            TypeMapperKind::Unknown => 0,
        }
    }

    // Go: checker/utilities.go:771 getDeclarationModifierFlagsFromSymbol
    pub fn get_declaration_modifier_flags_from_symbol(&self, s: SymbolId) -> ModifierFlags {
        self.get_declaration_modifier_flags_from_symbol_ex(s, false /*isWrite*/)
    }

    /// The accessibility modifiers of `get_declaration_modifier_flags_from_symbol`.
    // PERF: Go drops them for a symbol that is not a class member, so the
    // declaration of such a symbol is not read here (a cache miss).
    pub fn get_accessibility_from_symbol(&self, s: SymbolId) -> ModifierFlags {
        let parent = s.parent();
        if s.value_declaration().is_some()
            && !s.check_flags().intersects(CheckFlags::SYNTHETIC)
            && !(parent.is_some() && parent.flags().intersects(SymbolFlags::CLASS))
        {
            return ModifierFlags::NONE;
        }
        self.get_declaration_modifier_flags_from_symbol(s) & ModifierFlags::ACCESSIBILITY_MODIFIER
    }

    // Go: checker/utilities.go:775 getDeclarationModifierFlagsFromSymbolEx
    pub fn get_declaration_modifier_flags_from_symbol_ex(
        &self,
        s: SymbolId,
        is_write: bool,
    ) -> ModifierFlags {
        let check_flags = s.check_flags();
        if check_flags.intersects(CheckFlags::SYNTHETIC) {
            let mut access_modifier = ModifierFlags::NONE;
            if !is_write && check_flags.intersects(CheckFlags::CONTAINS_PUBLIC)
                || is_write && check_flags.intersects(CheckFlags::CONTAINS_WRITE_PUBLIC)
            {
                access_modifier = ModifierFlags::PUBLIC;
            } else if !is_write && check_flags.intersects(CheckFlags::CONTAINS_PROTECTED)
                || is_write && check_flags.intersects(CheckFlags::CONTAINS_WRITE_PROTECTED)
            {
                access_modifier = ModifierFlags::PROTECTED;
            } else if !is_write && check_flags.intersects(CheckFlags::CONTAINS_PRIVATE)
                || is_write && check_flags.intersects(CheckFlags::CONTAINS_WRITE_PRIVATE)
            {
                access_modifier = ModifierFlags::PRIVATE;
            }
            if check_flags.intersects(CheckFlags::CONTAINS_STATIC) {
                return access_modifier | ModifierFlags::STATIC;
            }
            return access_modifier;
        }
        // PERF: the binder looked at the declarations.
        if check_flags.intersects(CheckFlags::NO_MODIFIERS) {
            return ModifierFlags::NONE;
        }
        if s.value_declaration().is_some() {
            let mut declaration = Node::NIL;
            if is_write {
                declaration = s
                    .declarations()
                    .into_iter()
                    .find(|&d| is_set_accessor_declaration(d))
                    .unwrap_or(Node::NIL);
            }
            if declaration.is_nil() && s.flags().intersects(SymbolFlags::GET_ACCESSOR) {
                declaration = s
                    .declarations()
                    .into_iter()
                    .find(|&d| is_get_accessor_declaration(d))
                    .unwrap_or(Node::NIL);
            }
            if declaration.is_nil() {
                declaration = s.value_declaration();
            }
            let flags = get_combined_modifier_flags(declaration);
            if s.parent().is_some() && s.parent().flags().intersects(SymbolFlags::CLASS) {
                return flags;
            }
            return flags.without(ModifierFlags::ACCESSIBILITY_MODIFIER);
        }
        if s.flags().intersects(SymbolFlags::PROTOTYPE) {
            return ModifierFlags::PUBLIC | ModifierFlags::STATIC;
        }
        ModifierFlags::NONE
    }
}

// PORT: the operator predicates below are renamed with a `checker_` prefix.
// `ast/fields.rs` already exports `is_exponentiation_operator`, ...,
// `is_binary_operator` (Go `ast.IsXxxOperator`, generated from the same kind
// sets), so the unprefixed names would be ambiguous through the prelude.

// Go: checker/utilities.go:2002 quotedAndCommaSeparated
pub fn quoted_and_comma_separated(items: &[String]) -> String {
    items
        .iter()
        .map(|item| format!("'{item}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

// Go: checker/utilities.go:814 isExponentiationOperator
pub fn checker_is_exponentiation_operator(kind: SyntaxKind) -> bool {
    kind == SyntaxKind::AsteriskAsteriskToken
}

// Go: checker/utilities.go:818 isMultiplicativeOperator
pub fn checker_is_multiplicative_operator(kind: SyntaxKind) -> bool {
    kind == SyntaxKind::AsteriskToken
        || kind == SyntaxKind::SlashToken
        || kind == SyntaxKind::PercentToken
}

// Go: checker/utilities.go:822 isMultiplicativeOperatorOrHigher
pub fn checker_is_multiplicative_operator_or_higher(kind: SyntaxKind) -> bool {
    checker_is_exponentiation_operator(kind) || checker_is_multiplicative_operator(kind)
}

// Go: checker/utilities.go:826 isAdditiveOperator
pub fn checker_is_additive_operator(kind: SyntaxKind) -> bool {
    kind == SyntaxKind::PlusToken || kind == SyntaxKind::MinusToken
}

// Go: checker/utilities.go:830 isAdditiveOperatorOrHigher
pub fn checker_is_additive_operator_or_higher(kind: SyntaxKind) -> bool {
    checker_is_additive_operator(kind) || checker_is_multiplicative_operator_or_higher(kind)
}

// Go: checker/utilities.go:834 isShiftOperator
pub fn checker_is_shift_operator(kind: SyntaxKind) -> bool {
    kind == SyntaxKind::LessThanLessThanToken
        || kind == SyntaxKind::GreaterThanGreaterThanToken
        || kind == SyntaxKind::GreaterThanGreaterThanGreaterThanToken
}

// Go: checker/utilities.go:839 isShiftOperatorOrHigher
pub fn checker_is_shift_operator_or_higher(kind: SyntaxKind) -> bool {
    checker_is_shift_operator(kind) || checker_is_additive_operator_or_higher(kind)
}

// Go: checker/utilities.go:843 isRelationalOperator
pub fn checker_is_relational_operator(kind: SyntaxKind) -> bool {
    kind == SyntaxKind::LessThanToken
        || kind == SyntaxKind::LessThanEqualsToken
        || kind == SyntaxKind::GreaterThanToken
        || kind == SyntaxKind::GreaterThanEqualsToken
        || kind == SyntaxKind::InstanceOfKeyword
        || kind == SyntaxKind::InKeyword
}

// Go: checker/utilities.go:848 isRelationalOperatorOrHigher
pub fn checker_is_relational_operator_or_higher(kind: SyntaxKind) -> bool {
    checker_is_relational_operator(kind) || checker_is_shift_operator_or_higher(kind)
}

// Go: checker/utilities.go:852 isEqualityOperator
pub fn checker_is_equality_operator(kind: SyntaxKind) -> bool {
    kind == SyntaxKind::EqualsEqualsToken
        || kind == SyntaxKind::EqualsEqualsEqualsToken
        || kind == SyntaxKind::ExclamationEqualsToken
        || kind == SyntaxKind::ExclamationEqualsEqualsToken
}

// Go: checker/utilities.go:857 isEqualityOperatorOrHigher
pub fn checker_is_equality_operator_or_higher(kind: SyntaxKind) -> bool {
    checker_is_equality_operator(kind) || checker_is_relational_operator_or_higher(kind)
}

// Go: checker/utilities.go:861 isBitwiseOperator
pub fn checker_is_bitwise_operator(kind: SyntaxKind) -> bool {
    kind == SyntaxKind::AmpersandToken
        || kind == SyntaxKind::BarToken
        || kind == SyntaxKind::CaretToken
}

// Go: checker/utilities.go:865 isBitwiseOperatorOrHigher
pub fn checker_is_bitwise_operator_or_higher(kind: SyntaxKind) -> bool {
    checker_is_bitwise_operator(kind) || checker_is_equality_operator_or_higher(kind)
}

impl Checker {
    // Go: checker/utilities.go:881 isObjectLiteralType
    pub fn is_object_literal_type(&self, t: TypeId) -> bool {
        t.object_flags().intersects(ObjectFlags::OBJECT_LITERAL)
    }
}

// Go: checker/utilities.go:885 isDeclarationReadonly
pub fn is_declaration_readonly(declaration: Node) -> bool {
    get_combined_modifier_flags(declaration).intersects(ModifierFlags::READONLY)
        && !is_parameter_property_declaration(declaration, declaration.parent())
}

// orderedSetMapThreshold is the size at which an orderedSet materializes its dedup map.
// Below this, contains() scans the values slice.
// Go: checker/utilities.go:891 orderedSetMapThreshold
pub const ORDERED_SET_MAP_THRESHOLD: usize = 16;

// Go: checker/utilities.go:893 orderedSet
// PORT: Go nil map is `None`.
#[derive(Clone, Debug)]
pub struct OrderedSet<T: Eq + std::hash::Hash + Clone> {
    pub values_by_key: Option<FxHashSet<T>>,
    pub values: Vec<T>,
}

impl<T: Eq + std::hash::Hash + Clone> Default for OrderedSet<T> {
    fn default() -> Self {
        Self {
            values_by_key: None,
            values: Vec::new(),
        }
    }
}

impl<T: Eq + std::hash::Hash + Clone> OrderedSet<T> {
    // Go: checker/utilities.go:963 orderedSet.contains
    pub fn contains(&self, value: &T) -> bool {
        match &self.values_by_key {
            None => self.values.contains(value),
            Some(values_by_key) => values_by_key.contains(value),
        }
    }

    // Go: checker/utilities.go:971 orderedSet.add
    pub fn add(&mut self, value: T) {
        self.values.push(value.clone());
        // Small sets are served by a linear scan over values; only materialize the map once the set
        // grows large enough for hashing to win.
        if self.values_by_key.is_none() {
            if self.values.len() <= ORDERED_SET_MAP_THRESHOLD {
                return;
            }
            let mut values_by_key = FxHashSet::default();
            values_by_key.reserve(self.values.len());
            for v in &self.values[..self.values.len() - 1] {
                values_by_key.insert(v.clone());
            }
            self.values_by_key = Some(values_by_key);
        }
        if let Some(values_by_key) = &mut self.values_by_key {
            values_by_key.insert(value);
        }
    }
}

// Go: checker/utilities.go:987 getContainingFunctionOrClassStaticBlock
pub fn get_containing_function_or_class_static_block(node: Node) -> Node {
    find_ancestor(
        node.parent(),
        is_function_like_or_class_static_block_declaration,
    )
}

impl Checker {
    // Go: checker/utilities.go:1001 isTypeUsableAsPropertyName
    pub fn is_type_usable_as_property_name(&self, t: TypeId) -> bool {
        t.flags()
            .intersects(TypeFlags::STRING_OR_NUMBER_LITERAL_OR_UNIQUE)
    }

    // Go: checker/utilities.go:1008 getPropertyNameFromType
    /**
     * Gets the symbolic name for a member from its type.
     */
    pub fn get_property_name_from_type(&self, t: TypeId) -> String {
        if t.flags().intersects(TypeFlags::STRING_LITERAL) {
            return self
                .property_name_of_text(literal_string_value(t))
                .to_string();
        }
        if t.flags().intersects(TypeFlags::NUMBER_LITERAL) {
            return literal_number_value(t).to_string();
        }
        if t.flags().intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
            return t.as_unique_es_symbol_type().name().to_string();
        }
        panic!("Unhandled case in getPropertyNameFromType")
    }
}

// Go: checker/utilities.go:1020 isNumericLiteralName
pub fn is_numeric_literal_name(name: &str) -> bool {
    // The intent of numeric names is that
    //     - they are names with text in a numeric form, and that
    //     - setting properties/indexing with them is always equivalent to doing so with the numeric literal 'numLit',
    //         acquired by applying the abstract 'ToNumber' operation on the name's text.
    //
    // The subtlety is in the latter portion, as we cannot reliably say that anything that looks like a numeric literal is a numeric name.
    // In fact, it is the case that the text of the name must be equal to 'ToString(numLit)' for this to hold.
    //
    // Consider the property name '"0xF00D"'. When one indexes with '0xF00D', they are actually indexing with the value of 'ToString(0xF00D)'
    // according to the ECMAScript specification, so it is actually as if the user indexed with the string '"61453"'.
    // Thus, the text of all numeric literals equivalent to '61543' such as '0xF00D', '0xf00D', '0170015', etc. are not valid numeric names
    // because their 'ToString' representation is not equal to their original text.
    // This is motivated by ECMA-262 sections 9.3.1, 9.8.1, 11.1.5, and 11.2.1.
    //
    // Here, we test whether 'ToString(ToNumber(name))' is exactly equal to 'name'.
    // The '+' prefix operator is equivalent here to applying the abstract ToNumber operation.
    // Applying the 'toString()' method on a number gives us the abstract ToString operation on a number.
    //
    // Note that this accepts the values 'Infinity', '-Infinity', and 'NaN', and that this is intentional.
    // This is desired behavior, because when indexing with them as numeric entities, you are indexing
    // with the strings '"Infinity"', '"-Infinity"', and '"NaN"' respectively.
    //
    // PERF: each number text starts with one of these bytes.
    matches!(
        name.as_bytes().first(),
        Some(b'0'..=b'9' | b'-' | b'I' | b'N')
    ) && crate::jsnum::from_string(name).to_string() == name
}

// Go: checker/utilities.go:1045 isThisProperty
pub fn is_this_property(node: Node) -> bool {
    (is_property_access_expression(node) || is_element_access_expression(node))
        && node.expression().kind() == SyntaxKind::ThisKeyword
}

#[cfg(test)]
mod merged_declaration_tests {
    use crate::checker::checker_p21::augment_filter_tests::with_diagnostics_of_a;

    /// What one declaration of a symbol says is not true for the others. Two
    /// marks of the binder gave a false error in these programs. Go prints
    /// nothing.
    #[test]
    fn a_mark_holds_for_all_declarations_of_a_symbol() {
        // Only one declaration of `List` is in the exports of the file.
        let list = r#"interface List { items: number[]; }
export interface List { [Symbol.iterator](): Iterator<number>; }
declare const list: List;
export default list;
"#;
        let iterates = r#"import list from "./list";
for (const x of list) x.toFixed();
"#;
        // The `prototype` of a class is static, but it has no declaration.
        let prototype = r#"declare class C { x: number }
declare namespace C { type prototype = string }
declare class D { prototype: any }
declare const Base: typeof C & D;
class S extends Base { static m() { return super.prototype; } }
"#;
        for a in [iterates, prototype] {
            let files = [("list.d.ts", list.to_string()), ("a.ts", a.to_string())];
            let options = r#""strict": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "noEmit": true"#;
            let codes: Vec<i32> = with_diagnostics_of_a(&files, options, |_, diagnostics, _| {
                diagnostics.iter().map(|d| d.code).collect()
            });
            assert!(codes.is_empty(), "{codes:?}: {a}");
        }
    }
}

#[cfg(test)]
pub(crate) mod union_sort_tests {
    use super::*;
    use crate::gostd::slices::{binary_search_func, sort_stable_func};
    use crate::scanner_util::go_string_from_bytes;
    use std::cmp::Ordering;

    /// Strings in the port form of Go strings: ASCII, long shared prefixes,
    /// NUL, non-ASCII, lone surrogate and invalid byte units, the internal
    /// symbol name prefix.
    fn strings() -> Vec<String> {
        let mut v: Vec<String> = [
            "",
            "a",
            "ab",
            "abc",
            "abcdefghijk",
            "abcdefghijkl",
            "abcdefghijkm",
            "abcdefghij",
            "abcdefghijk\u{0}",
            "\u{0}",
            "Z",
            "zz",
            "é",
            "aé",
            "a\u{7f}",
            "abcdefghijé",
            "abcdefghijkéz",
            "\u{FDD0}",
            crate::ast::INTERNAL_SYMBOL_NAME_PREFIX,
            "日本",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for bytes in [
            &[0x61, 0xfe][..],
            &[0x61, 0x80, 0x62],
            &[0xed, 0xa0, 0x80],
            &[0x61, 0xed, 0xbf, 0xbf],
            &[0xff],
        ] {
            v.push(go_string_from_bytes(bytes.to_vec()));
        }
        v
    }

    /// The prefix order never contradicts Go `strings.Compare`.
    #[test]
    fn go_bytes_prefix_keeps_go_string_order() {
        let v = strings();
        let mut decided = 0;
        for a in &v {
            for b in &v {
                if go_bytes_prefix(a) < go_bytes_prefix(b) {
                    decided += 1;
                    assert_eq!(compare_go_strings(a, b), Ordering::Less, "{a:?} {b:?}");
                }
            }
        }
        assert!(decided > 200, "{decided}");
    }

    /// `compare_numbers`, the order of number literal types, is Go
    /// `cmp.Compare` order.
    #[test]
    fn number_sort_value_is_cmp_compare_order() {
        let v = [
            f64::NAN,
            f64::NEG_INFINITY,
            -1e300,
            -1.5,
            -f64::MIN_POSITIVE,
            -0.0,
            0.0,
            5e-324,
            1.0,
            1.5,
            1e300,
            f64::INFINITY,
        ];
        for (i, &a) in v.iter().enumerate() {
            for (j, &b) in v.iter().enumerate() {
                let c = compare_numbers(crate::jsnum::Number(a), crate::jsnum::Number(b));
                // `v` is in order, and -0 is equal to +0.
                let want = if a == b { Ordering::Equal } else { i.cmp(&j) };
                assert_eq!(c.cmp(&0), want, "{a:?} {b:?}");
            }
        }
    }

    /// The types of the type aliases in `source` (one file `a.ts`), then
    /// the members of those that are unions or intersections, on the
    /// checker of that file. Each call writes its files in a temp dir of
    /// its own, so no call reads or removes the files of another.
    pub(crate) fn with_alias_types<R: Send + 'static>(
        source: &str,
        f: impl FnOnce(&mut Checker, &[TypeId]) -> R + Send + 'static,
    ) -> R {
        static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ts_goport_unionsort_{}_{call}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.ts"), source).unwrap();
        std::fs::write(
            dir.join("tsconfig.json"),
            r#"{ "compilerOptions": { "strict": true, "target": "es2020", "types": [] }, "files": ["a.ts"] }"#,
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
            let mut types: Vec<TypeId> = file
                .statements()
                .iter()
                .filter(|s| s.kind() == SyntaxKind::TypeAliasDeclaration)
                .map(|alias| checker.get_type_from_type_node(alias.type_()))
                .collect();
            // Then the members of the unions and intersections, which have
            // no alias.
            for i in 0..types.len() {
                if types[i]
                    .flags()
                    .intersects(TypeFlags::UNION_OR_INTERSECTION)
                {
                    for m in types[i].types() {
                        if !types.contains(&m) {
                            types.push(m);
                        }
                    }
                }
            }
            f(checker, &types)
        });
        drop(scope);
        crate::program::release_program(program);
        result
    }

    /// Members with a declaration (interfaces, a class, an object literal
    /// type) and mapped type members without one, whose names share long
    /// prefixes or are not ASCII.
    const SYMBOL_SOURCE: &str = r#"
interface I { b: 1; a: 1; abcdefghij1: 1; abcdefghij2: 1 }
interface J { a: 2; z: 2 }
class C { m() {} n = 1 }
type O = { q: 1; p: 2 }
type K = "b" | "a" | "abcdefghij1" | "abcdefghij2" | "abcdefgh" | "abcdefghX" | "abcdefg" | "abcdefgX" | "é" | "aé" | "Z" | "";
type M = { [P in K]: P };
type M2 = { [P in K | "extra" | "q"]: 1 };
type H = { [P in keyof I]: 2 };
type U = I & M & O;
"#;

    /// The `SymbolSortKey` order never contradicts `compareSymbolsWorker`, and
    /// `sort_symbols` gives Go's sort (`gostd` with
    /// `compare_symbols_worker`) on many orders of the symbols.
    #[test]
    fn symbol_sort_order_agrees_with_compare_symbols() {
        with_alias_types(SYMBOL_SOURCE, |c, types| {
            let mut symbols: Vec<SymbolId> = Vec::new();
            for &t in types {
                for s in c.get_properties_of_type(t) {
                    if !symbols.contains(&s) {
                        symbols.push(s);
                    }
                }
            }
            let mut last_file = (Node::NIL, 0);
            let keys: Vec<SymbolSortKey> = symbols
                .iter()
                .map(|&s| c.symbol_sort_key(s, &mut last_file))
                .collect();
            let mut decided = 0;
            let mut by_name = 0;
            let mut ties = 0;
            for a in &keys {
                for b in &keys {
                    let (order_a, order_b, a, b) = (a.order, b.order, a.symbol, b.symbol);
                    if a == b {
                        continue;
                    }
                    assert!(order_a != NO_SORT_ORDER, "{:?}", a.name());
                    let s = c.compare_symbols_worker(a, b).signum();
                    match order_a.cmp(&order_b) {
                        Ordering::Less => assert_eq!(s, -1, "{:?} {:?}", a.name(), b.name()),
                        Ordering::Greater => assert_eq!(s, 1, "{:?} {:?}", a.name(), b.name()),
                        Ordering::Equal => ties += 1,
                    }
                    decided += usize::from(order_a != order_b);
                    by_name += usize::from(
                        order_a != order_b
                            && a.declarations().is_empty()
                            && b.declarations().is_empty(),
                    );
                }
            }
            // Names that share their first 8 bytes tie (the order keeps 63
            // bits of them).
            let key = |name: &str| {
                keys.iter()
                    .find(|k| k.symbol.declarations().is_empty() && &*k.symbol.name() == name)
                    .unwrap_or_else(|| panic!("no member {name:?} without a declaration"))
                    .order
            };
            assert_eq!(key("abcdefghij1"), key("abcdefghij2"));
            assert_eq!(key("abcdefgh"), key("abcdefghX"));
            assert_ne!(key("abcdefg"), key("abcdefgX"));
            assert!(
                decided > 400 && by_name > 100 && ties > 0,
                "{decided} {by_name} {ties}"
            );
            let mut state = 0x9e37_79b9_7f4a_7c15u64;
            for round in 0..64 {
                let mut list: Vec<SymbolId> = symbols.clone();
                for i in (1..list.len()).rev() {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    list.swap(i, (state % (i as u64 + 1)) as usize);
                }
                let n = 2 + round % (list.len() - 1);
                list.truncate(n);
                let mut keyed = list.clone();
                c.sort_symbols(&mut keyed);
                let mut go = list;
                crate::gostd::slices::sort_func(&mut go, |&a, &b| c.compare_symbols_worker(a, b));
                assert_eq!(keyed, go, "round {round}");
            }
        });
    }

    /// Each arm of `compare_types`, and the ties: two interfaces with one
    /// name, references to one generic type, intersections with the same
    /// first member, string literals with a long shared prefix, objects
    /// with no symbol (tuples), instantiations of one anonymous type,
    /// instantiation expression types beside other object types.
    const SOURCE: &str = r#"
interface A { a: 1 }
interface B { b: 1 }
interface Abcdefghijklmn1 { c: 1 }
interface Abcdefghijklmn2 { d: 1 }
namespace N1 { export interface Same { x: 1 } }
namespace N2 { export interface Same { y: 1 } }
enum E { X, Y, Z = "z" }
declare const s1: unique symbol;
declare const s2: unique symbol;
declare function f<T>(x: T): { v: T };
type T0 = string;
type T1 = number;
type T2 = boolean;
type T3 = any;
type T4 = unknown;
type T5 = never;
type T6 = undefined;
type T7 = null;
type T8 = void;
type T9 = object;
type T10 = bigint;
type T11 = symbol;
type T12 = "abcdefghijklmnop1";
type T13 = "abcdefghijklmnop2";
type T14 = "abc";
type T15 = "";
type T16 = "é";
type T17 = "aé";
type T18 = 1;
type T19 = -1;
type T20 = 0;
type T21 = 1.5;
type T22 = 1e300;
type T23 = true;
type T24 = false;
type T25 = 10n;
type T26 = -5n;
type T27 = A;
type T28 = B;
type T29 = N1.Same;
type T30 = N2.Same;
type T31 = A[];
type T32 = B[];
type T33 = Array<string>;
type T34 = Promise<A>;
type T35 = Promise<B>;
type T36 = [string];
type T37 = [number, string];
type T38 = readonly [string];
type T39 = { x: 1 };
type T40 = { y: 2 };
type T41 = () => void;
type T42 = A & B;
type T43 = A & { z: 1 };
type T44 = A & B & { z: 1 };
type T45 = string & { __brand: 1 };
type T46 = number & { __brand: 1 };
type T47 = E;
type T48 = E.X;
type T49 = E.Y;
type T50 = E.Z;
type T51 = typeof s1;
type T52 = typeof s2;
type T53 = `a${string}`;
type T54 = `b${number}`;
type T55 = `abcdefghijklmn${string}x`;
type T56 = `abcdefghijklmn${number}y`;
type T57 = keyof A;
type T58 = A["a"];
type T59 = Uppercase<string>;
type T60 = A | B;
type T61 = "a" | "b";
type T62 = string | number;
type T63 = Abcdefghijklmn1;
type T64 = Abcdefghijklmn2;
type T65 = ReturnType<typeof f<string>>;
type T66 = ReturnType<typeof f<number>>;
type T67 = Abcdefghijklmn1 & B;
type T68 = Abcdefghijklmn2 & B;
type T69 = Promise<A> | Promise<B> | Array<A> | Array<B> | [A] | [B, A];
type T70 = (A & B) | (A & { z: 1 }) | (Abcdefghijklmn1 & B) | (B & Abcdefghijklmn2);
type T71 = "abcdefghijklmnop1" | "abcdefghijklmnop2" | `x${string}` | `x${number}`;
type T72 = { x: 1 } | { y: 2 } | ReturnType<typeof f<string>> | ReturnType<typeof f<number>>;
type T73 = typeof f;
type T74 = typeof f<string>;
type T75 = typeof f<number>;
type T76 = typeof f<boolean> | [string] | {} | { x: 1 };
"#;

    /// With `SharedRules::type_order` two types can be equal in all that their
    /// constructors set. The arbitrary order of two such parts must not decide
    /// the order of two types that differ in another part: a user can see that
    /// order in a message, and it would change from run to run.
    #[test]
    fn equal_parts_do_not_decide_the_order_of_types() {
        with_alias_types("type A = { a: 1 }; type B = { b: 1 };", |c, types| {
            let symbol = c.new_symbol(
                SymbolFlags::TYPE_LITERAL,
                crate::ast::INTERNAL_SYMBOL_NAME_TYPE,
            );
            let twins =
                [0, 1].map(|_| c.new_anonymous_type(symbol, SymbolTable::NIL, &[], &[], &[]));
            let a = c.create_tuple_type(&[twins[0], types[0]]);
            let b = c.create_tuple_type(&[twins[1], types[1]]);
            let mut twin_orders = FxHashSet::default();
            // All seeds can give one order by chance.
            for seed in 0..64 {
                c.fixed.shared_rules.type_order = true;
                c.fixed.shared_rules.scramble = seed;
                assert!(c.compare_types(a, b) < 0 && c.compare_types(b, a) > 0);
                let order = c.compare_types(twins[0], twins[1]).signum();
                assert_eq!(order, -c.compare_types(twins[1], twins[0]).signum());
                twin_orders.insert(order);
            }
            assert_eq!(twin_orders.len(), 2, "the seed changes nothing");
        });
    }

    /// `compare_types` is a strict total order on the types of `SOURCE`. A run
    /// merge needs that.
    #[test]
    fn union_sort_key_agrees_with_compare_types() {
        with_alias_types(SOURCE, |c, types| {
            let mut types = types.to_vec();
            sort_stable_func(&mut types, |&a, &b| c.compare_types(a, b));
            types.dedup();
            assert!(types.len() > 70, "{}", types.len());
            for (i, &a) in types.iter().enumerate() {
                for (j, &b) in types.iter().enumerate() {
                    let c = (
                        c.compare_types(a, b).signum(),
                        -c.compare_types(b, a).signum(),
                    );
                    let want = i.cmp(&j) as i32;
                    assert_eq!(c, (want, want), "{a:?} {b:?}");
                }
            }
        });
    }

    /// Go `addTypesToUnion`: all members, with Go's stable sort and
    /// `CompareTypes`, once each.
    fn go_union_members(c: &Checker, sources: &[TypeId]) -> Vec<TypeId> {
        let mut types = Vec::new();
        let mut last = TypeId::NIL;
        for &t in sources {
            if t == last {
                continue;
            }
            if t.flags().intersects(TypeFlags::UNION) {
                types.extend(t.types());
            } else if !t.flags().intersects(TypeFlags::NEVER) {
                types.push(t);
            }
            last = t;
        }
        sort_stable_func(&mut types, |&a, &b| c.compare_types(a, b));
        types.dedup();
        types
    }

    /// The next number of a deterministic random row.
    fn next_random(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state as usize
    }

    /// The member list of a union and the searches in it are Go's (`gostd`
    /// sort and search with `compare_types`), for many orders of the types
    /// with repeated types.
    #[test]
    fn keyed_sort_and_search_match_go() {
        with_alias_types(SOURCE, |c, types| {
            let mut state = 0x9e37_79b9_7f4a_7c15u64;
            for round in 0..256 {
                let n = 2 + round % 79;
                let mut list: Vec<TypeId> = (0..n)
                    .map(|_| types[next_random(&mut state) % types.len()])
                    .collect();
                if round % 3 == 0 {
                    // Few long runs.
                    let middle = next_random(&mut state) % n;
                    list[..middle].sort_by(|&a, &b| c.compare_types(a, b).cmp(&0));
                    list[middle..].sort_by(|&a, &b| c.compare_types(a, b).cmp(&0));
                }
                let go = go_union_members(c, &list);
                let mut set = TypeSet::new();
                let (_, ordered) = c.add_types_to_union(&list, &mut set);
                assert_eq!((&set[..], ordered), (&go[..], true), "round {round}");
                for &t in types {
                    let want = binary_search_func(&go[..], t, |&a, &b| c.compare_types(a, b));
                    assert_eq!(c.search_union_types(&go, t), want, "round {round}");
                    assert_eq!(c.contains_type(&go, t), want.1, "round {round}");
                }
            }
        });
    }

    /// `SOURCE` with unions of interfaces crossed with unions of interfaces,
    /// so many intersections share their first member.
    const LARGE_SOURCE: &str = r#"
interface SvelteShorthandAttribute { k: 1 }
interface SvelteShorthandDirective { k: 2 }
interface SvelteProgram { k: 3 }
interface SvelteScriptElement { k: 4 }
interface Box<T> { v: T }
type U0 = (A | B | SvelteProgram | SvelteScriptElement) & (SvelteShorthandAttribute | SvelteShorthandDirective | Box<A> | Box<B> | { w: 1 });
type U1 = (A | SvelteProgram) & (B | Box<string>) & ({ p: 1 } | SvelteShorthandAttribute);
"#;

    /// `aliases` and the members of the unions of them, once each.
    fn with_members(aliases: &[TypeId]) -> Vec<TypeId> {
        let mut types = aliases.to_vec();
        for &t in aliases {
            if t.flags().intersects(TypeFlags::UNION) {
                types.extend(t.types());
            }
        }
        types.sort_unstable_by_key(|t| t.id());
        types.dedup();
        types
    }

    /// Go compares two instantiation expression types by expression. It
    /// compares one of them and a spread, which can have its symbol, by
    /// symbol. So Go's order can have a cycle. No merge runs then, and a
    /// union has the list of Go's sort.
    #[test]
    fn spread_of_an_instantiation_expression_is_sorted_as_go() {
        const SPREAD: &str = r#"
declare function f<T>(x: T): T;
declare namespace f { export const p: 1; }
declare const c: boolean;
const s = f<string>;
const n = f<number>;
function spread<T>(t: T) { return { ...t, ...(c ? s : {}) }; }
type S = typeof s;
type N = typeof n;
type Copy = ReturnType<typeof spread>;
"#;
        with_alias_types(SPREAD, |c, types| {
            let (s, n) = (types[0], types[1]);
            let copy = *types
                .iter()
                .find(|&&t| t != s && t.symbol() == s.symbol())
                .expect("a spread with the symbol of `s`");
            assert!(!c.type_order.not_transitive.get());
            // The later expression gets the lower symbol id.
            assert!(symbol_number(n.symbol()) < symbol_number(s.symbol()));
            for (a, b) in [(copy, s), (s, n), (n, copy)] {
                assert!(c.compare_types(a, b) < 0, "{a:?} {b:?}");
            }
            for list in [
                [copy, s, n],
                [copy, n, s],
                [s, copy, n],
                [s, n, copy],
                [n, copy, s],
                [n, s, copy],
            ] {
                let go = go_union_members(c, &list);
                let mut set = TypeSet::new();
                let (_, ordered) = c.add_types_to_union(&list, &mut set);
                assert_eq!((&set[..], ordered), (&go[..], false), "{list:?}");
            }
        });
    }

    /// Long lists with many repeated types and unions have Go's members.
    #[test]
    fn large_union_sort_matches_go() {
        with_alias_types(&format!("{SOURCE}{LARGE_SOURCE}"), |c, aliases| {
            let types = with_members(aliases);
            let mut state = 0x2545_f491_4f6c_dd1du64;
            for n in [4097, 12295] {
                let list: Vec<TypeId> = (0..n)
                    .map(|_| types[next_random(&mut state) % types.len()])
                    .collect();
                let go = go_union_members(c, &list);
                let mut set = TypeSet::new();
                let (_, ordered) = c.add_types_to_union(&list, &mut set);
                assert_eq!((&set[..], ordered), (&go[..], true), "n {n}");
            }
        });
    }

    /// `contains_types` gives Go's answer: each source searched with
    /// `compare_types` in Go's order of the targets, up to the first miss.
    /// The targets lack some of the types.
    #[test]
    fn entry_searches_match_go() {
        with_alias_types(&format!("{SOURCE}{LARGE_SOURCE}"), |c, aliases| {
            let mut types = with_members(aliases);
            sort_stable_func(&mut types, |&a, &b| c.compare_types(a, b));
            let go = |targets: &[TypeId], sources: &[TypeId]| {
                sources
                    .iter()
                    .all(|&t| binary_search_func(targets, t, |&a, &b| c.compare_types(a, b)).1)
            };
            let mut state = 0x9e37_79b9_7f4a_7c15u64;
            let (mut found, mut missed) = (0, 0);
            for round in 0..64 {
                let (mut targets, mut sources) = (Vec::new(), Vec::new());
                for &t in &types {
                    let random = next_random(&mut state);
                    if round % 2 == 0 || random % 16 != 0 {
                        targets.push(t);
                    }
                    if random % 3 == 0 {
                        sources.push(t);
                    }
                }
                let want = go(&targets, &sources);
                assert_eq!(c.contains_types(&targets, &sources), want, "round {round}");
                if want {
                    found += 1
                } else {
                    missed += 1
                }
                for &t in &types {
                    let want = go(&targets, &[t]);
                    assert_eq!(c.contains_types(&targets, &[t]), want, "{t:?}");
                }
            }
            assert!(found > 0 && missed > 0, "{found} {missed}");
        });
    }

    /// The one effect of `compare_types` is a lazy symbol id:
    /// `compare_symbols_worker` falls back to ids for two symbols with no
    /// declaration and one name (Go makes such symbols for import
    /// attributes, checker.go:5604). A run merge gives up there, and Go's
    /// sort runs. So the `LARGE_SOURCE` types get 24 anonymous types of such
    /// symbols, and the intersections of each with `A`, and
    /// `add_types_to_union` and Go's sort of one shuffle, each on its own
    /// checker, give the same list, and give ids to the same symbols in the
    /// same order. Then the symbols have ids, and a merge does not give up.
    #[test]
    fn large_union_sort_assigns_go_symbol_ids() {
        let run = |merge: bool| {
            with_alias_types(&format!("{SOURCE}{LARGE_SOURCE}"), move |c, aliases| {
                let mut types = with_members(aliases);
                let a = aliases[0];
                let bare: Vec<SymbolId> = (0..24)
                    .map(|_| {
                        c.new_symbol(
                            SymbolFlags::TYPE_LITERAL,
                            crate::ast::INTERNAL_SYMBOL_NAME_TYPE,
                        )
                    })
                    .collect();
                for &symbol in &bare {
                    let t = c.new_anonymous_type(symbol, SymbolTable::NIL, &[], &[], &[]);
                    let both = c.get_intersection_type(&[t, a]);
                    types.extend([t, both]);
                }
                let mut state = 0x6a09_e667_f3bc_c908u64;
                let list: Vec<TypeId> = (0..4097)
                    .map(|_| types[next_random(&mut state) % types.len()])
                    .collect();
                assert!(bare.iter().all(|symbol| symbol.go_id() == 0));
                let members = if merge {
                    let mut members = TypeSet::new();
                    let (_, ordered) = c.add_types_to_union(&list, &mut members);
                    assert!(!ordered, "the merge gave up");
                    let mut again = TypeSet::new();
                    let (_, ordered) = c.add_types_to_union(&list, &mut again);
                    assert_eq!((&again, ordered), (&members, true));
                    members.to_vec()
                } else {
                    go_union_members(c, &list)
                };
                // The bare symbols that the sort gave an id, in the order of
                // their ids. Other tests of the process take ids too.
                let mut given: Vec<usize> =
                    (0..bare.len()).filter(|&i| bare[i].go_id() != 0).collect();
                given.sort_by_key(|&i| bare[i].go_id());
                let order: Vec<usize> = members
                    .iter()
                    .map(|t| types.iter().position(|x| x == t).unwrap())
                    .collect();
                (order, given)
            })
        };
        let (merged, go) = (run(true), run(false));
        assert!(go.1.len() >= 12, "Go's sort gave {} symbol ids", go.1.len());
        assert_eq!(merged.1, go.1, "the bare symbols with an id");
        assert_eq!(merged.0, go.0, "the order");
    }
}
