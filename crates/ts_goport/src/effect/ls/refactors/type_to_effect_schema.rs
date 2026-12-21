//! Port of Effect-TS/tsgo `internal/refactors/type_to_effect_schema.go`,
//! `type_to_effect_schema_class.go` and `structural_type_to_schema.go`.

use crate::effect::ls::prelude::*;
use crate::effect::ls::schemagen::{SchemaGen, StructuralSchemaGen, has_index_signatures};
use crate::ls::change::LeadingTriviaOption;
use crate::printer::new_emit_context;

/// `export const X = Schema.Struct(..)` for an interface or a type alias.
pub static TYPE_TO_EFFECT_SCHEMA: Refactor = Refactor {
    kind: "typeToEffectSchema",
    run: |ctx| add_schema(ctx, "Generate Effect.Schema from type", false),
};

/// `export class X extends Schema.Class<X>("X")(..) {}`
pub static TYPE_TO_EFFECT_SCHEMA_CLASS: Refactor = Refactor {
    kind: "typeToEffectSchemaClass",
    run: |ctx| add_schema(ctx, "Generate Schema.Class from type", true),
};

/// Schemas from what the checker knows of the type, one for each named type
/// that it uses.
pub static STRUCTURAL_TYPE_TO_SCHEMA: Refactor = Refactor {
    kind: "structuralTypeToSchema",
    run: |ctx| {
        let declaration = find_interface_or_type_alias(ctx);
        if declaration.is_nil() {
            return;
        }
        let version = ctx.tp.supported_effect_version();
        let t = ctx.tp.get_type_at_location(declaration.name());
        let name = declaration.name().text();
        let modifiers = get_combined_modifier_flags(declaration);
        let is_exported = modifiers.intersects(ModifierFlags::EXPORT);
        // PORT: Go runs the generator in the closure of the action. The port
        // runs it before, with a factory of its own: the generator only makes
        // nodes, and these have no data in the context.
        let emit_context = new_emit_context();
        let schemas = SchemaGen::new(&emit_context.factory().ast, ctx.source_file, version);
        let generator = StructuralSchemaGen::new(schemas, ctx.tp, name, t, is_exported);
        let statements = generator.process(declaration);
        ctx.action(
            "Refactor to Schema (Recursive Structural)",
            &mut |tracker| {
                for &statement in statements.iter().rev() {
                    insert_before(tracker, ctx.source_file, declaration, statement);
                }
            },
        );
    },
};

fn add_schema(ctx: &mut ActionContext<'_, '_>, description: &str, as_class: bool) {
    let declaration = find_interface_or_type_alias(ctx);
    if declaration.is_nil() || as_class && has_index_signatures(declaration) {
        return;
    }
    let version = ctx.tp.supported_effect_version();
    let sf = ctx.source_file;
    ctx.action(description, &mut |tracker| {
        let schemas = SchemaGen::new(tracker.node_factory(), sf, version);
        insert_before(
            tracker,
            sf,
            declaration,
            schemas.process(declaration, as_class),
        );
    });
}

fn insert_before(tracker: &mut Tracker, sf: Node, declaration: Node, new: Node) {
    tracker.insert_node_before(sf, declaration, new, true, LeadingTriviaOption::NONE);
}

// Go: refactors/type_to_effect_schema.go findInterfaceOrTypeAlias
/// The interface or type alias, without type parameters, whose name the request
/// is on.
fn find_interface_or_type_alias(ctx: &ActionContext<'_, '_>) -> Node {
    let kinds = [
        SyntaxKind::InterfaceDeclaration,
        SyntaxKind::TypeAliasDeclaration,
    ];
    let found = ctx.enclosing().find(|node| {
        kinds.contains(&node.kind()) && node.type_parameters().is_empty() && ctx.is_on(node.name())
    });
    found.unwrap_or_default()
}
