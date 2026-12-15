// Go: internal/rules/leaking_requirements.go

use super::deterministic_keys::declaration_mentions;
use super::prelude::*;

/// LeakingRequirements detects services whose methods all require the same
/// other service.
pub static LEAKING_REQUIREMENTS: Rule = Rule {
    name: "leakingRequirements",
    default_severity: Severity::Suggestion,
    codes: &[377041],
    only: None,
    check: Check::Outermost(
        &[SyntaxKind::CallExpression, SyntaxKind::ClassDeclaration],
        |ctx, node| {
            let (at, t) = declared_type(ctx.tp, node);
            if t.is_nil() {
                return false;
            }
            let mut service = ctx.tp.context_tag(t);
            if service.is_none() {
                service = ctx.tp.service_type(t);
            }
            let Some(service) = service else {
                return false;
            };
            let mut leaked: Vec<String> = leaked_requirements(ctx.tp, service.shape, node)
                .into_iter()
                .map(|t| ctx.tp.checker.type_to_string_exported(t))
                .filter(|name| !is_leak_expected(at, name))
                .collect();
            if !leaked.is_empty() {
                crate::gostd::slices::stable_sort_by(&mut leaked, |a, b| a.cmp(b));
                ctx.report_node(at, diag::Methods_of_this_Service_require_0_from_every_caller_The_requirement_becomes_part_of_the_public_service_surface_instead_of_remaining_internal_to_Layer_implementation_Resolve_these_dependencies_at_Layer_creation_and_provide_them_to_each_method_so_the_service_s_type_reflects_its_purpose_not_its_implementation_To_suppress_this_diagnostic_for_specific_dependency_types_that_are_intentionally_passed_through_e_g_HttpServerRequest_add_effect_leakable_service_JSDoc_to_their_interface_declarations_or_to_this_service_by_adding_a_effect_expect_leaking_0_JSDoc_More_info_and_examples_at_https_Colon_Slash_Slasheffect_website_Slashdocs_Slashrequirements_management_Slashlayers_Slash_avoiding_requirement_leakage_effect_leakingRequirements, &[&leaked.join(" | ")]);
            }
            true
        },
    ),
};

/// The type of a node that can declare a service, and where to report it.
fn declared_type(tp: &mut TypeParser<'_>, node: Node) -> (Node, TypeId) {
    if node.kind() == SyntaxKind::ClassDeclaration {
        if node.name().is_nil() || node.heritage_clauses().is_nil() {
            return (Node::NIL, TypeId::NIL);
        }
        return (node.name(), tp.type_of_name(node.name(), node));
    }
    let method = method_of(node.expression());
    if method.kind() == SyntaxKind::Identifier
        && matches!(method.text(), "GenericTag" | "Service")
    {
        return (node, tp.get_type_at_location(node));
    }
    (Node::NIL, TypeId::NIL)
}

/// A comment on the declaration expects this leak.
fn is_leak_expected(at: Node, service: &str) -> bool {
    let sf = get_source_file_of_node(at);
    if sf.is_nil() || service.is_empty() {
        return false;
    }
    let mut node = at;
    while node.is_some() {
        if has_expected_leaking_comment(&source_file_text(sf), node.pos(), service) {
            return true;
        }
        if is_statement(node) {
            return false;
        }
        node = node.parent();
    }
    false
}

fn has_expected_leaking_comment(text: &str, pos: i32, service: &str) -> bool {
    let factory = NodeFactory::default();
    crate::frontend::scanner::get_leading_comment_ranges(&factory, text, pos)
        .into_iter()
        .any(|comment| {
            let comment = text.get(comment.pos() as usize..comment.end() as usize);
            comment.unwrap_or_default().split('\n').any(|line| {
                line.split_once("@effect-expect-leaking")
                    .is_some_and(|(_, names)| names.contains(service))
            })
        })
}

/// The services that each effect in the shape requires, when there are at least
/// two effects.
fn leaked_requirements(tp: &mut TypeParser<'_>, shape: TypeId, at: Node) -> Vec<TypeId> {
    let mut services = Vec::new();
    let mut shared: Vec<usize> = Vec::new();
    let mut effects = 0;
    for property in tp.checker.get_properties_of_type_exported(shape) {
        let t = tp.checker.get_type_of_symbol_at_location(property, at);
        if t.is_nil() {
            continue;
        }
        let mut effect = tp.effect_type(t);
        if effect.is_none()
            && let &[returned] = &*tp.return_types(t)
        {
            effect = tp.effect_type(returned);
        }
        let Some(effect) = effect.filter(|effect| effect.r.is_some()) else {
            continue;
        };
        let required = tp.add_unique_types(&mut services, effect.r, |tp, t| {
            t.flags().intersects(TypeFlags::NEVER) || tp.is_scope_type(t)
        });
        effects += 1;
        if effects == 1 {
            shared = required;
        } else {
            shared.retain(|i| required.contains(i));
            if shared.is_empty() {
                return Vec::new();
            }
        }
    }
    if effects < 2 {
        return Vec::new();
    }
    let shared = shared.into_iter().map(|i| services[i]);
    shared.filter(|&t| !is_leakable(tp.checker, t)).collect()
}

/// The declaration of the service allows that others leak it.
fn is_leakable(c: &mut Checker, t: TypeId) -> bool {
    let mut symbol = t.symbol();
    if symbol.is_some() && symbol.flags().intersects(SymbolFlags::ALIAS) {
        let resolved = c.get_aliased_symbol(symbol);
        if resolved.is_some() {
            symbol = resolved;
        }
    }
    declaration_mentions(symbol, "@effect-leakable-service")
}
