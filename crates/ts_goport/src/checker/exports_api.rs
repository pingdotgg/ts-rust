//! Exported methods of Go's checker that only the API calls: parts of
//! `checker/exports.go`, `checker/services.go` and `checker/printer.go`.
//!
//! PORT: names. `_exported` when the unexported twin in Go has the same snake
//! name (PORTING.md).

use crate::checker::nodebuilder::NodeBuilder;
use crate::prelude::*;
use goport_util::json_struct;

// Go: checker/types.go:17 RelationCacheSizes
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelationCacheSizes {
    pub assignable: isize,
    pub identity: isize,
    pub subtype: isize,
    pub strict_subtype: isize,
}

json_struct!("checker" RelationCacheSizes {
    assignable: "assignable" plain,
    identity: "identity" plain,
    subtype: "subtype" plain,
    strict_subtype: "strictSubtype" plain,
});

impl Checker {
    // Go: checker/exports.go:11 GetRelationCacheSizes
    pub fn get_relation_cache_sizes(&self) -> RelationCacheSizes {
        let size = |relation: &Rc<RefCell<Relation>>| relation.borrow().size() as isize;
        RelationCacheSizes {
            assignable: size(&self.assignable_relation),
            identity: size(&self.identity_relation),
            subtype: size(&self.subtype_relation),
            strict_subtype: size(&self.strict_subtype_relation),
        }
    }

    // Go: checker/exports.go:88 GetFalseType
    pub fn get_false_type(&self) -> TypeId {
        self.regular_false_type
    }

    // Go: checker/exports.go:92 GetTrueType
    pub fn get_true_type(&self) -> TypeId {
        self.regular_true_type
    }

    // Go: checker/exports.go:103 GetPrivateIdentifierPropertyOfType
    // GetPrivateIdentifierPropertyOfType looks up a private identifier named name (e.g. "#foo", including
    // the leading '#') lexically in scope at location, and if it resolves to a symbol, returns the
    // corresponding property of leftType (or nil if leftType has no such property).
    pub fn get_private_identifier_property_of_type_exported(
        &mut self,
        left_type: TypeId,
        name: &str,
        location: Node,
    ) -> SymbolId {
        let identifier = self.lookup_symbol_for_private_identifier_declaration(name, location);
        if identifier.is_nil() {
            return SymbolId::NIL;
        }
        self.get_private_identifier_property_of_type(left_type, identifier)
    }

    // Go: checker/services.go:165 GetTypeArgumentsForResolvedSignature
    pub fn get_type_arguments_for_resolved_signature(
        &mut self,
        signature: SignatureId,
    ) -> Vec<TypeId> {
        let mapper = signature.mapper();
        if mapper.is_nil() {
            return Vec::new();
        }
        let target = signature.target();
        let target = if target.is_nil() { signature } else { target };
        self.instantiate_types(&target.type_parameters(), mapper)
    }

    /// The node builder of the functions below: Go `getNodeBuilder`.
    // PORT: Go also releases the nodes, but the callers keep them
    // (`signature_to_signature_declaration_exported`).
    fn node_builder_for_api(&mut self) -> Rc<RefCell<NodeBuilder>> {
        let node_builder = self.get_node_builder();
        crate::ast::pin_print_scope();
        node_builder
    }

    // Go: checker/printer.go:309 SymbolToEntityName
    pub fn symbol_to_entity_name_exported(
        &mut self,
        symbol: SymbolId,
        meaning: SymbolFlags,
        enclosing_declaration: Node,
        flags: NodeBuilderFlags,
    ) -> Node {
        let node_builder = self.node_builder_for_api();
        self.node_builder_symbol_to_entity_name(
            &node_builder,
            symbol,
            meaning,
            enclosing_declaration,
            flags,
            InternalNodeBuilderFlags::NONE,
            None,
        )
    }

    // Go: checker/printer.go:315 SymbolToExpression
    pub fn symbol_to_expression_exported(
        &mut self,
        symbol: SymbolId,
        meaning: SymbolFlags,
        enclosing_declaration: Node,
        flags: NodeBuilderFlags,
    ) -> Node {
        let node_builder = self.node_builder_for_api();
        self.node_builder_symbol_to_expression(
            &node_builder,
            symbol,
            meaning,
            enclosing_declaration,
            flags,
            InternalNodeBuilderFlags::NONE,
            None,
        )
    }

    // Go: checker/printer.go:321 SymbolToParameterDeclaration
    pub fn symbol_to_parameter_declaration_exported(
        &mut self,
        symbol: SymbolId,
        enclosing_declaration: Node,
        flags: NodeBuilderFlags,
    ) -> Node {
        let node_builder = self.node_builder_for_api();
        self.node_builder_symbol_to_parameter_declaration(
            &node_builder,
            symbol,
            enclosing_declaration,
            flags,
            InternalNodeBuilderFlags::NONE,
            None,
        )
    }

    // Go: checker/printer.go:327 SymbolToTypeParameterDeclarations
    pub fn symbol_to_type_parameter_declarations_exported(
        &mut self,
        symbol: SymbolId,
        enclosing_declaration: Node,
        flags: NodeBuilderFlags,
    ) -> Vec<Node> {
        let node_builder = self.node_builder_for_api();
        self.node_builder_symbol_to_type_parameter_declarations(
            &node_builder,
            symbol,
            enclosing_declaration,
            flags,
            InternalNodeBuilderFlags::NONE,
            None,
        )
    }

    // Go: checker/printer.go:333 TypeParameterToDeclaration
    pub fn type_parameter_to_declaration_exported(
        &mut self,
        parameter: TypeId,
        enclosing_declaration: Node,
        flags: NodeBuilderFlags,
    ) -> Node {
        let node_builder = self.node_builder_for_api();
        self.node_builder_type_parameter_to_declaration(
            &node_builder,
            parameter,
            enclosing_declaration,
            flags,
            InternalNodeBuilderFlags::NONE,
            None,
        )
    }

    // Go: checker/printer.go:339 IndexInfoToIndexSignatureDeclaration
    pub fn index_info_to_index_signature_declaration_exported(
        &mut self,
        info: IndexInfoId,
        enclosing_declaration: Node,
        flags: NodeBuilderFlags,
    ) -> Node {
        let node_builder = self.node_builder_for_api();
        self.node_builder_index_info_to_index_signature_declaration(
            &node_builder,
            info,
            enclosing_declaration,
            flags,
            InternalNodeBuilderFlags::NONE,
            None,
        )
    }
}
