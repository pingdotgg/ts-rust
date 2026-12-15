//! Port of Effect-TS/tsgo `internal/refactors/make_schema_opaque.go` and
//! `make_schema_opaque_with_ns.go`.

use crate::effect::ls::prelude::*;

/// Gives the types of the schema `X` names of their own: `X`, `XEncoded` and
/// `XContext`.
pub static MAKE_SCHEMA_OPAQUE: Refactor = Refactor {
    kind: "makeSchemaOpaque",
    run: |ctx| make_opaque(ctx, "Make Schema opaque", false),
};

/// The names are `X`, `X.Encoded` and `X.Context`.
pub static MAKE_SCHEMA_OPAQUE_WITH_NS: Refactor = Refactor {
    kind: "makeSchemaOpaqueWithNs",
    run: |ctx| make_opaque(ctx, "Make Schema opaque with namespace", true),
};

fn make_opaque(ctx: &mut ActionContext<'_, '_>, description: &str, with_namespace: bool) {
    let Some((variable, types)) = find_schema_variable_declaration(ctx) else {
        return;
    };
    let is_v4 = ctx.tp.supported_effect_version() == EffectMajorVersion::V4;
    let (module, members): (_, &[&str]) = if is_v4 {
        (
            "Codec",
            &["Encoded", "DecodingServices", "EncodingServices"],
        )
    } else {
        ("Schema", &["Encoded", "Context"])
    };
    let is_object = |t: TypeId| t.flags().intersects(TypeFlags::OBJECT);
    let sf = ctx.source_file;
    ctx.action(description, &mut |tracker| {
        let old = variable.name();
        let name = old.text();
        let new_name = format!("{name}_");
        tracker.replace(old, tracker.node_factory().new_identifier(&*new_name));
        let f = tracker.node_factory();
        let schema = find_module_identifier(sf, "Schema");
        let declare = |name: &str, module: &str, member: &str, as_interface: bool| {
            let typeof_new = f.new_type_query_node(f.new_identifier(&*new_name), NodeList::NIL);
            let arguments = f.new_node_list(&[typeof_new]);
            let export = export(f);
            let name = f.new_identifier(name);
            if !as_interface {
                let module =
                    f.new_qualified_name(f.new_identifier(schema), f.new_identifier(module));
                let t = f.new_qualified_name(module, f.new_identifier(member));
                let t = f.new_type_reference_node(t, arguments);
                return f.new_type_alias_declaration(export, name, NodeList::NIL, t);
            }
            let parent = access(f, access(f, f.new_identifier(schema), module), member);
            let parent = f.new_expression_with_type_arguments(parent, arguments);
            let parents = f.new_node_list(&[parent]);
            let extends = f.new_heritage_clause(SyntaxKind::ExtendsKeyword, parents);
            let extends = f.new_node_list(&[extends]);
            let no_members = f.new_node_list(&[]);
            f.new_interface_declaration(export, name, NodeList::NIL, extends, no_members)
        };
        let own_type = |name| f.new_type_reference_node(name, NodeList::NIL);
        let as_interface = with_namespace || is_object(types.a);
        let mut new = vec![declare(name, "Schema", "Type", as_interface)];
        let mut arguments = vec![own_type(f.new_identifier(name))];
        let mut inner = Vec::new();
        for (i, member) in members.iter().enumerate() {
            let as_interface = i == 0 && is_object(types.e);
            if with_namespace {
                inner.push(declare(member, module, member, as_interface));
                if i < 2 {
                    let member = f.new_identifier(*member);
                    arguments.push(own_type(
                        f.new_qualified_name(f.new_identifier(name), member),
                    ));
                }
            } else {
                let member_name = format!("{name}{member}");
                new.push(declare(&member_name, module, member, as_interface));
                arguments.push(own_type(f.new_identifier(member_name)));
            }
        }
        if with_namespace {
            let block = f.new_module_block(f.new_node_list(&inner));
            let kind = SyntaxKind::NamespaceKeyword;
            let name = f.new_identifier(name);
            new.push(f.new_module_declaration(export(f), kind, name, Node::NIL, block));
        }
        let module = f.new_identifier(if with_namespace { "Schema" } else { module });
        let t = f.new_qualified_name(f.new_identifier(schema), module);
        let t = f.new_type_reference_node(t, f.new_node_list(&arguments));
        let value = f.new_identifier(&*new_name);
        let constant = f.new_variable_declaration(f.new_identifier(name), Node::NIL, t, value);
        let constant = f.new_node_list(&[constant]);
        let constant = f.new_variable_declaration_list(constant, NodeFlags::CONST);
        new.push(f.new_variable_statement(export(f), constant));
        for &node in &new {
            set_parent_in_children(node);
        }
        tracker.insert_nodes_after(sf, variable.parent().parent(), &new);
    });
}

fn export(f: &NodeFactory) -> ModifierList {
    f.new_modifier_list(&[f.new_modifier(SyntaxKind::ExportKeyword)])
}

// Go: refactors/make_schema_opaque.go findSchemaVariableDeclaration
/// The variable whose name the request is on, when its value is a schema.
fn find_schema_variable_declaration(
    ctx: &mut ActionContext<'_, '_>,
) -> Option<(Node, SchemaTypes)> {
    ctx.enclosing().find_map(|node| {
        let is_statement = node.kind() == SyntaxKind::VariableDeclaration
            && node.name().kind() == SyntaxKind::Identifier
            && node.parent().parent().kind() == SyntaxKind::VariableStatement
            && ctx.is_on(node.name());
        let t = ctx.tp.get_type_at_location(if is_statement {
            node.initializer()
        } else {
            Node::NIL
        });
        Some((node, ctx.tp.effect_schema_types(t)?))
    })
}
