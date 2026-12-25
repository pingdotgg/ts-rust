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
    /// Its place in `MODULES`, from 1. A part of the cache key.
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

/// The modules in the order of their ids, from 1.
static MODULES: [&Module; 25] = [
    &EFFECT,
    &LAYER,
    &SCHEMA,
    &CONTEXT,
    &DATA,
    &MODEL,
    &SQL_MODEL,
    &CAUSE,
    &OPTION,
    &PARSE_RESULT,
    &SCHEMA_PARSER,
    &EFFECT_PACKAGE,
    &VITEST,
    &VITEST_RUNNER,
    &EFFECT_VITEST,
    &FUNCTION,
    &METRIC,
    &DURATION,
    &RESULT,
    &EITHER,
    &EXIT,
    &PREDICATE,
    &PLATFORM_NODE,
    &PLATFORM_BUN,
    &PLATFORM_BROWSER,
];

impl Module {
    /// Its bit in a set of modules.
    fn bit(&self) -> u32 {
        1 << self.id
    }
}

/// A symbol with a declaration in the file of a module.
#[derive(Default)]
pub(super) struct SymbolOfModules {
    symbol: SymbolId,
    /// The modules that have it in their file: `Module::bit`.
    modules: u32,
    /// All its declarations are in one file. Then each module that has it there gives
    /// the same answers.
    is_in_one_file: bool,
    /// Two bits for each `ExportMember::id`: a rule has asked if the symbol is this
    /// export, and it is.
    // PERF: about 90 rules ask for the function of each step.
    exports: Vec<[u32; 2]>,
}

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
        let place = self.place_of_symbol(node);
        let known = &self.links().symbols_of_modules[place];
        if known.modules & module.bit() == 0 {
            return false;
        }
        let (at, bit) = (member.id() as usize / 32, 1 << (member.id() % 32));
        if known.is_in_one_file
            && let Some([asked, exports]) = known.exports.get(at)
            && asked & bit != 0
        {
            return exports & bit != 0;
        }
        let symbol = known.symbol;
        let export = (member.id() << 8) | u32::from(module.id);
        let key = LinkKey::new(Topic::Export, symbol, export);
        let is_api = self.kept(key, &mut |tp| {
            let is_export = symbol.declarations().iter().any(|&declaration| {
                let file = get_source_file_of_node(declaration);
                if tp.modules_of_file(file) & module.bit() == 0 {
                    return false;
                }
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
        let exports = &mut self.links().symbols_of_modules[place].exports;
        if exports.len() <= at {
            exports.resize(at + 1, [0; 2]);
        }
        exports[at][0] |= bit;
        exports[at][1] |= if is_api != 0 { bit } else { 0 };
        is_api != 0
    }

    /// `node` refers to something in the file of `module`.
    // Go: typeparser/module_export_reference.go IsNodeReferenceToModule
    pub fn is_in_module(&mut self, node: Node, module: &Module) -> bool {
        let place = self.place_of_symbol(node);
        self.links().symbols_of_modules[place].modules & module.bit() != 0
    }

    /// `node` refers to something in the file of one of the modules. When not,
    /// `is_api` and `is_in_module` are false for each module.
    pub fn is_of_packages(&mut self, node: Node) -> bool {
        self.place_of_symbol(node) != 0
    }

    /// The place in `symbols_of_modules` of the symbol that `node` refers to. 0 when
    /// no module has it in its file.
    // PERF: nearly no symbol has a module, and each rule asks if `node` is one of its
    // functions. So the answer is kept for the node.
    fn place_of_symbol(&mut self, node: Node) -> usize {
        if let Some(known) = self.links().symbol_of_modules.try_get(node) {
            return known as usize;
        }
        if node.is_nil() {
            return 0;
        }
        let symbol = self.reference_symbol_at_node(node);
        let mut place = 0;
        if symbol.is_some() {
            place = self.kept(LinkKey::new(Topic::Modules, symbol, 0), &mut |tp| {
                let modules = tp.modules_of(symbol);
                if modules == 0 {
                    return 0;
                }
                let declarations = symbol.declarations();
                let mut files = declarations
                    .iter()
                    .map(|&node| get_source_file_of_node(node));
                let first = files.next();
                let known = SymbolOfModules {
                    symbol,
                    modules,
                    is_in_one_file: files.all(|file| Some(file) == first),
                    exports: Vec::new(),
                };
                let symbols = &mut tp.links().symbols_of_modules;
                symbols.push(known);
                symbols.len() as u32 - 1
            });
        }
        self.links().symbol_of_modules.set(node, place);
        place as usize
    }

    /// The modules that have a declaration of `symbol` in their file.
    fn modules_of(&mut self, symbol: SymbolId) -> u32 {
        let declarations = symbol.declarations().into_iter();
        declarations.fold(0, |modules, declaration| {
            let file = get_source_file_of_node(declaration);
            modules | self.modules_of_file(file)
        })
    }

    /// The modules that `file` is the file of.
    fn modules_of_file(&mut self, file: Node) -> u32 {
        if file.is_nil() {
            return 0;
        }
        self.kept(LinkKey::new(Topic::ModulesOfFile, file, 0), &mut |tp| {
            let package = tp.package_name_of(file);
            let modules = MODULES.iter().filter(|module| {
                is_package_name(package, PACKAGES[module.package as usize])
                    && tp.is_file_of_module(file, module)
            });
            modules.fold(0, |modules, module| modules | module.bit())
        })
    }

    /// A file of the package of `module` is the file of `module`.
    fn is_file_of_module(&mut self, file: Node, module: &Module) -> bool {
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
            return false;
        }
        let Some((name, kind)) = module.type_of_kind else {
            return true;
        };
        let export = export(name);
        if export.is_nil() {
            return false;
        }
        let t = self.checker.get_declared_type_of_symbol_exported(export);
        self.is_of_kind(t, kind)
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
        symbol.is_some()
            && self.modules_of(symbol) & FUNCTION.bit() != 0
            && self.is_function_api(node, member)
    }

    // Go: typeparser/module_export_reference.go isSourceFileInPackage
    pub fn is_source_file_in_package(&mut self, file: Node, package: &str) -> bool {
        is_package_name(self.package_name_of(file), package)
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
        let symbol = self.aliased_symbol_at(node);
        let symbol = self.reference_symbol_from(node, symbol);
        self.links().reference_symbol.set(node, symbol);
        symbol
    }

    /// `resolve_aliased_symbol(get_symbol_at_location(node))`.
    pub fn aliased_symbol_at(&mut self, node: Node) -> SymbolId {
        if node.is_nil() {
            return SymbolId::NIL;
        }
        if let Some(known) = self.links().aliased_symbol.try_get(node) {
            return known;
        }
        let symbol = self.get_symbol_at_location(node);
        let symbol = self.resolve_aliased_symbol(symbol);
        self.links().aliased_symbol.set(node, symbol);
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

fn is_package_name(name: &str, package: &str) -> bool {
    crate::gostd::strings::equal_fold(name.as_bytes(), package.as_bytes())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_module_has_its_place() {
        for (i, module) in MODULES.iter().enumerate() {
            assert_eq!(usize::from(module.id), i + 1);
        }
    }
}
