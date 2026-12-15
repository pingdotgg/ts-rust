//! Port of the parts of `internal/typeparser` that know the modules of Effect and
//! vitest, for example `module_export_reference.go`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};

use crate::effect::typeparser::{EffectMajorVersion, EffectKind, TypeParser, cached};
use crate::prelude::*;

/// A module of a package. Its file is known by what it exports.
pub struct Module {
    /// A part of the cache key.
    id: u8,
    package: &'static str,
    /// The file exports one of the names in each list.
    exports: &'static [&'static [&'static str]],
    /// Another export: its name in version 4, and its name before.
    by_version: Option<[&'static str; 2]>,
    /// An exported type of this kind.
    type_of_kind: Option<(&'static str, EffectKind)>,
}

const fn module(
    id: u8,
    package: &'static str,
    exports: &'static [&'static [&'static str]],
) -> Module {
    Module {
        id,
        package,
        exports,
        by_version: None,
        type_of_kind: None,
    }
}

const fn typed(id: u8, name: &'static str, kind: EffectKind) -> Module {
    Module {
        type_of_kind: Some((name, kind)),
        ..module(id, "effect", &[])
    }
}

pub static EFFECT: Module = typed(1, "Effect", EffectKind::Effect);
pub static LAYER: Module = typed(2, "Layer", EffectKind::Layer);
pub static SCHEMA: Module = typed(3, "Schema", EffectKind::Schema);
pub static CONTEXT: Module = Module {
    by_version: Some(["Service", "Tag"]),
    ..module(4, "effect", &[&["Context"]])
};
pub static DATA: Module = module(
    5,
    "effect",
    &[&["TaggedError"], &["TaggedEnum", "taggedEnum"]],
);
pub static MODEL: Module = module(
    6,
    "effect",
    &[
        &["Class"],
        &["Generated", "GeneratedByDb", "GeneratedByApp"],
        &["FieldOption"],
    ],
);
pub static SQL_MODEL: Module = module(
    7,
    "@effect/sql",
    &[&["Class"], &["makeRepository"], &["makeDataLoaders"]],
);
pub static CAUSE: Module = module(
    8,
    "effect",
    &[&["Cause"], &["isCause"], &["NoSuchElementError"]],
);
pub static OPTION: Module = module(
    9,
    "effect",
    &[&["Option"], &["some"], &["none"], &["isOption"]],
);
pub static PARSE_RESULT: Module = module(
    10,
    "effect",
    &[&["ParseIssue"], &["decodeSync"], &["encodeSync"]],
);
pub static SCHEMA_PARSER: Module = module(11, "effect", &[&["decodeEffect"], &["encodeEffect"]]);
/// Each file of a package.
pub static EFFECT_PACKAGE: Module = module(12, "effect", &[]);
pub static VITEST: Module = module(13, "vitest", &[]);
pub static VITEST_RUNNER: Module = module(14, "@vitest/runner", &[]);
pub static EFFECT_VITEST: Module = module(15, "@effect/vitest", &[]);

/// `is_effect_api(node, member!("map"))`: `node` is `Effect.map`, by any name.
macro_rules! apis {
    ($($name:ident: $module:ident,)*) => {
        impl TypeParser<'_> {
            $(pub fn $name(&mut self, node: Node, member: &ExportMember) -> bool {
                self.is_api(node, &$module, member)
            })*
        }
    };
}
apis! {
    is_effect_api: EFFECT,
    is_layer_api: LAYER,
    is_schema_api: SCHEMA,
    is_context_api: CONTEXT,
    is_data_api: DATA,
    is_cause_api: CAUSE,
    is_option_api: OPTION,
    is_parse_result_api: PARSE_RESULT,
    is_schema_parser_api: SCHEMA_PARSER,
    is_effect_package_export: EFFECT_PACKAGE,
    is_effect_vitest_api: EFFECT_VITEST,
}

impl TypeParser<'_> {
    /// `node` refers to the export `member` of `module`, by any name.
    // Go: typeparser/module_export_reference.go IsNodeReferenceToModuleExport
    pub fn is_api(&mut self, node: Node, module: &Module, member: &ExportMember) -> bool {
        let symbol = self.reference_symbol_at_node(node);
        if symbol.is_nil() {
            return false;
        }
        let key = (symbol, (member.id() << 8) | u32::from(module.id));
        cached!(self, module_export_reference, key, {
            symbol.declarations().iter().any(|&declaration| {
                let file = self.file_of_module(declaration, module);
                let checker = &mut *self.checker;
                let file = checker.get_symbol_of_declaration(file);
                if file.is_nil() {
                    return false;
                }
                let export =
                    checker.try_get_member_in_module_exports_and_properties(member.name, file);
                let export = self.resolve_aliased_symbol(export);
                self.checker
                    .get_symbol_if_same_reference(export, symbol)
                    .is_some()
            })
        })
    }

    /// The file of `declaration` when it is the file of `module`.
    fn file_of_module(&mut self, declaration: Node, module: &Module) -> Node {
        let file = get_source_file_of_node(declaration);
        if file.is_nil() || !self.is_source_file_in_package(file, module.package) {
            return Node::NIL;
        }
        let by_version = module.by_version.map(|[new, old]| {
            if self.supported_effect_version() == EffectMajorVersion::V4 {
                new
            } else {
                old
            }
        });
        let checker = &mut *self.checker;
        let symbol = checker.get_symbol_of_declaration(file);
        let mut export = |name: &'static str| {
            if symbol.is_nil() {
                return SymbolId::NIL;
            }
            checker.try_get_member_in_module_exports_and_properties(name, symbol)
        };
        let mut lists = module.exports.iter();
        if !lists.all(|names| names.iter().any(|name| export(name).is_some()))
            || by_version.is_some_and(|name| export(name).is_nil())
        {
            return Node::NIL;
        }
        if let Some((name, kind)) = module.type_of_kind {
            let export = export(name);
            if export.is_nil() {
                return Node::NIL;
            }
            let t = self.checker.get_declared_type_of_symbol_exported(export);
            if !self.is_of_kind(t, kind) {
                return Node::NIL;
            }
        }
        file
    }

    /// `node` refers to something in the file of `module`.
    // Go: typeparser/module_export_reference.go IsNodeReferenceToModule
    pub fn is_in_module(&mut self, node: Node, module: &Module) -> bool {
        let symbol = self.reference_symbol_at_node(node);
        symbol.is_some()
            && symbol
                .declarations()
                .iter()
                .any(|&declaration| self.file_of_module(declaration, module).is_some())
    }

    // Go: typeparser/vitest_api.go IsNodeReferenceToVitestApi
    pub fn is_vitest_api(&mut self, node: Node, member: &ExportMember) -> bool {
        let modules = [&VITEST_RUNNER, &VITEST];
        let name = match node.kind() {
            SyntaxKind::Identifier => node.text(),
            SyntaxKind::PropertyAccessExpression => node.name().text(),
            _ => "",
        };
        modules
            .into_iter()
            .any(|module| self.is_api(node, module, member))
            || name == member.name
                && modules
                    .into_iter()
                    .any(|module| self.is_in_module(node, module))
    }

    // Go: typeparser/module_export_reference.go isSourceFileInPackage
    pub fn is_source_file_in_package(&mut self, file: Node, package: &str) -> bool {
        let json = self.package_json_for_source_file(file);
        json.is_some_and(|json| {
            let name = &json.fields.name;
            name.valid
                && crate::gostd::strings::equal_fold(name.value.as_bytes(), package.as_bytes())
        })
    }

    /// The symbol that the node refers to, not an alias of it.
    // Go: typeparser/module_export_reference.go referenceSymbolAtNode
    pub fn reference_symbol_at_node(&mut self, node: Node) -> SymbolId {
        if node.is_nil() {
            return SymbolId::NIL;
        }
        if let Some(&known) = self.links().reference_symbol.try_get(node) {
            return known;
        }
        let mut symbol = self.get_symbol_at_location(node);
        if symbol.is_nil() && node.kind() == SyntaxKind::PropertyAccessExpression {
            symbol = self.get_symbol_at_location(node.name());
        }
        symbol = self.resolve_aliased_symbol(symbol);
        if node.kind() == SyntaxKind::Identifier && !is_declaration_name(node) {
            symbol = self.resolve_constant_alias_symbol(symbol);
        }
        *self.links().reference_symbol.get(node) = symbol;
        symbol
    }

    /// Follows `const a = b`.
    // Go: typeparser/module_export_reference.go resolveConstantAliasSymbol
    fn resolve_constant_alias_symbol(&mut self, mut symbol: SymbolId) -> SymbolId {
        let mut seen = Vec::new();
        while symbol.is_some() && !seen.contains(&symbol) {
            seen.push(symbol);
            let declaration = symbol.value_declaration();
            let list = declaration.parent();
            if declaration.kind() != SyntaxKind::VariableDeclaration
                || list.kind() != SyntaxKind::VariableDeclarationList
                || !list.flags().intersects(NodeFlags::CONST)
                || declaration.initializer().is_nil()
            {
                break;
            }
            let next = self.get_symbol_at_location(skip_parentheses(declaration.initializer()));
            if next.is_nil() {
                break;
            }
            symbol = self.resolve_aliased_symbol(next);
        }
        symbol
    }
}

/// A member name that a rule asks about (the `memberName` argument of Go
/// `IsNodeReferenceToModuleExport`). Make one per call site with
/// `member!("name")`, or keep them in a static table.
// PERF: the static keeps the id of its name, so a module-export check reads
// one number for its cache key and does not hash the name (effperf3 item 2).
#[derive(Debug)]
pub struct ExportMember {
    pub name: &'static str,
    /// `id()`, or 0 before the first call.
    id: AtomicU32,
}

impl ExportMember {
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            id: AtomicU32::new(0),
        }
    }

    /// The id of the name, the same for every `ExportMember` with that name
    /// in this process. Ids count from 1.
    #[inline]
    pub fn id(&self) -> u32 {
        match self.id.load(Ordering::Relaxed) {
            0 => self.first_id(),
            id => id,
        }
    }

    #[cold]
    #[inline(never)]
    fn first_id(&self) -> u32 {
        static IDS: LazyLock<Mutex<FxHashMap<&'static str, u32>>> = LazyLock::new(Mutex::default);
        let mut ids = IDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = u32::try_from(ids.len() + 1).unwrap_or(u32::MAX);
        let id = *ids.entry(self.name).or_insert(next);
        self.id.store(id, Ordering::Relaxed);
        id
    }
}

/// `&'static ExportMember` of a string literal: `member!("succeed")`.
#[macro_export]
#[doc(hidden)]
macro_rules! effect_export_member {
    ($name:literal) => {{
        static MEMBER: $crate::effect::typeparser::ExportMember =
            $crate::effect::typeparser::ExportMember::new($name);
        &MEMBER
    }};
}
pub use crate::effect_export_member as member;
