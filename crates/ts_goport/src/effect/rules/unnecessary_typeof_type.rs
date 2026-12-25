// Go: internal/rules/unnecessary_typeof_type.go

use super::prelude::*;

pub static UNNECESSARY_TYPEOF_TYPE: Rule = Rule {
    name: "unnecessaryTypeofType",
    default_severity: Severity::Suggestion,
    codes: &[377090],
    only: None,
    check: Check::Nodes(&[SyntaxKind::TypeQuery], |ctx, query| {
        let name = name_of_same_type(ctx.tp, query);
        if name.is_some() {
            ctx.report_node(
                query,
                diag::This_typeof_Type_query_can_be_replaced_with_0_effect_unnecessaryTypeofType,
                &[&get_text_of_node(name)],
            );
        }
    }),
};

/// The `Name` in `typeof Name.Type` when it is a type, and the same one.
pub fn name_of_same_type(tp: &mut TypeParser<'_>, query: Node) -> Node {
    let path = query.expr_name();
    if path.kind() != SyntaxKind::QualifiedName
        || !query.type_arguments().is_empty()
        || path.right().text() != "Type"
    {
        return Node::NIL;
    }
    let old = tp.get_type_at_location(query);
    if old.is_nil() {
        return Node::NIL;
    }
    let (symbol, new) = symbol_and_type(tp, path.left(), query);
    if new.is_nil() {
        return Node::NIL;
    }
    // A type can not name itself in its alias, and an interface not in what it extends.
    let inside_itself = find_ancestor(query.parent(), |node| {
        let declaration = match node.kind() {
            SyntaxKind::TypeAliasDeclaration => node,
            SyntaxKind::HeritageClause if is_interface_declaration(node.parent()) => node.parent(),
            _ => return false,
        };
        symbol.declarations().contains(&declaration)
    });
    let is_same = inside_itself.is_nil()
        && tp.checker.is_type_assignable_to(old, new)
        && tp.checker.is_type_assignable_to(new, old);
    if is_same { path.left() } else { Node::NIL }
}

/// What a name of a type or a namespace stands for at `location`.
fn symbol_and_type(tp: &mut TypeParser<'_>, name: Node, location: Node) -> (SymbolId, TypeId) {
    let mut symbol = SymbolId::NIL;
    if name.kind() == SyntaxKind::Identifier {
        let flags = SymbolFlags::TYPE | SymbolFlags::NAMESPACE;
        symbol = tp
            .checker
            .resolve_name_exported(name.text(), location, flags, false);
    } else if name.kind() == SyntaxKind::QualifiedName {
        let (owner, t) = symbol_and_type(tp, name.left(), location);
        symbol = member_of(tp.checker, owner, t, name.right().text());
    }
    let symbol = tp.resolve_aliased_symbol(symbol);
    let mut t = TypeId::NIL;
    if symbol.is_some() {
        if symbol.flags().intersects(SymbolFlags::TYPE) {
            t = tp.checker.get_declared_type_of_symbol_exported(symbol);
        }
        if t.is_nil() {
            t = tp.checker.get_type_of_symbol_at_location(symbol, location);
        }
    }
    (symbol, t)
}

fn member_of(c: &mut Checker, owner: SymbolId, t: TypeId, name: &str) -> SymbolId {
    let mut types = [TypeId::NIL, t];
    if owner.is_some() {
        let member = c.try_get_member_in_module_exports_and_properties(name, owner);
        if member.is_some() {
            return member;
        }
        types[0] = c.get_declared_type_of_symbol_exported(owner);
    }
    let types = types.into_iter().filter(|t| t.is_some());
    let mut members = types.map(|t| c.get_property_of_type_exported(t, name));
    members.find(|member| member.is_some()).unwrap_or_default()
}
