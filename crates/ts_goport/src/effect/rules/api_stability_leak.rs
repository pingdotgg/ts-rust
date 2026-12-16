//! Port of Effect-TS/tsgo `internal/rules/api_stability_leak.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): `apiStabilityLeak`, an opt-in rule in
//! the `maintainers` group.
//!
//! PORT: Go's walker holds `ctx`; here the walker holds only its own state and
//! its methods take `ctx`, because the session and the rule context both use
//! the type parser.

use super::prelude::*;
use super::stability_api_usage::{api_module_name, resolve_stability_alias};

/// Reports an export with a surface that has something less stable than the
/// export says it is itself.
pub static API_STABILITY_LEAK: Rule = Rule {
    name: "apiStabilityLeak",
    default_severity: Severity::Off,
    codes: &[377137, 377138],
    only: None,
    check: Check::File(check_api_stability_leaks),
};

// Go: rules/api_stability_leak.go checkApiStabilityLeaks
/// Each export has its own session, with its type and signatures.
fn check_api_stability_leaks(ctx: &mut RuleContext<'_, '_>) {
    // Fast mode comes here only when a directive turns the rule on
    // (`rulerunner::depends_on_split`). It checks the program again.
    ctx.tp.checker.reach_limit();
    if ctx.tp.checker.has_frames() {
        return;
    }
    let module = ctx.tp.checker.get_symbol_of_declaration(ctx.source_file);
    if module.is_nil() {
        return;
    }
    for export in sorted_exports(ctx.tp.checker, module) {
        if is_internal(ctx.tp.checker, module, export, &mut Vec::new()) {
            continue;
        }
        let declared = ctx.tp.declared_api_stability_of_symbol(export).level;
        let ceiling = forwarded_level(ctx, export).unwrap_or(declared);
        if ceiling == ApiStabilityLevel::Experimental {
            continue;
        }
        let target = resolve_stability_alias(ctx.tp.checker, export);
        let location = export_location(ctx, export);
        if target.is_some() && location.is_some() {
            let mut walker = Walker {
                session: ApiStabilitySession::default(),
                ceiling,
                export,
                target,
                location,
                modules: Vec::new(),
                reported: Vec::new(),
            };
            walker.inspect(ctx, target);
        }
    }
}

// Go: rules/api_stability_leak.go sortedApiStabilityExports
fn sorted_exports(c: &mut Checker, module: SymbolId) -> Vec<SymbolId> {
    let mut exports = c.get_exports_of_module_exported(module);
    crate::gostd::slices::stable_sort_by(&mut exports, |left, right| {
        crate::scanner_util::compare_go_strings(&left.name(), &right.name())
    });
    exports
}

/// Go `apiStabilityWalker`: the state for one export.
struct Walker {
    session: ApiStabilitySession,
    ceiling: ApiStabilityLevel,
    export: SymbolId,
    target: SymbolId,
    location: Node,
    modules: Vec<SymbolId>,
    reported: Vec<ApiStabilityDependency>,
}

impl Walker {
    // Go: rules/api_stability_leak.go apiStabilityWalker.inspectSymbol, inspectModule
    /// What a symbol exposes. A module exposes all that it exports.
    fn inspect(&mut self, ctx: &mut RuleContext<'_, '_>, symbol: SymbolId) {
        if symbol.is_nil() {
            return;
        }
        if !symbol.flags().intersects(SymbolFlags::MODULE) {
            let key = LinkKey::new(Topic::Symbol, symbol, 0);
            for dependency in self.session.used_by(ctx.tp, key).dependencies {
                self.report(ctx, dependency);
            }
            return;
        }
        if self.modules.contains(&symbol) {
            return;
        }
        self.modules.push(symbol);
        for member in sorted_exports(ctx.tp.checker, symbol) {
            if !is_internal(ctx.tp.checker, symbol, member, &mut Vec::new()) {
                let declared = ctx.tp.declared_api_stability_of_symbol(member);
                self.report(ctx, declared);
                let resolved = resolve_stability_alias(ctx.tp.checker, member);
                self.inspect(ctx, resolved);
            }
        }
    }

    // Go: rules/api_stability_leak.go apiStabilityWalker.report
    fn report(&mut self, ctx: &mut RuleContext<'_, '_>, dependency: ApiStabilityDependency) {
        if dependency.level <= self.ceiling
            || self.is_export(ctx.tp.checker, dependency)
            || self.reported.contains(&dependency)
        {
            return;
        }
        self.reported.push(dependency);
        let level = if dependency.level == ApiStabilityLevel::Experimental {
            "experimental"
        } else {
            "unstable"
        };
        let name = api_stability_dependency_name(ctx.tp.checker, &dependency);
        let related = ctx.related(
            dependency.declaration,
            diag::X_0_is_declared_1_here_effect_apiStabilityLeak,
            &[name, level],
        );
        let mut export = self.export.name().as_str();
        let module = api_module_name(ctx.tp, ctx.source_file);
        if !module.is_empty() {
            export = ctx.tp.concat(&[module, "#", export]);
        }
        ctx.report_related(
            ctx.get_error_range(self.location),
            diag::X_0_exposes_1_an_2_API_effect_apiStabilityLeak,
            &[export, name, level],
            vec![related],
        );
    }

    // Go: rules/api_stability_leak.go apiStabilityWalker.sameAsExport
    fn is_export(&self, c: &mut Checker, dependency: ApiStabilityDependency) -> bool {
        dependency.symbol.is_some()
            && [self.export, self.target].into_iter().any(|symbol| {
                c.get_symbol_if_same_reference(dependency.symbol, symbol)
                    .is_some()
            })
    }
}

// Go: rules/api_stability_leak.go apiStabilityExportLocation, apiStabilityReexportLocation
/// Where to report an export: at its name in this file, or at the `export *`
/// that it comes from.
fn export_location(ctx: &mut RuleContext<'_, '_>, export: SymbolId) -> Node {
    for declaration in export.declarations() {
        if get_source_file_of_node(declaration) == ctx.source_file {
            let name = get_name_of_declaration(declaration);
            return if name.is_some() { name } else { declaration };
        }
    }
    let mut first = Node::NIL;
    for statement in ctx.source_file.statements() {
        if is_star_export(statement) && statement.module_specifier().is_some() {
            if first.is_nil() {
                first = statement;
            }
            if forwards(ctx.tp.checker, statement, export) {
                return statement;
            }
        }
    }
    first
}

// Go: rules/api_stability_leak.go apiStabilityForwardingStability
/// The least stable tag of the export statements that forward an export.
fn forwarded_level(ctx: &mut RuleContext<'_, '_>, export: SymbolId) -> Option<ApiStabilityLevel> {
    let mut forwarded = None;
    for statement in ctx.source_file.statements() {
        if statement.kind() == SyntaxKind::ExportDeclaration {
            let level = stability_of_declaration_tag(statement);
            if level.is_some() && forwards(ctx.tp.checker, statement, export) {
                forwarded = forwarded.max(level);
            }
        }
    }
    forwarded
}

fn is_star_export(statement: Node) -> bool {
    statement.kind() == SyntaxKind::ExportDeclaration && statement.export_clause().is_nil()
}

// Go: rules/api_stability_leak.go apiStabilityExportDeclarationForwards
/// Does an export statement export this symbol?
fn forwards(c: &mut Checker, statement: Node, export: SymbolId) -> bool {
    let clause = statement.export_clause();
    match clause.kind() {
        SyntaxKind::NamespaceExport => clause.name().text() == export.name().as_str(),
        SyntaxKind::NamedExports => {
            let mut elements = clause.elements().iter();
            elements.any(|element| element.name().text() == export.name().as_str())
        }
        _ if clause.is_some() => false,
        _ => {
            let module = symbol_of_entity(c, statement.module_specifier());
            is_export_of(c, module, export)
        }
    }
}

/// Does `module` export `symbol` with its own name?
fn is_export_of(c: &mut Checker, module: SymbolId, symbol: SymbolId) -> bool {
    if module.is_nil() {
        return false;
    }
    let exported = c.try_get_member_in_module_exports_and_properties(&symbol.name(), module);
    exported.is_some() && c.get_symbol_if_same_reference(exported, symbol).is_some()
}

/// The module or namespace that a module specifier or a name stands for.
fn symbol_of_entity(c: &mut Checker, entity: Node) -> SymbolId {
    if entity.is_nil() {
        return SymbolId::NIL;
    }
    let symbol = c.get_symbol_at_location_exported(entity);
    if symbol.flags().intersects(SymbolFlags::ALIAS) {
        return c.get_aliased_symbol(symbol);
    }
    symbol
}

/// The export statements of a module are in these nodes: the source file or the
/// block of a `declare module`.
fn module_bodies(module: SymbolId) -> Vec<Node> {
    let mut bodies = Vec::new();
    for declaration in module.declarations() {
        let mut body = declaration;
        while body.kind() == SyntaxKind::ModuleDeclaration {
            body = body.body();
        }
        if matches!(
            body.kind(),
            SyntaxKind::SourceFile | SyntaxKind::ModuleBlock
        ) {
            bodies.push(body);
        }
    }
    bodies
}

type InternalPath = Vec<(SymbolId, SymbolId)>;

// Go: rules/api_stability_leak.go apiStabilitySymbolIsInternal, apiStabilitySymbolIsInternalBody
/// Has each way in which `module` exports `symbol` an `@internal` tag? `path`
/// has the modules and symbols that are looked at now.
fn is_internal(
    c: &mut Checker,
    module: SymbolId,
    symbol: SymbolId,
    path: &mut InternalPath,
) -> bool {
    if module.is_nil() || symbol.is_nil() {
        return false;
    }
    if path.contains(&(module, symbol)) {
        return true;
    }
    path.push((module, symbol));
    let is_internal = is_internal_in(c, module, symbol, path);
    path.pop();
    is_internal
}

fn is_internal_in(
    c: &mut Checker,
    module: SymbolId,
    symbol: SymbolId,
    path: &mut InternalPath,
) -> bool {
    let is_in_module = |declaration: Node| {
        let file = get_source_file_of_node(declaration);
        module
            .declarations()
            .iter()
            .any(|&module| is_module_node(module) && get_source_file_of_node(module) == file)
    };
    let mut found = false;
    for declaration in symbol.declarations() {
        if is_in_module(declaration) {
            found = true;
            if !is_internal_declaration(c, module, symbol, declaration, path) {
                return false;
            }
        }
    }
    if found && is_export_of(c, module, symbol) {
        return true;
    }
    for body in module_bodies(module) {
        for statement in body.statements() {
            if is_star_export(statement) && forwards(c, statement, symbol) {
                found = true;
                if !internal_tag_of_declaration(statement) {
                    let from = module_of_entity(c, statement.module_specifier());
                    if !is_internal(c, from, symbol, path) {
                        return false;
                    }
                }
            }
        }
    }
    found
}

fn is_module_node(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::ModuleDeclaration | SyntaxKind::SourceFile
    )
}

// Go: rules/api_stability_leak.go apiStabilityModuleOfEntity
/// As `symbol_of_entity`, but nil when it is not a module.
fn module_of_entity(c: &mut Checker, entity: Node) -> SymbolId {
    let module = symbol_of_entity(c, entity);
    if module.declarations().iter().copied().any(is_module_node) {
        return module;
    }
    SymbolId::NIL
}

// Go: rules/api_stability_leak.go apiStabilityDeclarationPathIsInternal, apiStabilityImportTargetIsInternal, apiStabilityAliasedTargetIsInternal
/// Has `declaration`, or what it is an alias of, an `@internal` tag?
fn is_internal_declaration(
    c: &mut Checker,
    module: SymbolId,
    symbol: SymbolId,
    declaration: Node,
    path: &mut InternalPath,
) -> bool {
    if internal_tag_of_declaration(declaration) {
        return true;
    }
    let mut statement = declaration.parent();
    if statement.kind() != SyntaxKind::ExportDeclaration {
        statement = statement.parent();
    }
    let is_forwarded = statement.kind() == SyntaxKind::ExportDeclaration;
    if is_forwarded && internal_tag_of_declaration(statement) {
        return true;
    }
    let from = match declaration.kind() {
        SyntaxKind::ExportSpecifier if statement.module_specifier().is_some() && is_forwarded => {
            module_of_entity(c, statement.module_specifier())
        }
        SyntaxKind::ExportSpecifier | SyntaxKind::ExportAssignment => module,
        SyntaxKind::ImportSpecifier | SyntaxKind::ImportClause => {
            let mut node = declaration;
            while !matches!(
                node.kind(),
                SyntaxKind::ImportDeclaration
                    | SyntaxKind::SourceFile
                    | SyntaxKind::ModuleBlock
                    | SyntaxKind::Unknown
            ) {
                node = node.parent();
            }
            if node.kind() != SyntaxKind::ImportDeclaration {
                return false;
            }
            module_of_entity(c, node.module_specifier())
        }
        SyntaxKind::ImportEqualsDeclaration => {
            return is_internal_import_equals(c, symbol, declaration.module_reference(), path);
        }
        _ => return false,
    };
    let target = api_stability_immediate_aliased_symbol(c, symbol);
    target != symbol && is_internal(c, from, target, path)
}

// Go: rules/api_stability_leak.go apiStabilityImportEqualsTargetIsInternal, apiStabilityDeclarationModules
fn is_internal_import_equals(
    c: &mut Checker,
    symbol: SymbolId,
    reference: Node,
    path: &mut InternalPath,
) -> bool {
    if !symbol.flags().intersects(SymbolFlags::ALIAS) {
        return false;
    }
    let mut target = api_stability_immediate_aliased_symbol(c, symbol);
    if target.is_nil() && reference.kind() == SyntaxKind::QualifiedName {
        let namespace = module_of_entity(c, reference.left());
        if namespace.is_some() {
            let name = reference.right().text();
            target = c.try_get_member_in_module_exports_and_properties(name, namespace);
        }
    }
    if target.is_nil() && reference.kind() == SyntaxKind::ExternalModuleReference {
        target = module_of_entity(c, reference.expression());
    }
    if target == symbol {
        return false;
    }
    let mut modules = Vec::new();
    for declaration in target.declarations() {
        let mut node = declaration;
        while node.is_some() && !is_module_node(node) {
            node = node.parent();
        }
        let module = c.get_symbol_of_declaration(node);
        if module.is_some() && !modules.contains(&module) {
            modules.push(module);
        }
    }
    !modules.is_empty()
        && modules
            .into_iter()
            .all(|module| is_internal(c, module, target, path))
}
