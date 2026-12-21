//! Go `ast.SourceFile`: the data of a file that is not in its nodes.
//!
//! The parser gives a `SourceFileInfo` to `register_source_file`. A factory
//! SourceFile (`NodeFactory::new_source_file`) has one too. So every
//! `source_file_*` function works for both kinds of SourceFile node.

use super::file_version::{CAN_FREE_FILES, FileNodes, note_dead_file};
use super::node::FileIds;
use super::source_file_ls::FileCaches;
use crate::frontend::parser::SourceFileParseOptions;
use crate::frontend::tspath::Path;
use crate::prelude::*;
use crate::switch::THREADS;
use goport_cell::heap::Pages;
use goport_cell::once::OnceLock;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};

/// Go `ast.PragmaArgument`.
#[derive(Clone, Debug, Default)]
pub struct PragmaArgument {
    pub name: String,
    pub value: String,
    pub range: TextRange,
}

/// Go `ast.Pragma`. `kind` is the comment kind (Go `CommentRange.Kind`).
#[derive(Clone, Debug)]
pub struct Pragma {
    pub name: String,
    pub args: IndexMap<String, PragmaArgument>,
    pub range: TextRange,
    pub kind: SyntaxKind,
}

/// Go `ast.CheckJsDirective`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CheckJsDirective {
    pub enabled: bool,
    pub range: TextRange,
}

/// Go `ast.FileReference`.
#[derive(Clone, Debug, Default)]
pub struct FileReference {
    pub range: TextRange,
    pub file_name: String,
    pub resolution_mode: ResolutionMode,
    pub preserve: bool,
}

/// Go `ast.CommentDirective`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommentDirective {
    pub loc: TextRange,
    pub kind: CommentDirectiveKind,
}

/// Go `ast.SourceFileMetaData`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceFileMetaData {
    pub package_json_type: String,
    /// The files of a directory share it.
    pub package_json_directory: Arc<str>,
    pub implied_node_format: ModuleKind,
}

/// Go `SourceFile.jsdocCache`: the JSDoc nodes of each host node.
pub type JsDocCache = FxHashMap<Node, NodeSlice>;

/// The fields of Go `ast.SourceFile` that the parser sets. A SourceFile that
/// the factory makes from another one shares them (Go `copyFrom`).
#[derive(Clone, Debug, Default)]
pub struct SourceFileInfo {
    // Fields set by NewSourceFile
    pub parse_options: SourceFileParseOptions,
    pub text: FileText,
    /// The line starts of `text`, made by the first reader. The factory
    /// SourceFiles of a file share it (Go computes it for each of them).
    pub(crate) line_map: Arc<OnceLock<Vec<i32>>>,

    // Fields set by parser
    pub diagnostics: Vec<Diagnostic>,
    pub js_diagnostics: Vec<Diagnostic>,
    pub jsdoc_diagnostics: Vec<Diagnostic>,
    pub language_variant: LanguageVariant,
    pub script_kind: ScriptKind,
    pub is_declaration_file: bool,
    pub uses_uri_style_node_core_modules: Tristate,
    pub identifier_count: i64,
    pub imports: NodeSlice,
    pub module_augmentations: NodeSlice,
    pub ambient_module_names: Vec<String>,
    pub comment_directives: Vec<CommentDirective>,
    pub jsdoc_cache: JsDocCache,
    /// True when a JSDoc cache miss means "not parsed" (Go parses lazily).
    pub has_lazy_js_doc: bool,
    pub reparsed_clones: Vec<Node>,
    pub pragmas: Vec<Pragma>,
    pub referenced_files: Vec<FileReference>,
    pub type_reference_directives: Vec<FileReference>,
    pub lib_reference_directives: Vec<FileReference>,
    pub check_js_directive: Option<CheckJsDirective>,
    pub node_count: usize,
    pub text_count: usize,
    pub common_js_module_indicator: Node,
    /// The SourceFile itself when the module was "forced" to be an external
    /// module.
    pub external_module_indicator: Node,
    /// True when the parse read `external_module_indicator_options`: the file
    /// is not a JSON or declaration file, and has no import, export or
    /// `import.meta`. Not in Go.
    pub reads_module_indicator_options: bool,
    /// True when the parse made a parameter with a decorator. When false, Go
    /// `getAdditionalJSSyntacticDiagnostics` finds nothing in the file
    /// (`program::has_syntactic_diagnostics`). Not in Go.
    pub has_decorated_parameter: bool,
    /// True when the parse made an enum declaration
    /// (`emitter::js_emit_needs_checker`). Not in Go.
    pub has_enum_declaration: bool,
    /// How many export declarations and export assignments the parse made
    /// (`EmitResolver::precalculate_declaration_emit_visibility`). Not in Go.
    pub export_statements: usize,
    /// True when the parse made an identifier with the text `arguments`
    /// (`Checker::check_unmatched_js_doc_parameters`). Not in Go.
    pub has_arguments_identifier: bool,
}

impl SourceFileInfo {
    // Go: ast.go:2637 (*SourceFile).FileName
    #[must_use]
    pub fn file_name(&self) -> &str {
        &self.parse_options.file_name
    }

    // Go: ast.go:2632 (*SourceFile).Path
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.parse_options.path
    }

    /// True when a parse of the same text with `opts` gives this file. Not
    /// in Go: Go compares `ParseOptions()` and parses the file again.
    #[must_use]
    pub fn is_parse_with(&self, opts: &SourceFileParseOptions) -> bool {
        let own = &self.parse_options;
        own.file_name == opts.file_name
            && own.path == opts.path
            && (!self.reads_module_indicator_options
                || own.external_module_indicator_options == opts.external_module_indicator_options)
    }

    // Go: ast.go:2470 (*SourceFile).ParseOptions
    #[must_use]
    pub fn parse_options(&self) -> &SourceFileParseOptions {
        &self.parse_options
    }

    // Go: ast.go:2474 (*SourceFile).Text
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    // Go: ast.go:2724 (*SourceFile).IsJS
    #[must_use]
    pub fn is_js(&self) -> bool {
        matches!(self.script_kind, ScriptKind::JS | ScriptKind::JSX)
    }
}

/// Go `ast.SourceFile`. The registry has the parsed ones (`source_file`,
/// `go_file`). It derefs to `SourceFileInfo`.
#[derive(Debug)]
pub struct SourceFile {
    /// The SourceFile node.
    pub root: Node,
    pub info: Arc<SourceFileInfo>,
    /// The fields that the binder sets. Set once, by the bind of the file.
    pub file_bind: OnceLock<FileBindData>,
    /// Set after the bind, by the first program that has the file.
    pub(crate) bind_note: OnceLock<crate::program::BindNote>,
    /// Go `SourceFile.Hash`, for the parse caches of the language server.
    pub hash: OnceLock<u128>,
    content_mapper: OnceLock<&'static ContentMapperFileInfo>,
    content_mapper_links: OnceLock<ContentMapperLinks>,
    name_table: OnceLock<FxHashMap<&'static str, i32>>,
    position_map: OnceLock<PositionMap>,
    declaration_map: OnceLock<FxHashMap<&'static str, Vec<Node>>>,
    identifiers: OnceLock<FxHashSet<&'static str>>,
    has_go_string_marker: OnceLock<bool>,
    /// Made by the first reader that caches something.
    pub(super) caches: OnceLock<Box<Mutex<FileCaches>>>,
    /// The memory of the nodes. Empty for a factory SourceFile.
    nodes: Pages,
    /// The ids of the nodes of a freeable file.
    node_ids: Mutex<FileIds>,
    /// In `FREEABLE_FILES` of the registry.
    freeable: bool,
    /// How many of its `Arc`s are in a `file_version::Pin`.
    pub(super) pins: AtomicUsize,
}

impl SourceFile {
    pub(super) fn new(
        root: Node,
        info: Arc<SourceFileInfo>,
        (nodes, node_ids): FileNodes,
        freeable: bool,
    ) -> Self {
        Self {
            root,
            info,
            file_bind: OnceLock::new(),
            bind_note: OnceLock::new(),
            hash: OnceLock::new(),
            content_mapper: OnceLock::new(),
            content_mapper_links: OnceLock::new(),
            name_table: OnceLock::new(),
            position_map: OnceLock::new(),
            declaration_map: OnceLock::new(),
            identifiers: OnceLock::new(),
            has_go_string_marker: OnceLock::new(),
            caches: OnceLock::new(),
            nodes,
            node_ids: Mutex::new(node_ids),
            freeable,
            pins: AtomicUsize::new(0),
        }
    }

    pub(super) fn node_ids(&self) -> MutexGuard<'_, FileIds> {
        self.node_ids.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The file id (`Node::file_index` of its nodes).
    #[inline]
    #[must_use]
    pub fn id(&self) -> usize {
        self.root.file_index()
    }

    /// True when the last holder frees the file (`file_version.rs`).
    #[must_use]
    pub fn is_freeable(&self) -> bool {
        self.freeable
    }

    /// Go `file.Statements`.
    #[must_use]
    pub fn statements(&self) -> NodeList {
        self.root.statement_list()
    }

    /// Go `file.Hash`, or the hash of the text when no parse cache set it.
    #[must_use]
    pub fn source_hash(&self) -> u128 {
        match self.hash.get() {
            Some(hash) => *hash,
            None => xxhash_rust::xxh3::xxh3_128(self.text.as_bytes()),
        }
    }

    /// Whether an offset in the text can differ from the offset of Go
    /// (`GO_STRING_MARKER`).
    #[must_use]
    pub fn has_go_string_marker(&self) -> bool {
        *self
            .has_go_string_marker
            .get_or_init(|| contains_go_string_marker(&self.text))
    }

    // Go: ast.go:2770 (*SourceFile).ECMALineMap
    #[must_use]
    pub fn ecma_line_map(&self) -> &[i32] {
        self.line_map
            .get_or_init(|| compute_ecma_line_starts(&self.text))
    }

    // Go: ast.go:2424 (*SourceFile).CommonJSModuleIndicator
    #[must_use]
    pub fn common_js_module_indicator(&self) -> Node {
        self.info.common_js_module_indicator
    }
}

impl Deref for SourceFile {
    type Target = SourceFileInfo;
    #[inline]
    fn deref(&self) -> &SourceFileInfo {
        &self.info
    }
}

impl Drop for SourceFile {
    fn drop(&mut self) {
        if CAN_FREE_FILES && self.freeable {
            let ids = std::mem::take(&mut *self.node_ids());
            let nodes = (std::mem::take(&mut self.nodes), ids);
            let memory = (nodes, self.file_bind.take(), self.caches.take());
            note_dead_file(self.id(), memory);
        }
    }
}

// ── Factory SourceFiles ───────────────────────────────────────────────

/// The SourceFiles that a factory made, by node. The memory of the node
/// removes the entry (`heaps.rs`).
static FACTORY_FILES: RwLock<FxHashMap<Node, Arc<SourceFile>>> =
    RwLock::new(FxHashMap::with_hasher(rustc_hash::FxBuildHasher));

/// Gives the factory SourceFile `root` its data. `original` is the
/// SourceFile that it comes from, or nil.
pub(super) fn set_factory_file(root: Node, info: Arc<SourceFileInfo>, original: Node) {
    let file = SourceFile::new(root, info, FileNodes::default(), false);
    if let Some(mapper) = source_file_content_mapper_info(original) {
        file.content_mapper.get_or_init(|| mapper);
    }
    FACTORY_FILES
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(root, Arc::new(file));
}

/// The memory of the factory SourceFiles `roots` ends.
pub(super) fn forget_factory_files(roots: &[Node]) {
    if roots.is_empty() {
        return;
    }
    let mut files = FACTORY_FILES
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    let old: Vec<_> = roots.iter().filter_map(|root| files.remove(root)).collect();
    drop(files);
    drop(old);
}

/// Go writes to the fields of a factory SourceFile
/// (`file.AsSourceFile().IsDeclarationFile = true`).
///
/// # Panics
///
/// For a parsed SourceFile.
pub fn update_source_file_info(file: Node, write: impl FnOnce(&mut SourceFileInfo)) {
    let mut info = Arc::clone(&factory_file(file).info);
    write(Arc::make_mut(&mut info));
    set_factory_file(file, info, file);
}

fn factory_file(file: Node) -> Arc<SourceFile> {
    FACTORY_FILES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&file)
        .cloned()
        .expect("node is not a factory SourceFile")
}

// ── The data of a SourceFile node ─────────────────────────────────────

/// The data of the SourceFile node `file`, parsed or made by a factory.
///
/// # Panics
///
/// When `file` is not a SourceFile node, or its memory is freed.
#[inline]
#[must_use]
pub fn source_file(file: Node) -> FileRef<SourceFile> {
    if is_synthetic_node(file) {
        return FileRef::pinned(factory_file(file));
    }
    go_file(file.file_index())
}

/// The fields of `source_file(file)` that the parser sets.
#[inline]
#[must_use]
pub fn source_file_info(file: Node) -> FileRef<SourceFileInfo> {
    source_file(file).part(0, |file, _| &file.info)
}

/// Runs `read` on `source_file(file)`. For a small read it is faster.
#[inline]
pub fn with_source_file<R>(file: Node, read: impl FnOnce(&SourceFile) -> R) -> R {
    // SIZE: the paths below give each caller three copies of its `read`.
    if cfg!(target_family = "wasm") {
        return read(&source_file(file));
    }
    if is_synthetic_node(file) {
        return read(&factory_file(file));
    }
    with_go_file(file.file_index(), read)
}

/// Runs `read` on `source_file_info(file)`.
#[inline]
pub fn with_source_file_info<R>(file: Node, read: impl FnOnce(&SourceFileInfo) -> R) -> R {
    with_source_file(file, |file| read(&file.info))
}

/// The fields of `source_file(file)` that the binder sets.
///
/// # Panics
///
/// Before the bind of the file.
#[must_use]
pub fn file_bind_data(file: Node) -> FileRef<FileBindData> {
    source_file(file).part(0, |file, _| {
        file.file_bind.get().expect("source file is not bound")
    })
}

/// Go `file.LanguageVariant`.
#[must_use]
pub fn source_file_language_variant(file: Node) -> LanguageVariant {
    with_source_file_info(file, |info| info.language_variant)
}

// Go: ast.go:2474 (*SourceFile).Text
/// The text of a SourceFile node. Hold the result only as long as it is
/// read: the text of a freeable file goes with the last holder.
#[must_use]
pub fn source_file_text(file: Node) -> FileText {
    with_source_file_info(file, |info| info.text.clone())
}

// Go: ast.go:2637 (*SourceFile).FileName
#[must_use]
pub fn source_file_file_name(file: Node) -> &'static str {
    match source_file(file) {
        FileRef::Static(file) => file.file_name(),
        // The versions of a file share the name.
        file => Name::from(file.file_name()).as_str(),
    }
}

// Go: ast.go:2645 (*SourceFile).Imports
#[must_use]
pub fn source_file_imports(file: Node) -> NodeSlice {
    with_source_file_info(file, |info| info.imports)
}

// Go: ast.go:2649 (*SourceFile).Diagnostics
#[must_use]
pub fn source_file_diagnostics(file: Node) -> FileRef<[Diagnostic]> {
    source_file(file).part(0, |file, _| &file.diagnostics)
}

// Go: ast.go:2819 (*SourceFile).IsBound
#[must_use]
pub fn source_file_is_bound(file: Node) -> bool {
    source_file(file).file_bind.get().is_some()
}

// Go: ast.go:2770 (*SourceFile).ECMALineMap
#[must_use]
pub fn source_file_ecma_line_map(file: Node) -> FileRef<[i32]> {
    source_file(file).part(0, |file, _| file.ecma_line_map())
}

// Go: ast.go:2788 (*SourceFile).GetNameTable
/// All names in the file mapped to their position. A name that appears
/// more than once maps to -1.
#[must_use]
pub fn source_file_get_name_table(file: Node) -> FileRef<FxHashMap<&'static str, i32>> {
    source_file(file).part(0, |file, _| {
        file.name_table
            .get_or_init(|| compute_name_table(file.root))
    })
}

/// Go `(*SourceFile).GetNameTable` without the cache.
fn compute_name_table(file: Node) -> FxHashMap<&'static str, i32> {
    fn walk(file: Node, node: Node, name_table: &mut FxHashMap<&'static str, i32>) -> bool {
        if is_identifier(node) && !is_tag_name(node) && !node.text().is_empty()
            || is_string_or_numeric_literal_like(node) && literal_is_name(node)
            || is_private_identifier(node)
        {
            let text = node.text();
            if let Some(pos) = name_table.get_mut(text) {
                *pos = -1;
            } else {
                name_table.insert(text, node.pos());
            }
        }
        node.for_each_child(|child| walk(file, child, name_table));
        for jsdoc in node.js_doc(file) {
            jsdoc.for_each_child(|child| walk(file, child, name_table));
        }
        false
    }
    let mut name_table = FxHashMap::default();
    file.for_each_child(|child| walk(file, child, &mut name_table));
    name_table
}

// Go: ast.go:2824 (*SourceFile).GetPositionMap
#[must_use]
pub fn source_file_get_position_map(file: Node) -> FileRef<PositionMap> {
    source_file(file).part(0, |file, _| {
        file.position_map
            .get_or_init(|| compute_position_map(&file.text))
    })
}

// Go: ast.go:2610 (*SourceFile).HasIdentifier
#[must_use]
pub fn source_file_has_identifier(file: Node, name: &str) -> bool {
    let file = source_file(file);
    let identifiers = file
        .identifiers
        .get_or_init(|| collect_identifiers_for_source_file(file.root));
    identifiers.contains(name)
}

// Go: ast.go:2617 collectIdentifiersForSourceFile
fn collect_identifiers_for_source_file(source_file: Node) -> FxHashSet<&'static str> {
    fn collect(node: Node, identifiers: &mut FxHashSet<&'static str>) -> bool {
        match node.kind() {
            SyntaxKind::Identifier
            | SyntaxKind::PrivateIdentifier
            | SyntaxKind::StringLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::BigIntLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral => {
                identifiers.insert(node.text());
            }
            _ => {}
        }
        node.for_each_child(|child| collect(child, identifiers));
        false
    }
    let mut identifiers = FxHashSet::default();
    collect(source_file, &mut identifiers);
    identifiers
}

// Go: ast.go:2904 (*SourceFile).GetDeclarationMap
#[must_use]
pub fn source_file_get_declaration_map(file: Node) -> FileRef<FxHashMap<&'static str, Vec<Node>>> {
    source_file(file).part(0, |file, _| {
        file.declaration_map
            .get_or_init(|| compute_declaration_map(file.root))
    })
}

// Go: ast.go:2913 (*SourceFile).computeDeclarationMap
fn compute_declaration_map(file: Node) -> FxHashMap<&'static str, Vec<Node>> {
    fn add_declaration(result: &mut FxHashMap<&'static str, Vec<Node>>, declaration: Node) {
        let name = get_declaration_name(declaration);
        if !name.is_empty() {
            result.entry(name).or_default().push(declaration);
        }
    }
    fn visit(result: &mut FxHashMap<&'static str, Vec<Node>>, node: Node) -> bool {
        match node.kind() {
            SyntaxKind::FunctionDeclaration
            | SyntaxKind::FunctionExpression
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::MethodSignature => {
                let declaration_name = get_declaration_name(node);
                if !declaration_name.is_empty() {
                    let declarations = result.entry(declaration_name).or_default();
                    let last_declaration = declarations.last().copied().unwrap_or(Node::NIL);
                    // Check whether this declaration belongs to an "overload group".
                    if last_declaration.is_some()
                        && node.parent() == last_declaration.parent()
                        && node.symbol() == last_declaration.symbol()
                    {
                        // Overwrite the last declaration if it was an overload and this one is an implementation.
                        if node.body().is_some() && last_declaration.body().is_nil() {
                            let last = declarations.len() - 1;
                            declarations[last] = node;
                        }
                    } else {
                        declarations.push(node);
                    }
                }
                node.for_each_child(|child| visit(result, child));
            }
            SyntaxKind::ClassDeclaration
            | SyntaxKind::ClassExpression
            | SyntaxKind::InterfaceDeclaration
            | SyntaxKind::TypeAliasDeclaration
            | SyntaxKind::EnumDeclaration
            | SyntaxKind::ModuleDeclaration
            | SyntaxKind::ImportEqualsDeclaration
            | SyntaxKind::ImportClause
            | SyntaxKind::NamespaceImport
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::TypeLiteral => {
                add_declaration(result, node);
                node.for_each_child(|child| visit(result, child));
            }
            SyntaxKind::ImportSpecifier | SyntaxKind::ExportSpecifier => {
                if node.property_name().is_some() {
                    add_declaration(result, node);
                }
            }
            SyntaxKind::Parameter
            | SyntaxKind::VariableDeclaration
            | SyntaxKind::BindingElement => {
                // Only consider parameter properties.
                if node.kind() == SyntaxKind::Parameter
                    && !has_syntactic_modifier(node, ModifierFlags::PARAMETER_PROPERTY_MODIFIER)
                {
                    return false;
                }
                let name = node.name();
                if name.is_some() {
                    if is_binding_pattern(name) {
                        name.for_each_child(|child| visit(result, child));
                    } else {
                        if node.initializer().is_some() {
                            visit(result, node.initializer());
                        }
                        add_declaration(result, node);
                    }
                }
            }
            SyntaxKind::EnumMember
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::PropertySignature => {
                add_declaration(result, node);
            }
            SyntaxKind::ExportDeclaration => {
                // Handle named exports case e.g.:
                //    export {a, b as B} from "mod";
                let export_clause = node.export_clause();
                if export_clause.is_some() {
                    if is_named_exports(export_clause) {
                        for element in export_clause.elements() {
                            visit(result, element);
                        }
                    } else {
                        visit(result, export_clause.name());
                    }
                }
            }
            SyntaxKind::ImportDeclaration => {
                let import_clause = node.import_clause();
                if import_clause.is_some() {
                    // Handle default import case e.g.:
                    //    import d from "mod";
                    if import_clause.name().is_some() {
                        add_declaration(result, import_clause.name());
                    }
                    // Handle named bindings in imports e.g.:
                    //    import * as NS from "mod";
                    //    import {a, b as B} from "mod";
                    let named_bindings = import_clause.named_bindings();
                    if named_bindings.is_some() {
                        if named_bindings.kind() == SyntaxKind::NamespaceImport {
                            add_declaration(result, named_bindings);
                        } else {
                            for element in named_bindings.elements() {
                                visit(result, element);
                            }
                        }
                    }
                }
            }
            SyntaxKind::BinaryExpression => {
                let kind = get_assignment_declaration_kind(node);
                if kind == JSDeclarationKind::EXPORTS_PROPERTY
                    || kind == JSDeclarationKind::THIS_PROPERTY
                    || kind == JSDeclarationKind::PROPERTY
                {
                    add_declaration(result, node);
                }
                node.for_each_child(|child| visit(result, child));
            }
            _ => {
                node.for_each_child(|child| visit(result, child));
            }
        }
        false
    }
    let mut result = FxHashMap::default();
    file.for_each_child(|child| visit(&mut result, child));
    result
}

// Go: ast.go:3023 GetDeclarationName
/// The plain text name of a declaration, or "" when it has none.
#[must_use]
pub fn get_declaration_name(declaration: Node) -> &'static str {
    let name = get_non_assigned_name_of_declaration(declaration);
    if name.is_some() {
        if is_computed_property_name(name) {
            if is_string_or_numeric_literal_like(name.expression()) {
                return name.expression().text();
            }
            if is_property_access_expression(name.expression()) {
                return name.expression().name().text();
            }
        } else if is_property_name(name) {
            return name.text();
        }
    }
    ""
}

// ---------------------------------------------------------------------------
// Content mapper info of a SourceFile (tsgo#4712)
// ---------------------------------------------------------------------------

// Go: ast/ast.go:2538 MappedDiagnosticDirectivePolicy
crate::flags_macros::go_enum!(MappedDiagnosticDirectivePolicy, u8 {
    IGNORE = 0; // MappedDiagnosticDirectivePolicyIgnore
    EXPECT = 1; // MappedDiagnosticDirectivePolicyExpect
});

// Go: ast/ast.go:2545 MappedDiagnosticDirective
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MappedDiagnosticDirective {
    pub original_range: TextRange,
    pub virtual_range: TextRange,
    pub policy: MappedDiagnosticDirectivePolicy,
    pub unused_code: i32,
    pub unused_message_text: String,
    pub source: String,
}

// Go: ast/ast.go:2554 ContentMapperSourceFileInfo
// PORT: `SourceFile::set_content_mapper_info` keeps it as a
// `ContentMapperFileInfo`.
#[derive(Clone, Debug, Default)]
pub struct ContentMapperSourceFileInfo {
    pub content_mapper: String,
    pub transform_identity: String,
    pub parse_options: SourceFileParseOptions,
    pub virtual_file_name: String,
    pub original_text: String,
    pub span_map: Option<Arc<crate::spanmap::SpanMap>>,
    pub diagnostic_directives: Vec<MappedDiagnosticDirective>,
    pub supplemental_source_files: Vec<Arc<SourceFile>>,
    pub canonical_source_file: Option<Arc<SourceFile>>,
}

/// Go `SourceFile.contentMapperInfo` as the readers of a SourceFile node
/// see it: `ContentMapperSourceFileInfo` with each linked file as its
/// SourceFile node (`Node::NIL` for no canonical file).
// PORT: never freed, so the readers get `'static` borrows.
#[derive(Debug)]
pub struct ContentMapperFileInfo {
    pub content_mapper: String,
    pub transform_identity: String,
    pub parse_options: SourceFileParseOptions,
    pub virtual_file_name: String,
    pub original_text: String,
    pub span_map: Option<Arc<crate::spanmap::SpanMap>>,
    pub diagnostic_directives: Vec<MappedDiagnosticDirective>,
    pub supplemental_source_files: Vec<Node>,
    pub canonical_source_file: Node,
}

/// The files that Go `ContentMapperSourceFileInfo` points at. A canonical
/// file keeps its supplemental files.
#[derive(Debug)]
struct ContentMapperLinks {
    supplemental: Vec<Arc<SourceFile>>,
    canonical: Weak<SourceFile>,
}

/// True once any file has content mapper info.
static HAS_CONTENT_MAPPER_INFO: AtomicBool = AtomicBool::new(false);

/// Go `SourceFileParseOptions{}`, which `ContentMapperParseOptions` returns
/// for a file with no content mapper info.
static EMPTY_PARSE_OPTIONS: SourceFileParseOptions = SourceFileParseOptions {
    file_name: String::new(),
    path: Path::EMPTY,
    external_module_indicator_options: crate::frontend::parser::ExternalModuleIndicatorOptions {
        jsx: false,
        force: false,
    },
};

impl SourceFile {
    // Go: ast/ast.go:2575 (*SourceFile).SetContentMapperInfo
    /// # Panics
    ///
    /// When the info is already set, as Go.
    pub fn set_content_mapper_info(&self, info: ContentMapperSourceFileInfo) {
        let (supplemental, canonical) =
            (info.supplemental_source_files, info.canonical_source_file);
        let info = ContentMapperFileInfo {
            content_mapper: info.content_mapper,
            transform_identity: info.transform_identity,
            parse_options: info.parse_options,
            virtual_file_name: info.virtual_file_name,
            original_text: info.original_text,
            span_map: info.span_map,
            diagnostic_directives: info.diagnostic_directives,
            supplemental_source_files: supplemental.iter().map(|file| file.root).collect(),
            canonical_source_file: canonical.as_ref().map_or(Node::NIL, |file| file.root),
        };
        let links = ContentMapperLinks {
            supplemental,
            canonical: canonical.map_or_else(Weak::new, |file| Arc::downgrade(&file)),
        };
        if self.content_mapper_links.set(links).is_err() {
            panic!("content mapper source file info already set");
        }
        self.content_mapper
            .get_or_init(|| Box::leak(Box::new(info)));
        HAS_CONTENT_MAPPER_INFO.store(true, Ordering::Release);
    }

    // Go: ast/ast.go:2590 (*SourceFile).SupplementalSourceFiles
    #[must_use]
    pub fn supplemental_source_files(&self) -> &[Arc<SourceFile>] {
        self.content_mapper_links
            .get()
            .map_or(&[], |links| &links.supplemental)
    }

    // Go: ast/ast.go:2598 (*SourceFile).CanonicalSourceFile
    /// `None` also after the canonical file is dropped. A reader has the
    /// canonical file or a program that holds both files.
    #[must_use]
    pub fn canonical_source_file(&self) -> Option<Arc<SourceFile>> {
        self.content_mapper_links.get()?.canonical.upgrade()
    }

    // Go: ast/ast.go:2479 (*SourceFile).OriginalText
    #[must_use]
    pub fn original_text(&self) -> &str {
        match self.content_mapper.get() {
            Some(info) if !info.content_mapper.is_empty() => &info.original_text,
            _ => &self.text,
        }
    }

    // The next methods are the `source_file_*` functions of the same name.
    #[must_use]
    pub fn original_file_name(&self) -> &str {
        source_file_original_file_name(self.root)
    }
    #[must_use]
    pub fn span_map(&self) -> Option<&'static crate::spanmap::SpanMap> {
        source_file_span_map(self.root)
    }
    #[must_use]
    pub fn content_mapper(&self) -> &'static str {
        source_file_content_mapper(self.root)
    }
    #[must_use]
    pub fn is_content_mapper_failure_stub(&self) -> bool {
        source_file_is_content_mapper_failure_stub(self.root)
    }
    #[must_use]
    pub fn content_mapper_transform_identity(&self) -> &'static str {
        source_file_content_mapper_transform_identity(self.root)
    }
    #[must_use]
    pub fn virtual_file_name(&self) -> &'static str {
        source_file_virtual_file_name(self.root)
    }
    #[must_use]
    pub fn content_mapper_parse_options(&self) -> &'static SourceFileParseOptions {
        source_file_content_mapper_parse_options(self.root)
    }
    #[must_use]
    pub fn diagnostic_directives(&self) -> &'static [MappedDiagnosticDirective] {
        source_file_diagnostic_directives(self.root)
    }
    #[must_use]
    pub fn is_content_mapper_supplemental(&self) -> bool {
        source_file_is_content_mapper_supplemental(self.root)
    }
}

/// Go `node.contentMapperInfo` of the SourceFile `file`: `None` for nil. A
/// factory SourceFile has the info of the parsed file that it comes from.
#[must_use]
pub fn source_file_content_mapper_info(file: Node) -> Option<&'static ContentMapperFileInfo> {
    if file.is_nil() || !HAS_CONTENT_MAPPER_INFO.load(Ordering::Acquire) {
        return None;
    }
    source_file(file).content_mapper.get().copied()
}

// Go: ast/ast.go:2479 (*SourceFile).OriginalText
// OriginalText returns the untransformed source text for content-mapped files, or Text() otherwise.
#[must_use]
pub fn source_file_original_text(file: Node) -> FileText {
    match source_file_content_mapper_info(file) {
        Some(info) if !info.content_mapper.is_empty() => FileText::Static(&info.original_text),
        _ => source_file_text(file),
    }
}

// Go: ast/ast.go:2487 (*SourceFile).OriginalFileName
// OriginalFileName returns the canonical filename associated with a supplemental source file, or FileName() otherwise.
#[must_use]
pub fn source_file_original_file_name(file: Node) -> &'static str {
    let canonical = source_file_canonical_source_file(file);
    if canonical.is_some() {
        return source_file_file_name(canonical);
    }
    source_file_file_name(file)
}

// Go: ast/ast.go:2497 (*SourceFile).SpanMap
// SpanMap returns the span map that maps positions in this file's transformed Text() back to its
// original, untransformed content, or nil if the file is not content-mapped (or is a failure stub).
// The returned map is nil-safe: a nil map maps positions identically.
// PORT: nil is `None`; the `SpanMap` methods take `Option<&SpanMap>`.
#[must_use]
pub fn source_file_span_map(file: Node) -> Option<&'static crate::spanmap::SpanMap> {
    mapped_file_info(file)?.span_map.as_deref()
}

/// The info of a file that a content mapper made, for what only a mapper
/// process gives. On wasm it is `None`: no process can start there, so each
/// content-mapped file is a failure stub.
fn mapped_file_info(file: Node) -> Option<&'static ContentMapperFileInfo> {
    if THREADS {
        source_file_content_mapper_info(file)
    } else {
        None
    }
}

// Go: ast/ast.go:2505 (*SourceFile).IsContentMapped (ts#64518)
// IsContentMapped reports whether this file was produced by a content mapper.
#[must_use]
pub fn source_file_is_content_mapped(file: Node) -> bool {
    source_file_content_mapper_info(file).is_some()
}

// Go: ast/ast.go:2511 (*SourceFile).ContentMapper
// ContentMapper returns the identity of the content mapper that produced this file, or "" if the file
// was not produced by a content mapper (or the mapper did not identify itself).
#[must_use]
pub fn source_file_content_mapper(file: Node) -> &'static str {
    source_file_content_mapper_info(file).map_or("", |info| &info.content_mapper)
}

// Go: ast/ast.go:2520 (*SourceFile).IsContentMapperFailureStub
// IsContentMapperFailureStub reports whether this file is the empty placeholder produced when a content
// mapper's transform failed.
#[must_use]
pub fn source_file_is_content_mapper_failure_stub(file: Node) -> bool {
    !source_file_content_mapper(file).is_empty() && source_file_span_map(file).is_none()
}

// Go: ast/ast.go:2524 (*SourceFile).ContentMapperTransformIdentity
#[must_use]
pub fn source_file_content_mapper_transform_identity(file: Node) -> &'static str {
    source_file_content_mapper_info(file).map_or("", |info| &info.transform_identity)
}

// Go: ast/ast.go:2531 (*SourceFile).VirtualFileName
#[must_use]
pub fn source_file_virtual_file_name(file: Node) -> &'static str {
    source_file_content_mapper_info(file).map_or("", |info| &info.virtual_file_name)
}

// Go: ast/ast.go:2567 (*SourceFile).ContentMapperParseOptions
// ContentMapperParseOptions returns the parse options used to acquire this file from the mapped parse cache.
// PORT: returns a reference; the zero value is `EMPTY_PARSE_OPTIONS`.
#[must_use]
pub fn source_file_content_mapper_parse_options(file: Node) -> &'static SourceFileParseOptions {
    source_file_content_mapper_info(file).map_or(&EMPTY_PARSE_OPTIONS, |info| &info.parse_options)
}

// Go: ast/ast.go:2582 (*SourceFile).DiagnosticDirectives
#[must_use]
pub fn source_file_diagnostic_directives(file: Node) -> &'static [MappedDiagnosticDirective] {
    match mapped_file_info(file) {
        Some(info) => &info.diagnostic_directives,
        None => &[],
    }
}

// Go: ast/ast.go:2590 (*SourceFile).SupplementalSourceFiles
// SupplementalSourceFiles returns the additional outputs produced from this canonical source file.
#[must_use]
pub fn source_file_supplemental_source_files(file: Node) -> &'static [Node] {
    match mapped_file_info(file) {
        Some(info) => &info.supplemental_source_files,
        None => &[],
    }
}

// Go: ast/ast.go:2598 (*SourceFile).CanonicalSourceFile
// CanonicalSourceFile returns the canonical output associated with this supplemental source file.
#[must_use]
pub fn source_file_canonical_source_file(file: Node) -> Node {
    mapped_file_info(file).map_or(Node::NIL, |info| info.canonical_source_file)
}

// Go: ast/ast.go:2606 (*SourceFile).IsContentMapperSupplemental
// IsContentMapperSupplemental reports whether this is an unnamed supplemental mapper output.
#[must_use]
pub fn source_file_is_content_mapper_supplemental(file: Node) -> bool {
    source_file_canonical_source_file(file).is_some()
}
