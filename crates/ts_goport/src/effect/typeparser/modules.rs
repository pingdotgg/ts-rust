//! Port of the parts of `internal/typeparser` that know the modules of Effect and
//! vitest, for example `module_export_reference.go`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::effect::typeparser::{EffectKind, EffectMajorVersion, LinkKey, Topic, TypeParser};
use crate::prelude::*;
use goport_cell::once::LazyLock;

/// A package with modules that a rule asks about.
#[derive(Clone, Copy)]
enum Package {
    Effect,
    Sql,
    Vitest,
    VitestRunner,
    EffectVitest,
    PlatformNode,
    PlatformBun,
    PlatformBrowser,
}

/// The name of each `Package`.
static PACKAGES: [&str; 8] = [
    "effect",
    "@effect/sql",
    "vitest",
    "@vitest/runner",
    "@effect/vitest",
    "@effect/platform-node",
    "@effect/platform-bun",
    "@effect/platform-browser",
];

/// A module of a package. Its file is known by what it exports.
pub struct Module {
    /// A part of the cache key.
    id: u8,
    package: Package,
    /// The file exports one of the names in each list.
    exports: &'static [&'static [&'static str]],
    /// Another export: its name in version 4, and its name before.
    by_version: Option<[&'static str; 2]>,
    /// An exported type of this kind.
    type_of_kind: Option<(&'static str, EffectKind)>,
}

const fn module(id: u8, package: Package, exports: &'static [&'static [&'static str]]) -> Module {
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
        ..module(id, Package::Effect, &[])
    }
}

pub static EFFECT: Module = typed(1, "Effect", EffectKind::Effect);
pub static LAYER: Module = typed(2, "Layer", EffectKind::Layer);
pub static SCHEMA: Module = typed(3, "Schema", EffectKind::Schema);
pub static CONTEXT: Module = Module {
    by_version: Some(["Service", "Tag"]),
    ..module(4, Package::Effect, &[&["Context"]])
};
pub static DATA: Module = module(
    5,
    Package::Effect,
    &[&["TaggedError"], &["TaggedEnum", "taggedEnum"]],
);
pub static MODEL: Module = module(
    6,
    Package::Effect,
    &[
        &["Class"],
        &["Generated", "GeneratedByDb", "GeneratedByApp"],
        &["FieldOption"],
    ],
);
pub static SQL_MODEL: Module = module(
    7,
    Package::Sql,
    &[&["Class"], &["makeRepository"], &["makeDataLoaders"]],
);
pub static CAUSE: Module = module(
    8,
    Package::Effect,
    &[&["Cause"], &["isCause"], &["fail"], &["die"], &["empty"]],
);
pub static OPTION: Module = module(
    9,
    Package::Effect,
    &[&["Option"], &["some"], &["none"], &["isOption"]],
);
pub static PARSE_RESULT: Module = module(
    10,
    Package::Effect,
    &[&["ParseIssue"], &["decodeSync"], &["encodeSync"]],
);
pub static SCHEMA_PARSER: Module =
    module(11, Package::Effect, &[&["decodeEffect"], &["encodeEffect"]]);
/// Each file of a package.
pub static EFFECT_PACKAGE: Module = module(12, Package::Effect, &[]);
pub static VITEST: Module = module(13, Package::Vitest, &[]);
pub static VITEST_RUNNER: Module = module(14, Package::VitestRunner, &[]);
pub static EFFECT_VITEST: Module = module(15, Package::EffectVitest, &[]);
pub static FUNCTION: Module = module(
    16,
    Package::Effect,
    &[&["identity"], &["dual"], &["pipe"], &["flow"]],
);
pub static METRIC: Module = module(
    17,
    Package::Effect,
    &[
        &["Metric"],
        &["update"],
        &["counter"],
        &["gauge"],
        &["withConstantInput"],
    ],
);
pub static DURATION: Module = module(
    18,
    Package::Effect,
    &[&["Duration"], &["zero"], &["millis"], &["isDuration"]],
);
/// Only in version 4.
pub static RESULT: Module = module(
    19,
    Package::Effect,
    &[
        &["Result"],
        &["isResult"],
        &["isSuccess"],
        &["isFailure"],
        &["match"],
    ],
);
/// Only before version 4.
pub static EITHER: Module = module(
    20,
    Package::Effect,
    &[&["Either"], &["right"], &["left"], &["isEither"]],
);
pub static EXIT: Module = module(
    21,
    Package::Effect,
    &[
        &["Exit"],
        &["isExit"],
        &["isFailure"],
        &["isSuccess"],
        &["failCause"],
    ],
);
pub static PREDICATE: Module = module(
    22,
    Package::Effect,
    &[
        &["Predicate"],
        &["Refinement"],
        &["hasProperty"],
        &["isTagged"],
    ],
);
static PLATFORM_NODE: Module = module(23, Package::PlatformNode, &[]);
static PLATFORM_BUN: Module = module(24, Package::PlatformBun, &[]);
static PLATFORM_BROWSER: Module = module(25, Package::PlatformBrowser, &[]);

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
    is_function_api: FUNCTION,
    is_metric_api: METRIC,
    is_duration_api: DURATION,
    is_result_api: RESULT,
    is_either_api: EITHER,
    is_exit_api: EXIT,
    is_predicate_api: PREDICATE,
}

impl TypeParser<'_> {
    /// `node` refers to the export `member` of `module`, by any name.
    // Go: typeparser/module_export_reference.go IsNodeReferenceToModuleExport
    pub fn is_api(&mut self, node: Node, module: &Module, member: &ExportMember) -> bool {
        let symbol = self.symbol_in_package(node, module.package);
        if symbol.is_nil() {
            return false;
        }
        let export = (member.id() << 8) | u32::from(module.id);
        let key = LinkKey::new(Topic::Export, symbol, export);
        let is_api = self.kept(key, &mut |tp| {
            let is_export = symbol.declarations().iter().any(|&declaration| {
                let file = tp.file_of_module(declaration, module);
                let checker = &mut *tp.checker;
                let file = checker.get_symbol_of_declaration(file);
                if file.is_nil() {
                    return false;
                }
                let export =
                    checker.try_get_member_in_module_exports_and_properties(member.name, file);
                let export = tp.resolve_aliased_symbol(export);
                tp.checker
                    .get_symbol_if_same_reference(export, symbol)
                    .is_some()
            });
            is_export.into()
        });
        is_api != 0
    }

    /// The symbol that `node` refers to, when `package` declares it.
    // PERF: nearly no symbol is of these packages. So the table has one entry
    // for a symbol, and not one for each export that a rule asks for.
    fn symbol_in_package(&mut self, node: Node, package: Package) -> SymbolId {
        let symbol = self.reference_symbol_at_node(node);
        if symbol.is_nil() {
            return symbol;
        }
        // A bit for each package.
        let packages = self.kept(LinkKey::new(Topic::Packages, symbol, 0), &mut |tp| {
            let mut packages = 0;
            for &declaration in symbol.declarations().iter() {
                let file = get_source_file_of_node(declaration);
                for (i, name) in PACKAGES.iter().enumerate() {
                    if file.is_some() && tp.is_source_file_in_package(file, name) {
                        packages |= 1 << i;
                    }
                }
            }
            packages
        });
        if packages & (1 << package as u32) == 0 {
            return SymbolId::NIL;
        }
        symbol
    }

    /// The file of `declaration` when it is the file of `module`.
    fn file_of_module(&mut self, declaration: Node, module: &Module) -> Node {
        let file = get_source_file_of_node(declaration);
        let package = PACKAGES[module.package as usize];
        if file.is_nil() || !self.is_source_file_in_package(file, package) {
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
        let symbol = self.symbol_in_package(node, module.package);
        self.is_declared_in(symbol, module)
    }

    fn is_declared_in(&mut self, symbol: SymbolId, module: &Module) -> bool {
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

    /// `node` is an export of the platform package for Node, Bun or browsers, such
    /// as `NodeRuntime.runMain`.
    // Go: typeparser/platform_runtime_api.go IsNodeReferenceToPlatformRuntimeApi
    pub fn is_platform_api(&mut self, node: Node, member: &ExportMember) -> bool {
        [&PLATFORM_NODE, &PLATFORM_BUN, &PLATFORM_BROWSER]
            .into_iter()
            .any(|module| self.is_api(node, module, member))
    }

    /// As `is_function_api`, but not for a constant that holds the function.
    // Go: typeparser/function_module.go IsNodeDirectReferenceToEffectFunctionModuleApi
    pub fn is_direct_function_api(&mut self, node: Node, member: &ExportMember) -> bool {
        let symbol = self.get_symbol_at_location(node);
        let symbol = self.resolve_aliased_symbol(symbol);
        self.is_declared_in(symbol, &FUNCTION) && self.is_function_api(node, member)
    }

    // Go: typeparser/module_export_reference.go isSourceFileInPackage
    pub fn is_source_file_in_package(&mut self, file: Node, package: &str) -> bool {
        let name = self.package_name_of(file);
        crate::gostd::strings::equal_fold(name.as_bytes(), package.as_bytes())
    }

    /// The symbol that the node refers to, not an alias of it.
    // Go: typeparser/module_export_reference.go referenceSymbolAtNode
    pub fn reference_symbol_at_node(&mut self, node: Node) -> SymbolId {
        if node.is_nil() {
            return SymbolId::NIL;
        }
        if let Some(known) = self.links().reference_symbol.try_get(node) {
            return known;
        }
        let symbol = self.get_symbol_at_location(node);
        let symbol = self.reference_symbol_from(node, symbol);
        self.links().reference_symbol.set(node, symbol);
        symbol
    }

    /// `reference_symbol_at_node` for a node with this symbol.
    // Go: typeparser/module_export_reference.go referenceSymbolFrom
    pub(super) fn reference_symbol_from(&mut self, node: Node, mut symbol: SymbolId) -> SymbolId {
        if symbol.is_nil() && node.kind() == SyntaxKind::PropertyAccessExpression {
            symbol = self.get_symbol_at_location(node.name());
        }
        symbol = self.resolve_aliased_symbol(symbol);
        if node.kind() == SyntaxKind::Identifier && !is_declaration_name(node) {
            symbol = self.resolve_constant_alias_symbol(symbol);
        }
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
