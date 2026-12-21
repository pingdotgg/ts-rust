// Go: internal/rules/schema_opaque_instance_member.go

use super::prelude::*;

/// SchemaOpaqueInstanceMember detects instance members in a class that extends
/// Schema.Opaque.
pub static SCHEMA_OPAQUE_INSTANCE_MEMBER: Rule = Rule {
    name: "schemaOpaqueInstanceMember",
    default_severity: Severity::Error,
    codes: &[377102],
    only: None,
    check: Check::Nodes(
        &[SyntaxKind::ClassDeclaration, SyntaxKind::ClassExpression],
        |ctx, class| {
            if ctx.tp.class_parent(class, &SCHEMA_OPAQUE).is_none() {
                return;
            }
            for member in class.members() {
                if is_instance_member(member) {
                    ctx.report_node(member, diag::Classes_extending_Schema_Opaque_must_not_declare_instance_members_effect_schemaOpaqueInstanceMember, &[]);
                }
            }
        },
    ),
};

fn is_instance_member(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::PropertyDeclaration
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::Constructor
    ) && !has_syntactic_modifier(node, ModifierFlags::STATIC)
}
