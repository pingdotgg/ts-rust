use crate::api::prelude::*;

// Port of Go `internal/api/session.go`: the handlers that TypeScript 7.2
// adds, the snapshot file system of a request, and the print with emit nodes
// and originals. The file header of `session_p1.rs` holds the PORT notes.

use crate::api::requestfilesystem;
use crate::ast::is_assignment_pattern;
use crate::checker::emit_resolver_p1::new_emit_resolver_of_shared_checker;
use crate::frontend::outputpaths;
use crate::gostd::errors;
use crate::jsnum::PseudoBigInt;
use crate::ls::lsutil;
use crate::printer::{EmitContext, EmitFlags, SynthesizedComment};

/// Go `fmt.Errorf("%w: text", ErrClientError)`.
pub(super) fn client_error(text: impl std::fmt::Display) -> GoError {
    wrap_error(&ERR_CLIENT_ERROR, &text)
}

/// Go `fmt.Errorf("%w: text", ErrInvalidRequest)`.
pub(super) fn invalid_request(text: impl std::fmt::Display) -> GoError {
    wrap_error(&ERR_INVALID_REQUEST, &text)
}

fn wrap_error(kind: &GoError, text: &dyn std::fmt::Display) -> GoError {
    errors::errorf(format!("{kind}: {text}"), vec![kind.clone()])
}

impl CheckerSetup {
    /// The node of a request handle.
    fn resolve_node(&self, handle: &NodeHandle) -> Result<Node, GoError> {
        self.sd.resolve_node_handle(&self.program, handle)
    }

    fn new_type_response(&self, t: TypeId) -> Option<TypeResponse> {
        self.sd.new_type_response(self.project_id, &self.checker, t)
    }

    // Go: api/session.go:3593 checkerSetup.newTypeResponses
    pub fn new_type_responses(&self, types: &[TypeId]) -> Vec<Option<TypeResponse>> {
        types.iter().map(|&t| self.new_type_response(t)).collect()
    }

    fn new_symbol_responses(&self, symbols: &[SymbolId]) -> Vec<Option<SymbolResponse>> {
        symbols
            .iter()
            .map(|&symbol| self.new_symbol_response(symbol))
            .collect()
    }
}

impl Session {
    // Go: api/session.go:1494 handleGetDefaultFormatCodeSettings
    pub fn handle_get_default_format_code_settings(
        &self,
    ) -> Result<lsutil::FormatCodeSettings, GoError> {
        Ok(lsutil::get_default_format_code_settings())
    }

    // Go: api/session.go:1599 createRequestFileSystem
    // PORT: Go takes the file system of `source` as an interface that can be
    // nil. `Rebase` returns `base` for it.
    pub fn create_request_file_system(
        &self,
        params: &requestfilesystem::RequestFileSystem,
        mut base: Rc<dyn vfs::Fs>,
        base_contents: &dyn vfs::Fs,
        file_changes: &mut project::FileChangeSummary,
    ) -> Result<Rc<dyn vfs::Fs>, GoError> {
        let mut params = params;
        if params.kind == requestfilesystem::Kind::SNAPSHOT {
            if !params.files.is_empty()
                || !params.directories.is_empty()
                || !params.symlinks.is_empty()
                || !params.removed_paths.is_empty()
            {
                return Err(client_error(
                    "snapshot filesystem entries must be supplied in fileSystem",
                ));
            }
            if params.file_system.as_ref().is_some_and(|file_system| {
                file_system.kind != requestfilesystem::Kind::LAYER
                    && file_system.kind != requestfilesystem::Kind::FULL
            }) {
                return Err(client_error(
                    "only a layer or full filesystem can be applied on top of a snapshot filesystem",
                ));
            }
            let snapshot_id = SnapshotID(params.snapshot);
            let source = self.retain_snapshot_data(snapshot_id)?;
            if let Some(file_system) = &source.file_system {
                base = requestfilesystem::rebase(&**file_system, base, base_contents, file_changes);
            }
            let _ = self.release_snapshot(snapshot_id);
            let Some(file_system) = &params.file_system else {
                return Ok(base);
            };
            params = file_system;
        }
        if params.snapshot != 0 || params.file_system.is_some() {
            return Err(client_error(
                "snapshot and fileSystem are only valid for a snapshot filesystem",
            ));
        }
        requestfilesystem::new_for_update(
            Some(params),
            base,
            &self.get_current_directory(),
            file_changes,
        )
    }

    // Go: api/session.go:2098 handleGetEffectiveTypeRoots
    pub fn handle_get_effective_type_roots(
        &self,
        params: &CompilerOptionsParams,
    ) -> Result<Vec<String>, GoError> {
        let (roots, _) = params
            .compiler_options
            .get_effective_type_roots(&self.get_current_directory());
        Ok(roots)
    }

    // Go: api/session.go:2104 handleGetTsBuildInfoEmitOutputFilePath
    pub fn handle_get_ts_build_info_emit_output_file_path(
        &self,
        params: &CompilerOptionsParams,
    ) -> Result<Option<String>, GoError> {
        let path = outputpaths::get_build_info_file_name(
            &params.compiler_options,
            &tspath::ComparePathsOptions {
                use_case_sensitive_file_names: self.use_case_sensitive_file_names(),
                current_directory: self.get_current_directory(),
            },
        );
        Ok((!path.is_empty()).then_some(path))
    }

    // Go: api/session.go:2141 handleParseConfigFileTextToJson
    // handleParseConfigFileTextToJson parses a string (contents of a JSON file) into a ParsedCommandLine
    pub fn handle_parse_config_file_text_to_json(
        &self,
        params: &ParseConfigFileTextToJsonParams,
    ) -> Result<ReadConfigFileResponse, GoError> {
        let file_name = to_rooted_path(&params.file_name, &self.get_current_directory());
        let (config, parse_errors) = tsoptions::parse_config_file_text_to_json(
            &file_name,
            self.to_path(&file_name),
            &params.json_text,
        );
        Ok(ReadConfigFileResponse {
            config,
            error: parse_errors.first().map(new_diagnostic_response),
        })
    }

    // Go: api/session.go:2490 handleGetProgramStatistics
    pub fn handle_get_program_statistics(
        &self,
        ctx: &Context,
        params: &GetProjectDiagnosticsParams,
    ) -> Result<ProgramStatisticsResponse, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;
        let c = setup.checker.borrow();
        let mut result = ProgramStatisticsResponse {
            node_count: 0,
            identifier_count: 0,
            symbol_count: c.symbol_count as isize,
            type_count: c.type_count,
            instantiation_count: c.total_instantiation_count,
            relation_cache_sizes: c.get_relation_cache_sizes(),
        };
        for file in setup.program.get_source_files() {
            result.node_count += file.node_count as isize;
            result.identifier_count += file.identifier_count as isize;
            // Go has the zero value in a file that is not bound.
            let symbols = file.file_bind.get().map_or(0, |data| data.symbol_count);
            result.symbol_count += symbols as isize;
        }
        Ok(result)
    }

    // Go: api/session.go:3275 handleGetOriginOfType
    pub fn handle_get_origin_of_type(
        &self,
        ctx: &Context,
        params: &GetTypePropertyParams,
    ) -> Result<Option<TypeResponse>, GoError> {
        self.resolve_type_property_of_type(ctx, params, |t| {
            cast_type(t, TypeKind::Union).as_union_type().origin()
        })
    }

    // Go: api/session.go:3340 handleGetRootOfConditionalType
    pub fn handle_get_root_of_conditional_type(
        &self,
        ctx: &Context,
        params: &GetTypePropertyParams,
    ) -> Result<ConditionalTypeRootResponse, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let t = setup.resolve_type_handle(params.type_)?;
        if !t.flags().intersects(TypeFlags::CONDITIONAL) {
            return Err(client_error(format!(
                "type {} is not conditional",
                params.type_.0
            )));
        }

        let root = t.as_conditional_type().root();
        let alias = root.alias();
        Ok(ConditionalTypeRootResponse {
            check_type: setup.new_type_response(root.check_type()),
            extends_type: setup.new_type_response(root.extends_type()),
            is_distributive: root.is_distributive(),
            infer_type_parameters: setup.new_type_responses(&root.infer_type_parameters()),
            outer_type_parameters: setup.new_type_responses(&root.outer_type_parameters()),
            alias: alias.is_some().then(|| TypeAliasResponse {
                symbol: setup.new_symbol_response(alias.symbol()),
                type_arguments: setup.new_type_responses(&alias.type_arguments()),
            }),
        })
    }

    // Go: api/session.go:3889 handleGetNullableType
    pub fn handle_get_nullable_type(
        &self,
        ctx: &Context,
        params: &GetNullableTypeParams,
    ) -> Result<Option<TypeResponse>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let t = setup.resolve_type_handle(params.type_)?;

        let flags = TypeFlags(params.flags as u32);
        let result = setup.checker.borrow_mut().get_nullable_type(t, flags);
        Ok(setup.new_type_response(result))
    }

    /// Go `handleGetStringLiteralType`, `handleGetNumberLiteralType` and
    /// `handleGetBigIntLiteralType` after their value is read.
    fn literal_type_response(
        &self,
        ctx: &Context,
        snapshot: SnapshotID,
        project: project::Handle,
        get: &mut dyn FnMut(&mut Checker) -> Result<TypeId, GoError>,
    ) -> Result<Option<TypeResponse>, GoError> {
        let setup = self.setup_checker(ctx, snapshot, project)?;
        let t = get(&mut setup.checker.borrow_mut())?;
        Ok(setup.new_type_response(t))
    }

    // Go: api/session.go:3905 handleGetStringLiteralType
    pub fn handle_get_string_literal_type(
        &self,
        ctx: &Context,
        params: &GetStringLiteralTypeParams,
    ) -> Result<Option<TypeResponse>, GoError> {
        self.literal_type_response(ctx, params.snapshot, params.project, &mut |c| {
            Ok(c.get_string_literal_type(params.value.as_str()))
        })
    }

    // Go: api/session.go:3916 handleGetNumberLiteralType
    pub fn handle_get_number_literal_type(
        &self,
        ctx: &Context,
        params: &GetNumberLiteralTypeParams,
    ) -> Result<Option<TypeResponse>, GoError> {
        self.literal_type_response(ctx, params.snapshot, params.project, &mut |c| {
            let value = number_literal_value_from_json(&params.value)?;
            Ok(c.get_number_literal_type(value))
        })
    }

    // Go: api/session.go:3932 handleGetBigIntLiteralType
    pub fn handle_get_big_int_literal_type(
        &self,
        ctx: &Context,
        params: &GetBigIntLiteralTypeParams,
    ) -> Result<Option<TypeResponse>, GoError> {
        self.literal_type_response(ctx, params.snapshot, params.project, &mut |c| {
            Ok(c.get_big_int_literal_type(PseudoBigInt {
                negative: params.negative,
                base10_value: params.base10_value.clone(),
            }))
        })
    }

    // Go: api/session.go:3945 handleGetJsxIntrinsicTagNamesAt
    pub fn handle_get_jsx_intrinsic_tag_names_at(
        &self,
        ctx: &Context,
        params: &CheckerNodeParams,
    ) -> Result<Vec<Option<SymbolResponse>>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let node = setup.resolve_node(&params.location)?;

        let props = setup
            .checker
            .borrow_mut()
            .get_jsx_intrinsic_tag_names_at(node);
        Ok(setup.new_symbol_responses(&props))
    }

    // Go: api/session.go:3976 handleGetPrivateIdentifierPropertyOfType
    // handleGetPrivateIdentifierPropertyOfType looks up a private identifier (e.g. "#foo") lexically in
    // scope at the given location, and if found, returns the corresponding property of the type.
    pub fn handle_get_private_identifier_property_of_type(
        &self,
        ctx: &Context,
        params: &GetPrivateIdentifierPropertyOfTypeParams,
    ) -> Result<Option<SymbolResponse>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let t = setup.resolve_type_handle(params.type_)?;

        let node = setup.resolve_node(&params.location)?;

        let symbol = setup
            .checker
            .borrow_mut()
            .get_private_identifier_property_of_type_exported(t, &params.name, node);
        Ok(setup.new_symbol_response(symbol))
    }

    // Go: api/session.go:4069 handleIsOptionalParameter
    pub fn handle_is_optional_parameter(
        &self,
        ctx: &Context,
        params: &CheckerNodeParams,
    ) -> Result<bool, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let node = setup.resolve_node(&params.location)?;
        if !is_parameter_declaration(node) {
            return Err(invalid_request("expected a parameter declaration"));
        }
        let result = setup.checker.borrow_mut().is_optional_parameter(node);
        Ok(result)
    }

    // Go: api/session.go:4086 handleGetRootSymbols
    pub fn handle_get_root_symbols(
        &self,
        ctx: &Context,
        params: &CheckerSymbolParams,
    ) -> Result<Vec<Option<SymbolResponse>>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let symbol = setup.resolve_symbol_handle(&params.symbol)?;
        let roots = setup.checker.borrow_mut().get_root_symbols(symbol);
        Ok(setup.new_symbol_responses(&roots))
    }

    // Go: api/session.go:4105 handleGetTypeArgumentsForResolvedSignature
    pub fn handle_get_type_arguments_for_resolved_signature(
        &self,
        ctx: &Context,
        params: &GetSignaturePropertyParams,
    ) -> Result<Vec<Option<TypeResponse>>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let signature = setup.resolve_signature_handle(params.signature)?;
        let types = setup
            .checker
            .borrow_mut()
            .get_type_arguments_for_resolved_signature(signature);
        Ok(setup.new_type_responses(&types))
    }

    // Go: api/session.go:4125 handleGetTypeOfAssignmentPattern
    pub fn handle_get_type_of_assignment_pattern(
        &self,
        ctx: &Context,
        params: &CheckerNodeParams,
    ) -> Result<Option<TypeResponse>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let node = setup.resolve_node(&params.location)?;
        if !is_supported_assignment_pattern(node) {
            return Err(invalid_request(
                "expected an object or array assignment pattern in an assignment or for-of initializer",
            ));
        }
        let t = setup
            .checker
            .borrow_mut()
            .get_type_of_assignment_pattern(node);
        Ok(setup.new_type_response(t))
    }

    // Go: api/session.go:4165 handleGetSymbolsOfParameterPropertyDeclaration
    pub fn handle_get_symbols_of_parameter_property_declaration(
        &self,
        ctx: &Context,
        params: &CheckerNodeParams,
    ) -> Result<ParameterPropertySymbolsResponse, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let node = setup.resolve_node(&params.location)?;
        if !is_parameter_property_declaration(node, node.parent()) || !is_identifier(node.name()) {
            return Err(invalid_request(
                "expected a parameter property with an identifier name",
            ));
        }
        let (parameter, property) = setup
            .checker
            .borrow_mut()
            .get_symbols_of_parameter_property_declaration(node, node.name().text());
        Ok(ParameterPropertySymbolsResponse {
            parameter: setup.new_symbol_response(parameter),
            property: setup.new_symbol_response(property),
        })
    }

    // Go: api/session.go:4186 handleIsValidPropertyAccess
    pub fn handle_is_valid_property_access(
        &self,
        ctx: &Context,
        params: &IsValidPropertyAccessParams,
    ) -> Result<bool, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let node = setup.resolve_node(&params.location)?;
        match node.kind() {
            SyntaxKind::PropertyAccessExpression
            | SyntaxKind::QualifiedName
            | SyntaxKind::ImportType => Ok(setup
                .checker
                .borrow_mut()
                .is_valid_property_access_exported(node, &params.property_name)),
            _ => Err(invalid_request(
                "expected a property access, qualified name, or import type",
            )),
        }
    }

    // Go: api/session.go:4399 handleSignatureToString
    pub fn handle_signature_to_string(
        &self,
        ctx: &Context,
        params: &SignatureToStringParams,
    ) -> Result<String, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;
        let signature = setup.resolve_signature_handle(params.signature)?;
        let location = setup.resolve_location(&params.location, None, None)?;
        let text = setup.checker.borrow_mut().signature_to_string_ex(
            signature,
            location,
            TypeFormatFlags(params.flags),
            None,
        );
        Ok(text)
    }

    // Go: api/session.go:4419 handleSymbolToString
    pub fn handle_symbol_to_string(
        &self,
        ctx: &Context,
        params: &SymbolToStringParams,
    ) -> Result<String, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;
        let symbol = setup.resolve_symbol_handle(&params.symbol)?;
        let location = setup.resolve_location(&params.location, None, None)?;
        let meaning = params.meaning.map_or(SymbolFlags::ALL, SymbolFlags);
        let flags = params
            .flags
            .map_or(SymbolFormatFlags::ALLOW_ANY_NODE_KIND, SymbolFormatFlags);
        let text = setup
            .checker
            .borrow_mut()
            .symbol_to_string_ex(symbol, location, meaning, flags);
        Ok(text)
    }

    // Go: api/session.go:4448 handlePrintNode
    // handlePrintNode decodes a binary-encoded AST node and prints it to text.
    pub fn handle_print_node(
        &self,
        _ctx: &Context,
        params: &PrintNodeParams,
    ) -> Result<String, GoError> {
        let emit_nodes = node_index_map(&params.emit_nodes, "emitNodes")?;
        let original_nodes = node_index_map(&params.original_nodes, "originalNodes")?;
        // The leases hold the files of the originals until the text is made.
        let (originals, _leases) =
            self.resolve_print_originals(&params.original_files, &original_nodes)?;
        let (node, emit_context) = decode_print_node(&params.data, &emit_nodes, &originals)?;

        let source_file = if is_source_file(node) {
            node
        } else {
            Node::NIL
        };
        Ok(new_printer(params, emit_context).emit(node, source_file))
    }

    // Go: api/session.go:4481 resolvePrintOriginals
    // resolvePrintOriginals finds the parsed nodes that printed nodes were created from. Originals
    // whose source files are no longer cached are skipped. The returned function releases the
    // source files and must be called once printing is finished.
    fn resolve_print_originals(
        &self,
        files: &[SourceFileDescriptor],
        nodes: &NodeIndexMap<PrintOriginalNode>,
    ) -> Result<(FxHashMap<usize, Node>, Vec<Option<LeaseGuard>>), GoError> {
        let mut originals = FxHashMap::default();
        // `None` when the file was not asked for yet.
        let mut leases: Vec<Option<Option<LeaseGuard>>> = files.iter().map(|_| None).collect();
        for (index, original) in nodes.iter() {
            let Some(original) = original else {
                continue;
            };
            let file = original.file as usize;
            if file >= files.len() {
                return Err(client_error(format!(
                    "original node {index} references file {} outside of originalFiles",
                    original.file
                )));
            }
            let lease = leases[file].get_or_insert_with(|| {
                let lease = self.acquire_cached_source_file(&files[file]);
                lease.ok().map(LeaseGuard)
            });
            let Some(lease) = lease else {
                continue;
            };
            let table = encoder::get_node_index_table(lease.0.source_file());
            if original.index != 0
                && let Some(&parsed) = table.nodes.get(original.index as usize)
                && parsed.is_some()
            {
                originals.insert(*index as usize, parsed);
            }
        }
        Ok((originals, leases.into_iter().flatten().collect()))
    }

    // Go: api/session.go:4959 handleIsImplementationOfOverload
    // handleIsImplementationOfOverload returns whether a function-like declaration is the implementation signature of a set of overloads.
    pub fn handle_is_implementation_of_overload(
        &self,
        ctx: &Context,
        params: &CheckerNodeParams,
    ) -> Result<bool, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let node = setup.resolve_node(&params.location)?;
        if !is_function_like(node) {
            return Ok(false);
        }
        let resolver =
            new_emit_resolver_of_shared_checker(&setup.checker, crate::printer::new_emit_context());
        Ok(crate::printer::EmitResolver::is_implementation_of_overload(
            &*resolver, node,
        ))
    }

    // Go: api/session.go:4981 handleGetPropertySymbolOfDestructuringAssignment
    pub fn handle_get_property_symbol_of_destructuring_assignment(
        &self,
        ctx: &Context,
        params: &CheckerNodeParams,
    ) -> Result<Option<SymbolResponse>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let node = setup.resolve_node(&params.location)?;

        let symbol = setup
            .checker
            .borrow_mut()
            .get_property_symbol_of_destructuring_assignment(node);
        Ok(setup.new_symbol_response(symbol))
    }

    // Go: api/session.go:5006 handleGetAmbientModules
    // handleGetAmbientModules returns all ambient modules declared in the program `declare module "foo" { ... }`.
    pub fn handle_get_ambient_modules(
        &self,
        ctx: &Context,
        params: &GetIntrinsicTypeParams,
    ) -> Result<Vec<Option<SymbolResponse>>, GoError> {
        let setup = self.setup_checker(ctx, params.snapshot, params.project)?;

        let modules = {
            let mut c = setup.checker.borrow_mut();
            // PORT: Go sorts the list of the checker itself.
            let mut modules = c.get_ambient_modules();
            gostd::slices::sort_func(&mut modules, |&a, &b| c.compare_symbols_exported(a, b));
            modules
        };
        Ok(setup.new_symbol_responses(&modules))
    }
}

// Go: api/session.go:4146 isSupportedAssignmentPattern
fn is_supported_assignment_pattern(node: Node) -> bool {
    if !is_assignment_pattern(node) {
        return false;
    }
    let parent = node.parent();
    match parent.kind() {
        SyntaxKind::BinaryExpression => {
            parent.operator_token().kind() == SyntaxKind::EqualsToken && parent.left() == node
        }
        SyntaxKind::ForOfStatement => parent.initializer() == node,
        SyntaxKind::PropertyAssignment => {
            parent.initializer() == node && is_supported_assignment_pattern(parent.parent())
        }
        SyntaxKind::ArrayLiteralExpression => is_supported_assignment_pattern(parent),
        _ => false,
    }
}

/// Go `map[int]*T` of the print parameters.
// PORT: a list, in the order of the message. Go's map order is random.
pub type NodeIndexMap<T> = Vec<(i64, Option<T>)>;

/// The entries of a print parameter with their node indices.
// PORT: Go's JSON reader fails at a name that is not an `int`.
pub fn node_index_map<T: Clone>(
    map: &IndexMap<String, Option<T>>,
    member: &str,
) -> Result<NodeIndexMap<T>, GoError> {
    map.iter()
        .map(|(name, value)| match name.parse::<i64>() {
            Ok(index) if index.to_string() == *name => Ok((index, value.clone())),
            _ => Err(invalid_request(format!(
                "invalid node index {} in {member}",
                gostd::strconv::quote(name)
            ))),
        })
        .collect()
}

// Go: api/session.go:4466 mapComments
fn map_comments(comments: &[PrintSynthesizedComment]) -> Vec<SynthesizedComment> {
    comments
        .iter()
        .map(|c| SynthesizedComment {
            kind: SyntaxKind(c.kind as u16),
            loc: TextRange::new(-1, -1),
            has_leading_new_line: c.has_leading_new_line,
            has_trailing_new_line: c.has_trailing_new_line,
            text: c.text.clone(),
        })
        .collect()
}

// Go: api/session.go:4523 decodePrintNode
pub fn decode_print_node(
    encoded: &str,
    emit_nodes: &NodeIndexMap<PrintEmitNode>,
    originals: &FxHashMap<usize, Node>,
) -> Result<(Node, Rc<EmitContext>), GoError> {
    let emit_context = crate::printer::new_emit_context();
    let data = match base64_std_encoding_decode_string(encoded) {
        Ok(data) => data,
        Err(err) => {
            return Err(errors::errorf(
                format!("{}: invalid base64 data: {}", *ERR_CLIENT_ERROR, err),
                vec![ERR_CLIENT_ERROR.clone(), err],
            ));
        }
    };
    for (index, emit_node) in emit_nodes {
        let Some(emit_node) = emit_node else {
            continue;
        };
        let comments = emit_node.leading_comments.iter();
        for comment in comments.chain(&emit_node.trailing_comments) {
            if comment.kind != i32::from(SyntaxKind::SingleLineCommentTrivia.0)
                && comment.kind != i32::from(SyntaxKind::MultiLineCommentTrivia.0)
            {
                return Err(client_error(format!(
                    "invalid synthetic comment kind {} for node {index}",
                    comment.kind
                )));
            }
        }
    }
    let by_index: FxHashMap<i64, &PrintEmitNode> = emit_nodes
        .iter()
        .filter_map(|(index, emit_node)| Some((*index, emit_node.as_ref()?)))
        .collect();
    let mut used_emit_nodes = 0;
    let node = encoder::decode_nodes_with_callback(&data, &mut |node, index| {
        // A decoded source file stays its own original so that emit flags set on it
        // by the client are not hidden behind the cached file.
        if let Some(&original) = originals.get(&index)
            && original.kind() == node.kind()
            && !is_source_file(node)
        {
            emit_context.set_original(node, original);
        }
        let Some(emit_node) = by_index.get(&(index as i64)) else {
            return;
        };
        used_emit_nodes += 1;
        emit_context.set_emit_flags(node, EmitFlags(emit_node.emit_flags));
        if !emit_node.leading_comments.is_empty() {
            let comments = map_comments(&emit_node.leading_comments);
            emit_context.set_synthetic_leading_comments(node, comments);
        }
        if !emit_node.trailing_comments.is_empty() {
            let comments = map_comments(&emit_node.trailing_comments);
            emit_context.set_synthetic_trailing_comments(node, comments);
        }
    });
    let node = match node {
        Ok(node) => node,
        Err(err) => {
            return Err(errors::errorf(
                format!("{}: failed to decode AST: {}", *ERR_CLIENT_ERROR, err),
                vec![ERR_CLIENT_ERROR.clone(), err],
            ));
        }
    };
    if used_emit_nodes != emit_nodes.len() {
        return Err(client_error(
            "emitNodes had indices outside of the actual parsed nodes",
        ));
    }
    Ok((node, emit_context))
}

// Go: api/session.go:4572 newPrinter (ts#64320)
// PORT: private, so it does not collide with `printer::new_printer` in the
// api prelude; it calls that one by path.
fn new_printer(params: &PrintNodeParams, emit_context: Rc<EmitContext>) -> crate::printer::Printer {
    crate::printer::new_printer(
        PrinterOptions {
            preserve_source_newlines: params.preserve_source_newlines,
            never_ascii_escape: params.never_ascii_escape,
            terminate_unterminated_literals: params.terminate_unterminated_literals,
            ..Default::default()
        },
        PrintHandlers::default(),
        Some(emit_context),
    )
}
