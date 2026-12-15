//! Port of Effect-TS/tsgo `internal/fixables/service_not_as_class.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::service_not_as_class::analyze_service_not_as_class;

// Go: fixables/service_not_as_class.go:12 ServiceNotAsClassFix
pub static SERVICE_NOT_AS_CLASS_FIX: Fixable = Fixable {
    error_codes: &[377056],
    fix_ids: &["serviceNotAsClass_fix"],
    fix: Fix::Popped(
        &[SyntaxKind::VariableDeclaration],
        run_service_not_as_class_fix,
    ),
};

// Go: fixables/service_not_as_class.go:20 runServiceNotAsClassFix
fn run_service_not_as_class_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_service_not_as_class(ctx.tp, ctx.source_file, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }

    ctx.action("Convert to class declaration", &mut |tracker| {
        let call_expr = m.call_expr_node;
        if call_expr.kind() != SyntaxKind::CallExpression {
            go_node_as_panic(call_expr, "CallExpression");
        }
        let f = tracker.node_factory();

        let service_map_service = access(f, f.new_identifier(m.service_module), "Service");

        let self_type_ref =
            f.new_type_reference_node(f.new_identifier(m.variable_name), NodeList::NIL);
        let mut type_arg_nodes = vec![self_type_ref];
        let type_arguments = call_expr.type_argument_list();
        if type_arguments.is_some() {
            for ta in type_arguments.nodes().iter() {
                type_arg_nodes.push(f.deep_clone_node(ta));
            }
        }

        let inner_call = f.new_call_expression(
            service_map_service,
            Node::NIL,
            f.new_node_list(&type_arg_nodes),
            NodeList::NIL,
            NodeFlags::NONE,
        );

        let mut cloned_args = NodeList::NIL;
        let arguments = call_expr.argument_list();
        if arguments.is_some() && !arguments.nodes().is_empty() {
            let arg_nodes: Vec<Node> = arguments
                .nodes()
                .iter()
                .map(|arg| f.deep_clone_node(arg))
                .collect();
            cloned_args = f.new_node_list(&arg_nodes);
        }
        let outer_call = f.new_call_expression(
            inner_call,
            Node::NIL,
            NodeList::NIL,
            cloned_args,
            NodeFlags::NONE,
        );

        let expr_with_type_args = f.new_expression_with_type_arguments(outer_call, NodeList::NIL);
        let heritage_clause = f.new_heritage_clause(
            SyntaxKind::ExtendsKeyword,
            f.new_node_list(&[expr_with_type_args]),
        );

        let mut modifiers = ModifierList::NIL;
        if m.modifier_nodes.is_some() && !m.modifier_nodes.nodes().is_empty() {
            let mod_nodes: Vec<Node> = m
                .modifier_nodes
                .nodes()
                .iter()
                .map(|modifier| f.new_modifier(modifier.kind()))
                .collect();
            modifiers = f.new_modifier_list(&mod_nodes);
        }

        let class_decl = f.new_class_declaration(
            modifiers,
            f.new_identifier(m.variable_name),
            NodeList::NIL, // no type parameters
            f.new_node_list(&[heritage_clause]),
            f.new_node_list(&[]), // empty members
        );

        tracker.replace_by_new(m.target_node, class_decl);
    });
}
