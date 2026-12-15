//! Port of Effect-TS/tsgo `shim/checker/integration.go` at `@effect/tsgo@0.51.1`
//! (`47cb1ed7`): what the checker has already resolved. The API stability
//! analysis reads it; nothing here resolves more, and nil or `None` says that
//! the checker does not have it.
//!
//! PORT: Go gives a value and a bool where the value can be empty; that is an
//! `Option` here. The functions are used as `known::members(..)`.

use crate::effect::typeparser::NodeAt;
use crate::prelude::*;

// Go: shim/checker/integration.go GetNonDistributedTypeParameter
/// The type parameter that a distributed conditional type made this one from,
/// or `t`.
pub fn non_distributed(c: &Checker, t: TypeId) -> TypeId {
    if !t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
        return t;
    }
    let normalized = c.get_non_distributed_type_parameter(t);
    if normalized.is_some() { normalized } else { t }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MappedPart {
    Constraint,
    Name,
    Template,
}

// Go: shim/checker/integration.go GetMappedTypeConstraintType, GetMappedTypeNameType, GetMappedTypeTemplateType
pub fn mapped_part(c: &Checker, t: TypeId, part: MappedPart) -> TypeId {
    let mapped = t.as_mapped_type();
    match part {
        MappedPart::Constraint => c.get(mapped.mapped_constraint_type()),
        MappedPart::Name => c.get(mapped.mapped_name_type()),
        MappedPart::Template => c.get(mapped.template_type()),
    }
}

// Go: shim/checker/integration.go GetResolvedConditionalTypeBranch
pub fn conditional_branch(c: &Checker, t: TypeId, is_true: bool) -> TypeId {
    let conditional = t.as_conditional_type();
    if is_true {
        return c.get(conditional.resolved_true_type());
    }
    c.get(conditional.resolved_false_type())
}

// Go: shim/checker/integration.go GetConditionalTypeBranchNode
pub fn conditional_branch_node(t: TypeId, is_true: bool) -> Node {
    let node = t.as_conditional_type().root().node();
    if is_true {
        return node.true_type();
    }
    node.false_type()
}

// Go: shim/checker/integration.go GetResolvedTypeArguments
pub fn type_arguments(c: &Checker, t: TypeId) -> List<TypeId> {
    if !t.object_flags().intersects(ObjectFlags::REFERENCE) {
        return List::NIL;
    }
    c.get(t.as_type_reference().resolved_type_arguments())
}

// Go: shim/checker/integration.go GetResolvedTypeOfSymbolIfMaterialized
pub fn type_of_symbol(c: &Checker, symbol: SymbolId) -> TypeId {
    if symbol.is_nil() {
        return TypeId::NIL;
    }
    c.get(materialized_value_symbol_links(c, symbol).resolved_type())
}

// Go: shim/checker/integration.go GetResolvedDeclaredTypeOfSymbolIfMaterialized
pub fn declared_type_of_symbol(c: &Checker, symbol: SymbolId) -> TypeId {
    let flags = symbol.flags();
    if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE | SymbolFlags::ALIAS) {
        c.get(c.find_declared_type_links(symbol).declared_type())
    } else if flags.intersects(SymbolFlags::TYPE_ALIAS) {
        c.get(c.find_type_alias_links(symbol).declared_type())
    } else {
        TypeId::NIL
    }
}

// Go: shim/checker/integration.go GetDeclaredIndexInfosOfSymbol
/// The index signatures in the declarations of a symbol. `getIndexSymbol` needs
/// the member table for this.
///
/// PORT: Go gives an index info with the types that the checker has; here the
/// caller asks for the types.
pub fn index_signatures_of_symbol(symbol: SymbolId) -> Vec<Node> {
    let mut found = Vec::new();
    let mut add = |declaration: Node| {
        let is_instance = is_index_signature_declaration(declaration)
            && !has_static_modifier(declaration)
            && declaration.parameters().len() == 1
            && declaration.parameters().at(0).type_().is_some();
        if is_instance {
            found.push(declaration);
        }
    };
    for declaration in symbol.declarations() {
        if matches!(
            declaration.kind(),
            SyntaxKind::ClassDeclaration
                | SyntaxKind::ClassExpression
                | SyntaxKind::InterfaceDeclaration
                | SyntaxKind::EnumDeclaration
                | SyntaxKind::TypeLiteral
                | SyntaxKind::MappedType
        ) {
            declaration.members().iter().for_each(&mut add);
        }
        add(declaration);
    }
    found
}

/// A resolved type of a type parameter; the checker has marks for none and for
/// one that it resolves now.
fn unless_mark(c: &Checker, t: TypeId) -> TypeId {
    if [
        c.no_constraint_type,
        c.circular_constraint_type,
        c.resolving_default_type,
    ]
    .contains(&t)
    {
        return TypeId::NIL;
    }
    t
}

// Go: shim/checker/integration.go GetResolvedConstraintOfTypeParameterIfMaterialized
pub fn constraint(c: &Checker, t: TypeId) -> TypeId {
    unless_mark(c, c.get(t.as_type_parameter().type_parameter_constraint()))
}

// Go: shim/checker/integration.go GetResolvedDefaultFromTypeParameterIfMaterialized
pub fn default_type(c: &Checker, t: TypeId) -> TypeId {
    unless_mark(c, c.get(t.as_type_parameter().resolved_default_type()))
}

// Go: shim/checker/integration.go GetResolvedBaseTypesOfTypeIfMaterialized
pub fn base_types(c: &Checker, t: TypeId) -> Option<List<TypeId>> {
    if !t
        .object_flags()
        .intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::TUPLE)
    {
        return None;
    }
    let resolved = c.get(t.as_interface_type().resolved_base_types());
    resolved.is_some().then_some(resolved)
}

/// The members of an object type, or nil.
fn known_members(c: &Checker, t: TypeId) -> ResolvedMembers {
    if !t.flags().intersects(TypeFlags::OBJECT) {
        return ResolvedMembers::NIL;
    }
    c.get(Members(t))
}

pub fn has_members(c: &Checker, t: TypeId) -> bool {
    known_members(c, t).is_some()
}

// Go: shim/checker/integration.go GetResolvedMembersOfTypeIfMaterialized
pub fn members(c: &mut Checker, t: TypeId) -> Option<SymbolTable> {
    let members = known_members(c, t);
    members.is_some().then(|| c.get_members(members))
}

// Go: shim/checker/integration.go GetResolvedSignaturesOfTypeIfMaterialized
pub fn signatures(c: &Checker, t: TypeId, kind: SignatureKind) -> Option<Span<SignatureId>> {
    let members = known_members(c, t);
    if members.is_nil() {
        return None;
    }
    if kind == SignatureKind::CALL {
        return Some(members.call_signatures());
    }
    Some(members.construct_signatures())
}

// Go: shim/checker/integration.go GetResolvedIndexInfosOfTypeIfMaterialized
pub fn index_infos(c: &Checker, t: TypeId) -> Option<List<IndexInfoId>> {
    let members = known_members(c, t);
    members.is_some().then(|| members.index_infos())
}

// Go: shim/checker/integration.go GetInstantiatedSymbolMapper
pub fn mapper_of_symbol(c: &Checker, symbol: SymbolId) -> MapperId {
    if !symbol.check_flags().intersects(CheckFlags::INSTANTIATED) {
        return MapperId::NIL;
    }
    materialized_value_symbol_links(c, symbol).mapper()
}

// Go: shim/checker/integration.go IsSourceFileTypeChecked, IsCheckingSourceFile
/// Is the file checked, or does the checker check a file now?
pub fn is_checked(c: &Checker, source_file: Node) -> bool {
    c.ctx.is_some()
        || c.find_source_file_links(source_file)
            .is_some_and(|links| links.type_checked)
}

// Go: shim/checker/integration.go IsAliasResolutionFailed
pub fn is_alias_resolution_failed(c: &Checker, symbol: SymbolId) -> bool {
    symbol.is_some() && c.get(c.find_alias_symbol_links(symbol).alias_target()) == c.unknown_symbol
}

// Go: shim/checker/integration.go materializedValueSymbolLinks
/// PORT: this is the one place where the Effect port reads
/// `value_symbol_links` (2 callers). The read gives the symbol its id, as Go
/// `symbolLinkStore.TryGet` does.
fn materialized_value_symbol_links(c: &Checker, symbol: SymbolId) -> ValueSymbolLinks {
    c.value_symbol_links(symbol)
}
