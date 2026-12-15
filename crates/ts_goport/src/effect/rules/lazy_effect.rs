// Go: internal/rules/lazy_effect.go

use super::prelude::*;

/// LazyEffect detects exported functions without parameters that return an
/// Effect, Layer or Stream.
pub static LAZY_EFFECT: Rule = Rule {
    name: "lazyEffect",
    default_severity: Severity::Suggestion,
    codes: &[377091],
    only: None,
    check: Check::File(|ctx| {
        // Go: typeparser/discover.go DetectEffectVersionString
        let packages = ctx.tp.discover_packages();
        let effect = packages.iter().filter(|package| package.name == "effect");
        let mut versions = effect.filter_map(|package| package.version);
        let first = versions.next().unwrap_or_default();
        if !first.starts_with("4.") || versions.any(|version| version != first) {
            return;
        }
        for statement in ctx.source_file.statements() {
            check_export(ctx, statement);
            check_service(ctx, statement);
        }
    }),
};

fn check_export(ctx: &mut RuleContext<'_, '_>, statement: Node) {
    if !has_syntactic_modifier(statement, ModifierFlags::EXPORT) {
        return;
    }
    let mut names = Vec::new();
    match statement.kind() {
        SyntaxKind::FunctionDeclaration if statement.body().is_some() => {
            names.push(statement.name());
        }
        SyntaxKind::VariableStatement => {
            let declarations = statement.declaration_list().declarations().nodes();
            names.extend(declarations.iter().map(|declaration| declaration.name()));
        }
        SyntaxKind::InterfaceDeclaration if statement.name().is_some() => {
            let interface = get_text_of_node(statement.name());
            for member in statement.members() {
                if member.name().is_some()
                    && matches!(
                        member.kind(),
                        SyntaxKind::PropertySignature | SyntaxKind::MethodSignature
                    )
                {
                    let t = ctx.tp.get_type_at_location(member.name());
                    let name = get_text_of_node(member.name());
                    let subject = format!("Interface '{interface}' member '{name}'");
                    report_lazy(ctx, member.name(), t, &subject);
                }
            }
        }
        _ => {}
    }
    for name in names {
        if name.kind() == SyntaxKind::Identifier {
            let t = ctx.tp.get_type_at_location(name);
            let subject = format!("Exported declaration '{}'", get_text_of_node(name));
            report_lazy(ctx, name, t, &subject);
        }
    }
}

fn check_service(ctx: &mut RuleContext<'_, '_>, class: Node) {
    let name = class.name();
    if class.kind() != SyntaxKind::ClassDeclaration
        || name.kind() != SyntaxKind::Identifier
        || ctx.tp.class_parent(class, &CONTEXT_SERVICE).is_none()
    {
        return;
    }
    let t = ctx.tp.type_of_name(name, name);
    let Some(service) = ctx.tp.service_type(t) else {
        return;
    };
    if service.shape.is_nil() {
        return;
    }
    for member in ctx
        .tp
        .checker
        .get_properties_of_type_exported(service.shape)
    {
        let t = ctx.tp.checker.get_type_of_symbol_at_location(member, name);
        let service = get_text_of_node(name);
        let subject = format!("Service '{service}' member '{}'", member.name());
        report_lazy(ctx, name, t, &subject);
    }
}

/// Reports `name` when `t` is a function without parameters that gives an
/// Effect, a Layer or a Stream.
fn report_lazy(ctx: &mut RuleContext<'_, '_>, name: Node, t: TypeId, subject: &str) {
    if t.is_nil() {
        return;
    }
    let tp = &mut *ctx.tp;
    let signatures = tp
        .checker
        .get_signatures_of_type_exported(t, SignatureKind::CALL);
    let &[signature] = &*signatures else {
        return;
    };
    if !signature.type_parameters().is_empty() || !signature.parameters().is_empty() {
        return;
    }
    let returned = tp.checker.get_return_type_of_signature_exported(signature);
    if returned.is_nil() {
        return;
    }
    let lazy = if tp.strict_is_effect_type(returned) {
        "Effect"
    } else if tp.layer_type(returned).is_some() {
        "Layer"
    } else if tp.stream_type(returned).is_some() {
        "Stream"
    } else {
        return;
    };
    ctx.report_node(name, diag::X_0_returns_a_lazy_1_1_is_already_lazy_so_wrapping_it_in_a_zero_argument_function_adds_unnecessary_indirection_effect_lazyEffect, &[subject, lazy]);
}
