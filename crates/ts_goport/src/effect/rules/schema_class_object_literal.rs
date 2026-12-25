// Go: internal/rules/schema_class_object_literal.go

use super::prelude::*;

/// SchemaClassObjectLiteral detects an object literal in the place of an instance
/// of a Schema class.
pub static SCHEMA_CLASS_OBJECT_LITERAL: Rule = Rule {
    name: "schemaClassObjectLiteral",
    default_severity: Severity::Warning,
    codes: &[377149],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ObjectLiteralExpression], |ctx, node| {
        let wanted = ctx
            .checker()
            .get_contextual_type_exported(node, ContextFlags::NONE);
        let mut class = SymbolId::NIL;
        for member in ctx.tp.unroll_union_members(wanted) {
            if member
                .flags()
                .intersects(TypeFlags::NULL | TypeFlags::UNDEFINED)
            {
                continue;
            }
            if !is_schema_class_instance(ctx.tp, member) {
                return;
            }
            if class.is_nil() {
                class = member.symbol();
            }
        }
        if class.is_some() && !is_for_constructor(ctx.tp, node) {
            ctx.report_node(node, diag::This_object_literal_is_checked_as_an_instance_of_Schema_class_0_but_has_no_class_prototype_instanceof_checks_methods_and_Schema_encoding_can_fail_Use_0_make_or_new_0_instead_effect_schemaClassObjectLiteral, &[&class.name()]);
        }
    }),
};

/// `t` is an instance of a class that extends `Schema.Class` or one of the makers
/// like it, or of a class that extends such a class.
fn is_schema_class_instance(tp: &mut TypeParser<'_>, t: TypeId) -> bool {
    static MAKERS: [&ClassMaker; 4] = [
        &SCHEMA_CLASS,
        &SCHEMA_TAGGED_CLASS,
        &SCHEMA_ERROR,
        &SCHEMA_TAGGED_ERROR,
    ];
    let class = t.symbol();
    if !t
        .object_flags()
        .intersects(ObjectFlags::CLASS | ObjectFlags::REFERENCE)
        || class.is_nil()
        || !class.flags().intersects(SymbolFlags::CLASS)
    {
        return false;
    }
    let is_instance = tp.kept(LinkKey::new(Topic::SchemaClass, class, 0), &mut |tp| {
        for &declaration in class.declarations().iter() {
            let is_class = matches!(
                declaration.kind(),
                SyntaxKind::ClassDeclaration | SyntaxKind::ClassExpression
            );
            if is_class
                && declaration.name().is_some()
                && MAKERS
                    .iter()
                    .any(|maker| tp.class_parent(declaration, maker).is_some())
            {
                return 1;
            }
        }
        // The checker takes a circle of base types apart, so this ends.
        let declared = tp.checker.get_declared_type_of_symbol_exported(class);
        let mut bases = tp.checker.get_base_types_exported(declared).into_iter();
        bases.any(|base| is_schema_class_instance(tp, base)).into()
    });
    is_instance != 0
}

/// In version 4 a constructor of a Schema class also makes the instances in its
/// argument: `new A({ b: { .. } })`, `B.make([{ .. }])`.
// Go: schemaClassObjectLiteralInV4Constructor
fn is_for_constructor(tp: &mut TypeParser<'_>, mut node: Node) -> bool {
    if tp.supported_effect_version() != EffectMajorVersion::V4 {
        return false;
    }
    loop {
        let parent = node.parent();
        let class = match parent.kind() {
            SyntaxKind::ObjectLiteralExpression
            | SyntaxKind::PropertyAssignment
            | SyntaxKind::ArrayLiteralExpression
            | SyntaxKind::ParenthesizedExpression => {
                node = parent;
                continue;
            }
            SyntaxKind::NewExpression => parent.expression(),
            SyntaxKind::CallExpression
                if matches!(
                    method_of(parent.expression()).text(),
                    "make" | "makeOption" | "makeEffect"
                ) =>
            {
                module_of(parent.expression())
            }
            _ => return false,
        };
        if !parent.arguments().contains(&node) {
            return false;
        }
        let class = tp.get_type_at_location(class);
        return tp.effect_schema_types(class).is_some();
    }
}
