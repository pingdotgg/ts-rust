// Go: internal/fixables/service_not_as_class.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::service_not_as_class::is_service_value;

pub static SERVICE_NOT_AS_CLASS_FIX: Fixable = Fixable {
    error_codes: &[377056],
    fix_ids: &["serviceNotAsClass_fix"],
    fix: Fix::Popped(&[SyntaxKind::VariableDeclaration], |ctx, variable| {
        if !is_service_value(ctx.tp, variable) || !ctx.touches(variable.initializer()) {
            return;
        }
        let sf = ctx.source_file;
        ctx.action("Convert to class declaration", &mut |tracker| {
            let f = tracker.node_factory();
            let call = variable.initializer();
            let name = get_source_text_of_node_from_source_file(sf, variable.name(), false);
            let itself = f.new_type_reference_node(f.new_identifier(&name), NodeList::NIL);
            let mut types = vec![itself];
            types.extend(copies(f, call.type_arguments()));
            let mut arguments = NodeList::NIL;
            if !call.arguments().is_empty() {
                arguments = f.new_node_list(&copies(f, call.arguments()));
            }
            let (nil, none) = (Node::NIL, NodeFlags::NONE);
            let types = f.new_node_list(&types);
            let service = access(f, f.new_identifier("Context"), "Service");
            let service = f.new_call_expression(service, nil, types, NodeList::NIL, none);
            let service = f.new_call_expression(service, nil, NodeList::NIL, arguments, none);
            let service = f.new_expression_with_type_arguments(service, NodeList::NIL);
            let parents = f.new_node_list(&[service]);
            let extends = f.new_heritage_clause(SyntaxKind::ExtendsKeyword, parents);
            let list = variable.parent();
            let statement = list.parent();
            let is_statement = statement.kind() == SyntaxKind::VariableStatement;
            let old = if is_statement { statement } else { list };
            let class = f.new_class_declaration(
                modifiers(f, old.modifiers(), &[]),
                f.new_identifier(&name),
                NodeList::NIL,
                f.new_node_list(&[extends]),
                f.new_node_list(&[]),
            );
            tracker.replace_by_new(old, class);
        });
    }),
};
