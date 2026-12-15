// Go: internal/rules/service_not_as_class.go

use super::prelude::*;

pub static SERVICE_NOT_AS_CLASS: Rule = Rule {
    name: "serviceNotAsClass",
    default_severity: Severity::Off,
    codes: &[377056],
    only: Some(EffectMajorVersion::V4),
    check: Check::Popped(&[SyntaxKind::VariableDeclaration], |ctx, variable| {
        if !is_service_value(ctx.tp, variable) {
            return;
        }
        let call = variable.initializer();
        let text =
            |node: Node| get_source_text_of_node_from_source_file(ctx.source_file, node, false);
        let all = |nodes: NodeSlice| nodes.into_iter().map(text).collect::<Vec<_>>().join(", ");
        let (name, types) = (text(variable.name()), all(call.type_arguments()));
        let mut arguments = all(call.arguments());
        if !arguments.is_empty() {
            arguments = format!("({arguments})");
        }
        let class =
            format!("class {name} extends Context.Service<{name}, {types}>(){arguments} {{}}");
        ctx.report_node(call, diag::Context_Service_is_assigned_to_a_variable_here_but_this_API_is_intended_for_a_class_declaration_shape_such_as_0_effect_serviceNotAsClass, &[&class]);
    }),
};

/// `const Name = Context.Service<Shape>(..)`
pub fn is_service_value(tp: &mut TypeParser<'_>, variable: Node) -> bool {
    let call = variable.initializer();
    let list = variable.parent();
    call.kind() == SyntaxKind::CallExpression
        && !call.type_arguments().is_empty()
        && list.kind() == SyntaxKind::VariableDeclarationList
        && list.flags().intersects(NodeFlags::CONST)
        && tp.is_context_api(call.expression(), member!("Service"))
}
