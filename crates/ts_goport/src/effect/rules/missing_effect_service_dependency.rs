// Go: internal/rules/missing_effect_service_dependency.go

use super::prelude::*;

/// MissingEffectServiceDependency checks that Effect.Service dependencies
/// satisfy all required services.
pub static MISSING_EFFECT_SERVICE_DEPENDENCY: Rule = Rule {
    name: "missingEffectServiceDependency",
    default_severity: Severity::Off,
    codes: &[377039, 377040],
    only: Some(EffectMajorVersion::V3),
    check: Check::Outermost(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let missing = missing_services(ctx.tp, class);
        match &*missing {
            [] => return false,
            [name] => ctx.report_node(class.name(), diag::Service_0_is_required_but_not_provided_by_dependencies_effect_missingEffectServiceDependency, &[name]),
            names => {
                let names = format!("'{}'", names.join("', '"));
                ctx.report_node(class.name(), diag::Services_0_are_required_but_not_provided_by_dependencies_effect_missingEffectServiceDependency, &[&names]);
            }
        }
        true
    }),
};

fn missing_services(tp: &mut TypeParser<'_>, class: Node) -> Vec<String> {
    if class.name().is_nil() {
        return Vec::new();
    }
    let Some(service) = tp.class_parent(class, &EFFECT_SERVICE) else {
        return Vec::new();
    };
    let class_type = tp.type_of_name(class.name(), class);
    let mut layer = tp.type_of_property(class_type, "DefaultWithoutDependencies", class);
    if layer.is_nil() {
        layer = tp.type_of_property(class_type, "Default", class);
    }
    let Some(layer) = tp.layer_type(layer) else {
        return Vec::new();
    };
    let is_never = |_: &mut TypeParser<'_>, t: TypeId| t.flags().intersects(TypeFlags::NEVER);
    let mut services = Vec::new();
    let required = tp.add_unique_types(&mut services, layer.r_in, is_never);
    let mut provided = Vec::new();
    if !required.is_empty() && service.options.is_some() {
        let options = tp.get_type_at_location(service.options);
        let dependencies = tp.type_of_property(options, "dependencies", service.options);
        if dependencies.is_some() {
            let dependency = tp.checker.get_number_index_type(dependencies);
            for t in tp.unroll_union_members(dependency) {
                if let Some(layer) = tp.layer_type(t) {
                    provided.extend(tp.add_unique_types(&mut services, layer.r_out, is_never));
                }
            }
        }
    }
    required
        .iter()
        .filter(|i| !provided.contains(i))
        .map(|&i| tp.checker.type_to_string_exported(services[i]))
        .collect()
}
