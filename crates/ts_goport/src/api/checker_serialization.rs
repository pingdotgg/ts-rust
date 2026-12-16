//! Port of Go `internal/api/checker_serialization.go` (ts#65585): the text of
//! a type predicate, and the declarations and names that the node builder of
//! the checker makes.

use crate::api::prelude::*;

use crate::api::session_p3::client_error;
use crate::frontend::json_ext::AnyValue;
use crate::gostd::errors;

impl Session {
    // Go: api/checker_serialization.go:14 encodeCheckerNode
    pub fn encode_checker_node(&self, node: Node) -> Result<Option<AnyValue>, GoError> {
        if node.is_nil() {
            return Ok(self.no_node());
        }
        let data = encode_node_as("checker node", node)?;
        if self.use_binary_responses {
            return Ok(to_any(RawBinary(data)));
        }
        Ok(to_any(SourceFileResponse {
            data: base64_std_encoding_encode_to_string(&data),
        }))
    }

    /// The answer for a nil node: no bytes in a binary response, else null.
    pub(super) fn no_node(&self) -> Option<AnyValue> {
        self.use_binary_responses
            .then(|| AnyValue::new(RawBinary(Vec::new())))
    }

    // Go: api/checker_serialization.go:31 handleTypePredicateToString
    pub fn handle_type_predicate_to_string(
        &self,
        ctx: &Context,
        params: &TypePredicateToStringParams,
    ) -> Result<String, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;
        let kind = TypePredicateKind(params.kind);
        if kind < TypePredicateKind::THIS || kind > TypePredicateKind::ASSERTS_IDENTIFIER {
            return Err(client_error("invalid type predicate kind"));
        }
        if (kind == TypePredicateKind::IDENTIFIER || kind == TypePredicateKind::ASSERTS_IDENTIFIER)
            && params.parameter_name.is_empty()
        {
            return Err(client_error(
                "identifier type predicate requires a parameter name",
            ));
        }
        let mut t = TypeId::NIL;
        if params.type_.0 != 0 {
            t = setup.resolve_type_handle(params.type_)?;
        } else if kind == TypePredicateKind::THIS || kind == TypePredicateKind::IDENTIFIER {
            return Err(client_error("non-assertion type predicate requires a type"));
        }
        let location = setup.resolve_location(&params.location, None, None)?;
        let flags = params.flags.map_or(
            TypeFormatFlags::USE_ALIAS_DEFINED_OUTSIDE_CURRENT_SCOPE,
            TypeFormatFlags,
        );
        let mut c = setup.checker.borrow_mut();
        let predicate = c.new_type_predicate(
            kind,
            params.parameter_name.as_str(),
            params.parameter_index,
            t,
        );
        Ok(c.type_predicate_to_string_ex(predicate, location, flags))
    }

    // Go: api/checker_serialization.go:68 handleIndexInfoToIndexSignatureDeclaration
    pub fn handle_index_info_to_index_signature_declaration(
        &self,
        ctx: &Context,
        params: &IndexInfoToIndexSignatureDeclarationParams,
    ) -> Result<Option<AnyValue>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;
        let key_type = setup.resolve_type_handle(params.key_type)?;
        let value_type = setup.resolve_type_handle(params.value_type)?;
        let declaration = setup.resolve_location(&params.declaration, None, None)?;
        if declaration.is_some()
            && (!is_index_signature_declaration(declaration) || declaration.parameters().len() != 1)
        {
            return Err(client_error(
                "expected an index signature declaration with one parameter",
            ));
        }
        let location = setup.resolve_location(&params.location, None, None)?;
        let node = {
            let mut c = setup.checker.borrow_mut();
            let info = c.new_index_info(key_type, value_type, params.is_readonly, declaration, &[]);
            c.index_info_to_index_signature_declaration_exported(
                info,
                location,
                NodeBuilderFlags(params.flags),
            )
        };
        self.encode_checker_node(node)
    }

    // Go: api/checker_serialization.go:102 handleTypeParameterToDeclaration
    pub fn handle_type_parameter_to_declaration(
        &self,
        ctx: &Context,
        params: &TypeToTypeNodeParams,
    ) -> Result<Option<AnyValue>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;
        let parameter = setup.resolve_type_handle(params.type_)?;
        if !parameter.flags().intersects(TypeFlags::TYPE_PARAMETER) {
            return Err(client_error("expected a type parameter"));
        }
        let location = setup.resolve_location(&params.location, None, None)?;
        let node = setup
            .checker
            .borrow_mut()
            .type_parameter_to_declaration_exported(
                parameter,
                location,
                NodeBuilderFlags(params.flags as u32),
            );
        self.encode_checker_node(node)
    }

    /// The four handlers below: the symbol and the location of the request,
    /// and what `build` makes of them.
    fn symbol_to_node(
        &self,
        ctx: &Context,
        (snapshot, project): (SnapshotID, project::Handle),
        symbol: &SymbolReference,
        location: &NodeHandle,
        build: &dyn Fn(&mut Checker, SymbolId, Node) -> Node,
    ) -> Result<Option<AnyValue>, GoError> {
        let setup = self.setup_checker(ctx, snapshot, project)?;
        let symbol = setup.resolve_symbol_handle(symbol)?;
        let location = setup.resolve_location(location, None, None)?;
        let node = build(&mut setup.checker.borrow_mut(), symbol, location);
        self.encode_checker_node(node)
    }

    // Go: api/checker_serialization.go:125 handleSymbolToEntityName
    pub fn handle_symbol_to_entity_name(
        &self,
        ctx: &Context,
        params: &SymbolToNodeParams,
    ) -> Result<Option<AnyValue>, GoError> {
        self.symbol_to_node(
            ctx,
            (params.snapshot, params.project),
            &params.symbol,
            &params.location,
            &|c, symbol, location| {
                c.symbol_to_entity_name_exported(
                    symbol,
                    SymbolFlags(params.meaning),
                    location,
                    NodeBuilderFlags(params.flags),
                )
            },
        )
    }

    // Go: api/checker_serialization.go:146 handleSymbolToExpression
    pub fn handle_symbol_to_expression(
        &self,
        ctx: &Context,
        params: &SymbolToNodeParams,
    ) -> Result<Option<AnyValue>, GoError> {
        self.symbol_to_node(
            ctx,
            (params.snapshot, params.project),
            &params.symbol,
            &params.location,
            &|c, symbol, location| {
                c.symbol_to_expression_exported(
                    symbol,
                    SymbolFlags(params.meaning),
                    location,
                    NodeBuilderFlags(params.flags),
                )
            },
        )
    }

    // Go: api/checker_serialization.go:166 handleSymbolToParameterDeclaration
    pub fn handle_symbol_to_parameter_declaration(
        &self,
        ctx: &Context,
        params: &SymbolToDeclarationParams,
    ) -> Result<Option<AnyValue>, GoError> {
        self.symbol_to_node(
            ctx,
            (params.snapshot, params.project),
            &params.symbol,
            &params.location,
            &|c, symbol, location| {
                c.symbol_to_parameter_declaration_exported(
                    symbol,
                    location,
                    NodeBuilderFlags(params.flags),
                )
            },
        )
    }

    // Go: api/checker_serialization.go:185 handleSymbolToTypeParameterDeclarations
    pub fn handle_symbol_to_type_parameter_declarations(
        &self,
        ctx: &Context,
        params: &SymbolToDeclarationParams,
    ) -> Result<Vec<SourceFileResponse>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;
        let symbol = setup.resolve_symbol_handle(&params.symbol)?;
        let location = setup.resolve_location(&params.location, None, None)?;
        let nodes = setup
            .checker
            .borrow_mut()
            .symbol_to_type_parameter_declarations_exported(
                symbol,
                location,
                NodeBuilderFlags(params.flags),
            );
        nodes
            .into_iter()
            .map(|node| {
                let data = encode_node_as("type parameter declaration", node)?;
                Ok(SourceFileResponse {
                    data: base64_std_encoding_encode_to_string(&data),
                })
            })
            .collect()
    }
}

/// Go `encoder.EncodeNode(node, nil)`, with the error `failed to encode <what>: %w`.
fn encode_node_as(what: &str, node: Node) -> Result<Vec<u8>, GoError> {
    match encoder::encode_node(node, Node::NIL) {
        Ok((data, _)) => Ok(data),
        Err(err) => Err(errors::errorf(
            format!("failed to encode {what}: {err}"),
            vec![err],
        )),
    }
}
