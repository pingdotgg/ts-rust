//! Port of typescript-go `internal/binder/binder.go` lines 1-910.
//!
//! As in Go, the binder writes the symbol, the flow node and the flags of a
//! node into the node. The fields that Go keeps on `ast.SourceFile` are in
//! `FileBindData`, which `BoundFile::install` gives to the file.

use super::*;
use crate::frontend::module::try_parse_pattern;
use crate::frontend::tspath::remove_file_extension;
use crate::prelude::*;
use std::cell::Cell;

// Go: binder/binder.go:44 ExpandoAssignmentInfo
#[derive(Clone, Copy, Debug, Default)]
pub struct ExpandoAssignmentInfo {
    pub(super) node: Node,
    pub(super) container: Node,
    pub(super) block_scope_container: Node,
}

// Go: binder/binder.go:50 Binder
//
// PORT: `bindFunc` (a cached closure over `b.bind`) is not stored. The arenas
// of Go are `heap`.
pub struct Binder<'a> {
    pub(super) file: Node,
    /// The other fields of `file`.
    pub(super) info: &'a SourceFileInfo,
    pub(super) unreachable_flow: FlowNodeId,

    pub(super) container: Node,
    pub(super) this_container: Node,
    pub(super) block_scope_container: Node,
    pub(super) last_container: Node,
    pub(super) current_flow: FlowNodeId,
    pub(super) current_break_target: FlowNodeId,
    pub(super) current_continue_target: FlowNodeId,
    pub(super) current_return_target: FlowNodeId,
    pub(super) current_true_target: FlowNodeId,
    pub(super) current_false_target: FlowNodeId,
    /// Target of a nullish left operand of the ?? or ??= whose left operand is being bound
    pub(super) current_nullish_target: FlowNodeId,
    /// Target of a falsy, non-nullish left operand of that ?? or ??=
    pub(super) current_falsy_target: FlowNodeId,
    pub(super) current_exception_target: FlowNodeId,
    pub(super) pre_switch_case_flow: FlowNodeId,
    /// The labels around the current node, the innermost last.
    pub(super) active_labels: Vec<ActiveLabel>,
    pub(super) emit_flags: NodeFlags,
    pub(super) seen_this_keyword: bool,
    pub(super) has_explicit_return: bool,
    pub(super) has_flow_effects: bool,
    pub(super) in_assignment_pattern: bool,
    pub(super) not_const_enum_only_modules: FxHashSet<SymbolId>,
    /// The memory of the symbols, tables and flow nodes of `file`.
    pub(super) heap: Bump,
    /// `FileBindData::flow_count`.
    flow_count: Cell<u32>,
    /// The labels that `finish_flow_label` gave back.
    free_labels: Vec<FlowNodeId>,
    pub(super) expando_assignments: Vec<ExpandoAssignmentInfo>,
    pub(super) seen_common_js_module_indicator: bool,
    /// The binder fields of Go `ast.SourceFile`.
    pub(super) file_bind: FileBindData,
    /// The stack of `bind_binary_expression_flow`.
    pub(super) binary_frames: Vec<super::binder_p3::BinaryFrame>,
    /// For `get_module_instance_state_in`.
    searched_blocks: SearchedBlocks,
    /// `bind_new_source_file` gives up below this stack address. 0: it is
    /// another bind.
    stack_end: usize,
}

// Go: binder/binder.go:88 ActiveLabel
#[derive(Clone, Copy, Debug)]
pub struct ActiveLabel {
    pub(super) break_target: FlowNodeId,
    pub(super) continue_target: FlowNodeId,
    pub(super) name: Name,
    pub(super) referenced: bool,
}

// Go: binder/binder.go:99 BindSourceFile
//
// PORT: the `OnceLock` of `SourceFile::file_bind` is Go's `file.BindOnce`.
// Threads can bind different files at the same time.
pub fn bind_source_file(file: Node) {
    source_file(file)
        .file_bind
        .get_or_init(|| bind_source_file_detached(file).take());
}

/// The output of a bind that the file does not have yet. A drop before
/// `install` sets the nodes back as the parse left them: the symbols that they
/// name die with the bind. A panic in the binder does this too.
#[must_use]
pub struct BoundFile {
    /// `None` when the output is taken.
    file: Option<SharedFile>,
    data: FileBindData,
}

impl BoundFile {
    /// Gives the output to the file. Panics when the file is bound.
    pub fn install(mut self) {
        let file = self.file.take().expect("the output is not taken");
        let data = std::mem::take(&mut self.data);
        assert!(file.file_bind.set(data).is_ok(), "file already bound");
    }

    fn take(mut self) -> FileBindData {
        self.file = None;
        std::mem::take(&mut self.data)
    }
}

impl Drop for BoundFile {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            reset_binder_data(file.root);
        }
    }
}

/// Test builds only: `Some((file, symbols))` makes the next bind of file
/// `file` (`Node::file_index`) panic when it has made `symbols` symbols. The
/// bind that takes it sets it back to `None`.
#[cfg(test)]
pub(crate) static TEST_PANIC_IN_BIND: std::sync::Mutex<Option<(usize, usize)>> =
    std::sync::Mutex::new(None);

/// Held by the tests that use `TEST_PANIC_IN_BIND`.
#[cfg(test)]
pub(crate) static TEST_PANIC_BINDS: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Go: binder/binder.go:124 bindSourceFile
/// Binds `file`, which no other thread binds. `program::bind_all` binds the
/// files this way before anything must see their binder output.
pub fn bind_source_file_detached(file: Node) -> BoundFile {
    bind_source_file_above(file, 0)
}

/// The stack of `bind_new_source_file`: about 1,000 levels of nodes.
const NEW_FILE_STACK: usize = 256 << 10;

/// `bind_source_file_detached` for a file that no other code has seen.
/// `None`: the file is deep, or the bind panicked. Then its nodes have a part
/// of the binder output, and the caller must parse it again.
// PORT: not in Go. A bind of a deep file can overflow the stack, and it can
// take quadratic time (`is_narrowing_expression` of each `?.` in a chain).
pub fn bind_new_source_file(file: Node) -> Option<BoundFile> {
    let stack_end = stack_address().saturating_sub(NEW_FILE_STACK);
    crate::core::go_recover(|| bind_source_file_above(file, stack_end)).ok()
}

/// An address in the current stack frame.
#[inline(always)]
fn stack_address() -> usize {
    let here = 0u8;
    std::ptr::from_ref(&here).addr()
}

fn bind_source_file_above(file: Node, stack_end: usize) -> BoundFile {
    let source = source_file(file);
    assert!(source.file_bind.get().is_none(), "file already bound");
    let mut bound = BoundFile {
        file: Some(source.share()),
        data: FileBindData::default(),
    };
    let mut b = Binder::new(&source);
    b.stack_end = stack_end;
    b.unreachable_flow = b.new_flow_node(FlowFlags::UNREACHABLE);
    b.bind(file);
    b.bind_deferred_expando_assignments();
    // The binder does not go in the order of the positions. It adds an
    // assignment before the ones in it.
    let assignments = &mut b.file_bind.assignments;
    crate::gostd::slices::stable_sort_by_u32(assignments, |&(pos, _)| pos as u32);
    bound.data = FileBindData {
        heap: b.heap.freeze(),
        flow_count: b.flow_count.get(),
        ..b.file_bind
    };
    bound
}

/// Ends the bind of `bind_new_source_file` without a message.
#[cold]
#[inline(never)]
fn give_up() -> ! {
    std::panic::resume_unwind(Box::new("a deep file"))
}

impl<'a> Binder<'a> {
    /// Notes that `levels` nodes wait in a list and not on the stack.
    #[inline]
    pub(super) fn check_depth(&self, levels: usize) {
        if levels > 1_000 && self.stack_end != 0 {
            give_up();
        }
    }

    fn new(source: &'a SourceFile) -> Self {
        Binder {
            file: source.root,
            info: &source.info,
            unreachable_flow: FlowNodeId::NIL,
            container: Node::NIL,
            this_container: Node::NIL,
            block_scope_container: Node::NIL,
            last_container: Node::NIL,
            current_flow: FlowNodeId::NIL,
            current_break_target: FlowNodeId::NIL,
            current_continue_target: FlowNodeId::NIL,
            current_return_target: FlowNodeId::NIL,
            current_true_target: FlowNodeId::NIL,
            current_false_target: FlowNodeId::NIL,
            current_nullish_target: FlowNodeId::NIL,
            current_falsy_target: FlowNodeId::NIL,
            current_exception_target: FlowNodeId::NIL,
            pre_switch_case_flow: FlowNodeId::NIL,
            active_labels: Vec::new(),
            emit_flags: NodeFlags::NONE,
            seen_this_keyword: false,
            has_explicit_return: false,
            has_flow_effects: false,
            in_assignment_pattern: false,
            not_const_enum_only_modules: FxHashSet::default(),
            // `FlowNodeId::file` reads the owner.
            heap: Bump::with_owner(source.root.file_index() as u32 + 1),
            flow_count: Cell::new(0),
            free_labels: Vec::new(),
            expando_assignments: Vec::new(),
            seen_common_js_module_indicator: false,
            file_bind: FileBindData::default(),
            binary_frames: Vec::new(),
            searched_blocks: SearchedBlocks::default(),
            stack_end: 0,
        }
    }

    /// Go `ast.GetLocals(container)`. A new table has room for the statements
    /// of `container`.
    pub(super) fn get_locals(&self, container: Node) -> SymbolTable {
        let mut locals = container.locals();
        if locals.is_nil() {
            locals = SymbolTable::with_capacity(&self.heap, statement_count(container));
            container.set_locals(locals);
        }
        locals
    }

    /// Go `ast.GetMembers(container.Symbol())`. A new table has room for the
    /// members of `container`.
    pub(super) fn get_container_members(&self, container: Node) -> SymbolTable {
        let symbol = container.symbol();
        let mut members = symbol.members();
        if members.is_nil() {
            let count = match container.kind() {
                SyntaxKind::ClassDeclaration
                | SyntaxKind::ClassExpression
                | SyntaxKind::InterfaceDeclaration
                | SyntaxKind::TypeLiteral => container.members().len(),
                SyntaxKind::ObjectLiteralExpression | SyntaxKind::JsxAttributes => {
                    container.properties().len()
                }
                _ => 0,
            };
            members = SymbolTable::with_capacity(&self.heap, count);
            symbol.set_members(&self.heap, members);
        }
        members
    }

    /// Go `ast.GetExports(container.Symbol())`. A new table has room for the
    /// exports of `container`.
    pub(super) fn get_container_exports(&self, container: Node) -> SymbolTable {
        let symbol = container.symbol();
        let mut exports = symbol.exports();
        if exports.is_nil() {
            let count = if container.kind() == SyntaxKind::EnumDeclaration {
                container.members().len()
            } else {
                statement_count(container)
            };
            exports = SymbolTable::with_capacity(&self.heap, count);
            symbol.set_exports(&self.heap, exports);
        }
        exports
    }

    // Go: binder/binder.go:964 isExternalOrCommonJSModule
    /// Like `ast::is_external_or_common_js_module`, but a CommonJS file only
    /// counts as a module once the walk has reached its first CommonJS
    /// construct.
    pub(super) fn is_external_or_common_js_module(&self) -> bool {
        self.info.external_module_indicator.is_some() || self.seen_common_js_module_indicator
    }
}

/// The number of statements of a source file or of a namespace body, else 0.
fn statement_count(container: Node) -> usize {
    match container.kind() {
        SyntaxKind::SourceFile => container.statements().len(),
        // A nested namespace as the body has no statements.
        SyntaxKind::ModuleDeclaration => container.body().statements().len(),
        _ => 0,
    }
}

impl Binder<'_> {
    // Go: binder/binder.go:136 newSymbol
    pub(super) fn new_symbol(&mut self, flags: SymbolFlags, name: impl Into<Name>) -> SymbolId {
        self.file_bind.symbol_count += 1;
        #[cfg(test)]
        self.panic_in_test();
        SymbolId::new(&self.heap, flags, name)
    }

    /// Panics when `TEST_PANIC_IN_BIND` asks for it.
    #[cfg(test)]
    fn panic_in_test(&self) {
        let mut hook = TEST_PANIC_IN_BIND.lock().unwrap();
        let made = self.file_bind.symbol_count as usize;
        if *hook == Some((self.file.file_index(), made)) {
            *hook = None;
            drop(hook);
            panic!("test: a bind panics after it made {made} symbols");
        }
    }

    /**
     * Declares a Symbol for the node and adds it to symbols. Reports errors for conflicting identifier names.
     * @param symbolTable - The symbol table which node will be added to.
     * @param parent - node's parent declaration.
     * @param node - The declaration to be added to the symbol table
     * @param includes - The SymbolFlags that node has in addition to its declaration type (eg: export, ambient, etc.)
     * @param excludes - The flags which node cannot be declared alongside in a symbol table. Used to report forbidden declarations.
     */
    // Go: binder/binder.go:152 declareSymbol
    pub(super) fn declare_symbol(
        &mut self,
        symbol_table: SymbolTable,
        parent: SymbolId,
        node: Node,
        includes: SymbolFlags,
        excludes: SymbolFlags,
    ) -> SymbolId {
        self.declare_symbol_ex(
            symbol_table,
            parent,
            node,
            includes,
            excludes,
            false, /*isReplaceableByMethod*/
            false, /*isComputedName*/
        )
    }

    // Go: binder/binder.go:156 declareSymbolEx
    pub(super) fn declare_symbol_ex(
        &mut self,
        symbol_table: SymbolTable,
        parent: SymbolId,
        node: Node,
        includes: SymbolFlags,
        excludes: SymbolFlags,
        is_replaceable_by_method: bool,
        is_computed_name: bool,
    ) -> SymbolId {
        debug_assert!(is_computed_name || !has_dynamic_name(node));
        let is_default_export = has_syntactic_modifier(node, ModifierFlags::DEFAULT)
            || is_export_specifier(node) && module_export_name_is_default(node.name());
        // The exported symbol for an export default function/class node is always named "default"
        let name: Name = if is_computed_name {
            Name::from(INTERNAL_SYMBOL_NAME_COMPUTED)
        } else if is_default_export && parent.is_some() {
            Name::from(INTERNAL_SYMBOL_NAME_DEFAULT)
        } else {
            self.get_declaration_name(node)
        };
        let mut symbol;
        if name == INTERNAL_SYMBOL_NAME_MISSING {
            symbol = self.new_symbol(SymbolFlags::NONE, INTERNAL_SYMBOL_NAME_MISSING);
        } else {
            // Check and see if the symbol table already has a symbol with this name.  If not,
            // create a new symbol with this name and add it to the table.  Note that we don't
            // give the new symbol any flags *yet*.  This ensures that it will not conflict
            // with the 'excludes' flags we pass in.
            //
            // If we do get an existing symbol, see if it conflicts with the new symbol we're
            // creating.  For example, a 'var' symbol and a 'class' symbol will conflict within
            // the same symbol table.  If we have a conflict, report the issue on each
            // declaration we have for this symbol, and then create a new symbol for this
            // declaration.
            //
            // Note that when properties declared in Javascript constructors
            // (marked by isReplaceableByMethod) conflict with another symbol, the property loses.
            // Always. This allows the common Javascript pattern of overwriting a prototype method
            // with an bound instance method of the same type: `this.method = this.method.bind(this)`
            //
            // If we created a new symbol, either because we didn't have a symbol with this name
            // in the symbol table, or we conflicted with an existing symbol, then just add this
            // node as the sole declaration of the new symbol.
            //
            // Otherwise, we'll be merging into a compatible existing symbol (for example when
            // you have multiple 'vars' with the same name in the same container).  In this case
            // just add this node into the declarations list of the symbol.
            //
            symbol = symbol_table.get(name);
            if symbol.is_nil() {
                symbol = self.new_symbol(SymbolFlags::NONE, name);
                symbol_table.add(&self.heap, name, symbol);
                if is_replaceable_by_method {
                    symbol.add_flags(SymbolFlags::REPLACEABLE_BY_METHOD);
                }
            } else if is_replaceable_by_method
                && !symbol
                    .flags()
                    .intersects(SymbolFlags::REPLACEABLE_BY_METHOD)
            {
                // A symbol already exists, so don't add this as a declaration.
                return symbol;
            } else if symbol.flags().intersects(excludes) {
                let symbol_flags = symbol.flags();
                if symbol_flags.intersects(SymbolFlags::REPLACEABLE_BY_METHOD) {
                    // Javascript constructor-declared symbols can be discarded in favor of
                    // prototype symbols like methods.
                    symbol = self.new_symbol(SymbolFlags::NONE, name);
                    symbol_table.set(&self.heap, name, symbol);
                } else if !(includes.intersects(SymbolFlags::VARIABLE)
                    && symbol_flags.intersects(SymbolFlags::ASSIGNMENT)
                    || includes.intersects(SymbolFlags::ASSIGNMENT)
                        && symbol_flags.intersects(SymbolFlags::VARIABLE))
                {
                    // Assignment declarations are allowed to merge with variables, no matter what other flags they have.
                    // Report errors every position with duplicate declaration
                    // Report errors on previous encountered declarations
                    let mut message = if symbol_flags.intersects(SymbolFlags::BLOCK_SCOPED_VARIABLE)
                    {
                        diag::Cannot_redeclare_block_scoped_variable_0
                    } else {
                        diag::Duplicate_identifier_0
                    };
                    let mut message_needs_name = true;
                    if symbol_flags.intersects(SymbolFlags::ENUM)
                        || includes.intersects(SymbolFlags::ENUM)
                    {
                        message = diag::Enum_declarations_can_only_merge_with_namespace_or_other_enum_declarations;
                        message_needs_name = false;
                    }
                    let declarations = symbol.declarations();
                    // If the current node is a default export of some sort, then check if
                    // there are any other default exports that we need to error on.
                    // We'll know whether we have other default exports depending on if `symbol` already has a declaration list set.
                    //
                    // The second test is to properly report an error in the case "export default { }" is after export default of class declaration or function declaration.
                    // Error on multiple export default in the following case:
                    // 1. multiple export default of class declaration or function declaration by checking NodeFlags.Default
                    // 2. multiple export default of export assignment. This one doesn't have NodeFlags.Default on (as export default doesn't considered as modifiers)
                    let multiple_default_exports = !declarations.is_empty()
                        && (is_default_export
                            || is_export_assignment(node) && !node.is_export_equals());
                    if multiple_default_exports {
                        message = diag::A_module_cannot_have_multiple_default_exports;
                        message_needs_name = false;
                    }
                    let mut declaration_name = get_name_of_declaration(node);
                    if declaration_name.is_nil() {
                        declaration_name = node;
                    }
                    let name_args = |b: &mut Self, node: Node| {
                        if message_needs_name {
                            args![b.get_display_name(node)]
                        } else {
                            args![]
                        }
                    };
                    let args = name_args(self, node);
                    let mut diagnostic =
                        self.create_diagnostic_for_node(declaration_name, message, args);
                    if is_type_alias_declaration(node)
                        && node_is_missing(node.type_())
                        && has_syntactic_modifier(node, ModifierFlags::EXPORT)
                        && symbol_flags.intersects(
                            SymbolFlags::ALIAS | SymbolFlags::TYPE | SymbolFlags::NAMESPACE,
                        )
                    {
                        // export type T; - may have meant export type { T }?
                        diagnostic
                            .related_information
                            .push(self.create_diagnostic_for_node(
                                node,
                                diag::Did_you_mean_0,
                                args![format!("export type {{ {} }}", node.name().text())],
                            ));
                    }
                    for (index, &declaration) in declarations.iter().enumerate() {
                        let mut decl = get_name_of_declaration(declaration);
                        if decl.is_nil() {
                            decl = declaration;
                        }
                        let args = name_args(self, declaration);
                        let mut d = self.create_diagnostic_for_node(decl, message, args);
                        if multiple_default_exports {
                            d.related_information.push(self.create_diagnostic_for_node(
                                declaration_name,
                                if index == 0 {
                                    diag::Another_export_default_is_here
                                } else {
                                    diag::X_and_here
                                },
                                args![],
                            ));
                        }
                        self.add_diagnostic(d);
                        if multiple_default_exports {
                            diagnostic
                                .related_information
                                .push(self.create_diagnostic_for_node(
                                    decl,
                                    diag::The_first_export_default_is_here,
                                    args![],
                                ));
                        }
                    }
                    self.add_diagnostic(diagnostic);
                    // When get or set accessor conflicts with a non-accessor or an accessor of a different kind, we mark
                    // the symbol as a full accessor such that all subsequent declarations are considered conflicting. This
                    // for example ensures that a get accessor followed by a non-accessor followed by a set accessor with the
                    // same name are all marked as duplicates.
                    let symbol_flags = symbol.flags();
                    if symbol_flags.intersects(SymbolFlags::ACCESSOR)
                        && (symbol_flags & SymbolFlags::ACCESSOR)
                            != (includes & SymbolFlags::ACCESSOR)
                    {
                        symbol.add_flags(SymbolFlags::ACCESSOR);
                    }
                    symbol = self.new_symbol(SymbolFlags::NONE, name);
                }
            }
        }
        self.add_declaration_to_symbol(symbol, node, includes);
        let existing_parent = symbol.parent();
        if existing_parent.is_nil() {
            symbol.set_parent(parent);
        } else if existing_parent != parent {
            panic!("Existing symbol parent should match new one");
        }
        symbol
    }

    // Should not be called on a declaration with a computed property name,
    // unless it is a well known Symbol.
    // Go: binder/binder.go:305 getDeclarationName
    pub(super) fn get_declaration_name(&mut self, node: Node) -> Name {
        if is_export_assignment(node) {
            return if node.is_export_equals() {
                Name::from(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS)
            } else {
                Name::from(INTERNAL_SYMBOL_NAME_DEFAULT)
            };
        }
        let name = get_name_of_declaration(node);
        if name.is_some() {
            if is_ambient_module(node) {
                if is_global_scope_augmentation(node) {
                    return Name::from(INTERNAL_SYMBOL_NAME_GLOBAL);
                }
                let module_name = name.text();
                let pattern = try_parse_pattern(module_name);
                if pattern.is_valid() && pattern.star_index >= 0 && node.attributes().is_some() {
                    return Name::from(format!(
                        "{INTERNAL_SYMBOL_NAME_PREFIX}\"{module_name}\"pattern@{}",
                        give_node_ids(1)
                    ));
                }
                return Name::from(format!("\"{module_name}\""));
            }
            return match name.kind() {
                SyntaxKind::PrivateIdentifier => {
                    // containingClass exists because private names only allowed inside classes
                    let containing_class = get_containing_class(node);
                    if containing_class.is_nil() {
                        // we can get here in cases where there is already a parse error.
                        return Name::from(INTERNAL_SYMBOL_NAME_MISSING);
                    }
                    self.get_private_name(containing_class, name.text())
                }
                // Go `IsPropertyNameLiteral(name) || IsJsxNamespacedName(name)`
                SyntaxKind::Identifier
                | SyntaxKind::StringLiteral
                | SyntaxKind::NoSubstitutionTemplateLiteral
                | SyntaxKind::NumericLiteral
                | SyntaxKind::JsxNamespacedName => name.text_name(),
                SyntaxKind::ComputedPropertyName => {
                    let name_expression = name.expression();
                    // treat computed property names where expression is string/numeric literal as just string/numeric literal
                    if is_string_or_numeric_literal_like(name_expression) {
                        return name_expression.text_name();
                    }
                    if is_signed_numeric_literal(name_expression) {
                        return Name::from(format!(
                            "{}{}",
                            token_to_string(name_expression.operator()),
                            name_expression.operand().text()
                        ));
                    }
                    panic!("Only computed properties with literal names have declaration names");
                }
                _ => Name::from(INTERNAL_SYMBOL_NAME_MISSING),
            };
        }
        Name::from(match node.kind() {
            SyntaxKind::Constructor => INTERNAL_SYMBOL_NAME_CONSTRUCTOR,
            SyntaxKind::FunctionType | SyntaxKind::CallSignature => INTERNAL_SYMBOL_NAME_CALL,
            SyntaxKind::ConstructorType | SyntaxKind::ConstructSignature => {
                INTERNAL_SYMBOL_NAME_NEW
            }
            SyntaxKind::IndexSignature => INTERNAL_SYMBOL_NAME_INDEX,
            SyntaxKind::ExportDeclaration => INTERNAL_SYMBOL_NAME_EXPORT_STAR,
            SyntaxKind::SourceFile | SyntaxKind::BinaryExpression => {
                INTERNAL_SYMBOL_NAME_EXPORT_EQUALS
            }
            _ => INTERNAL_SYMBOL_NAME_MISSING,
        })
    }

    /// Go `GetSymbolNameForPrivateIdentifier` for a declaration in
    /// `containing_class`. It notes the class: Go's bind gives the class symbol
    /// its id here, and the port gives it after the bind, in this order
    /// (`program::bind_all`).
    fn get_private_name(&mut self, containing_class: Node, description: &str) -> Name {
        let classes = &mut self.file_bind.private_name_classes;
        let index = classes.get_index_of(&containing_class).unwrap_or_else(|| {
            classes.insert(containing_class);
            classes.len() - 1
        });
        Name::from(private_name(
            class_key(self.info.file_name(), index),
            description,
        ))
    }

    // Go: binder/binder.go:366 getDisplayName
    pub(super) fn get_display_name(&mut self, node: Node) -> String {
        let name_node = node.name();
        if name_node.is_some() {
            return declaration_name_to_string(name_node);
        }
        let name = self.get_declaration_name(node);
        if name != INTERNAL_SYMBOL_NAME_MISSING {
            return name.into();
        }
        "(Missing)".to_string()
    }
}

// Private names
//
// Go `GetSymbolNameForPrivateIdentifier` (binder.go:378) puts the id of the
// class symbol in the name. An id depends on the order in which threads take
// it, so the number here is a key of the class (`class_key`). Where somebody
// can see a name, or the order of names, `Checker::go_name` puts the id of Go
// back. `go_symbol_name` is for code without a checker.

fn private_name(number: u128, description: &str) -> String {
    format!("{INTERNAL_SYMBOL_NAME_PREFIX}#{number}@{description}")
}

/// The key of a class: the hash of the name of its file, and its place in
/// `FileBindData::private_name_classes`. The names live as long as the
/// process, so the next version of an edited file must give the same keys. A
/// key is above every `SymbolId::bits`.
fn class_key(file_name: &str, index: usize) -> u128 {
    let file_hash = xxhash_rust::xxh3::xxh3_64(file_name.as_bytes());
    ((u128::from(file_hash) + 1) << 32) | index as u128
}

/// `class_key` of class-like node `class`, or None when no private identifier
/// declares a member of it.
fn key_of_class(class: Node) -> Option<u128> {
    let file = source_file(get_source_file_of_node(class));
    let classes = &file.file_bind.get()?.private_name_classes;
    let index = classes.get_index_of(&class)?;
    Some(class_key(file.file_name(), index))
}

// Go: binder/binder.go:378 GetSymbolNameForPrivateIdentifier
/// The name that the binder gave to private member `description` of the class
/// of `containing_class_symbol`. For any other symbol (an interface, a merged
/// copy of a class) no member has the name, and it is the name of Go.
#[must_use]
pub fn get_symbol_name_for_private_identifier_of_symbol(
    containing_class_symbol: SymbolId,
    description: &str,
) -> String {
    let key = containing_class_symbol
        .declarations()
        .iter()
        .find(|&&declaration| {
            is_class_like(declaration) && declaration.symbol() == containing_class_symbol
        })
        .and_then(|&class| key_of_class(class))
        .unwrap_or_else(|| u128::from(symbol_handle_number(containing_class_symbol)));
    private_name(key, description)
}

/// The text of Go `symbol.Name` for a symbol of a file. A symbol that a checker
/// makes can have a private name and no declaration: `Checker::go_name`.
#[must_use]
pub fn go_symbol_name(symbol: SymbolId) -> String {
    go_private_name(symbol).unwrap_or_else(|| symbol.name().to_string())
}

/// `go_symbol_name` for the name of a private member, else None.
fn go_private_name(symbol: SymbolId) -> Option<String> {
    if !symbol.name().is_internal() {
        return None;
    }
    with_number(symbol.name().as_str(), &|key| {
        let declarations = symbol.declarations();
        let class = declarations
            .iter()
            .filter(|&&declaration| is_private_identifier(get_name_of_declaration(declaration)))
            .map(|&declaration| get_containing_class(declaration))
            .find(|&class| {
                class.is_some() && key_of_class(class).is_some_and(|it| it.to_string() == key)
            })?;
        Some(symbol_handle_number(class.symbol()).into())
    })
}

/// Private name `name` with the number that `other` gives for the one in it.
pub(crate) fn with_number(name: &str, other: &dyn Fn(&str) -> Option<u128>) -> Option<String> {
    let rest = name
        .strip_prefix(INTERNAL_SYMBOL_NAME_PREFIX)?
        .strip_prefix('#')?;
    let (number, description) = rest.split_once('@')?;
    Some(private_name(other(number)?, description))
}

/// The numbers in the private names of a program (`with_number`): the key of
/// the class (`class_key`), and in the names of Go the id of its symbol.
// PORT: a class has its id at the end of the bind, before the first check. So
// each thread gets the same names, at any time.
#[derive(Default)]
pub struct PrivateNumbers {
    pub(crate) id_of_key: FxHashMap<String, u128>,
    pub(crate) key_of_id: FxHashMap<String, u128>,
}

impl PrivateNumbers {
    /// `shares_files`: other programs have the files too, on threads that decide the
    /// ids of the classes. So the numbers are the places of the classes in this
    /// program.
    pub(crate) fn new(files: impl Iterator<Item = Node>, shares_files: bool) -> Self {
        let mut numbers = Self::default();
        for file in files {
            let file = source_file(file);
            let classes = file.file_bind.get().map(|bind| &bind.private_name_classes);
            for (index, &class) in classes.into_iter().flatten().enumerate() {
                let key = class_key(file.file_name(), index);
                let id = if shares_files {
                    numbers.id_of_key.len() as u128 + 1
                } else {
                    symbol_handle_number(class.symbol()).into()
                };
                numbers.id_of_key.insert(key.to_string(), id);
                numbers.key_of_id.insert(id.to_string(), key);
            }
        }
        numbers
    }
}

impl Binder<'_> {
    // Go: binder/binder.go:382 declareModuleMember
    pub(super) fn declare_module_member(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        symbol_excludes: SymbolFlags,
    ) -> SymbolId {
        let container = self.container;
        let has_export_modifier = get_combined_modifier_flags(node)
            .intersects(ModifierFlags::EXPORT)
            || is_implicitly_exported_js_doc_declaration(node);
        if symbol_flags.intersects(SymbolFlags::ALIAS) {
            if node.kind() == SyntaxKind::ExportSpecifier
                || (node.kind() == SyntaxKind::ImportEqualsDeclaration && has_export_modifier)
            {
                return self.declare_symbol(
                    self.get_container_exports(container),
                    container.symbol(),
                    node,
                    symbol_flags,
                    symbol_excludes,
                );
            }
            return self.declare_symbol(
                self.get_locals(container),
                SymbolId::NIL, /*parent*/
                node,
                symbol_flags,
                symbol_excludes,
            );
        }
        // Exported module members are given 2 symbols: A local symbol that is classified with an ExportValue flag,
        // and an associated export symbol with all the correct flags set on it. There are 2 main reasons:
        //
        //   1. We treat locals and exports of the same name as mutually exclusive within a container.
        //      That means the binder will issue a Duplicate Identifier error if you mix locals and exports
        //      with the same name in the same container.
        //      TODO: Make this a more specific error and decouple it from the exclusion logic.
        //   2. When we checkIdentifier in the checker, we set its resolved symbol to the local symbol,
        //      but return the export symbol (by calling getExportSymbolOfValueSymbolIfExported). That way
        //      when the emitter comes back to it, it knows not to qualify the name if it was found in a containing scope.
        //
        // NOTE: Nested ambient modules always should go to to 'locals' table to prevent their automatic merge
        //       during global merging in the checker. Why? The only case when ambient module is permitted inside another module is module augmentation
        //       and this case is specially handled. Module augmentations should only be merged with original module definition
        //       and should never be merged directly with other augmentation, and the latter case would be possible if automatic merge is allowed.
        if !is_ambient_module(node)
            && (has_export_modifier || container.flags().intersects(NodeFlags::EXPORT_CONTEXT))
        {
            if !is_locals_container(container)
                || (has_syntactic_modifier(node, ModifierFlags::DEFAULT)
                    && self.get_declaration_name(node) == INTERNAL_SYMBOL_NAME_MISSING)
            {
                return self.declare_symbol(
                    self.get_container_exports(container),
                    container.symbol(),
                    node,
                    symbol_flags,
                    symbol_excludes,
                );
                // No local symbol for an unnamed default!
            }
            let export_kind = if symbol_flags.intersects(SymbolFlags::VALUE) {
                SymbolFlags::EXPORT_VALUE
            } else {
                SymbolFlags::NONE
            };
            let local = self.declare_symbol(
                self.get_locals(container),
                SymbolId::NIL, /*parent*/
                node,
                export_kind,
                symbol_excludes,
            );
            let export_symbol = self.declare_symbol(
                self.get_container_exports(container),
                container.symbol(),
                node,
                symbol_flags,
                symbol_excludes,
            );
            local.set_export_symbol(&self.heap, export_symbol);
            node.set_local_symbol(local);
            return local;
        }
        self.declare_symbol(
            self.get_locals(container),
            SymbolId::NIL, /*parent*/
            node,
            symbol_flags,
            symbol_excludes,
        )
    }

    // Go: binder/binder.go:423 declareClassMember
    pub(super) fn declare_class_member(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        symbol_excludes: SymbolFlags,
    ) -> SymbolId {
        let class_symbol = self.container.symbol();
        let table = if is_static(node) {
            get_exports(&self.heap, class_symbol)
        } else {
            self.get_container_members(self.container)
        };
        self.declare_symbol(table, class_symbol, node, symbol_flags, symbol_excludes)
    }

    // Go: binder/binder.go:430 declareSourceFileMember
    pub(super) fn declare_source_file_member(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        symbol_excludes: SymbolFlags,
    ) -> SymbolId {
        if self.info.external_module_indicator.is_some() {
            return self.declare_module_member(node, symbol_flags, symbol_excludes);
        }
        self.declare_symbol(
            self.get_locals(self.file),
            SymbolId::NIL, /*parent*/
            node,
            symbol_flags,
            symbol_excludes,
        )
    }

    // Go: binder/binder.go:437 declareSymbolAndAddToSymbolTable
    pub(super) fn declare_symbol_and_add_to_symbol_table(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        symbol_excludes: SymbolFlags,
    ) -> SymbolId {
        let container = self.container;
        let (table, parent) = match container.kind() {
            SyntaxKind::ModuleDeclaration => {
                return self.declare_module_member(node, symbol_flags, symbol_excludes);
            }
            SyntaxKind::SourceFile => {
                return self.declare_source_file_member(node, symbol_flags, symbol_excludes);
            }
            SyntaxKind::ClassExpression | SyntaxKind::ClassDeclaration => {
                return self.declare_class_member(node, symbol_flags, symbol_excludes);
            }
            SyntaxKind::EnumDeclaration => {
                (self.get_container_exports(container), container.symbol())
            }
            SyntaxKind::TypeLiteral
            | SyntaxKind::ObjectLiteralExpression
            | SyntaxKind::InterfaceDeclaration
            | SyntaxKind::JsxAttributes => {
                (self.get_container_members(container), container.symbol())
            }
            SyntaxKind::FunctionType
            | SyntaxKind::ConstructorType
            | SyntaxKind::CallSignature
            | SyntaxKind::ConstructSignature
            | SyntaxKind::IndexSignature
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::MethodSignature
            | SyntaxKind::Constructor
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::FunctionDeclaration
            | SyntaxKind::FunctionExpression
            | SyntaxKind::ArrowFunction
            | SyntaxKind::ClassStaticBlockDeclaration
            | SyntaxKind::TypeAliasDeclaration
            | SyntaxKind::JsTypeAliasDeclaration
            | SyntaxKind::MappedType => (self.get_locals(container), SymbolId::NIL),
            _ => panic!("Unhandled case in declareSymbolAndAddToSymbolTable"),
        };
        self.declare_symbol(table, parent, node, symbol_flags, symbol_excludes)
    }

    // Go: binder/binder.go:458 newFlowNode
    pub(super) fn new_flow_node(&self, flags: FlowFlags) -> FlowNodeId {
        self.flow_count.set(self.flow_count.get() + 1);
        FlowNodeId::new(&self.heap, flags)
    }

    // Go: binder/binder.go:464 newFlowNodeEx
    fn new_flow_node_ex(&self, flags: FlowFlags, node: Node, antecedent: FlowNodeId) -> FlowNodeId {
        self.flow_count.set(self.flow_count.get() + 1);
        FlowNodeId::new_ex(&self.heap, flags, node, antecedent)
    }

    // Go: binder/binder.go:471 createLoopLabel
    pub(super) fn create_loop_label(&self) -> FlowNodeId {
        self.new_flow_node(FlowFlags::LOOP_LABEL)
    }

    // Go: binder/binder.go:475 createBranchLabel
    pub(super) fn create_branch_label(&mut self) -> FlowNodeId {
        match self.free_labels.pop() {
            Some(label) => label,
            None => self.new_flow_node(FlowFlags::BRANCH_LABEL),
        }
    }

    // Go: binder/binder.go:479 createReduceLabel
    pub(super) fn create_reduce_label(
        &self,
        target: FlowNodeId,
        antecedents: Grow<FlowNodeId>,
        antecedent: FlowNodeId,
    ) -> FlowNodeId {
        self.flow_count.set(self.flow_count.get() + 1);
        let data = FlowReduceLabelData {
            target,
            antecedents,
        };
        FlowNodeId::new_reduce_label(&self.heap, data, antecedent)
    }

    // Go: binder/binder.go:483 createFlowCondition
    pub(super) fn create_flow_condition(
        &self,
        flags: FlowFlags,
        antecedent: FlowNodeId,
        expression: Node,
    ) -> FlowNodeId {
        if antecedent.flags().intersects(FlowFlags::UNREACHABLE) {
            return antecedent;
        }
        if expression.is_nil() {
            if flags.intersects(FlowFlags::TRUE_CONDITION) {
                return antecedent;
            }
            return self.unreachable_flow;
        }
        if flags.intersects(FlowFlags::NON_NULLISH)
            && matches!(
                skip_parentheses(expression).kind(),
                SyntaxKind::TrueKeyword | SyntaxKind::NullKeyword
            )
        {
            return self.unreachable_flow;
        }
        if (expression.kind() == SyntaxKind::TrueKeyword
            && flags.intersects(FlowFlags::FALSE_CONDITION)
            || expression.kind() == SyntaxKind::FalseKeyword
                && flags.intersects(FlowFlags::TRUE_CONDITION))
            && !is_expression_of_optional_chain_root(expression)
            && !is_nullish_coalesce(expression.parent())
        {
            return self.unreachable_flow;
        }
        if !is_narrowing_expression(expression) {
            return antecedent;
        }
        set_flow_node_referenced(antecedent);
        self.new_flow_node_ex(flags, expression, antecedent)
    }

    // Go: binder/binder.go:509 createFlowMutation
    pub(super) fn create_flow_mutation(
        &mut self,
        flags: FlowFlags,
        antecedent: FlowNodeId,
        node: Node,
    ) -> FlowNodeId {
        set_flow_node_referenced(antecedent);
        self.has_flow_effects = true;
        let result = self.new_flow_node_ex(flags, node, antecedent);
        if self.current_exception_target.is_some() {
            self.add_antecedent(self.current_exception_target, result);
        }
        result
    }

    // Go: binder/binder.go:519 createFlowSwitchClause
    pub(super) fn create_flow_switch_clause(
        &self,
        antecedent: FlowNodeId,
        switch_statement: Node,
        clause_start: i32,
        clause_end: i32,
    ) -> FlowNodeId {
        set_flow_node_referenced(antecedent);
        self.flow_count.set(self.flow_count.get() + 1);
        let data = FlowSwitchClauseData {
            switch_statement,
            clause_start,
            clause_end,
        };
        FlowNodeId::new_switch_clause(&self.heap, data, antecedent)
    }

    // Go: binder/binder.go:524 createFlowCall
    pub(super) fn create_flow_call(&mut self, antecedent: FlowNodeId, node: Node) -> FlowNodeId {
        set_flow_node_referenced(antecedent);
        self.has_flow_effects = true;
        self.new_flow_node_ex(FlowFlags::CALL, node, antecedent)
    }

    // Go: binder/binder.go:557 addAntecedent
    pub(super) fn add_antecedent(&self, label: FlowNodeId, antecedent: FlowNodeId) {
        if antecedent.flags().intersects(FlowFlags::UNREACHABLE) {
            return;
        }
        // If antecedent isn't already on the Antecedents list, add it to the end of the list
        let antecedents = label.antecedents();
        if antecedents.contains(&antecedent) {
            return;
        }
        label.set_antecedents(antecedents.push(&self.heap, antecedent));
        set_flow_node_referenced(antecedent);
    }

    // Go: binder/binder.go:577 finishFlowLabel
    //
    // PORT: a label with fewer than two antecedents is not in the flow graph.
    // The next `create_branch_label` uses it again, with a new list.
    pub(super) fn finish_flow_label(&mut self, label: FlowNodeId) -> FlowNodeId {
        let antecedents = label.antecedents();
        let flow = match *antecedents {
            [] => self.unreachable_flow,
            [antecedent] => antecedent,
            _ => return label,
        };
        label.set_antecedents(List::NIL);
        self.free_labels.push(label);
        flow
    }
}

// Go: binder/binder.go:548 setFlowNodeReferenced
fn set_flow_node_referenced(flow: FlowNodeId) {
    // On first reference we set the Referenced flag, thereafter we set the Shared flag
    let flags = flow.flags();
    flow.set_flags(
        flags
            | if flags.intersects(FlowFlags::REFERENCED) {
                FlowFlags::SHARED
            } else {
                FlowFlags::REFERENCED
            },
    );
}

/// The end of Go `bind` (binder.go:745) for a node: with a parse error, it and
/// the nodes around it get a flag.
// PORT: Go keeps `seenParseError` while it binds the children of a node.
pub(super) fn note_parse_error(mut node: Node) {
    const FLAG: NodeFlags = NodeFlags::THIS_NODE_OR_ANY_SUB_NODES_HAS_ERROR;
    if !node.flags().intersects(NodeFlags::THIS_NODE_HAS_ERROR) {
        return;
    }
    // The nodes around a node with the flag have it.
    while node.is_some() && !node.flags().intersects(FLAG) {
        add_node_flags(node, FLAG);
        node = node.parent();
    }
}

impl Binder<'_> {
    // Go: binder/binder.go:587 bind
    //
    // PERF: half of all nodes are tokens. Every call here is a tail call, so
    // the function saves no register for them.
    pub(super) fn bind(&mut self, node: Node) {
        if node.is_nil() {
            return;
        }
        if node.flags().intersects(NodeFlags::THIS_NODE_HAS_ERROR) {
            return self.bind_node_with_error(node);
        }
        self.bind_node(node);
    }

    #[cold]
    fn bind_node_with_error(&mut self, node: Node) {
        note_parse_error(node);
        self.bind_node(node);
    }

    #[inline(always)]
    fn bind_node(&mut self, node: Node) {
        let kind = node.kind();
        if kind > SyntaxKind::LAST_TOKEN {
            return self.bind_inner_node(node, kind);
        }
        match kind {
            SyntaxKind::Identifier => {
                node.set_identifier_flow_node(self.current_flow);
                // Go asks for the keyword last. Most names are none, so this asks first.
                if node.text_is_keyword() {
                    self.check_contextual_identifier(node);
                }
            }
            SyntaxKind::ThisKeyword | SyntaxKind::SuperKeyword => {
                self.bind_this_or_super(node, kind);
            }
            SyntaxKind::PrivateIdentifier => {
                self.check_private_identifier(node);
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn bind_this_or_super(&mut self, node: Node, kind: SyntaxKind) {
        if kind == SyntaxKind::ThisKeyword {
            self.seen_this_keyword = true;
        }
        node.set_flow_node(self.current_flow);
    }

    /// Go `bind` for a node that can have children.
    #[inline(never)]
    fn bind_inner_node(&mut self, node: Node, kind: SyntaxKind) {
        if stack_address() < self.stack_end {
            give_up();
        }
        // Even though in the AST the jsdoc @typedef node belongs to the current node,
        // its symbol might be in the same scope with the current node's symbol. Consider:
        //
        //     /** @typedef {string | number} MyType */
        //     function foo();
        //
        // Here the current node is "foo", which is a container, but the scope of "MyType" should
        // not be inside "foo". Therefore we always bind @typedef before bind the parent node,
        // and skip binding this tag later when binding all the other jsdoc tags.

        // First we bind declaration nodes to a symbol if possible. We'll both create a symbol
        // and then potentially add the symbol to an appropriate symbol table. Possible
        // destination symbol tables are:
        //
        //  1) The 'exports' table of the current container's symbol.
        //  2) The 'members' table of the current container's symbol.
        //  3) The 'locals' table of the current container.
        //
        // However, not all symbols will end up in any of these tables. 'Anonymous' symbols
        // (like TypeLiterals for example) will not be put in any table.
        match kind {
            SyntaxKind::QualifiedName => {
                if self.current_flow.is_some() && is_part_of_type_query(node) {
                    node.set_flow_node(self.current_flow);
                }
            }
            SyntaxKind::MetaProperty => {
                node.set_flow_node(self.current_flow);
            }
            SyntaxKind::PropertyAccessExpression | SyntaxKind::ElementAccessExpression => {
                if self.current_flow.is_some() && is_narrowable_access(node) {
                    node.set_flow_node(self.current_flow);
                }
            }
            SyntaxKind::BinaryExpression => {
                self.bind_binary_expression(node);
            }
            SyntaxKind::CatchClause => {
                self.check_strict_mode_catch_clause(node);
            }
            SyntaxKind::DeleteExpression => {
                self.check_strict_mode_delete_expression(node);
            }
            SyntaxKind::PostfixUnaryExpression => {
                self.add_assignment(node);
                self.check_strict_mode_postfix_unary_expression(node);
            }
            SyntaxKind::PrefixUnaryExpression => {
                self.check_strict_mode_prefix_unary_expression(node);
            }
            SyntaxKind::ForInStatement | SyntaxKind::ForOfStatement => {
                if node.initializer().kind() != SyntaxKind::VariableDeclarationList {
                    self.add_assignment(node);
                }
            }
            SyntaxKind::WithStatement => {
                self.check_strict_mode_with_statement(node);
            }
            SyntaxKind::LabeledStatement => {
                self.check_strict_mode_labeled_statement(node);
            }
            SyntaxKind::ThisType => {
                self.seen_this_keyword = true;
            }
            SyntaxKind::TypeParameter => {
                self.bind_type_parameter(node);
            }
            SyntaxKind::Parameter => {
                self.bind_parameter(node);
            }
            SyntaxKind::VariableDeclaration => {
                self.bind_variable_declaration_or_binding_element(node);
            }
            SyntaxKind::BindingElement => {
                node.set_flow_node(self.current_flow);
                self.bind_variable_declaration_or_binding_element(node);
            }
            SyntaxKind::PropertyDeclaration | SyntaxKind::PropertySignature => {
                self.bind_property_worker(node);
            }
            SyntaxKind::PropertyAssignment | SyntaxKind::ShorthandPropertyAssignment => {
                self.bind_property_or_method_or_accessor(
                    node,
                    SymbolFlags::PROPERTY,
                    SymbolFlags::PROPERTY_EXCLUDES,
                );
            }
            SyntaxKind::EnumMember => {
                self.bind_property_or_method_or_accessor(
                    node,
                    SymbolFlags::ENUM_MEMBER,
                    SymbolFlags::ENUM_MEMBER_EXCLUDES,
                );
            }
            SyntaxKind::CallSignature
            | SyntaxKind::ConstructSignature
            | SyntaxKind::IndexSignature => {
                self.declare_symbol_and_add_to_symbol_table(
                    node,
                    SymbolFlags::SIGNATURE,
                    SymbolFlags::NONE,
                );
            }
            SyntaxKind::MethodDeclaration | SyntaxKind::MethodSignature => {
                let excludes = if is_object_literal_method(node) {
                    SymbolFlags::VALUE
                } else {
                    SymbolFlags::METHOD_EXCLUDES
                };
                self.bind_property_or_method_or_accessor(
                    node,
                    SymbolFlags::METHOD | get_optional_symbol_flag_for_node(node),
                    excludes,
                );
            }
            SyntaxKind::FunctionDeclaration => {
                self.bind_function_declaration(node);
            }
            SyntaxKind::Constructor => {
                self.declare_symbol_and_add_to_symbol_table(
                    node,
                    SymbolFlags::CONSTRUCTOR,
                    SymbolFlags::NONE,
                );
            }
            SyntaxKind::GetAccessor => {
                self.bind_property_or_method_or_accessor(
                    node,
                    SymbolFlags::GET_ACCESSOR,
                    SymbolFlags::GET_ACCESSOR_EXCLUDES,
                );
            }
            SyntaxKind::SetAccessor => {
                self.bind_property_or_method_or_accessor(
                    node,
                    SymbolFlags::SET_ACCESSOR,
                    SymbolFlags::SET_ACCESSOR_EXCLUDES,
                );
            }
            SyntaxKind::FunctionType | SyntaxKind::ConstructorType => {
                self.bind_function_or_constructor_type(node);
            }
            SyntaxKind::TypeLiteral | SyntaxKind::MappedType => {
                self.bind_anonymous_declaration(
                    node,
                    SymbolFlags::TYPE_LITERAL,
                    INTERNAL_SYMBOL_NAME_TYPE,
                );
            }
            SyntaxKind::ObjectLiteralExpression => {
                self.bind_anonymous_declaration(
                    node,
                    SymbolFlags::OBJECT_LITERAL,
                    INTERNAL_SYMBOL_NAME_OBJECT,
                );
            }
            SyntaxKind::FunctionExpression | SyntaxKind::ArrowFunction => {
                self.bind_function_expression(node);
            }
            SyntaxKind::ClassExpression | SyntaxKind::ClassDeclaration => {
                self.bind_class_like_declaration(node);
            }
            SyntaxKind::InterfaceDeclaration => {
                self.bind_block_scoped_declaration(
                    node,
                    SymbolFlags::INTERFACE,
                    SymbolFlags::INTERFACE_EXCLUDES,
                );
            }
            SyntaxKind::CallExpression => {
                match get_assignment_declaration_kind(node) {
                    JSDeclarationKind::OBJECT_DEFINE_PROPERTY_VALUE => {
                        self.bind_expando_property_assignment(node)
                    }
                    JSDeclarationKind::OBJECT_DEFINE_PROPERTY_EXPORTS => {
                        self.bind_exports_or_object_define_property(node)
                    }
                    _ => {}
                }
                if is_in_js_file(node) {
                    self.bind_call_expression(node);
                }
            }
            SyntaxKind::TypeAliasDeclaration => {
                self.bind_block_scoped_declaration(
                    node,
                    SymbolFlags::TYPE_ALIAS,
                    SymbolFlags::TYPE_ALIAS_EXCLUDES,
                );
            }
            SyntaxKind::JsTypeAliasDeclaration => {
                // Top-level JSTypeAliasDeclaration nodes are processed in bindContainer
                if !is_source_file(self.block_scope_container) {
                    self.bind_block_scoped_declaration(
                        node,
                        SymbolFlags::TYPE_ALIAS,
                        SymbolFlags::TYPE_ALIAS_EXCLUDES,
                    );
                }
            }
            SyntaxKind::EnumDeclaration => {
                self.bind_enum_declaration(node);
            }
            SyntaxKind::ModuleDeclaration => {
                self.bind_module_declaration(node);
            }
            SyntaxKind::ImportEqualsDeclaration
            | SyntaxKind::NamespaceImport
            | SyntaxKind::ImportSpecifier
            | SyntaxKind::ExportSpecifier => {
                if kind == SyntaxKind::ExportSpecifier {
                    self.add_assignment(node);
                }
                self.declare_symbol_and_add_to_symbol_table(
                    node,
                    SymbolFlags::ALIAS,
                    SymbolFlags::ALIAS_EXCLUDES,
                );
            }
            SyntaxKind::NamespaceExportDeclaration => {
                self.bind_namespace_export_declaration(node);
            }
            SyntaxKind::ImportClause => {
                self.bind_import_clause(node);
            }
            SyntaxKind::ExportDeclaration => {
                self.bind_export_declaration(node);
            }
            SyntaxKind::ExportAssignment => {
                self.bind_export_assignment(node);
            }
            SyntaxKind::SourceFile => {
                self.bind_source_file_if_external_module();
            }
            SyntaxKind::JsxAttributes => {
                self.bind_jsx_attributes(node);
            }
            SyntaxKind::JsxAttribute => {
                self.bind_jsx_attribute(
                    node,
                    SymbolFlags::PROPERTY,
                    SymbolFlags::PROPERTY_EXCLUDES,
                );
            }
            _ => {}
        }
        // Then we recurse into the children of the node to bind them as well. For certain
        // symbols we do specialized work when we recurse. For example, we'll keep track of
        // the current 'container' node when it changes. This helps us know which symbol table
        // a local should go into for example. Since terminal nodes are known not to have
        // children, as an optimization we don't process those.
        let container_flags = get_container_flags(node);
        if container_flags == ContainerFlags::NONE {
            self.bind_children(node);
        } else {
            self.bind_container(node, container_flags);
        }
    }

    /// See `FileBindData::assignments`.
    pub(super) fn add_assignment(&mut self, node: Node) {
        self.file_bind.assignments.push((node.pos(), node));
    }

    /// The BinaryExpression case of Go `bind` (binder.go:622).
    pub(super) fn bind_binary_expression(&mut self, node: Node) {
        // PERF: what Go does here needs an assignment.
        if !is_assignment_operator(node.operator_token().kind()) {
            return;
        }
        self.add_assignment(node);
        match get_assignment_declaration_kind(node) {
            JSDeclarationKind::MODULE_EXPORTS => self.bind_module_exports_assignment(node),
            JSDeclarationKind::EXPORTS_PROPERTY => {
                self.bind_exports_or_object_define_property(node)
            }
            JSDeclarationKind::PROPERTY => self.bind_expando_property_assignment(node),
            JSDeclarationKind::THIS_PROPERTY => self.bind_this_property_assignment(node),
            _ => {}
        }
        self.check_strict_mode_binary_expression(node);
    }

    // Go: binder/binder.go:762 bindPropertyWorker
    pub(super) fn bind_property_worker(&mut self, node: Node) {
        let (includes, excludes) = if is_auto_accessor_property_declaration(node) {
            (SymbolFlags::ACCESSOR, SymbolFlags::ACCESSOR_EXCLUDES)
        } else {
            (SymbolFlags::PROPERTY, SymbolFlags::PROPERTY_EXCLUDES)
        };
        self.bind_property_or_method_or_accessor(
            node,
            includes | get_optional_symbol_flag_for_node(node),
            excludes,
        );
    }

    // Go: binder/binder.go:769 bindSourceFileIfExternalModule
    pub(super) fn bind_source_file_if_external_module(&mut self) {
        let file = self.file;
        set_export_context_flag(file);
        if self.is_external_or_common_js_module() {
            self.bind_source_file_as_external_module();
        } else if is_json_source_file(file) {
            self.bind_source_file_as_external_module();
            // Create symbol equivalent for the module.exports = {}
            let original_symbol = file.symbol();
            self.declare_symbol(
                get_exports(&self.heap, original_symbol),
                original_symbol,
                file,
                SymbolFlags::PROPERTY,
                SymbolFlags::ALL,
            );
            file.set_symbol(original_symbol);
        }
    }

    // Go: binder/binder.go:782 bindSourceFileAsExternalModule
    pub(super) fn bind_source_file_as_external_module(&mut self) {
        let name = format!("\"{}\"", remove_file_extension(self.info.file_name()));
        self.bind_anonymous_declaration(self.file, SymbolFlags::VALUE_MODULE, name);
    }

    // Go: binder/binder.go:786 bindModuleDeclaration
    pub(super) fn bind_module_declaration(&mut self, node: Node) {
        set_export_context_flag(node);
        if is_ambient_module(node) {
            if has_syntactic_modifier(node, ModifierFlags::EXPORT) {
                self.error_on_first_token(
                    node,
                    diag::X_export_modifier_cannot_be_applied_to_ambient_modules_and_module_augmentations_since_they_are_always_visible,
                    args![],
                );
            }
            if is_module_augmentation_external(node) {
                self.declare_module_symbol(node);
            } else {
                let name = node.name();
                let symbol = self.declare_symbol_and_add_to_symbol_table(
                    node,
                    SymbolFlags::VALUE_MODULE,
                    SymbolFlags::VALUE_MODULE_EXCLUDES,
                );

                if is_string_literal(name) {
                    let pattern = try_parse_pattern(name.text());
                    if !pattern.is_valid() {
                        // An invalid pattern - must have multiple wildcards.
                        self.error_on_first_token(
                            name,
                            diag::Pattern_0_can_have_at_most_one_Asterisk_character,
                            args![name.text()],
                        );
                    } else if pattern.star_index >= 0 {
                        let star = pattern.star_index as usize;
                        self.file_bind
                            .pattern_ambient_modules
                            .push(PatternAmbientModule {
                                pattern_prefix: pattern.text[..star].to_string(),
                                pattern_suffix: pattern.text[star + 1..].to_string(),
                                symbol,
                            });
                    } else if node.attributes().is_some() {
                        self.error_on_node(
                            name,
                            diag::An_ambient_module_declaration_with_import_attributes_must_use_a_pattern_name_with_an_Asterisk_character,
                            args![],
                        );
                    }
                }
            }
        } else {
            let state = self.declare_module_symbol(node);
            if state != ModuleInstanceState::NON_INSTANTIATED {
                let symbol = node.symbol();
                // if module was already merged with some function, class or non-const enum, treat it as non-const-enum-only
                let const_enum_only_module = !symbol
                    .flags()
                    .intersects(SymbolFlags::FUNCTION | SymbolFlags::CLASS | SymbolFlags::REGULAR_ENUM)
                    // Current must be `const enum` only
                    && state == ModuleInstanceState::CONST_ENUM_ONLY
                    // Can't have been set to 'false' in a previous merged symbol. ('undefined' OK)
                    && !self.not_const_enum_only_modules.contains(&symbol);
                if const_enum_only_module {
                    symbol.add_flags(SymbolFlags::CONST_ENUM_ONLY_MODULE);
                } else {
                    symbol.set_flags(symbol.flags().without(SymbolFlags::CONST_ENUM_ONLY_MODULE));
                    self.not_const_enum_only_modules.insert(symbol);
                }
            }
        }
    }

    // Go: binder/binder.go:831 declareModuleSymbol
    pub(super) fn declare_module_symbol(&mut self, node: Node) -> ModuleInstanceState {
        let state = get_module_instance_state_in(node, &mut self.searched_blocks);
        // PERF: only a trace shows the ids.
        if crate::tracing::get().is_some() {
            self.searched_blocks.count_node_ids();
        }
        let (flags, excludes) = if state != ModuleInstanceState::NON_INSTANTIATED {
            (
                SymbolFlags::VALUE_MODULE,
                SymbolFlags::VALUE_MODULE_EXCLUDES,
            )
        } else {
            (
                SymbolFlags::NAMESPACE_MODULE,
                SymbolFlags::NAMESPACE_MODULE_EXCLUDES,
            )
        };
        self.declare_symbol_and_add_to_symbol_table(node, flags, excludes);
        state
    }

    // Go: binder/binder.go:838 bindNamespaceExportDeclaration
    pub(super) fn bind_namespace_export_declaration(&mut self, node: Node) {
        if !node.modifiers().is_nil() {
            self.error_on_node(node, diag::Modifiers_cannot_appear_here, args![]);
        }
        if !is_source_file(node.parent()) {
            self.error_on_node(
                node,
                diag::Global_module_exports_may_only_appear_at_top_level,
                args![],
            );
        } else if self.info.external_module_indicator.is_nil() {
            self.error_on_node(
                node,
                diag::Global_module_exports_may_only_appear_in_module_files,
                args![],
            );
        } else if !self.info.is_declaration_file {
            self.error_on_node(
                node,
                diag::Global_module_exports_may_only_appear_in_declaration_files,
                args![],
            );
        } else {
            let global_exports = get_symbol_table(&self.heap, &mut self.file_bind.global_exports);
            self.declare_symbol(
                global_exports,
                self.file.symbol(),
                node,
                SymbolFlags::ALIAS,
                SymbolFlags::ALIAS_EXCLUDES,
            );
        }
    }

    // Go: binder/binder.go:854 bindImportClause
    pub(super) fn bind_import_clause(&mut self, node: Node) {
        if node.name().is_some() {
            self.declare_symbol_and_add_to_symbol_table(
                node,
                SymbolFlags::ALIAS,
                SymbolFlags::ALIAS_EXCLUDES,
            );
        }
    }

    // Go: binder/binder.go:860 bindExportDeclaration
    pub(super) fn bind_export_declaration(&mut self, node: Node) {
        let export_clause = node.export_clause();
        let container_symbol = self.container.symbol();
        if container_symbol.is_nil() {
            // Export * in some sort of block construct
            let name = self.get_declaration_name(node);
            self.bind_anonymous_declaration(node, SymbolFlags::EXPORT_STAR, name);
        } else if export_clause.is_nil() {
            // All export * declarations are collected in an __export symbol
            self.declare_symbol(
                self.get_container_exports(self.container),
                container_symbol,
                node,
                SymbolFlags::EXPORT_STAR,
                SymbolFlags::NONE,
            );
        } else if is_namespace_export(export_clause) {
            self.declare_symbol(
                self.get_container_exports(self.container),
                container_symbol,
                export_clause,
                SymbolFlags::ALIAS,
                SymbolFlags::ALIAS_EXCLUDES,
            );
        }
    }

    // Go: binder/binder.go:873 bindExportAssignment
    pub(super) fn bind_export_assignment(&mut self, node: Node) {
        let container_symbol = self.container.symbol();
        if container_symbol.is_nil() && is_export_assignment(node) {
            // Incorrect export assignment in some sort of block construct
            let name = self.get_declaration_name(node);
            self.bind_anonymous_declaration(node, SymbolFlags::VALUE, name);
        } else {
            // If there is an `export default x;` alias declaration, can't `export default` anything else.
            // (In contrast, you can still have `export default function f() {}` and `export default interface I {}`.)
            let flags = if expression_is_alias(node.expression()) {
                SymbolFlags::ALIAS
            } else {
                SymbolFlags::PROPERTY
            };
            let symbol = self.declare_symbol(
                self.get_container_exports(self.container),
                container_symbol,
                node,
                flags,
                SymbolFlags::ALL,
            );
            if node.is_export_equals() {
                // Ensure export assignments have a ValueDeclaration set.
                set_value_declaration(&self.heap, symbol, node);
            }
        }
    }

    // Go: binder/binder.go:890 bindJsxAttributes
    pub(super) fn bind_jsx_attributes(&mut self, node: Node) {
        self.bind_anonymous_declaration(
            node,
            SymbolFlags::OBJECT_LITERAL,
            INTERNAL_SYMBOL_NAME_JSX_ATTRIBUTES,
        );
    }

    // Go: binder/binder.go:894 bindJsxAttribute
    pub(super) fn bind_jsx_attribute(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        symbol_excludes: SymbolFlags,
    ) {
        self.declare_symbol_and_add_to_symbol_table(node, symbol_flags, symbol_excludes);
    }
}

// Go: binder/binder.go:898 setExportContextFlag
fn set_export_context_flag(node: Node) {
    // A declaration source file or ambient module declaration that contains no export declarations (but possibly regular
    // declarations with export modifiers) is an export context in which declarations are implicitly exported.
    let flags = node.flags();
    if flags.intersects(NodeFlags::AMBIENT) && !has_export_declarations(node) {
        node.set_flags(flags | NodeFlags::EXPORT_CONTEXT);
    } else {
        node.set_flags(flags.without(NodeFlags::EXPORT_CONTEXT));
    }
}

// Go: binder/binder.go:908 hasExportDeclarations
fn has_export_declarations(node: Node) -> bool {
    let block = if is_module_declaration(node) {
        node.body()
    } else {
        node
    };
    block
        .statements()
        .iter()
        .any(|s| is_export_declaration(s) || is_export_assignment(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the binder writes in the nodes of `file`, in the order of the
    /// tree: the flags, then the symbol, the local symbol, the next container
    /// and the flow nodes, then the locals. A handle is given as a number, in
    /// the order of the reads: two loads of one file give the same data when
    /// they bound the same way.
    fn binder_data(file: Node) -> Vec<(NodeFlags, [usize; 7], Vec<(Name, usize)>)> {
        let mut nodes = vec![file];
        let mut next = 0;
        while let Some(&node) = nodes.get(next) {
            nodes.extend(node.iter_children());
            next += 1;
        }
        let mut seen: FxHashMap<u32, usize> = FxHashMap::default();
        let mut place = |handle: u32| {
            let next = seen.len() + 1;
            if handle == 0 {
                0
            } else {
                *seen.entry(handle).or_insert(next)
            }
        };
        let data = nodes.into_iter().map(|node| {
            let handles = [
                node.symbol().bits(),
                node.local_symbol().bits(),
                node.next_container().bits(),
                node.flow_node().bits(),
                node.end_flow_node().bits(),
                node.return_flow_node().bits(),
                node.fallthrough_flow_node().bits(),
            ]
            .map(&mut place);
            let locals = node.locals().iter();
            let locals = locals.map(|(name, symbol)| (name, place(symbol.bits())));
            (node.flags(), handles, locals.collect())
        });
        data.collect()
    }

    /// The text of a file in which the binder writes every kind of field.
    const TEXT: &str = "export class C { x = 1; constructor() { return; } m() { return this.x; } }\n\
         export function f(n: number) { if (n) { return n; } }\n\
         namespace N { export const v = 1; }\n\
         outer: for (const i of [1]) { break outer; }\n\
         unused: switch (1 as number) { case 1: f(1); case 2: f(2); }\n\
         export let y = f(1) ?? N.v;\n";

    /// Writes a project with `files` and gives its config file.
    fn write_project(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ts_goport_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let names: Vec<_> = files
            .iter()
            .map(|(name, _)| format!("\"{name}\""))
            .collect();
        let config = dir.join("tsconfig.json");
        std::fs::write(
            &config,
            format!(
                r#"{{ "compilerOptions": {{ "noLib": true, "types": [] }}, "files": [{}] }}"#,
                names.join(", ")
            ),
        )
        .unwrap();
        config
    }

    /// A bind that is not installed (a parallel bind that is dropped, or a
    /// panic) sets the nodes back as the parse left them, so the bind after it
    /// gives the output of a first bind.
    #[test]
    fn a_bind_that_is_not_installed_resets_the_node_records() {
        let config = write_project("bindonce2", &[("a.ts", TEXT)]);
        let program = crate::program::try_load_version(&config.to_string_lossy(), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
        let _ = std::fs::remove_dir_all(config.parent().unwrap());
        let _scope = crate::core::enter_program(Some(program));
        let file = program
            .source_files()
            .find(|file| file.file_name().ends_with("/a.ts"))
            .expect("a.ts is in the program")
            .root;
        let parsed = binder_data(file);
        let bind = || bind_source_file_detached(file);

        let first = bind();
        assert_ne!(binder_data(file), parsed, "the bind wrote nothing");
        drop(first);
        assert_eq!(binder_data(file), parsed, "a dropped bind left its writes");

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _bound = bind();
            panic!("test: a bind thread panics after the bind");
        }));
        assert!(panicked.is_err());
        assert_eq!(binder_data(file), parsed, "a panicked bind left its writes");

        bind().install();
        let bound = binder_data(file);
        for field in 0..7 {
            assert!(
                bound.iter().any(|(_, handles, _)| handles[field] != 0),
                "the bind wrote no field {field}"
            );
        }
        assert!(source_file(file).file_bind.get().is_some());
    }

    /// R219 reviewer item b: a bind that panics in the binder after it wrote
    /// nodes, on a bind thread. The nodes of the file go back to the parse
    /// state, and the join raises the panic. The next `bind_all` then binds
    /// every file, and the binder data of each file is that of a serial bind
    /// with no panic.
    #[test]
    fn a_bind_that_panics_on_a_bind_thread_rebinds_as_a_clean_serial_bind() {
        let config = write_project(
            "bind_panic",
            &[
                ("a.ts", "export const a = 1;\n"),
                ("b.ts", TEXT),
                (
                    "c.ts",
                    "import { C } from \"./b\";\nexport const c = new C().m();\n",
                ),
                (
                    "d.ts",
                    "export interface I { m(): this; }\n\
                     export function g(this: I) { return this; }\n",
                ),
                ("e.ts", "export const e = async () => 1;\n"),
            ],
        );
        // Loads and binds the program on `threads` bind threads, each load
        // on a new thread. With `panic_after`, the first bind of b.ts panics
        // when it has made that many symbols. Returns the binder data.
        let bind = |threads: usize, panic_after: Option<usize>| {
            let config = config.clone();
            std::thread::spawn(move || {
                crate::program::TEST_BIND_THREADS.set(Some(threads));
                let program = crate::program::try_load_version(&config.to_string_lossy(), |_| {})
                    .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
                let _program = crate::core::enter_program(Some(program));
                let files: Vec<Node> = program.source_files().map(|file| file.root).collect();
                if let Some(symbols) = panic_after {
                    let _guard = TEST_PANIC_BINDS.lock().unwrap();
                    let parsed = binder_data(files[1]);
                    *TEST_PANIC_IN_BIND.lock().unwrap() = Some((files[1].file_index(), symbols));
                    let join = crate::program::test_bind_on_threads(&files);
                    let raised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(join));
                    assert!(raised.is_err(), "the join raises the panic");
                    assert_eq!(binder_data(files[1]), parsed, "the bind left its writes");
                }
                crate::program::bind_all();
                files.into_iter().map(binder_data).collect::<Vec<_>>()
            })
            .join()
            .unwrap()
        };
        let clean = bind(1, None);
        let rebound = bind(4, Some(4));
        let _ = std::fs::remove_dir_all(config.parent().unwrap());
        assert_eq!(rebound, clean);
    }
}
