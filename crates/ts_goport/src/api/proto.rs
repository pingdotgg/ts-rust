//! Port of internal/api/proto.go.
//!
//! PORT: Go marshals and unmarshals the tagged structs by reflection (JSON
//! v2 default rules). Here each struct has a table (`json_struct!`) with its
//! fields in Go declaration order and the Go tag options (`plain`,
//! `omitzero`, `omitempty`). A type with its own Go method is a `Custom`.
//!
//! Go `*T` fields are `Option<T>`; Go `[]*T` fields are `Vec<T>` (no Go
//! code stores a nil element). Go `any` in `TypeResponse.Value` only holds
//! JSON primitives, so it is `LspAny`.
//!
//! PORT: tsgo#4915 generates the TS API from this Go source
//! (`_tools/gen-proto`). Its `nonnil`, `deprecated` and `internal` struct
//! tags and the `@gen-proto-*` comments on the session handlers only steer
//! that generator. They do not change the JSON, so the port leaves them out.

use crate::api::prelude::*;

use crate::api::requestfilesystem;
use crate::ast::escape_all_internal_symbol_names;
use crate::checker::exports_api::RelationCacheSizes;
use crate::execute::tsc::diagnostics as diagnosticwriter;
use crate::frontend::core_ext::ProjectReference;
use crate::frontend::json::{
    JsonDecoder, JsonError, JsonToken, MarshalerTo, append_json_quote, json_unmarshal_decode,
};
use crate::frontend::json_ext::{
    AnyType, AnyValue, ErrorPos, JsonValue, LspAny, SemanticError, unmarshal_root,
    unmarshal_root_dyn,
};
use crate::frontend::json_map::JsonMapKey;
use crate::frontend::json_shape::{self, Custom, Json, OMIT_EMPTY};
use crate::frontend::tspath;
use crate::gostd::{GoError, errors, strconv};
use crate::jsnum::Number;
use crate::ls::lsconv;
use crate::ls::lsutil::{EditorSettings, FormatCodeSettings, IndentStyle, SemicolonPreference};
use crate::lsp::lsproto;
use crate::project;
use goport_cell::once::LazyLock;
use goport_cell::shape::Ref;
use goport_util::json_struct;
use std::borrow::Cow;

// Go: proto.go:20
pub static ERR_INVALID_REQUEST: LazyLock<GoError> =
    LazyLock::new(|| errors::new("api: invalid request"));
pub static ERR_CLIENT_ERROR: LazyLock<GoError> = LazyLock::new(|| errors::new("api: client error"));

// Go: proto.go:36 Method
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Method(pub Cow<'static, str>);

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

// PORT: `Method` is a Go string type.
goport_cell::shape_newtype!(Json, Method, "api.Method");

// Go: proto.go:27
// PORT: Go named integer and string types are newtypes. Their JSON form,
// zero test and `%v` text are those of the underlying Go type.
// Requests name a project by its `project::Handle`; `project::ID` is its logical name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SnapshotID(pub u64);
// ts#64299
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModuleResolverID(pub u64);
// ts#64434
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceFileLeaseID(pub u64);
// ts#64158
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuildOrchestratorID(pub u64);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolID(pub u64);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeID(pub u32);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SignatureID(pub u64);
// NodeHandle identifies a node in an exact source-file AST. Requests use
// "index.#sourceFileID"; responses use "index.kind.#sourceFileID.path".
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeHandle(pub String);

macro_rules! handle_json {
    ($($name:ident $go:literal),* $(,)?) => {$(
        goport_cell::shape_newtype!(Json, $name, $go);

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }
    )*};
}

handle_json!(
    SnapshotID "api.SnapshotID",
    ModuleResolverID "api.ModuleResolverID",
    SourceFileLeaseID "api.SourceFileLeaseID",
    BuildOrchestratorID "api.BuildOrchestratorID",
    SymbolID "api.SymbolID",
    TypeID "api.TypeID",
    SignatureID "api.SignatureID",
    NodeHandle "api.NodeHandle",
);

// Go: proto.go nextBuildOrchestratorId (ts#64158)
static NEXT_BUILD_ORCHESTRATOR_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

// Go: proto.go NewBuildOrchestratorID (ts#64158)
pub fn new_build_orchestrator_id() -> BuildOrchestratorID {
    BuildOrchestratorID(
        NEXT_BUILD_ORCHESTRATOR_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1,
    )
}

goport_cell::shape_newtype!(Json, project::ID, "project.ID");
goport_cell::shape_newtype!(Json, project::Handle, "project.Handle");

impl JsonMapKey for project::ID {
    const NAME: &'static str = "project.ID";
    const MAP_NAME: &'static str = "map[project.ID]";
    fn text(&self) -> &str {
        &self.0
    }
    fn from_text(text: String) -> Self {
        project::ID(text)
    }
}

impl Custom<Json> for project::SyntheticProjectID {
    const NAME: &'static str = "project.SyntheticProjectID";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        append_json_quote(enc, &self.0);
        Ok(())
    }

    // Go: project/project.go SyntheticProjectID.UnmarshalJSONFrom (ts#64319)
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let mut value = String::new();
        json_unmarshal_decode(dec, &mut value)?;
        let (parsed, ok) = project::parse_synthetic_project_id(&value);
        if !ok {
            return Err(SemanticError::method(
                ErrorPos::After,
                format!("invalid synthetic project ID: {value}"),
            ));
        }
        *self = parsed;
        Ok(())
    }

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }
}
goport_cell::shape_custom!(Json, project::SyntheticProjectID);

// Go: proto.go:55 SymbolHandle
// PORT: Go dereferences a nil symbol and panics.
pub fn symbol_handle(symbol: SymbolId) -> SymbolID {
    if symbol.is_nil() {
        panic!("runtime error: invalid memory address or nil pointer dereference");
    }
    SymbolID(symbol_handle_number(symbol))
}

// Go: proto.go:59 TypeHandle
// PORT: Go dereferences a nil type and panics.
pub fn type_handle(t: TypeId) -> TypeID {
    if t.is_nil() {
        panic!("runtime error: invalid memory address or nil pointer dereference");
    }
    TypeID(t.id())
}

// Go: proto.go:63 SignatureHandle
// PORT: Go dereferences a nil signature and panics.
pub fn signature_handle(sig: SignatureId) -> SignatureID {
    if sig.is_nil() {
        panic!("runtime error: invalid memory address or nil pointer dereference");
    }
    SignatureID(u64::from(sig.id()))
}

// ts#64319: Go `parseProjectHandle` is gone.

// Go: proto.go:56
impl Method {
    pub const RELEASE: Method = Method(Cow::Borrowed("release"));
    // ts#64434
    pub const RELEASE_SOURCE_FILE: Method = Method(Cow::Borrowed("releaseSourceFile"));
    // ts#64518
    pub const RETAIN_SOURCE_FILE: Method = Method(Cow::Borrowed("retainSourceFile"));
    pub const GET_CACHED_SOURCE_FILE: Method = Method(Cow::Borrowed("getCachedSourceFile"));
    // ts#64571
    pub const GET_SYMBOL_OF_DECLARATION: Method = Method(Cow::Borrowed("getSymbolOfDeclaration"));

    // ts#63937
    pub const BATCH_REQUESTS: Method = Method(Cow::Borrowed("batchRequests"));
    // ts#64158
    pub const CREATE_BUILD_ORCHESTRATOR: Method = Method(Cow::Borrowed("createBuildOrchestrator"));
    pub const DISPOSE_BUILD_ORCHESTRATOR: Method =
        Method(Cow::Borrowed("disposeBuildOrchestrator"));
    pub const BUILD: Method = Method(Cow::Borrowed("build"));
    pub const BUILD_REFERENCES: Method = Method(Cow::Borrowed("buildReferences"));
    pub const CLEAN_BUILD: Method = Method(Cow::Borrowed("cleanBuild"));
    pub const CLEAN_REFERENCES: Method = Method(Cow::Borrowed("cleanReferences"));

    // tsgo#4915: MethodGetServerTiming and MethodResetServerTiming are gone;
    // the connection answers them (`ipc::timing`).
    pub const INITIALIZE: Method = Method(Cow::Borrowed("initialize"));
    pub const GET_DEFAULT_FORMAT_CODE_SETTINGS: Method =
        Method(Cow::Borrowed("getDefaultFormatCodeSettings"));
    // ts#64204: createSnapshot, updateSnapshot (new params) and
    // getCurrentLanguageServerSnapshot replace updateSnapshot and
    // updateTemporarySnapshot.
    pub const CREATE_SNAPSHOT: Method = Method(Cow::Borrowed("createSnapshot"));
    pub const UPDATE_SNAPSHOT: Method = Method(Cow::Borrowed("updateSnapshot"));
    pub const GET_CURRENT_LANGUAGE_SERVER_SNAPSHOT: Method =
        Method(Cow::Borrowed("getCurrentLanguageServerSnapshot"));
    // ts#64299
    pub const CREATE_MODULE_RESOLVER: Method = Method(Cow::Borrowed("createModuleResolver"));
    pub const RELEASE_MODULE_RESOLVER: Method = Method(Cow::Borrowed("releaseModuleResolver"));
    pub const RESOLVE_MODULE_NAME: Method = Method(Cow::Borrowed("resolveModuleName"));
    pub const RESOLVE_TYPE_REFERENCE_DIRECTIVE: Method =
        Method(Cow::Borrowed("resolveTypeReferenceDirective"));
    pub const GET_EFFECTIVE_TYPE_ROOTS: Method = Method(Cow::Borrowed("getEffectiveTypeRoots"));
    pub const GET_TS_BUILD_INFO_EMIT_OUTPUT_FILE_PATH: Method =
        Method(Cow::Borrowed("getTsBuildInfoEmitOutputFilePath"));
    pub const PARSE_COMMAND_LINE: Method = Method(Cow::Borrowed("parseCommandLine"));
    pub const READ_CONFIG_FILE: Method = Method(Cow::Borrowed("readConfigFile"));
    pub const PARSE_CONFIG_FILE_TEXT_TO_JSON: Method =
        Method(Cow::Borrowed("parseConfigFileTextToJson"));
    pub const PARSE_JSON_CONFIG_FILE: Method = Method(Cow::Borrowed("parseJsonConfigFileContent"));
    pub const PARSE_CONFIG_FILE: Method = Method(Cow::Borrowed("parseConfigFile"));
    // ts#64216
    pub const CREATE_SOURCE_FILE: Method = Method(Cow::Borrowed("createSourceFile"));
    pub const CREATE_SOURCE_FILE_FROM_FILE: Method =
        Method(Cow::Borrowed("createSourceFileFromFile"));
    // tsgo#4849
    pub const TRANSPILE_MODULE: Method = Method(Cow::Borrowed("transpileModule"));
    pub const TRANSPILE_MODULE_FROM_FILE: Method = Method(Cow::Borrowed("transpileModuleFromFile"));
    pub const TRANSPILE_DECLARATION: Method = Method(Cow::Borrowed("transpileDeclaration"));
    pub const TRANSPILE_DECLARATION_FROM_FILE: Method =
        Method(Cow::Borrowed("transpileDeclarationFromFile"));
    pub const GET_DEFAULT_PROJECT_FOR_FILE: Method =
        Method(Cow::Borrowed("getDefaultProjectForFile"));
    pub const GET_SYMBOL_AT_POSITION: Method = Method(Cow::Borrowed("getSymbolAtPosition"));
    pub const GET_SYMBOLS_AT_POSITIONS: Method = Method(Cow::Borrowed("getSymbolsAtPositions"));
    pub const GET_SYMBOL_AT_LOCATION: Method = Method(Cow::Borrowed("getSymbolAtLocation"));
    pub const GET_SYMBOLS_AT_LOCATIONS: Method = Method(Cow::Borrowed("getSymbolsAtLocations"));
    pub const GET_SYMBOL_OF_SOURCE_FILE: Method = Method(Cow::Borrowed("getSymbolOfSourceFile"));
    pub const GET_SYMBOLS_OF_SOURCE_FILES: Method =
        Method(Cow::Borrowed("getSymbolsOfSourceFiles"));
    pub const GET_TYPE_OF_SYMBOL: Method = Method(Cow::Borrowed("getTypeOfSymbol"));
    pub const GET_TYPES_OF_SYMBOLS: Method = Method(Cow::Borrowed("getTypesOfSymbols"));
    pub const GET_DECLARED_TYPE_OF_SYMBOL: Method =
        Method(Cow::Borrowed("getDeclaredTypeOfSymbol"));
    // ts#63956
    pub const GET_NON_MISSING_TYPE_OF_SYMBOL: Method =
        Method(Cow::Borrowed("getNonMissingTypeOfSymbol"));
    pub const GET_SOURCE_FILE: Method = Method(Cow::Borrowed("getSourceFile"));
    pub const GET_SOURCE_FILE_NAMES: Method = Method(Cow::Borrowed("getSourceFileNames"));
    pub const GET_PROGRAM_STATISTICS: Method = Method(Cow::Borrowed("getProgramStatistics"));
    pub const GET_SOURCE_FILE_METADATA: Method = Method(Cow::Borrowed("getSourceFileMetadata"));
    // ts#64292
    pub const GET_MODE_FOR_USAGE_LOCATION: Method =
        Method(Cow::Borrowed("getModeForUsageLocation"));
    pub const GET_MODE_FOR_RESOLUTION_AT_INDEX: Method =
        Method(Cow::Borrowed("getModeForResolutionAtIndex"));
    // ts#64247
    pub const GET_RESOLVED_MODULE: Method = Method(Cow::Borrowed("getResolvedModule"));
    pub const GET_RESOLVED_MODULE_FROM_MODULE_SPECIFIER: Method =
        Method(Cow::Borrowed("getResolvedModuleFromModuleSpecifier"));
    pub const GET_RESOLVED_TYPE_REFERENCE_DIRECTIVE: Method =
        Method(Cow::Borrowed("getResolvedTypeReferenceDirective"));
    pub const GET_RESOLVED_TYPE_REFERENCE_DIRECTIVE_FROM_REFERENCE: Method = Method(Cow::Borrowed(
        "getResolvedTypeReferenceDirectiveFromTypeReferenceDirective",
    ));
    pub const GET_CONFIG_FILE_NAMES: Method = Method(Cow::Borrowed("getConfigFileNames"));
    pub const GET_CONFIG_SOURCE_FILE: Method = Method(Cow::Borrowed("getConfigSourceFile"));
    pub const RESOLVE_NAME: Method = Method(Cow::Borrowed("resolveName"));
    pub const GET_SYMBOLS_IN_SCOPE: Method = Method(Cow::Borrowed("getSymbolsInScope"));
    pub const GET_SIGNATURES_OF_TYPE: Method = Method(Cow::Borrowed("getSignaturesOfType"));
    pub const GET_RESOLVED_SIGNATURE: Method = Method(Cow::Borrowed("getResolvedSignature"));
    pub const GET_TYPE_AT_LOCATION: Method = Method(Cow::Borrowed("getTypeAtLocation"));
    pub const GET_TYPE_AT_LOCATIONS: Method = Method(Cow::Borrowed("getTypeAtLocations"));
    pub const GET_TYPE_AT_POSITION: Method = Method(Cow::Borrowed("getTypeAtPosition"));
    pub const GET_TYPES_AT_POSITIONS: Method = Method(Cow::Borrowed("getTypesAtPositions"));

    // Symbol sub-property methods
    pub const GET_PARENT_OF_SYMBOL: Method = Method(Cow::Borrowed("getParentOfSymbol"));
    pub const GET_MEMBERS_OF_SYMBOL: Method = Method(Cow::Borrowed("getMembersOfSymbol"));
    pub const GET_EXPORTS_OF_SYMBOL: Method = Method(Cow::Borrowed("getExportsOfSymbol"));
    pub const GET_EXPORT_SYMBOL_OF_SYMBOL: Method =
        Method(Cow::Borrowed("getExportSymbolOfSymbol"));

    // Type sub-property methods
    pub const GET_SYMBOL_OF_TYPE: Method = Method(Cow::Borrowed("getSymbolOfType"));
    pub const GET_TARGET_OF_TYPE: Method = Method(Cow::Borrowed("getTargetOfType"));
    pub const GET_FRESH_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getFreshTypeOfType"));
    pub const GET_REGULAR_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getRegularTypeOfType"));
    pub const GET_ORIGIN_OF_TYPE: Method = Method(Cow::Borrowed("getOriginOfType"));
    pub const GET_TYPES_OF_TYPE: Method = Method(Cow::Borrowed("getTypesOfType"));
    pub const GET_TYPE_PARAMETERS_OF_TYPE: Method =
        Method(Cow::Borrowed("getTypeParametersOfType"));
    pub const GET_OUTER_TYPE_PARAMETERS_OF_TYPE: Method =
        Method(Cow::Borrowed("getOuterTypeParametersOfType"));
    pub const GET_LOCAL_TYPE_PARAMETERS_OF_TYPE: Method =
        Method(Cow::Borrowed("getLocalTypeParametersOfType"));
    // ts#64264
    pub const GET_THIS_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getThisTypeOfType"));
    pub const GET_ALIAS_TYPE_ARGUMENTS_OF_TYPE: Method =
        Method(Cow::Borrowed("getAliasTypeArgumentsOfType"));
    pub const GET_ALIAS_SYMBOL_OF_TYPE: Method = Method(Cow::Borrowed("getAliasSymbolOfType"));
    pub const GET_OBJECT_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getObjectTypeOfType"));
    pub const GET_INDEX_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getIndexTypeOfType"));
    pub const GET_CHECK_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getCheckTypeOfType"));
    pub const GET_EXTENDS_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getExtendsTypeOfType"));
    pub const GET_BASE_TYPE_OF_TYPE: Method = Method(Cow::Borrowed("getBaseTypeOfType"));
    pub const GET_CONSTRAINT_OF_TYPE: Method = Method(Cow::Borrowed("getConstraintOfType"));
    // ts#64397
    pub const GET_TYPE_PARAMETER_OF_MAPPED_TYPE: Method =
        Method(Cow::Borrowed("getTypeParameterOfMappedType"));
    pub const GET_CONSTRAINT_TYPE_OF_MAPPED_TYPE: Method =
        Method(Cow::Borrowed("getConstraintTypeOfMappedType"));
    pub const GET_NAME_TYPE_OF_MAPPED_TYPE: Method =
        Method(Cow::Borrowed("getNameTypeOfMappedType"));
    pub const GET_TEMPLATE_TYPE_OF_MAPPED_TYPE: Method =
        Method(Cow::Borrowed("getTemplateTypeOfMappedType"));
    pub const GET_ROOT_OF_CONDITIONAL_TYPE: Method =
        Method(Cow::Borrowed("getRootOfConditionalType"));

    // Signature sub-property methods
    pub const GET_TYPE_PARAMETERS_OF_SIGNATURE: Method =
        Method(Cow::Borrowed("getTypeParametersOfSignature"));
    pub const GET_TYPE_ARGUMENTS_FOR_RESOLVED_SIGNATURE: Method =
        Method(Cow::Borrowed("getTypeArgumentsForResolvedSignature"));
    pub const GET_PARAMETERS_OF_SIGNATURE: Method =
        Method(Cow::Borrowed("getParametersOfSignature"));
    pub const GET_THIS_PARAMETER_OF_SIGNATURE: Method =
        Method(Cow::Borrowed("getThisParameterOfSignature"));
    pub const GET_TARGET_OF_SIGNATURE: Method = Method(Cow::Borrowed("getTargetOfSignature"));

    // Checker methods
    pub const GET_CONTEXTUAL_TYPE: Method = Method(Cow::Borrowed("getContextualType"));
    pub const IS_OPTIONAL_PARAMETER: Method = Method(Cow::Borrowed("isOptionalParameter"));
    pub const GET_TYPE_OF_ASSIGNMENT_PATTERN: Method =
        Method(Cow::Borrowed("getTypeOfAssignmentPattern"));
    pub const IS_VALID_PROPERTY_ACCESS: Method = Method(Cow::Borrowed("isValidPropertyAccess"));
    pub const GET_SYMBOLS_OF_PARAMETER_PROPERTY_DECLARATION: Method =
        Method(Cow::Borrowed("getSymbolsOfParameterPropertyDeclaration"));
    // ts#64264
    pub const GET_CONTEXTUAL_TYPE_FOR_ARGUMENT: Method =
        Method(Cow::Borrowed("getContextualTypeForArgument"));
    pub const GET_AWAITED_TYPE: Method = Method(Cow::Borrowed("getAwaitedType"));
    pub const GET_BASE_TYPE_OF_LITERAL_TYPE: Method =
        Method(Cow::Borrowed("getBaseTypeOfLiteralType"));
    pub const GET_NON_NULLABLE_TYPE: Method = Method(Cow::Borrowed("getNonNullableType"));
    pub const GET_NULLABLE_TYPE: Method = Method(Cow::Borrowed("getNullableType"));
    pub const GET_STRING_LITERAL_TYPE: Method = Method(Cow::Borrowed("getStringLiteralType"));
    pub const GET_NUMBER_LITERAL_TYPE: Method = Method(Cow::Borrowed("getNumberLiteralType"));
    pub const GET_BIG_INT_LITERAL_TYPE: Method = Method(Cow::Borrowed("getBigIntLiteralType"));
    pub const GET_FALSE_TYPE: Method = Method(Cow::Borrowed("getFalseType"));
    pub const GET_TRUE_TYPE: Method = Method(Cow::Borrowed("getTrueType"));
    pub const GET_JSX_INTRINSIC_TAG_NAMES_AT: Method =
        Method(Cow::Borrowed("getJsxIntrinsicTagNamesAt"));
    pub const GET_PRIVATE_IDENTIFIER_PROPERTY_OF_TYPE: Method =
        Method(Cow::Borrowed("getPrivateIdentifierPropertyOfType"));
    pub const GET_TYPE_FROM_TYPE_NODE: Method = Method(Cow::Borrowed("getTypeFromTypeNode"));
    pub const GET_WIDENED_TYPE: Method = Method(Cow::Borrowed("getWidenedType"));
    pub const GET_PARAMETER_TYPE: Method = Method(Cow::Borrowed("getParameterType"));
    pub const GET_TYPE_PARAMETER_AT_POSITION: Method =
        Method(Cow::Borrowed("getTypeParameterAtPosition"));
    pub const IS_ARRAY_LIKE_TYPE: Method = Method(Cow::Borrowed("isArrayLikeType"));
    pub const IS_TYPE_ASSIGNABLE_TO: Method = Method(Cow::Borrowed("isTypeAssignableTo"));
    pub const GET_SHORTHAND_ASSIGNMENT_VALUE_SYMBOL: Method =
        Method(Cow::Borrowed("getShorthandAssignmentValueSymbol"));
    pub const GET_TYPE_OF_SYMBOL_AT_LOCATION: Method =
        Method(Cow::Borrowed("getTypeOfSymbolAtLocation"));
    pub const TYPE_TO_TYPE_NODE: Method = Method(Cow::Borrowed("typeToTypeNode"));
    pub const SIGNATURE_TO_SIGNATURE_DECLARATION: Method =
        Method(Cow::Borrowed("signatureToSignatureDeclaration"));
    pub const TYPE_TO_STRING: Method = Method(Cow::Borrowed("typeToString"));
    pub const SYMBOL_TO_STRING: Method = Method(Cow::Borrowed("symbolToString"));
    pub const SYMBOL_TO_ENTITY_NAME: Method = Method(Cow::Borrowed("symbolToEntityName"));
    pub const SYMBOL_TO_EXPRESSION: Method = Method(Cow::Borrowed("symbolToExpression"));
    pub const SYMBOL_TO_PARAMETER_DECLARATION: Method =
        Method(Cow::Borrowed("symbolToParameterDeclaration"));
    pub const SYMBOL_TO_TYPE_PARAMETER_DECLARATIONS: Method =
        Method(Cow::Borrowed("symbolToTypeParameterDeclarations"));
    pub const TYPE_PARAMETER_TO_DECLARATION: Method =
        Method(Cow::Borrowed("typeParameterToDeclaration"));
    pub const INDEX_INFO_TO_INDEX_SIGNATURE_DECLARATION: Method =
        Method(Cow::Borrowed("indexInfoToIndexSignatureDeclaration"));
    pub const TYPE_PREDICATE_TO_STRING: Method = Method(Cow::Borrowed("typePredicateToString"));
    pub const SIGNATURE_TO_STRING: Method = Method(Cow::Borrowed("signatureToString"));
    pub const IS_CONTEXT_SENSITIVE: Method = Method(Cow::Borrowed("isContextSensitive"));
    pub const GET_RETURN_TYPE_OF_SIGNATURE: Method =
        Method(Cow::Borrowed("getReturnTypeOfSignature"));
    pub const GET_REST_TYPE_OF_SIGNATURE: Method = Method(Cow::Borrowed("getRestTypeOfSignature"));
    pub const GET_TYPE_PREDICATE_OF_SIGNATURE: Method =
        Method(Cow::Borrowed("getTypePredicateOfSignature"));
    pub const GET_BASE_TYPES: Method = Method(Cow::Borrowed("getBaseTypes"));
    pub const GET_PROPERTIES_OF_TYPE: Method = Method(Cow::Borrowed("getPropertiesOfType"));
    pub const GET_APPARENT_PROPERTIES_OF_TYPE: Method =
        Method(Cow::Borrowed("getApparentPropertiesOfType"));
    pub const GET_APPARENT_TYPE: Method = Method(Cow::Borrowed("getApparentType"));
    // ts#63899
    pub const GET_REDUCED_TYPE: Method = Method(Cow::Borrowed("getReducedType"));
    pub const GET_PROPERTY_OF_TYPE: Method = Method(Cow::Borrowed("getPropertyOfType"));
    // ts#64264 (MethodGetIndexTypeOfTypeByKind is not ported: ts#64408
    // removes it)
    pub const GET_TYPE_OF_PROPERTY_OF_TYPE: Method =
        Method(Cow::Borrowed("getTypeOfPropertyOfType"));
    pub const GET_INDEX_INFO_OF_TYPE: Method = Method(Cow::Borrowed("getIndexInfoOfType"));
    pub const GET_INDEX_INFOS_OF_TYPE: Method = Method(Cow::Borrowed("getIndexInfosOfType"));
    pub const GET_CONSTRAINT_OF_TYPE_PARAMETER: Method =
        Method(Cow::Borrowed("getConstraintOfTypeParameter"));
    pub const GET_DEFAULT_FROM_TYPE_PARAMETER: Method =
        Method(Cow::Borrowed("getDefaultFromTypeParameter"));
    pub const GET_BASE_CONSTRAINT_OF_TYPE: Method =
        Method(Cow::Borrowed("getBaseConstraintOfType"));
    pub const GET_TYPE_ARGUMENTS: Method = Method(Cow::Borrowed("getTypeArguments"));
    // tsgo#3881
    pub const GET_IMPORT_ADDER_EDITS: Method = Method(Cow::Borrowed("getImportAdderEdits"));
    pub const GET_TRUE_TYPE_OF_CONDITIONAL_TYPE: Method =
        Method(Cow::Borrowed("getTrueTypeOfConditionalType"));
    pub const GET_FALSE_TYPE_OF_CONDITIONAL_TYPE: Method =
        Method(Cow::Borrowed("getFalseTypeOfConditionalType"));
    pub const GET_CONSTANT_VALUE: Method = Method(Cow::Borrowed("getConstantValue"));
    pub const GET_SIGNATURE_FROM_DECLARATION: Method =
        Method(Cow::Borrowed("getSignatureFromDeclaration"));
    pub const GET_EXPORT_SPECIFIER_LOCAL_TARGET: Method =
        Method(Cow::Borrowed("getExportSpecifierLocalTargetSymbol"));
    pub const GET_ALIASED_SYMBOL: Method = Method(Cow::Borrowed("getAliasedSymbol"));
    pub const GET_IMMEDIATE_ALIASED_SYMBOL: Method =
        Method(Cow::Borrowed("getImmediateAliasedSymbol"));
    // ts#63945
    pub const GET_TARGET_SYMBOL: Method = Method(Cow::Borrowed("getTargetSymbol"));
    // ts#64598
    pub const GET_MERGED_SYMBOL: Method = Method(Cow::Borrowed("getMergedSymbol"));
    pub const GET_ROOT_SYMBOLS: Method = Method(Cow::Borrowed("getRootSymbols"));
    pub const GET_SYMBOL_OF_NODE: Method = Method(Cow::Borrowed("getSymbolOfNode"));
    pub const GET_SYMBOL_OF_DECLARATION_FOR_CHECKER: Method =
        Method(Cow::Borrowed("getSymbolOfDeclarationForChecker"));
    pub const GET_PARENT_OF_SYMBOL_FOR_CHECKER: Method =
        Method(Cow::Borrowed("getParentOfSymbolForChecker"));
    // ts#64264
    pub const GET_EXPORT_SYMBOL_OF_SYMBOL_FOR_CHECKER: Method =
        Method(Cow::Borrowed("getExportSymbolOfSymbolForChecker"));
    pub const GET_FULLY_QUALIFIED_NAME: Method = Method(Cow::Borrowed("getFullyQualifiedName"));
    pub const GET_EXPORTS_OF_MODULE: Method = Method(Cow::Borrowed("getExportsOfModule"));
    pub const GET_MEMBER_IN_MODULE_EXPORTS: Method =
        Method(Cow::Borrowed("getMemberInModuleExports"));
    pub const GET_JS_DOC_TAGS: Method = Method(Cow::Borrowed("getJsDocTags"));
    pub const GET_DOCUMENTATION_COMMENT: Method = Method(Cow::Borrowed("getDocumentationComment"));
    pub const IS_ARRAY_TYPE: Method = Method(Cow::Borrowed("isArrayType"));
    // ts#64080: MethodIsTupleType is gone; TypeResponse.IsTupleType replaces it.
    // ts#63943
    pub const IS_READONLY_SYMBOL: Method = Method(Cow::Borrowed("isReadonlySymbol"));
    pub const IS_IMPLEMENTATION_OF_OVERLOAD: Method =
        Method(Cow::Borrowed("isImplementationOfOverload"));
    pub const GET_PROPERTY_SYMBOL_OF_DESTRUCTURING_ASSIGNMENT: Method =
        Method(Cow::Borrowed("getPropertySymbolOfDestructuringAssignment"));
    pub const GET_AMBIENT_MODULES: Method = Method(Cow::Borrowed("getAmbientModules"));

    // Reference methods
    pub const GET_REFERENCES_TO_SYMBOL_IN_FILE: Method =
        Method(Cow::Borrowed("getReferencesToSymbolInFile"));
    pub const GET_REFERENCED_SYMBOLS_FOR_NODE: Method =
        Method(Cow::Borrowed("getReferencedSymbolsForNode"));
    pub const GET_SIGNATURE_USAGES: Method = Method(Cow::Borrowed("getSignatureUsages"));

    // Language service methods
    pub const GET_COMPLETIONS_AT_POSITION: Method =
        Method(Cow::Borrowed("getCompletionsAtPosition"));
    // ts#64681
    pub const FORMAT_NODE_FOR_INSERTION: Method = Method(Cow::Borrowed("formatNodeForInsertion"));

    // Diagnostic methods
    pub const GET_SYNTACTIC_DIAGNOSTICS: Method = Method(Cow::Borrowed("getSyntacticDiagnostics"));
    pub const GET_BIND_DIAGNOSTICS: Method = Method(Cow::Borrowed("getBindDiagnostics"));
    pub const GET_SEMANTIC_DIAGNOSTICS: Method = Method(Cow::Borrowed("getSemanticDiagnostics"));
    pub const GET_SUGGESTION_DIAGNOSTICS: Method =
        Method(Cow::Borrowed("getSuggestionDiagnostics"));
    pub const GET_DECLARATION_DIAGNOSTICS: Method =
        Method(Cow::Borrowed("getDeclarationDiagnostics"));
    pub const GET_PROGRAM_DIAGNOSTICS: Method = Method(Cow::Borrowed("getProgramDiagnostics"));
    pub const GET_GLOBAL_DIAGNOSTICS: Method = Method(Cow::Borrowed("getGlobalDiagnostics"));
    pub const GET_CONFIG_FILE_PARSING_DIAGNOSTICS: Method =
        Method(Cow::Borrowed("getConfigFileParsingDiagnostics"));

    // Printer methods
    pub const PRINT_NODE: Method = Method(Cow::Borrowed("printNode"));
    // tsgo#4699
    pub const EMIT: Method = Method(Cow::Borrowed("emit"));
    pub const EMIT_TO_STRING: Method = Method(Cow::Borrowed("emitToString"));
    pub const GET_JAVA_SCRIPT_EMIT: Method = Method(Cow::Borrowed("getJavaScriptEmit"));
    pub const GET_DECLARATION_EMIT: Method = Method(Cow::Borrowed("getDeclarationEmit"));

    // Intrinsic type getters
    pub const GET_ANY_TYPE: Method = Method(Cow::Borrowed("getAnyType"));
    pub const GET_STRING_TYPE: Method = Method(Cow::Borrowed("getStringType"));
    pub const GET_NUMBER_TYPE: Method = Method(Cow::Borrowed("getNumberType"));
    pub const GET_BOOLEAN_TYPE: Method = Method(Cow::Borrowed("getBooleanType"));
    pub const GET_VOID_TYPE: Method = Method(Cow::Borrowed("getVoidType"));
    pub const GET_UNDEFINED_TYPE: Method = Method(Cow::Borrowed("getUndefinedType"));
    pub const GET_NULL_TYPE: Method = Method(Cow::Borrowed("getNullType"));
    pub const GET_NEVER_TYPE: Method = Method(Cow::Borrowed("getNeverType"));
    pub const GET_UNKNOWN_TYPE: Method = Method(Cow::Borrowed("getUnknownType"));
    pub const GET_BIG_INT_TYPE: Method = Method(Cow::Borrowed("getBigIntType"));
    pub const GET_ES_SYMBOL_TYPE: Method = Method(Cow::Borrowed("getESSymbolType"));
    pub const GET_NON_PRIMITIVE_TYPE: Method = Method(Cow::Borrowed("getNonPrimitiveType"));

    // Well-known per-checker symbols
    pub const GET_WELL_KNOWN_SYMBOLS: Method = Method(Cow::Borrowed("getWellKnownSymbols"));

    // Well-known per-checker signatures
    pub const GET_WELL_KNOWN_SIGNATURES: Method = Method(Cow::Borrowed("getWellKnownSignatures"));

    // Profiling methods
    pub const START_CPU_PROFILE: Method = Method(Cow::Borrowed("startCPUProfile"));
    pub const STOP_CPU_PROFILE: Method = Method(Cow::Borrowed("stopCPUProfile"));
    pub const SAVE_HEAP_PROFILE: Method = Method(Cow::Borrowed("saveHeapProfile"));
}

// InitializeResponse is returned by the initialize method.
// Go: proto.go:273 InitializeResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InitializeResponse {
    // CaseSensitivity determines how the host file system compares paths.
    // ts#64159: replaces UseCaseSensitiveFileNames. PORT: Go
    // `tspath.CaseSensitivity` (a uint8: 0 insensitive, 1 sensitive,
    // tspath/path.go:1006) is `CaseSensitivity`.
    pub case_sensitivity: CaseSensitivity,
    // CurrentDirectory is the server's current working directory.
    pub current_directory: String,
}

json_struct!("api" InitializeResponse {
    case_sensitivity: "caseSensitivity" plain,
    current_directory: "currentDirectory" plain,
});

// Go: tspath/path.go:1003 CaseSensitivity (ts#64159)
// PORT: the port keeps a bool for case sensitivity (bump D plan section 3,
// behavior only); the API answers Go's number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaseSensitivity(pub u8);

impl CaseSensitivity {
    pub const INSENSITIVE: CaseSensitivity = CaseSensitivity(0);
    pub const SENSITIVE: CaseSensitivity = CaseSensitivity(1);

    pub fn from_use_case_sensitive_file_names(case_sensitive: bool) -> CaseSensitivity {
        if case_sensitive {
            CaseSensitivity::SENSITIVE
        } else {
            CaseSensitivity::INSENSITIVE
        }
    }
}

goport_cell::shape_newtype!(Json, CaseSensitivity, "tspath.CaseSensitivity");

// DocumentIdentifier identifies a document by either a file name (plain string) or a URI object.
// On the wire it is string | { uri: string }.
//
// @example
//
// Using a file name:
//
//	project.program.getSourceFile("/path/to/file.ts");
//
// Using a URI:
//
//	project.program.getSourceFile({ uri: "file:///path/to/file.ts" });
// Go: proto.go:284 DocumentIdentifier
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentIdentifier {
    pub file_name: String,
    pub uri: lsproto::DocumentUri,
}

// Go: proto.go:187 UnmarshalJSONFrom
// Go: proto.go:337 (*DocumentIdentifier).UnmarshalJSONFrom
// ts#64159: an empty file name, an object with no uri and a uri that is
// not a non-empty string are errors; other members are skipped whole.
impl Custom<Json> for DocumentIdentifier {
    const NAME: &'static str = "api.DocumentIdentifier";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        json_shape::write_object(
            enc,
            &[
                ("fileName", OMIT_EMPTY, Ref::new(&self.file_name)),
                ("uri", OMIT_EMPTY, Ref::new(&self.uri)),
            ],
        )
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let error = |text: String| Err(SemanticError::method(ErrorPos::After, text));
        // PORT: Go reports a method error at the start of the value
        // (`/openFiles/0`, not `/openFiles/0/uri`). The port reports it after
        // the value, so an error inside the object first reads the rest of
        // the object.
        let finish_object = |dec: &mut JsonDecoder<'_>, value_pending: bool| {
            if value_pending {
                dec.skip_value()?;
            }
            while dec.peek_kind() != b'}' {
                dec.read_token()?;
                dec.skip_value()?;
            }
            dec.read_token().map(|_| ())
        };
        *self = DocumentIdentifier::default();
        // Try reading as a plain string first
        let tok = dec.read_token()?;
        match tok.kind() {
            b'"' => {
                if token_string(&tok).is_empty() {
                    return error("DocumentIdentifier: file name must not be empty".to_string());
                }
                self.file_name = token_string(&tok);
                Ok(())
            }
            b'{' => {
                let mut found_uri = false;
                while dec.peek_kind() != b'}' {
                    let key = dec.read_token()?;
                    if key.kind() != b'"' {
                        return error(format!(
                            "DocumentIdentifier: expected object field name, got {}",
                            kind_string(key.kind())
                        ));
                    }
                    if token_string(&key) == "uri" {
                        if found_uri {
                            finish_object(dec, true)?;
                            return error(format!(
                                "DocumentIdentifier: duplicate field {}",
                                crate::gostd::strconv::quote(&token_string(&key))
                            ));
                        }
                        let val = dec.read_value()?;
                        if !val.starts_with(b"\"") || val == b"\"\"" {
                            finish_object(dec, false)?;
                            return error(
                                "DocumentIdentifier: uri must be a non-empty string".to_string(),
                            );
                        }
                        // The URI rules of the language server.
                        if let Err(err) = unmarshal_root(val, &mut self.uri) {
                            finish_object(dec, false)?;
                            return error(err.to_string());
                        }
                        found_uri = true;
                    } else {
                        dec.skip_value()?;
                    }
                }
                // Consume the closing brace
                dec.read_token()?;
                if !found_uri {
                    return error("DocumentIdentifier: object must contain uri".to_string());
                }
                Ok(())
            }
            // Go wraps the error of the method with the type (one token
            // was read).
            _ => error(format!(
                "DocumentIdentifier: expected string or object, got {}",
                kind_string(tok.kind())
            )),
        }
    }
}
goport_cell::shape_custom!(Json, DocumentIdentifier);

// Go jsontext `Token.String`: the unquoted text of a string token, else the
// raw JSON text of the token.
fn token_string(tok: &JsonToken) -> String {
    match tok {
        JsonToken::Null => "null".to_string(),
        JsonToken::False => "false".to_string(),
        JsonToken::True => "true".to_string(),
        JsonToken::String(s) => s.clone(),
        JsonToken::Number(raw) => raw.clone(),
        JsonToken::BeginObject => "{".to_string(),
        JsonToken::EndObject => "}".to_string(),
        JsonToken::BeginArray => "[".to_string(),
        JsonToken::EndArray => "]".to_string(),
    }
}

// Go jsontext `Kind.String` (the `%v` text of a token kind).
fn kind_string(k: u8) -> String {
    match k {
        b'n' => "null".to_string(),
        b'f' => "false".to_string(),
        b't' => "true".to_string(),
        b'"' => "string".to_string(),
        b'0' => "number".to_string(),
        b'{' => "{".to_string(),
        b'}' => "}".to_string(),
        b'[' => "[".to_string(),
        b']' => "]".to_string(),
        _ => format!(
            "<invalid jsontext.Kind: {}>",
            crate::frontend::json_ext::quote_rune(&[k])
        ),
    }
}

impl DocumentIdentifier {
    // Go: proto.go:353 ToFileName
    // ts#64159: a file name is rooted against `cwd` (Go
    // `tspath.ToRootedFilePath`). The Go N function ToAbsoluteFileName
    // (proto.go:344 at 673a5f17d713) is removed by ts#64159: this is it.
    // An empty file name (a missing field) or a URL name with a query or
    // fragment is a Go panic (`to_rooted_path`).
    pub fn to_file_name(&self, cwd: &str) -> String {
        if !self.uri.0.is_empty() {
            return self.uri.file_name();
        }
        super::to_rooted_path(&self.file_name, cwd)
    }

    // Go: proto.go:363 ToURI
    // ToURI returns the document URI for this identifier. An explicitly provided URI
    // is returned as-is; a file name is first normalized to an absolute path against
    // cwd before being converted to a URI.
    pub fn to_uri(&self, cwd: &str) -> lsproto::DocumentUri {
        if !self.uri.0.is_empty() {
            return self.uri.clone();
        }
        lsconv::file_name_to_document_uri(&self.to_file_name(cwd))
    }

    // Go: proto.go:351 String
    pub fn string(&self) -> String {
        if !self.uri.0.is_empty() {
            return self.uri.0.clone();
        }
        self.file_name.clone()
    }
}

// Go `%v` of a DocumentIdentifier calls its String method.
impl std::fmt::Display for DocumentIdentifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.string())
    }
}

// FileNotifications describes changes to files that have occurred on the host
// file system, used to notify the session to reload cached files and reevaluate
// tsconfig.json `include` globs. Either InvalidateAll is true (discard all caches)
// or Changed/Created/Deleted list individual documents.
// Go: proto.go FileNotifications (ts#64204; was APIFileChanges)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileNotifications {
    pub invalidate_all: bool,
    pub changed: Vec<DocumentIdentifier>,
    pub created: Vec<DocumentIdentifier>,
    pub deleted: Vec<DocumentIdentifier>,
}

json_struct!("api" FileNotifications {
    invalidate_all: "invalidateAll" omitempty,
    changed: "changed" omitempty,
    created: "created" omitempty,
    deleted: "deleted" omitempty,
});

// SnapshotRequestChangesParams describes project, file, and program changes to apply
// while creating or updating a snapshot.
// Go: proto.go SnapshotRequestChangesParams (ts#64204, ts#64319, ts#64374)
// PORT: Go `[]*CreateSnapshotProgramParams` can hold nil elements (a JSON
// `null`), which the session rejects, so they are `Vec<Option<..>>`. Go
// `CreatePrograms != nil` (an empty array included) is `Some`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotRequestChangesParams {
    // OpenProjects lists tsconfig.json files to open/load in the new snapshot.
    pub open_projects: Vec<DocumentIdentifier>,
    // CloseProjects lists tsconfig.json files to release in the new snapshot.
    // A project is only unloaded once every API client that opened it closes it.
    pub close_projects: Vec<DocumentIdentifier>,
    // OpenFiles lists files to open in the new snapshot, mirroring LSP's
    // textDocument/didOpen. For each file, ancestor directories are searched for a
    // tsconfig that contains it; if found, that configured project is loaded and
    // becomes the file's default project. Otherwise the file is loaded into the
    // inferred project (e.g. a node_modules d.ts not in any project's import graph).
    // If a file cannot be loaded into any project, the request fails.
    pub open_files: Option<Vec<DocumentIdentifier>>,
    // CloseFiles lists files to release in the new snapshot. A file is only fully
    // closed once every API client that opened it closes it.
    pub close_files: Vec<DocumentIdentifier>,
    // CreatePrograms describes synthetic programs to create in the snapshot.
    pub create_programs: Option<Vec<Option<CreateSnapshotProgramParams>>>,
    // ReconfigurePrograms replaces the configuration of existing synthetic programs.
    pub reconfigure_programs: Vec<Option<ReconfigureSnapshotProgramParams>>,
    // RemovePrograms lists synthetic project handles to remove from the snapshot.
    pub remove_programs: Vec<project::SyntheticProjectID>,
    // EnsurePrograms identifies projects whose programs should be updated if dirty,
    // or all contained projects when true.
    pub ensure_programs: Option<EnsurePrograms>,
}

json_struct!("api" SnapshotRequestChangesParams {
    open_projects: "openProjects" omitempty,
    close_projects: "closeProjects" omitempty,
    open_files: "openFiles" omitempty,
    close_files: "closeFiles" omitempty,
    create_programs: "createPrograms" omitempty,
    reconfigure_programs: "reconfigurePrograms" omitempty,
    remove_programs: "removePrograms" omitempty,
    ensure_programs: "ensurePrograms" omitempty,
});

// Go: proto.go EnsurePrograms (ts#64204, ts#64319)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnsurePrograms {
    pub all: bool,
    pub projects: Vec<project::ID>,
}

impl Custom<Json> for EnsurePrograms {
    const NAME: &'static str = "api.EnsurePrograms";

    // PORT: Go has no marshaler for `EnsurePrograms`, so it marshals by the v2
    // default struct rule: the untagged fields keep their Go names.
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        json_shape::write_object(
            enc,
            &[
                ("All", 0, Ref::new(&self.all)),
                ("Projects", 0, Ref::new(&self.projects)),
            ],
        )
    }

    // Go: proto.go EnsurePrograms.UnmarshalJSONFrom (ts#64204)
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let value = dec.read_value()?;
        if value == b"true" {
            self.all = true;
            return Ok(());
        }
        if value.first() != Some(&b'[') {
            return Err(SemanticError::method(
                ErrorPos::After,
                "ensurePrograms must be true or an array of project IDs",
            ));
        }
        crate::frontend::json::json_unmarshal(value, &mut self.projects, &[])
    }
}
goport_cell::shape_custom!(Json, EnsurePrograms);

// CreateSnapshotParams are the parameters for creating a new independent snapshot.
// Go: proto.go CreateSnapshotParams (ts#64204, ts#64115)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateSnapshotParams {
    pub snapshot_request_changes_params: SnapshotRequestChangesParams,
    // UserPreferences configures language service behavior in the new snapshot.
    // ts#64554 (Go N' api/proto.go:443). PORT: Go nil is `None`.
    pub user_preferences: Option<crate::ls::lsutil::UserPreferences>,
    // PrepareAutoImports identifies the file whose auto-import indexes should be ready in the new snapshot.
    // ts#64554 (Go N' api/proto.go:445)
    pub prepare_auto_imports: Option<DocumentIdentifier>,
    // FileNotifications describes host file system changes to invalidate while creating the snapshot.
    pub file_notifications: Option<FileNotifications>,
    // FileSystem supplies file contents and directory listings for the new snapshot.
    // A full filesystem is canonical and total. A filesystem layer is checked
    // before falling back to the base snapshot or host filesystem.
    pub file_system: Option<requestfilesystem::RequestFileSystem>,
}

json_struct!("api" CreateSnapshotParams {
    snapshot_request_changes_params: "" inline,
    user_preferences: "userPreferences" omitempty,
    prepare_auto_imports: "prepareAutoImports" omitempty,
    file_notifications: "fileNotifications" omitempty,
    file_system: "fileSystem" omitempty,
});

// Go: tsoptions/rawcompileroptions.go:16 RawCompilerOptions (ts#64159)
// RawCompilerOptions is the JSON/API representation of compiler options.
// Filesystem paths remain strings until Finalize resolves them against a base
// directory and constructs a CompilerOptions with typed path guarantees.
// PORT: Go keeps it in tsoptions; the port keeps it with the API protocol, its
// only user. Go `Finalize` is `tsoptions::finalize_raw_compiler_options` on
// `values`. A value is the Go `any` of its JSON (`json_value_to_go_any`): an
// object is a Go `map[string]any` (`GoMap`), except a "paths" object, which
// is an ordered map (`Map`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawCompilerOptions {
    pub values: IndexMap<String, tsoptions::CompilerOptionsValue>,
}

// Go: tsoptions/rawcompileroptions.go:32 (*RawCompilerOptions).UnmarshalJSONFrom
// PORT: a pointer field (`Option`) is `None` for null before this runs, as in
// Go. Go reports the non-object error at the value after it skips the rest of
// it; the port skips the value first.
impl Custom<Json> for RawCompilerOptions {
    const NAME: &'static str = "tsoptions.RawCompilerOptions";

    // Go: tsoptions/rawcompileroptions.go:25 (*RawCompilerOptions).MarshalJSONTo
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        self.values.marshal_json_to(enc)
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        match dec.peek_kind() {
            b'n' => {
                dec.read_token()?;
                return Ok(());
            }
            b'{' => {}
            _ => {
                dec.skip_value()?;
                return Err(SemanticError::method(
                    ErrorPos::After,
                    "cannot unmarshal non-object JSON value into RawCompilerOptions",
                ));
            }
        }
        dec.read_token()?;
        while dec.peek_kind() != b'}' {
            let mut key = String::new();
            json_unmarshal_decode(dec, &mut key)?;
            let paths = key == "paths" && dec.peek_kind() == b'{';
            let mut value = LspAny::Null;
            json_unmarshal_decode(dec, &mut value)?;
            let value = match value {
                // Go :52-57: `*collections.OrderedMap[string, any]`, whose
                // values are Go `any` (collections/ordered_map.go:291-300).
                LspAny::Object(paths_map) if paths => tsoptions::CompilerOptionsValue::Map(
                    paths_map
                        .iter()
                        .map(|(key, value)| (key.clone(), json_value_to_go_any(value)))
                        .collect(),
                ),
                value => json_value_to_go_any(&value),
            };
            self.values.insert(key, value);
        }
        dec.read_token()?;
        Ok(())
    }
}
goport_cell::shape_custom!(Json, RawCompilerOptions);

// Go json v2 decode into `any` (go1.27.1 encoding/json/v2 arshal_any.go:64
// unmarshalValueAny): null, bool, float64, string, `[]any` and
// `map[string]any` (`GoMap`).
fn json_value_to_go_any(value: &LspAny) -> tsoptions::CompilerOptionsValue {
    use crate::frontend::tsoptions::CompilerOptionsValue;
    match value {
        LspAny::Array(array) => {
            CompilerOptionsValue::List(array.iter().map(json_value_to_go_any).collect())
        }
        LspAny::Object(object) => CompilerOptionsValue::GoMap(
            object
                .iter()
                .map(|(key, value)| (key.clone(), json_value_to_go_any(value)))
                .collect(),
        ),
        value => json_value_to_any(value),
    }
}

// Go: proto.go:454 CreateSnapshotProgramParams (ts#64204, ts#64324, ts#64159)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateSnapshotProgramParams {
    pub root_files: Vec<DocumentIdentifier>,
    // Go `json:"-"`: options set in code. The session uses them when
    // `compiler_options_input` is `None`.
    pub compiler_options: CompilerOptions,
    // ts#64159: Go `CompilerOptionsInput`, the JSON "compilerOptions".
    pub compiler_options_input: Option<RawCompilerOptions>,
    pub options: Option<CreateProgramOptions>,
}

json_struct!("api" CreateSnapshotProgramParams {
    root_files: "rootFiles" plain,
    compiler_options_input: "compilerOptions" plain,
    options: "options" omitempty,
} skip { compiler_options });

// Go: proto.go:461 ReconfigureSnapshotProgramParams (ts#64204, ts#64319, ts#64324, ts#64159)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReconfigureSnapshotProgramParams {
    pub id: project::SyntheticProjectID,
    pub root_files: Vec<DocumentIdentifier>,
    // Go `json:"-"` (see `CreateSnapshotProgramParams`).
    pub compiler_options: CompilerOptions,
    // ts#64159: Go `CompilerOptionsInput`, the JSON "compilerOptions".
    pub compiler_options_input: Option<RawCompilerOptions>,
    pub options: Option<CreateProgramOptions>,
}

json_struct!("api" ReconfigureSnapshotProgramParams {
    id: "id" plain,
    root_files: "rootFiles" plain,
    compiler_options_input: "compilerOptions" plain,
    options: "options" omitempty,
} skip { compiler_options });

// UpdateSnapshotParams are the parameters for deriving a snapshot from an existing one.
// Go: proto.go UpdateSnapshotParams (ts#64204)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateSnapshotParams {
    pub snapshot: SnapshotID,
    pub changes: Option<CreateSnapshotParams>,
}

json_struct!("api" UpdateSnapshotParams {
    snapshot: "snapshot" plain,
    changes: "changes" omitempty,
});

// Go: proto.go GetCurrentLanguageServerSnapshotParams (ts#64204)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetCurrentLanguageServerSnapshotParams {
    pub base_snapshot: SnapshotID,
    pub changes: Option<LanguageServerSnapshotChanges>,
}

json_struct!("api" GetCurrentLanguageServerSnapshotParams {
    base_snapshot: "baseSnapshot" omitempty,
    changes: "changes" omitempty,
});

// LanguageServerSnapshotChanges describes API-driven changes to adopt into the
// language server's canonical state.
// Go: proto.go LanguageServerSnapshotChanges (ts#64204)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LanguageServerSnapshotChanges {
    pub snapshot_request_changes_params: SnapshotRequestChangesParams,
}

json_struct!("api" LanguageServerSnapshotChanges {
    snapshot_request_changes_params: "" inline,
});

// Go: proto.go CreateProgramOptions (ts#63950, ts#64324)
// PORT: Go `[]*core.ProjectReference` elements are never nil here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateProgramOptions {
    pub project_references: Option<Vec<ProjectReference>>,
    pub config_file_parsing_diagnostics: Vec<DiagnosticResponse>,
    // ts#64299
    pub module_resolver: ModuleResolverID,
}

json_struct!("api" CreateProgramOptions {
    project_references: "projectReferences" omitempty,
    config_file_parsing_diagnostics: "configFileParsingDiagnostics" omitempty,
    module_resolver: "moduleResolver" omitempty,
});

// Go: proto.go ModuleResolutionFallback (ts#64299)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleResolutionFallback(pub Cow<'static, str>);

impl ModuleResolutionFallback {
    pub const RESOLVE: ModuleResolutionFallback =
        ModuleResolutionFallback(Cow::Borrowed("resolve"));
    pub const UNRESOLVED: ModuleResolutionFallback =
        ModuleResolutionFallback(Cow::Borrowed("unresolved"));
}

goport_cell::shape_newtype!(
    Json,
    ModuleResolutionFallback,
    "api.ModuleResolutionFallback"
);

// Go: proto.go ResolutionMode (ts#64299): `type ResolutionMode core.ModuleKind`.
// PORT: named `ResolutionMode` as in Go; it is not the core alias
// (`crate::options::ResolutionMode`), which api code outside this file names
// `ModuleKind`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ResolutionMode(pub i32);

goport_cell::shape_newtype!(Json, ResolutionMode, "api.ResolutionMode");

// Go: proto.go ModuleResolutionSpec (ts#64299)
// PORT: Go `[]*ModuleResolutionEntry` elements can be nil (JSON `null`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModuleResolutionSpec {
    pub fallback: ModuleResolutionFallback,
    pub entries: Vec<Option<ModuleResolutionEntry>>,
}

json_struct!("api" ModuleResolutionSpec {
    fallback: "fallback" plain,
    entries: "entries" plain,
});

// Go: proto.go ModuleResolutionEntry (ts#64299)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModuleResolutionEntry {
    pub module_name: String,
    pub containing_directory: Option<DocumentIdentifier>,
    pub resolution_mode: Option<ResolutionMode>,
    pub result: Option<StaticModuleResolution>,
}

json_struct!("api" ModuleResolutionEntry {
    module_name: "moduleName" plain,
    containing_directory: "containingDirectory" omitempty,
    resolution_mode: "resolutionMode" omitempty,
    result: "result" plain,
});

// Go: proto.go StaticModuleResolution (ts#64299)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StaticModuleResolution {
    pub resolved_file_name: Option<DocumentIdentifier>,
    pub original_path: Option<DocumentIdentifier>,
    pub package_id: Option<PackageId>,
}

json_struct!("api" StaticModuleResolution {
    resolved_file_name: "resolvedFileName" omitempty,
    original_path: "originalPath" omitempty,
    package_id: "packageId" omitempty,
});

// Go: proto.go CreateModuleResolverParams (ts#64299)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateModuleResolverParams {
    pub compiler_options: CompilerOptions,
    pub module_resolutions: Option<ModuleResolutionSpec>,
    pub resolve_module_name_callback: String,
}

json_struct!("api" CreateModuleResolverParams {
    compiler_options: "compilerOptions" plain,
    module_resolutions: "moduleResolutions" omitempty,
    resolve_module_name_callback: "resolveModuleNameCallback" omitempty,
});

// Go: proto.go:567 CompilerOptionsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompilerOptionsParams {
    pub compiler_options: CompilerOptions,
}

json_struct!("api" CompilerOptionsParams {
    compiler_options: "compilerOptions" plain,
});

// Go: proto.go ReleaseModuleResolverParams (ts#64299)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReleaseModuleResolverParams {
    pub resolver: ModuleResolverID,
}

json_struct!("api" ReleaseModuleResolverParams {
    resolver: "resolver" plain,
});

// Go: proto.go ResolveModuleNameParams (ts#64299)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolveModuleNameParams {
    pub snapshot: SnapshotID,
    pub in_progress_snapshot: u64,
    pub resolver: ModuleResolverID,
    pub module_name: String,
    pub containing_directory: DocumentIdentifier,
    pub resolution_mode: Option<ResolutionMode>,
}

json_struct!("api" ResolveModuleNameParams {
    snapshot: "snapshot" omitempty,
    in_progress_snapshot: "inProgressSnapshot" omitempty,
    resolver: "resolver" plain,
    module_name: "moduleName" plain,
    containing_directory: "containingDirectory" plain,
    resolution_mode: "resolutionMode" omitempty,
});

// Go: proto.go:584 ResolveTypeReferenceDirectiveParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolveTypeReferenceDirectiveParams {
    pub snapshot: SnapshotID,
    pub in_progress_snapshot: u64,
    pub resolver: ModuleResolverID,
    pub type_reference_directive_name: String,
    pub containing_file: DocumentIdentifier,
    pub resolution_mode: Option<ResolutionMode>,
}

json_struct!("api" ResolveTypeReferenceDirectiveParams {
    snapshot: "snapshot" omitempty,
    in_progress_snapshot: "inProgressSnapshot" omitempty,
    resolver: "resolver" plain,
    type_reference_directive_name: "typeReferenceDirectiveName" plain,
    containing_file: "containingFile" plain,
    resolution_mode: "resolutionMode" omitempty,
});

// Go: proto.go:593 ResolveTypeReferenceDirectiveResult
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolveTypeReferenceDirectiveResult {
    pub resolved_type_reference_directive: Option<ResolvedTypeReferenceDirective>,
    // Trace is provided when compilerOptions.traceResolution is true.
    pub trace: Vec<String>,
}

json_struct!("api" ResolveTypeReferenceDirectiveResult {
    resolved_type_reference_directive: "resolvedTypeReferenceDirective" omitempty,
    trace: "trace" omitempty,
});

// Go: proto.go ResolveModuleNameCallbackParams (ts#64299)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolveModuleNameCallbackParams {
    pub module_name: String,
    pub containing_directory: String,
    pub resolution_mode: Option<ResolutionMode>,
    pub snapshot: Option<SnapshotID>,
    pub in_progress_snapshot: Option<u64>,
}

json_struct!("api" ResolveModuleNameCallbackParams {
    module_name: "moduleName" plain,
    containing_directory: "containingDirectory" plain,
    resolution_mode: "resolutionMode" omitempty,
    snapshot: "snapshot" omitempty,
    in_progress_snapshot: "inProgressSnapshot" omitempty,
});

// Go: proto.go ResolveModuleNameResult (ts#64299)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolveModuleNameResult {
    pub resolved_module: Option<ResolvedModule>,
    // Trace is provided when compilerOptions.traceResolution is true.
    pub trace: Vec<String>,
}

json_struct!("api" ResolveModuleNameResult {
    resolved_module: "resolvedModule" omitempty,
    trace: "trace" omitempty,
});

// ProjectFileChanges describes what source files changed within a single project.
// Go: proto.go:528 ProjectFileChanges
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectFileChanges {
    // ChangedFiles lists source file paths whose content differs.
    pub changed_files: Vec<tspath::Path>,
    // DeletedFiles lists source file paths removed from the project's program.
    pub deleted_files: Vec<tspath::Path>,
}

json_struct!("api" ProjectFileChanges {
    changed_files: "changedFiles" omitempty,
    deleted_files: "deletedFiles" omitempty,
});

// SnapshotChanges describes what changed between a response base and a new
// snapshot. Changes are reported per-project so clients
// can track cache refs at the (snapshot, project) level.
// Go: proto.go SnapshotChanges (ts#64204, ts#64319)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotChanges {
    // ChangedProjects maps project handles to the file changes within that project.
    // Projects not listed here (and not in RemovedProjects) are unchanged.
    // PORT: Go map order is random; the port writes insertion order. Go values
    // are never nil pointers, so the map holds values.
    pub changed_projects: IndexMap<project::ID, ProjectFileChanges>,
    // RemovedProjects lists project handles that were present in the previous
    // snapshot but absent from the new one.
    pub removed_projects: Vec<project::ID>,
}

json_struct!("api" SnapshotChanges {
    changed_projects: "changedProjects" omitempty,
    removed_projects: "removedProjects" omitempty,
});

// CreateSnapshotResponse is returned by createSnapshot.
// Go: proto.go CreateSnapshotResponse (ts#64204; was UpdateSnapshotResponse)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateSnapshotResponse {
    // Snapshot is the handle for the newly created snapshot.
    pub snapshot: SnapshotID,
    // Projects contains all projects when no response base was supplied, or only
    // projects added or replaced relative to that base.
    pub projects: Vec<ProjectResponse>,
    // Changes describes source file differences from the response base.
    pub changes: Option<SnapshotChanges>,
    // Operation describes results correlated with the request that produced the snapshot.
    pub operation: Option<SnapshotOperationResponse>,
}

json_struct!("api" CreateSnapshotResponse {
    snapshot: "snapshot" plain,
    projects: "projects" plain,
    changes: "changes" omitempty,
    operation: "operation" plain,
});

// Go: proto.go SnapshotOperationResponse (ts#64204, ts#64319)
// PORT: Go `*[]T` with `omitzero`: `None` is the nil pointer (omitted);
// `Some(vec![])` writes `[]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotOperationResponse {
    pub created_programs: Option<Vec<project::SyntheticProjectID>>,
    pub opened_files: Option<Vec<OpenedFileOperationResult>>,
}

json_struct!("api" SnapshotOperationResponse {
    created_programs: "createdPrograms" omitzero,
    opened_files: "openedFiles" omitzero,
});

// Go: proto.go OpenedFileOperationResult (ts#64204, ts#64319)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenedFileOperationResult {
    pub project: project::ID,
}

json_struct!("api" OpenedFileOperationResult {
    project: "project" plain,
});

// Go: proto.go:594 unmarshalers
/// The type of the params of each method; `None` for a method without params.
pub static PARAMS: &[(Method, Option<AnyType>)] = &[
    // ts#63937
    (
        Method::BATCH_REQUESTS,
        Some(AnyType::of::<BatchRequestsParams>()),
    ),
    (Method::RELEASE, Some(AnyType::of::<ReleaseParams>())),
    // ts#64158
    (
        Method::CREATE_BUILD_ORCHESTRATOR,
        Some(AnyType::of::<CreateBuildOrchestratorParams>()),
    ),
    (
        Method::DISPOSE_BUILD_ORCHESTRATOR,
        Some(AnyType::of::<DisposeBuildOrchestratorParams>()),
    ),
    (Method::BUILD, Some(AnyType::of::<BuildParams>())),
    (Method::BUILD_REFERENCES, Some(AnyType::of::<BuildParams>())),
    (Method::CLEAN_BUILD, Some(AnyType::of::<CleanBuildParams>())),
    (
        Method::CLEAN_REFERENCES,
        Some(AnyType::of::<CleanBuildParams>()),
    ),
    // ts#64434
    (
        Method::RELEASE_SOURCE_FILE,
        Some(AnyType::of::<ReleaseSourceFileParams>()),
    ),
    // ts#64518
    (
        Method::RETAIN_SOURCE_FILE,
        Some(AnyType::of::<RetainSourceFileParams>()),
    ),
    (
        Method::GET_CACHED_SOURCE_FILE,
        Some(AnyType::of::<GetCachedSourceFileParams>()),
    ),
    // ts#64571
    (
        Method::GET_SYMBOL_OF_DECLARATION,
        Some(AnyType::of::<GetSymbolOfDeclarationParams>()),
    ),
    (Method::INITIALIZE, None),
    (Method::GET_DEFAULT_FORMAT_CODE_SETTINGS, None),
    // ts#64204
    (
        Method::CREATE_SNAPSHOT,
        Some(AnyType::of::<CreateSnapshotParams>()),
    ),
    (
        Method::UPDATE_SNAPSHOT,
        Some(AnyType::of::<UpdateSnapshotParams>()),
    ),
    (
        Method::GET_CURRENT_LANGUAGE_SERVER_SNAPSHOT,
        Some(AnyType::of::<GetCurrentLanguageServerSnapshotParams>()),
    ),
    // ts#64299
    (
        Method::CREATE_MODULE_RESOLVER,
        Some(AnyType::of::<CreateModuleResolverParams>()),
    ),
    (
        Method::RELEASE_MODULE_RESOLVER,
        Some(AnyType::of::<ReleaseModuleResolverParams>()),
    ),
    (
        Method::RESOLVE_MODULE_NAME,
        Some(AnyType::of::<ResolveModuleNameParams>()),
    ),
    (
        Method::RESOLVE_TYPE_REFERENCE_DIRECTIVE,
        Some(AnyType::of::<ResolveTypeReferenceDirectiveParams>()),
    ),
    (
        Method::GET_EFFECTIVE_TYPE_ROOTS,
        Some(AnyType::of::<CompilerOptionsParams>()),
    ),
    (
        Method::GET_TS_BUILD_INFO_EMIT_OUTPUT_FILE_PATH,
        Some(AnyType::of::<CompilerOptionsParams>()),
    ),
    (
        Method::PARSE_COMMAND_LINE,
        Some(AnyType::of::<ParseCommandLineParams>()),
    ),
    (
        Method::READ_CONFIG_FILE,
        Some(AnyType::of::<ReadConfigFileParams>()),
    ),
    (
        Method::PARSE_CONFIG_FILE_TEXT_TO_JSON,
        Some(AnyType::of::<ParseConfigFileTextToJsonParams>()),
    ),
    (
        Method::PARSE_JSON_CONFIG_FILE,
        Some(AnyType::of::<ParseJsonConfigFileContentParams>()),
    ),
    (
        Method::PARSE_CONFIG_FILE,
        Some(AnyType::of::<ParseConfigFileParams>()),
    ),
    // ts#64216
    (
        Method::CREATE_SOURCE_FILE,
        Some(AnyType::of::<CreateSourceFileParams>()),
    ),
    (
        Method::CREATE_SOURCE_FILE_FROM_FILE,
        Some(AnyType::of::<CreateSourceFileFromFileParams>()),
    ),
    // tsgo#4849
    (
        Method::TRANSPILE_MODULE,
        Some(AnyType::of::<TranspileParams>()),
    ),
    (
        Method::TRANSPILE_MODULE_FROM_FILE,
        Some(AnyType::of::<TranspileFromFileParams>()),
    ),
    (
        Method::TRANSPILE_DECLARATION,
        Some(AnyType::of::<TranspileParams>()),
    ),
    (
        Method::TRANSPILE_DECLARATION_FROM_FILE,
        Some(AnyType::of::<TranspileFromFileParams>()),
    ),
    (
        Method::GET_DEFAULT_PROJECT_FOR_FILE,
        Some(AnyType::of::<GetDefaultProjectForFileParams>()),
    ),
    (
        Method::GET_SOURCE_FILE,
        Some(AnyType::of::<GetSourceFileParams>()),
    ),
    (
        Method::GET_SOURCE_FILE_NAMES,
        Some(AnyType::of::<GetSourceFileNamesParams>()),
    ),
    (
        Method::GET_PROGRAM_STATISTICS,
        Some(AnyType::of::<GetProjectDiagnosticsParams>()),
    ),
    (
        Method::GET_SOURCE_FILE_METADATA,
        Some(AnyType::of::<GetSourceFileParams>()),
    ),
    // ts#64292
    (
        Method::GET_MODE_FOR_USAGE_LOCATION,
        Some(AnyType::of::<GetModeForUsageLocationParams>()),
    ),
    (
        Method::GET_MODE_FOR_RESOLUTION_AT_INDEX,
        Some(AnyType::of::<GetModeForResolutionAtIndexParams>()),
    ),
    // ts#64247
    (
        Method::GET_RESOLVED_MODULE,
        Some(AnyType::of::<GetResolvedModuleParams>()),
    ),
    (
        Method::GET_RESOLVED_MODULE_FROM_MODULE_SPECIFIER,
        Some(AnyType::of::<GetResolvedModuleFromModuleSpecifierParams>()),
    ),
    (
        Method::GET_RESOLVED_TYPE_REFERENCE_DIRECTIVE,
        Some(AnyType::of::<GetResolvedTypeReferenceDirectiveParams>()),
    ),
    (
        Method::GET_RESOLVED_TYPE_REFERENCE_DIRECTIVE_FROM_REFERENCE,
        Some(AnyType::of::<
            GetResolvedTypeReferenceDirectiveFromReferenceParams,
        >()),
    ),
    (
        Method::GET_CONFIG_FILE_NAMES,
        Some(AnyType::of::<GetProjectDiagnosticsParams>()),
    ),
    (
        Method::GET_CONFIG_SOURCE_FILE,
        Some(AnyType::of::<GetSourceFileParams>()),
    ),
    (
        Method::GET_SYMBOL_AT_POSITION,
        Some(AnyType::of::<GetSymbolAtPositionParams>()),
    ),
    (
        Method::GET_SYMBOLS_AT_POSITIONS,
        Some(AnyType::of::<GetSymbolsAtPositionsParams>()),
    ),
    (
        Method::GET_SYMBOL_AT_LOCATION,
        Some(AnyType::of::<GetSymbolAtLocationParams>()),
    ),
    (
        Method::GET_SYMBOLS_AT_LOCATIONS,
        Some(AnyType::of::<GetSymbolsAtLocationsParams>()),
    ),
    (
        Method::GET_SYMBOL_OF_SOURCE_FILE,
        Some(AnyType::of::<GetSymbolOfSourceFileParams>()),
    ),
    (
        Method::GET_SYMBOLS_OF_SOURCE_FILES,
        Some(AnyType::of::<GetSymbolsOfSourceFilesParams>()),
    ),
    (
        Method::GET_TYPE_OF_SYMBOL,
        Some(AnyType::of::<GetTypeOfSymbolParams>()),
    ),
    (
        Method::GET_TYPES_OF_SYMBOLS,
        Some(AnyType::of::<GetTypesOfSymbolsParams>()),
    ),
    (
        Method::GET_DECLARED_TYPE_OF_SYMBOL,
        Some(AnyType::of::<GetTypeOfSymbolParams>()),
    ),
    // ts#63956
    (
        Method::GET_NON_MISSING_TYPE_OF_SYMBOL,
        Some(AnyType::of::<GetTypeOfSymbolParams>()),
    ),
    (
        Method::RESOLVE_NAME,
        Some(AnyType::of::<ResolveNameParams>()),
    ),
    (
        Method::GET_SYMBOLS_IN_SCOPE,
        Some(AnyType::of::<GetSymbolsInScopeParams>()),
    ),
    (
        Method::GET_SIGNATURES_OF_TYPE,
        Some(AnyType::of::<GetSignaturesOfTypeParams>()),
    ),
    (
        Method::GET_RESOLVED_SIGNATURE,
        Some(AnyType::of::<GetResolvedSignatureParams>()),
    ),
    (
        Method::GET_TYPE_AT_LOCATION,
        Some(AnyType::of::<GetTypeAtLocationParams>()),
    ),
    (
        Method::GET_TYPE_AT_LOCATIONS,
        Some(AnyType::of::<GetTypeAtLocationsParams>()),
    ),
    (
        Method::GET_TYPE_AT_POSITION,
        Some(AnyType::of::<GetTypeAtPositionParams>()),
    ),
    (
        Method::GET_TYPES_AT_POSITIONS,
        Some(AnyType::of::<GetTypesAtPositionsParams>()),
    ),
    (
        Method::GET_PARENT_OF_SYMBOL,
        Some(AnyType::of::<GetSymbolPropertyParams>()),
    ),
    (
        Method::GET_MEMBERS_OF_SYMBOL,
        Some(AnyType::of::<GetSymbolPropertyParams>()),
    ),
    (
        Method::GET_EXPORTS_OF_SYMBOL,
        Some(AnyType::of::<GetSymbolPropertyParams>()),
    ),
    (
        Method::GET_EXPORT_SYMBOL_OF_SYMBOL,
        Some(AnyType::of::<GetSymbolPropertyParams>()),
    ),
    (
        Method::GET_SYMBOL_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_TARGET_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_FRESH_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_REGULAR_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_ORIGIN_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_TYPES_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_TYPE_PARAMETERS_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_OUTER_TYPE_PARAMETERS_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_LOCAL_TYPE_PARAMETERS_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    // ts#64264
    (
        Method::GET_THIS_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_ALIAS_TYPE_ARGUMENTS_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_ALIAS_SYMBOL_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_OBJECT_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_INDEX_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_CHECK_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_EXTENDS_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_BASE_TYPE_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_CONSTRAINT_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    // ts#64397
    (
        Method::GET_TYPE_PARAMETER_OF_MAPPED_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_CONSTRAINT_TYPE_OF_MAPPED_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_NAME_TYPE_OF_MAPPED_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_TEMPLATE_TYPE_OF_MAPPED_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_ROOT_OF_CONDITIONAL_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_TRUE_TYPE_OF_CONDITIONAL_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_FALSE_TYPE_OF_CONDITIONAL_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_TYPE_PARAMETERS_OF_SIGNATURE,
        Some(AnyType::of::<GetSignaturePropertyParams>()),
    ),
    (
        Method::GET_TYPE_ARGUMENTS_FOR_RESOLVED_SIGNATURE,
        Some(AnyType::of::<GetSignaturePropertyParams>()),
    ),
    (
        Method::GET_PARAMETERS_OF_SIGNATURE,
        Some(AnyType::of::<GetSignaturePropertyParams>()),
    ),
    (
        Method::GET_THIS_PARAMETER_OF_SIGNATURE,
        Some(AnyType::of::<GetSignaturePropertyParams>()),
    ),
    (
        Method::GET_TARGET_OF_SIGNATURE,
        Some(AnyType::of::<GetSignaturePropertyParams>()),
    ),
    (
        Method::GET_CONTEXTUAL_TYPE,
        Some(AnyType::of::<GetContextualTypeParams>()),
    ),
    (
        Method::IS_OPTIONAL_PARAMETER,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_TYPE_OF_ASSIGNMENT_PATTERN,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::IS_VALID_PROPERTY_ACCESS,
        Some(AnyType::of::<IsValidPropertyAccessParams>()),
    ),
    (
        Method::GET_SYMBOLS_OF_PARAMETER_PROPERTY_DECLARATION,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    // ts#64264
    (
        Method::GET_CONTEXTUAL_TYPE_FOR_ARGUMENT,
        Some(AnyType::of::<GetContextualTypeForArgumentParams>()),
    ),
    (
        Method::GET_AWAITED_TYPE,
        Some(AnyType::of::<CheckerTypeParams>()),
    ),
    (
        Method::GET_BASE_TYPE_OF_LITERAL_TYPE,
        Some(AnyType::of::<GetBaseTypeOfLiteralTypeParams>()),
    ),
    (
        Method::GET_NON_NULLABLE_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_NULLABLE_TYPE,
        Some(AnyType::of::<GetNullableTypeParams>()),
    ),
    (
        Method::GET_STRING_LITERAL_TYPE,
        Some(AnyType::of::<GetStringLiteralTypeParams>()),
    ),
    (
        Method::GET_NUMBER_LITERAL_TYPE,
        Some(AnyType::of::<GetNumberLiteralTypeParams>()),
    ),
    (
        Method::GET_BIG_INT_LITERAL_TYPE,
        Some(AnyType::of::<GetBigIntLiteralTypeParams>()),
    ),
    (
        Method::GET_FALSE_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_TRUE_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_JSX_INTRINSIC_TAG_NAMES_AT,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_PRIVATE_IDENTIFIER_PROPERTY_OF_TYPE,
        Some(AnyType::of::<GetPrivateIdentifierPropertyOfTypeParams>()),
    ),
    (
        Method::GET_TYPE_FROM_TYPE_NODE,
        Some(AnyType::of::<GetTypeFromTypeNodeParams>()),
    ),
    (
        Method::GET_WIDENED_TYPE,
        Some(AnyType::of::<GetWidenedTypeParams>()),
    ),
    (
        Method::GET_PARAMETER_TYPE,
        Some(AnyType::of::<GetParameterTypeParams>()),
    ),
    (
        Method::GET_TYPE_PARAMETER_AT_POSITION,
        Some(AnyType::of::<GetParameterTypeParams>()),
    ),
    (
        Method::IS_ARRAY_LIKE_TYPE,
        Some(AnyType::of::<IsArrayLikeTypeParams>()),
    ),
    (
        Method::IS_TYPE_ASSIGNABLE_TO,
        Some(AnyType::of::<IsTypeAssignableToParams>()),
    ),
    (
        Method::GET_SHORTHAND_ASSIGNMENT_VALUE_SYMBOL,
        Some(AnyType::of::<GetTypeAtLocationParams>()),
    ),
    (
        Method::GET_TYPE_OF_SYMBOL_AT_LOCATION,
        Some(AnyType::of::<GetTypeOfSymbolAtLocationParams>()),
    ),
    (
        Method::TYPE_TO_TYPE_NODE,
        Some(AnyType::of::<TypeToTypeNodeParams>()),
    ),
    (
        Method::SIGNATURE_TO_SIGNATURE_DECLARATION,
        Some(AnyType::of::<SignatureToSignatureDeclarationParams>()),
    ),
    (
        Method::TYPE_TO_STRING,
        Some(AnyType::of::<TypeToTypeNodeParams>()),
    ),
    (
        Method::SYMBOL_TO_STRING,
        Some(AnyType::of::<SymbolToStringParams>()),
    ),
    (
        Method::SYMBOL_TO_ENTITY_NAME,
        Some(AnyType::of::<SymbolToNodeParams>()),
    ),
    (
        Method::SYMBOL_TO_EXPRESSION,
        Some(AnyType::of::<SymbolToNodeParams>()),
    ),
    (
        Method::SYMBOL_TO_PARAMETER_DECLARATION,
        Some(AnyType::of::<SymbolToDeclarationParams>()),
    ),
    (
        Method::SYMBOL_TO_TYPE_PARAMETER_DECLARATIONS,
        Some(AnyType::of::<SymbolToDeclarationParams>()),
    ),
    (
        Method::TYPE_PARAMETER_TO_DECLARATION,
        Some(AnyType::of::<TypeToTypeNodeParams>()),
    ),
    (
        Method::INDEX_INFO_TO_INDEX_SIGNATURE_DECLARATION,
        Some(AnyType::of::<IndexInfoToIndexSignatureDeclarationParams>()),
    ),
    (
        Method::TYPE_PREDICATE_TO_STRING,
        Some(AnyType::of::<TypePredicateToStringParams>()),
    ),
    (
        Method::SIGNATURE_TO_STRING,
        Some(AnyType::of::<SignatureToStringParams>()),
    ),
    (
        Method::IS_CONTEXT_SENSITIVE,
        Some(AnyType::of::<GetContextualTypeParams>()),
    ),
    (
        Method::GET_RETURN_TYPE_OF_SIGNATURE,
        Some(AnyType::of::<GetSignaturePropertyParams>()),
    ),
    (
        Method::GET_REST_TYPE_OF_SIGNATURE,
        Some(AnyType::of::<CheckerSignatureParams>()),
    ),
    (
        Method::GET_TYPE_PREDICATE_OF_SIGNATURE,
        Some(AnyType::of::<CheckerSignatureParams>()),
    ),
    (
        Method::GET_BASE_TYPES,
        Some(AnyType::of::<CheckerTypeParams>()),
    ),
    (
        Method::GET_PROPERTIES_OF_TYPE,
        Some(AnyType::of::<CheckerTypeParams>()),
    ),
    (
        Method::GET_APPARENT_PROPERTIES_OF_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_APPARENT_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    // ts#63899
    (
        Method::GET_REDUCED_TYPE,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_PROPERTY_OF_TYPE,
        Some(AnyType::of::<GetPropertyOfTypeParams>()),
    ),
    // ts#64264
    (
        Method::GET_TYPE_OF_PROPERTY_OF_TYPE,
        Some(AnyType::of::<GetPropertyOfTypeParams>()),
    ),
    (
        Method::GET_INDEX_INFO_OF_TYPE,
        Some(AnyType::of::<GetIndexInfoOfTypeParams>()),
    ),
    (
        Method::GET_INDEX_INFOS_OF_TYPE,
        Some(AnyType::of::<CheckerTypeParams>()),
    ),
    (
        Method::GET_CONSTRAINT_OF_TYPE_PARAMETER,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_BASE_CONSTRAINT_OF_TYPE,
        Some(AnyType::of::<CheckerTypeParams>()),
    ),
    (
        Method::GET_DEFAULT_FROM_TYPE_PARAMETER,
        Some(AnyType::of::<GetTypePropertyParams>()),
    ),
    (
        Method::GET_TYPE_ARGUMENTS,
        Some(AnyType::of::<CheckerTypeParams>()),
    ),
    (
        Method::GET_IMPORT_ADDER_EDITS,
        Some(AnyType::of::<GetImportAdderEditsParams>()),
    ),
    (
        Method::GET_CONSTANT_VALUE,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_SIGNATURE_FROM_DECLARATION,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_EXPORT_SPECIFIER_LOCAL_TARGET,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_ALIASED_SYMBOL,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::GET_IMMEDIATE_ALIASED_SYMBOL,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    // ts#63945
    (
        Method::GET_TARGET_SYMBOL,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    // ts#64598
    (
        Method::GET_MERGED_SYMBOL,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::GET_ROOT_SYMBOLS,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::GET_SYMBOL_OF_NODE,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_SYMBOL_OF_DECLARATION_FOR_CHECKER,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_PARENT_OF_SYMBOL_FOR_CHECKER,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    // ts#64264
    (
        Method::GET_EXPORT_SYMBOL_OF_SYMBOL_FOR_CHECKER,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::GET_FULLY_QUALIFIED_NAME,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::GET_EXPORTS_OF_MODULE,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::GET_MEMBER_IN_MODULE_EXPORTS,
        Some(AnyType::of::<GetMemberInModuleExportsParams>()),
    ),
    (
        Method::GET_JS_DOC_TAGS,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::GET_DOCUMENTATION_COMMENT,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::IS_ARRAY_TYPE,
        Some(AnyType::of::<CheckerTypeParams>()),
    ),
    // ts#63943
    (
        Method::IS_READONLY_SYMBOL,
        Some(AnyType::of::<CheckerSymbolParams>()),
    ),
    (
        Method::IS_IMPLEMENTATION_OF_OVERLOAD,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_PROPERTY_SYMBOL_OF_DESTRUCTURING_ASSIGNMENT,
        Some(AnyType::of::<CheckerNodeParams>()),
    ),
    (
        Method::GET_AMBIENT_MODULES,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_REFERENCES_TO_SYMBOL_IN_FILE,
        Some(AnyType::of::<GetReferencesToSymbolInFileParams>()),
    ),
    (
        Method::GET_REFERENCED_SYMBOLS_FOR_NODE,
        Some(AnyType::of::<GetReferencedSymbolsForNodeParams>()),
    ),
    (
        Method::GET_SIGNATURE_USAGES,
        Some(AnyType::of::<GetSignatureUsagesParams>()),
    ),
    (
        Method::GET_COMPLETIONS_AT_POSITION,
        Some(AnyType::of::<GetCompletionsAtPositionParams>()),
    ),
    (
        Method::FORMAT_NODE_FOR_INSERTION,
        Some(AnyType::of::<FormatNodeForInsertionParams>()),
    ),
    (Method::PRINT_NODE, Some(AnyType::of::<PrintNodeParams>())),
    // tsgo#4699
    (Method::EMIT, Some(AnyType::of::<EmitParams>())),
    (Method::EMIT_TO_STRING, Some(AnyType::of::<EmitParams>())),
    (
        Method::GET_JAVA_SCRIPT_EMIT,
        Some(AnyType::of::<SelectedFilesEmitParams>()),
    ),
    (
        Method::GET_DECLARATION_EMIT,
        Some(AnyType::of::<SelectedFilesEmitParams>()),
    ),
    (
        Method::GET_ANY_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_STRING_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_NUMBER_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_BOOLEAN_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_VOID_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_UNDEFINED_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_NULL_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_NEVER_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_UNKNOWN_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_BIG_INT_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_ES_SYMBOL_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_NON_PRIMITIVE_TYPE,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_WELL_KNOWN_SYMBOLS,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_WELL_KNOWN_SIGNATURES,
        Some(AnyType::of::<GetIntrinsicTypeParams>()),
    ),
    (
        Method::GET_SYNTACTIC_DIAGNOSTICS,
        Some(AnyType::of::<GetDiagnosticsParams>()),
    ),
    (
        Method::GET_BIND_DIAGNOSTICS,
        Some(AnyType::of::<GetDiagnosticsParams>()),
    ),
    (
        Method::GET_SEMANTIC_DIAGNOSTICS,
        Some(AnyType::of::<GetDiagnosticsParams>()),
    ),
    (
        Method::GET_SUGGESTION_DIAGNOSTICS,
        Some(AnyType::of::<GetDiagnosticsParams>()),
    ),
    (
        Method::GET_DECLARATION_DIAGNOSTICS,
        Some(AnyType::of::<GetDiagnosticsParams>()),
    ),
    (
        Method::GET_PROGRAM_DIAGNOSTICS,
        Some(AnyType::of::<GetProjectDiagnosticsParams>()),
    ),
    (
        Method::GET_GLOBAL_DIAGNOSTICS,
        Some(AnyType::of::<GetProjectDiagnosticsParams>()),
    ),
    (
        Method::GET_CONFIG_FILE_PARSING_DIAGNOSTICS,
        Some(AnyType::of::<GetProjectDiagnosticsParams>()),
    ),
    (
        Method::START_CPU_PROFILE,
        Some(AnyType::of::<ProfileParams>()),
    ),
    (Method::STOP_CPU_PROFILE, None),
    (
        Method::SAVE_HEAP_PROFILE,
        Some(AnyType::of::<ProfileParams>()),
    ),
];

// Go: proto.go:746 ParseConfigFileParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParseConfigFileParams {
    pub file: DocumentIdentifier,
}

json_struct!("api" ParseConfigFileParams {
    file: "file" plain,
});

// Go: proto.go:750 ParseCommandLineParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParseCommandLineParams {
    pub command_line: Vec<String>,
}

json_struct!("api" ParseCommandLineParams {
    command_line: "commandLine" plain,
});

// Go: proto.go:754 ReadConfigFileParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadConfigFileParams {
    pub file: DocumentIdentifier,
}

json_struct!("api" ReadConfigFileParams {
    file: "file" plain,
});

// Go: proto.go:886 ParseConfigFileTextToJsonParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParseConfigFileTextToJsonParams {
    pub file_name: String,
    pub json_text: String,
}

json_struct!("api" ParseConfigFileTextToJsonParams {
    file_name: "fileName" plain,
    json_text: "jsonText" plain,
});

// Go: proto.go:758 ParseJsonConfigFileContentParams
// PORT: Go `JSON packagejson.JSONValue` is `LspAny`. A decoded request value
// must be `Send` (`AnyValue`), and `packagejson::JSONValue` holds `Rc`.
// Both decode a JSON value to the same tree: null, bool, float64, string,
// array, and an object that keeps its member order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParseJsonConfigFileContentParams {
    pub json: LspAny,
    pub config_directory: Option<String>,
    pub config_file_name: Option<DocumentIdentifier>,
}

json_struct!("api" ParseJsonConfigFileContentParams {
    json: "json" plain,
    config_directory: "configDirectory" omitempty,
    config_file_name: "configFileName" omitempty,
});

// Go: proto.go:764 jsonValueToAny
// PORT: Go `any` from the tsoptions JSON code is `CompilerOptionsValue`
// (nil, string, float64, bool, `[]any`, `*collections.OrderedMap`). The
// input is the `LspAny` that stands for `packagejson.JSONValue` (see
// `ParseJsonConfigFileContentParams`); Go's "not present" is `Null` there.
pub fn json_value_to_any(value: &LspAny) -> tsoptions::CompilerOptionsValue {
    use crate::frontend::tsoptions::CompilerOptionsValue;
    match value {
        LspAny::Null => CompilerOptionsValue::Nil,
        LspAny::String(value) => CompilerOptionsValue::String(value.clone()),
        LspAny::Number(value) => CompilerOptionsValue::Number(*value),
        LspAny::Bool(value) => CompilerOptionsValue::Bool(*value),
        LspAny::Array(array) => {
            let mut result = Vec::with_capacity(array.len());
            for child in array {
                result.push(json_value_to_any(child));
            }
            CompilerOptionsValue::List(result)
        }
        LspAny::Object(object) => {
            let mut result = IndexMap::with_capacity(object.len());
            for (key, child) in object {
                result.insert(key.clone(), json_value_to_any(child));
            }
            CompilerOptionsValue::Map(result)
        }
    }
}

// Go: proto.go:821 TranspileOptions (tsgo#4849, ts#64159)
// PORT: Go `*core.CompilerOptions` is `Option<CompilerOptions>` (nil is
// `None`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TranspileOptions {
    // Go `json:"-"`: options set in code. `transpile_output` uses them when
    // `compiler_options_input` is `None`.
    pub compiler_options: Option<CompilerOptions>,
    // ts#64159: Go `CompilerOptionsInput`, the JSON "compilerOptions".
    pub compiler_options_input: Option<RawCompilerOptions>,
    pub file_name: String,
    pub report_diagnostics: bool,
}

json_struct!("api" TranspileOptions {
    compiler_options_input: "compilerOptions" omitempty,
    file_name: "fileName" omitempty,
    report_diagnostics: "reportDiagnostics" omitempty,
} skip { compiler_options });

// Go: proto.go CreateSourceFileOptions (ts#64216)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateSourceFileOptions {
    pub script_kind: ScriptKind,
}

json_struct!("api" CreateSourceFileOptions {
    script_kind: "scriptKind" omitempty,
});

// Go: proto.go CreateSourceFileParams (ts#64216)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateSourceFileParams {
    pub file_name: String,
    pub source_text: String,
    pub options: CreateSourceFileOptions,
}

json_struct!("api" CreateSourceFileParams {
    file_name: "fileName" plain,
    source_text: "sourceText" plain,
    options: "options" plain,
});

// Go: proto.go CreateSourceFileFromFileParams (ts#64216)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateSourceFileFromFileParams {
    pub file_name: String,
    pub options: CreateSourceFileOptions,
}

json_struct!("api" CreateSourceFileFromFileParams {
    file_name: "fileName" plain,
    options: "options" plain,
});

// Go: proto.go:810 TranspileParams (tsgo#4849)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TranspileParams {
    pub input: String,
    pub options: TranspileOptions,
}

json_struct!("api" TranspileParams {
    input: "input" plain,
    options: "options" plain,
});

// Go: proto.go:815 TranspileFromFileParams (tsgo#4849)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TranspileFromFileParams {
    pub file_name: String,
    pub options: TranspileOptions,
}

json_struct!("api" TranspileFromFileParams {
    file_name: "fileName" plain,
    options: "options" plain,
});

// Go: proto.go:820 TranspileOutputResponse (tsgo#4849)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TranspileOutputResponse {
    pub output_text: String,
    pub diagnostics: Vec<DiagnosticResponse>,
    pub source_map_text: String,
}

json_struct!("api" TranspileOutputResponse {
    output_text: "outputText" plain,
    diagnostics: "diagnostics" omitempty,
    source_map_text: "sourceMapText" omitempty,
});

// Go: proto.go BatchRequestsParams (ts#63937)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatchRequestsParams {
    pub requests: Vec<BatchRequest>,
    // ts#64061
    pub continuation_token: String,
    pub max_response_bytes_per_page: i32,
}

json_struct!("api" BatchRequestsParams {
    requests: "requests" plain,
    continuation_token: "continuationToken" omitempty,
    max_response_bytes_per_page: "maxResponseBytesPerPage" omitempty,
});

// Go: proto.go BatchRequest (ts#63937)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatchRequest {
    pub method: Method,
    pub params: JsonValue,
}

json_struct!("api" BatchRequest {
    method: "method" plain,
    params: "params" omitempty,
});

// Go: proto.go BatchRequestsResponse (ts#63937, ts#64061)
// PORT: Go `encodedResponses []json.Value` is `Option`: `None` is nil.
#[derive(Debug, Default)]
pub struct BatchRequestsResponse {
    pub responses: Vec<BatchResponse>,
    pub continuation_token: String,
    pub encoded_responses: Option<Vec<JsonValue>>,
}

impl Custom<Json> for BatchRequestsResponse {
    const NAME: &'static str = "api.BatchRequestsResponse";

    // Go: proto.go BatchRequestsResponse.MarshalJSONTo (ts#64061)
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let responses = match &self.encoded_responses {
            Some(encoded_responses) => Ref::new(encoded_responses),
            None => Ref::new(&self.responses),
        };
        json_shape::write_object(
            enc,
            &[
                ("responses", 0, responses),
                (
                    "continuationToken",
                    OMIT_EMPTY,
                    Ref::new(&self.continuation_token),
                ),
            ],
        )
    }
}
goport_cell::shape_custom!(Json, text_only BatchRequestsResponse);

// Go: proto.go BatchResponse (ts#63937)
// PORT: Go `Result any` is the handler result (`None` is a nil `any`).
#[derive(Debug, Default)]
pub struct BatchResponse {
    pub method: Method,
    pub result: Option<AnyValue>,
    pub error: String,
}

json_struct!("api" BatchResponse {
    method: "method" plain,
    result: "result" plain,
    error: "error" omitempty,
});

// ReleaseParams are the parameters for the release method.
// Go: proto.go:889 ReleaseParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReleaseParams {
    pub snapshot: SnapshotID,
}

json_struct!("api" ReleaseParams {
    snapshot: "snapshot" plain,
});

// Go: proto.go CreateBuildOrchestratorParams (ts#64158)
// PORT: Go embeds `*core.BuildOptions` and `*core.CompilerOptions` with
// JSON names; they decode as the members `buildOptions` and
// `compilerOptions`.
#[derive(Clone, Debug, Default)]
pub struct CreateBuildOrchestratorParams {
    pub root_names: Vec<String>,
    pub cwd: String,
    // Only a subset of these options are exposed  the API
    pub build_options: Option<crate::execute::build::BuildOptions>,
    pub compiler_options: Option<CompilerOptions>,
}

json_struct!("api" CreateBuildOrchestratorParams {
    root_names: "rootNames" plain,
    cwd: "cwd" omitempty,
    build_options: "buildOptions" omitempty,
    compiler_options: "compilerOptions" omitempty,
});

// Go: proto.go CreateBuildOrchestratorResponse (ts#64158)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateBuildOrchestratorResponse {
    pub build_orchestrator_id: BuildOrchestratorID,
}

json_struct!("api" CreateBuildOrchestratorResponse {
    build_orchestrator_id: "buildOrchestratorID" plain,
});

// Go: proto.go DisposeBuildOrchestratorParams (ts#64158)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisposeBuildOrchestratorParams {
    pub build_orchestrator_id: BuildOrchestratorID,
}

json_struct!("api" DisposeBuildOrchestratorParams {
    build_orchestrator_id: "buildOrchestratorID" plain,
});

// Go: proto.go BuildParams (ts#64158)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildParams {
    pub build_orchestrator_id: BuildOrchestratorID,
    pub project: String,
}

json_struct!("api" BuildParams {
    build_orchestrator_id: "buildOrchestratorID" plain,
    project: "project" omitempty,
});

// Go: proto.go BuildResponse (ts#64158)
// PORT: Go `tsc.ExitStatus` is a Go int type; it writes as a number.
#[derive(Clone, Debug, Default)]
pub struct BuildResponse {
    pub status: crate::execute::tsc::ExitStatus,
    pub diagnostics: Vec<DiagnosticResponse>,
    pub statistics: crate::execute::tsc::statistics::Statistics,
}

json_struct!("api" BuildResponse {
    status: "status" plain,
    diagnostics: "diagnostics" omitempty,
    statistics: "statistics" plain,
});

// Go: proto.go CleanBuildParams (ts#64158)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CleanBuildParams {
    pub build_orchestrator_id: BuildOrchestratorID,
    pub project: String,
}

json_struct!("api" CleanBuildParams {
    build_orchestrator_id: "buildOrchestratorID" plain,
    project: "project" omitempty,
});

// Go: proto.go CleanBuildResponse (ts#64158)
#[derive(Clone, Debug, Default)]
pub struct CleanBuildResponse {
    pub status: crate::execute::tsc::ExitStatus,
    pub diagnostics: Vec<DiagnosticResponse>,
    pub statistics: crate::execute::tsc::statistics::Statistics,
    pub files_deleted: Vec<String>,
}

json_struct!("api" CleanBuildResponse {
    status: "status" plain,
    diagnostics: "diagnostics" omitempty,
    statistics: "statistics" plain,
    files_deleted: "filesDeleted" omitempty,
});

// PORT: Go `BuildOrchestrator` (a struct of three func fields, ts#64158)
// is not used by any Go code; it is not ported. Go
// `ConfigFileResponse.BuildOptions` (ts#64158) is never set, so it is
// always omitted and not ported.

// Go: proto.go ReleaseSourceFileParams (ts#64434)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReleaseSourceFileParams {
    pub lease: SourceFileLeaseID,
}

json_struct!("api" ReleaseSourceFileParams {
    lease: "lease" plain,
});

// Go: proto.go:930 SourceFileDescriptor (ts#64518)
// The complete identity of an ordinary cached source file: its parse cache
// key and the node ID of the exact AST that the client saw.
// PORT: ts#64159 types FileName and Path (`tspath.RootedFilePath`,
// `tspath.PathKey`); the port keeps strings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceFileDescriptor {
    pub file_name: String,
    pub path: String,
    pub content_hash: String,
    pub parse_options_key: String,
    pub script_kind: ScriptKind,
    pub node_id: String,
}

json_struct!("api" SourceFileDescriptor {
    file_name: "fileName" plain,
    path: "path" plain,
    content_hash: "contentHash" plain,
    parse_options_key: "parseOptionsKey" plain,
    script_kind: "scriptKind" plain,
    node_id: "nodeId" plain,
});

// Go: proto.go:939 RetainSourceFileParams (ts#64518)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RetainSourceFileParams {
    pub file: SourceFileDescriptor,
}

json_struct!("api" RetainSourceFileParams {
    file: "file" plain,
});

// Go: proto.go:943 RetainSourceFileResponse (ts#64518)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RetainSourceFileResponse {
    pub lease: SourceFileLeaseID,
}

json_struct!("api" RetainSourceFileResponse {
    lease: "lease" plain,
});

// Go: proto.go:949 GetCachedSourceFileParams (ts#64518)
// GetCachedSourceFileParams address an ordinary cached source file by its complete identity,
// independent of any snapshot or lease.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetCachedSourceFileParams {
    pub file: SourceFileDescriptor,
}

json_struct!("api" GetCachedSourceFileParams {
    file: "file" plain,
});

// Go: proto.go:953 GetSymbolOfDeclarationParams (ts#64571)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolOfDeclarationParams {
    pub file: SourceFileDescriptor,
    pub index: u32,
}

json_struct!("api" GetSymbolOfDeclarationParams {
    file: "file" plain,
    index: "index" plain,
});

// Go: proto.go:897 ProfileParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileParams {
    pub dir: String,
}

json_struct!("api" ProfileParams {
    dir: "dir" plain,
});

// Go: proto.go:901 ProfileResult
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileResult {
    pub file: String,
}

json_struct!("api" ProfileResult {
    file: "file" plain,
});

// Go: proto.go:950 ConfigFileResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigFileResponse {
    pub file_names: Vec<String>,
    pub options: Option<CompilerOptions>,
    // Nil is omitted, and an empty list is not.
    pub project_references: Option<Vec<ProjectReference>>,
    pub type_acquisition: Option<crate::frontend::core_ext::TypeAcquisition>,
    pub compile_on_save: Option<bool>,
    pub raw: tsoptions::CompilerOptionsValue,
    pub errors: Vec<DiagnosticResponse>,
}

json_struct!("api" ConfigFileResponse {
    file_names: "fileNames" plain,
    options: "options" plain,
    project_references: "projectReferences" omitzero,
    type_acquisition: "typeAcquisition" omitempty,
    compile_on_save: "compileOnSave" omitempty,
    raw: "raw" omitempty,
    errors: "errors" plain,
});

// Go: proto.go:1123 ProgramStatisticsResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgramStatisticsResponse {
    pub node_count: isize,
    pub identifier_count: isize,
    pub symbol_count: isize,
    pub type_count: u32,
    pub instantiation_count: u32,
    pub relation_cache_sizes: RelationCacheSizes,
}

json_struct!("api" ProgramStatisticsResponse {
    node_count: "nodeCount" plain,
    identifier_count: "identifierCount" plain,
    symbol_count: "symbolCount" plain,
    type_count: "typeCount" plain,
    instantiation_count: "instantiationCount" plain,
    relation_cache_sizes: "relationCacheSizes" plain,
});

// Go: proto.go:961 ReadConfigFileResponse
// PORT: Go `Config any` is `CompilerOptionsValue` (see `json_value_to_any`).
#[derive(Clone, Debug, PartialEq)]
pub struct ReadConfigFileResponse {
    pub config: tsoptions::CompilerOptionsValue,
    pub error: Option<DiagnosticResponse>,
}

json_struct!("api" ReadConfigFileResponse {
    config: "config" plain,
    error: "error" omitempty,
});

// Go: proto.go:966 GetDefaultProjectForFileParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetDefaultProjectForFileParams {
    pub snapshot: SnapshotID,
    pub file: DocumentIdentifier,
}

json_struct!("api" GetDefaultProjectForFileParams {
    snapshot: "snapshot" plain,
    file: "file" plain,
});

// Go: proto.go:1032 ProjectResponse
// ts#64681: no deprecated `rootFiles` and `compilerOptions` (use
// `parsedCommandLine.fileNames` and `parsedCommandLine.options`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectResponse {
    pub id: project::ID,
    // Handle identifies this project's lifetime across snapshots; Id is its logical name.
    pub handle: project::Handle,
    // ts#64159: Go `*tspath.RootedFilePath` with omitempty; only a
    // configured project has it.
    pub config_file_name: Option<String>,
    // ts#63935
    pub current_directory: String,
    // ts#64204
    pub dirty: bool,
    pub parsed_command_line: Option<ConfigFileResponse>,
}

json_struct!("api" ProjectResponse {
    id: "id" plain,
    handle: "handle" plain,
    config_file_name: "configFileName" omitempty,
    current_directory: "currentDirectory" plain,
    dirty: "dirty" plain,
    parsed_command_line: "parsedCommandLine" plain,
});

// Go: proto.go:1040 NewConfigFileResponse
// PORT: Go shares the `*core.CompilerOptions`, `*core.TypeAcquisition` and
// project reference pointers; the response keeps copies (responses cross
// into `AnyValue`, which is `Send`). Go
// `Raw.(*collections.OrderedMap[string, any])` is `CompilerOptionsValue::Map`.
pub fn new_config_file_response(
    parsed_command_line: Option<&tsoptions::ParsedCommandLine>,
) -> Option<ConfigFileResponse> {
    let parsed_command_line = parsed_command_line?;
    let mut compile_on_save = parsed_command_line.compile_on_save;
    if compile_on_save.is_none()
        && let tsoptions::CompilerOptionsValue::Map(raw_config) = &parsed_command_line.raw
        && let Some(tsoptions::CompilerOptionsValue::Bool(value)) = raw_config.get("compileOnSave")
    {
        compile_on_save = Some(*value);
    }
    let compiler_options = parsed_command_line.compiler_options();
    // PORT: Go replaces a nil slice with an empty one; a `Vec` is never nil.
    // Go `p.Errors` holds the TS6059 errors of `CommonSourceDirectory` so
    // far (`errors_with_common_source_directory_errors`).
    let errors =
        new_diagnostic_responses(&parsed_command_line.errors_with_common_source_directory_errors());
    Some(ConfigFileResponse {
        file_names: parsed_command_line.file_names().to_vec(),
        options: Some((**compiler_options).clone()),
        project_references: parsed_command_line
            .has_project_references()
            .then(|| parsed_command_line.project_references().to_vec()),
        type_acquisition: parsed_command_line.type_acquisition().cloned(),
        compile_on_save,
        // ts#64457 (Go N' proto.go:1067). PORT: a nil list in `Raw`
        // marshals as `[]`, as the removed toProtocolJSONValue made it.
        raw: parsed_command_line.raw.clone(),
        errors,
    })
}

// Go: proto.go:1011 toProtocolJSONValue (at 673a5f17d713; removed by
// ts#64457 with the watch options: Go N' passes `Raw` through).

// Go: proto.go:1068 NewProjectResponse
pub fn new_project_response(p: &project::Project) -> ProjectResponse {
    let Some(command_line) = p.command_line.as_ref() else {
        panic!("NewProjectResponse called with unloaded project");
    };
    // ts#64204: the config file name of a configured project only.
    // ts#64159: nil (omitted) for other projects.
    let mut config_file_name = None;
    if p.kind == project::Kind::CONFIGURED {
        config_file_name = Some(p.config_file_name());
    }
    ProjectResponse {
        id: p.id(),
        handle: p.handle(),
        config_file_name,
        // PORT: Go `p.CurrentDirectory()` (ts#63935) returns this field.
        current_directory: p.current_directory.clone(),
        // PORT: Go `p.IsDirty()` returns this field.
        dirty: p.dirty,
        parsed_command_line: new_config_file_response(Some(command_line)),
    }
}

// Go: proto.go:1055 GetSymbolAtPositionParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolAtPositionParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub position: u32,
}

json_struct!("api" GetSymbolAtPositionParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    position: "position" plain,
});

// Go: proto.go:1062 GetSymbolsAtPositionsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolsAtPositionsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub positions: Vec<u32>,
}

json_struct!("api" GetSymbolsAtPositionsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    positions: "positions" plain,
});

// Go: proto.go:1069 GetSymbolOfSourceFileParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolOfSourceFileParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
}

json_struct!("api" GetSymbolOfSourceFileParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
});

// Go: proto.go:1075 GetSymbolsOfSourceFilesParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolsOfSourceFilesParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub files: Vec<DocumentIdentifier>,
}

json_struct!("api" GetSymbolsOfSourceFilesParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    files: "files" plain,
});

// Go: proto.go:1081 GetSymbolAtLocationParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolAtLocationParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
}

json_struct!("api" GetSymbolAtLocationParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
});

// Go: proto.go:1087 GetSymbolsAtLocationsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolsAtLocationsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub locations: Vec<NodeHandle>,
}

json_struct!("api" GetSymbolsAtLocationsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    locations: "locations" plain,
});

// Go: proto.go:1124 SymbolResponse
// ts#64518: `reference` names the symbol and its owner; `parent` and
// `exportSymbol` are compact references.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolResponse {
    pub reference: SymbolReference,
    pub name: String,
    pub flags: u32,
    pub check_flags: u32,
    pub declarations: Vec<NodeHandle>,
    pub value_declaration: NodeHandle,
    pub parent: Option<CompactSymbolReference>,
    pub export_symbol: Option<CompactSymbolReference>,
}

json_struct!("api" SymbolResponse {
    reference: "reference" plain,
    name: "name" plain,
    flags: "flags" plain,
    check_flags: "checkFlags" omitzero,
    declarations: "declarations" omitempty,
    value_declaration: "valueDeclaration" omitempty,
    parent: "parent" omitempty,
    export_symbol: "exportSymbol" omitempty,
});

// Go: proto.go:1135 SymbolOwnerKind (ts#64518)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SymbolOwnerKind(pub u32);

impl SymbolOwnerKind {
    // Go: proto.go:1143
    pub const FILE: SymbolOwnerKind = SymbolOwnerKind(0);
    pub const SNAPSHOT: SymbolOwnerKind = SymbolOwnerKind(1);
}

handle_json!(SymbolOwnerKind "api.SymbolOwnerKind");

// Go: proto.go:1142 SymbolOwner and proto.go:1150 SymbolReference (ts#64518)
// SymbolReference identifies a symbol and its server-resolvable owner.
// PORT: Go `SymbolReference` embeds `SymbolOwner`, whose fields JSON v2
// inlines (`kind`, `file`, `snapshot`, `project`, then `id`). Nothing else
// uses `SymbolOwner`, so the port has one flat struct.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolReference {
    pub kind: SymbolOwnerKind,
    pub file: Option<SourceFileDescriptor>,
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub id: SymbolID,
}

json_struct!("api" SymbolReference {
    kind: "kind" plain,
    file: "file" omitempty,
    snapshot: "snapshot" omitzero,
    project: "project" omitzero,
    id: "id" plain,
});

// Go: proto.go:1159 CompactSymbolReference (ts#64518)
// CompactSymbolReference is embedded in other responses. It identifies a cached
// symbol without repeating its owning file's full descriptor: File is the owning source file's
// node ID, or empty for a symbol owned by the response's snapshot. When the client has not cached
// the symbol, it fetches a full SymbolResponse through the corresponding property method.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompactSymbolReference {
    pub id: SymbolID,
    pub file: String,
}

json_struct!("api" CompactSymbolReference {
    id: "id" plain,
    file: "file" omitempty,
});

// Go: proto.go:1107 symbolHandles (at 673a5f17d713; removed by ts#64518)

// Go: proto.go:1164 GetTypeOfSymbolParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypeOfSymbolParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    // ts#64518
    pub symbol: SymbolReference,
}

json_struct!("api" GetTypeOfSymbolParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbol: "symbol" plain,
});

// Go: proto.go:1170 GetTypesOfSymbolsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypesOfSymbolsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    // ts#64518
    pub symbols: Vec<SymbolReference>,
}

json_struct!("api" GetTypesOfSymbolsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbols: "symbols" plain,
});

// Go: proto.go:1289 ConditionalTypeRootResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConditionalTypeRootResponse {
    // PORT: Go has values here, and no pointer of these two is nil.
    pub check_type: Option<TypeResponse>,
    pub extends_type: Option<TypeResponse>,
    pub is_distributive: bool,
    pub infer_type_parameters: Vec<Option<TypeResponse>>,
    pub outer_type_parameters: Vec<Option<TypeResponse>>,
    pub alias: Option<TypeAliasResponse>,
}

json_struct!("api" ConditionalTypeRootResponse {
    check_type: "checkType" plain,
    extends_type: "extendsType" plain,
    is_distributive: "isDistributive" plain,
    infer_type_parameters: "inferTypeParameters" omitempty,
    outer_type_parameters: "outerTypeParameters" omitempty,
    alias: "alias" omitempty,
});

// Go: proto.go:1298 TypeAliasResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TypeAliasResponse {
    pub symbol: Option<SymbolResponse>,
    pub type_arguments: Vec<Option<TypeResponse>>,
}

json_struct!("api" TypeAliasResponse {
    symbol: "symbol" plain,
    type_arguments: "typeArguments" omitempty,
});

// Go: proto.go:1176 TypeResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TypeResponse {
    pub id: TypeID,
    pub flags: u32,
    pub object_flags: u32,
    // ts#64080
    pub is_tuple_type: bool,

    // Value is literal type data. BigInt literals are encoded as signed decimal
    // strings because JSON cannot represent bigint; absent values are omitted.
    pub value: LspAny,

    // UniqueESSymbolType data
    pub escaped_name: String,

    // UnionType data
    pub origin: TypeID,

    // ObjectType / TypeReference / StringMappingType / IndexType target
    pub target: TypeID,

    // InterfaceType type parameters
    pub type_parameters: Vec<TypeID>,
    pub outer_type_parameters: Vec<TypeID>,
    pub local_type_parameters: Vec<TypeID>,

    // TupleType data
    pub element_flags: Vec<ElementFlags>,
    pub fixed_length: Option<i32>,
    pub tuple_readonly: Option<bool>,
    // ts#64109
    pub labeled_element_declarations: Vec<NodeHandle>,

    // IndexedAccessType data
    pub object_type: TypeID,
    pub index_type: TypeID,

    // ConditionalType data
    pub check_type: TypeID,
    pub extends_type: TypeID,
    pub conditional_root_node: NodeHandle,

    // SubstitutionType data
    pub base_type: TypeID,
    pub subst_constraint: TypeID,

    // MappedType data (ts#64397)
    pub type_parameter: TypeID,
    pub constraint_type: TypeID,
    pub name_type: TypeID,
    pub template_type: TypeID,

    // TemplateLiteralType text segments
    pub texts: Vec<String>,

    // FreshableType data (LiteralType and computed enum types)
    pub fresh_type: TypeID,
    pub regular_type: TypeID,

    // TypeParameter data
    pub is_this_type: bool,

    // InterfaceType data (ts#64264)
    pub this_type: TypeID,

    // IntrinsicType data
    pub intrinsic_name: String,

    // TypeAlias data
    pub alias_type_arguments: Vec<TypeID>,
    // ts#64518
    pub alias_symbol: Option<CompactSymbolReference>,

    // Symbol associated with structured types
    pub symbol: Option<CompactSymbolReference>,
}

json_struct!("api" TypeResponse {
    id: "id" plain,
    flags: "flags" plain,
    object_flags: "objectFlags" omitzero,
    is_tuple_type: "isTupleType" omitzero,
    value: "value" omitzero,
    escaped_name: "escapedName" omitempty,
    origin: "origin" omitzero,
    target: "target" omitzero,
    type_parameters: "typeParameters" omitempty,
    outer_type_parameters: "outerTypeParameters" omitempty,
    local_type_parameters: "localTypeParameters" omitempty,
    element_flags: "elementFlags" omitempty,
    fixed_length: "fixedLength" omitempty,
    tuple_readonly: "readonly" omitempty,
    labeled_element_declarations: "labeledElementDeclarations" omitempty,
    object_type: "objectType" omitzero,
    index_type: "indexType" omitzero,
    check_type: "checkType" omitzero,
    extends_type: "extendsType" omitzero,
    conditional_root_node: "conditionalRootNode" omitempty,
    base_type: "baseType" omitzero,
    subst_constraint: "substConstraint" omitzero,
    type_parameter: "typeParameter" omitzero,
    constraint_type: "constraintType" omitzero,
    name_type: "nameType" omitzero,
    template_type: "templateType" omitzero,
    texts: "texts" omitempty,
    fresh_type: "freshType" omitzero,
    regular_type: "regularType" omitzero,
    is_this_type: "isThisType" omitzero,
    this_type: "thisType" omitzero,
    intrinsic_name: "intrinsicName" omitempty,
    alias_type_arguments: "aliasTypeArguments" omitempty,
    alias_symbol: "aliasSymbol" omitempty,
    symbol: "symbol" omitempty,
});

// Go: proto.go:1242 newTypeResponse
// PORT: Go `checker.IsTupleType` and `checker.IsTupleTypeTarget` are
// methods of the checker here, so this takes `c`.
pub fn new_type_response(c: &Checker, t: TypeId, id: TypeID) -> TypeResponse {
    let mut resp = TypeResponse {
        id,
        flags: t.flags().0,
        ..TypeResponse::default()
    };

    // ts#64518: the symbol and alias symbol references are set by
    // `SnapshotData::new_type_response`.
    if t.alias().is_some() {
        resp.alias_type_arguments = type_handles(&t.alias().type_arguments());
    }

    let flags = t.flags();
    if flags.intersects(TypeFlags::FRESHABLE) {
        let lit = t.as_literal_type();
        if flags.intersects(TypeFlags::LITERAL) {
            resp.value = literal_value_to_json(lit.literal_value().as_ref());
        }
        if lit.fresh_type().plain().is_some() {
            resp.fresh_type = type_handle(lit.fresh_type().plain());
        }
        if lit.regular_type().is_some() {
            resp.regular_type = type_handle(lit.regular_type());
        }
    } else if flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
        resp.escaped_name = escape_all_internal_symbol_names(&t.as_unique_es_symbol_type().name());
    } else if flags.intersects(TypeFlags::OBJECT) {
        resp.object_flags = t.object_flags().0;
        // ts#64080
        resp.is_tuple_type = c.is_tuple_type_exported(t);
        let object_flags = t.object_flags();
        if object_flags.intersects(ObjectFlags::REFERENCE) {
            let reference = t.as_type_reference();
            if c.is_tuple_type_target(t) {
                let tuple = t.as_tuple_type();
                resp.element_flags = tuple.element_flags().to_vec();
                resp.fixed_length = Some(tuple.fixed_length());
                resp.tuple_readonly = Some(tuple.is_readonly());
            }
            if reference.target().is_some() {
                resp.target = type_handle(reference.target());
            }
        }
        if object_flags.intersects(ObjectFlags::CLASS_OR_INTERFACE) {
            let iface = t.as_interface_type();
            resp.type_parameters = type_handles(&iface.type_parameters());
            resp.outer_type_parameters = type_handles(&iface.outer_type_parameters());
            resp.local_type_parameters = type_handles(&iface.local_type_parameters());
            // ts#64264
            if iface.this_type().is_some() {
                resp.this_type = type_handle(iface.this_type());
            }
        }
    } else if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
        // types omitted; fetched via separate request
        if flags.intersects(TypeFlags::UNION) {
            let origin = t.as_union_type().origin();
            if origin.is_some() {
                resp.origin = type_handle(origin);
            }
        }
    } else if flags.intersects(TypeFlags::INDEX) {
        resp.target = type_handle(t.as_index_type().target());
    } else if flags.intersects(TypeFlags::INDEXED_ACCESS) {
        let data = t.as_indexed_access_type();
        resp.object_type = type_handle(data.object_type());
        resp.index_type = type_handle(data.index_type());
    } else if flags.intersects(TypeFlags::CONDITIONAL) {
        let data = t.as_conditional_type();
        resp.check_type = type_handle(data.check_type());
        resp.extends_type = type_handle(data.extends_type());
    } else if flags.intersects(TypeFlags::SUBSTITUTION) {
        let data = t.as_substitution_type();
        resp.base_type = type_handle(data.base_type());
        resp.subst_constraint = type_handle(data.constraint());
    } else if flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
        let tl = t.as_template_literal_type();
        resp.texts = tl.texts().into_iter().map(|s| s.to_string()).collect();
        // types omitted; fetched via separate request
    } else if flags.intersects(TypeFlags::STRING_MAPPING) {
        resp.target = type_handle(t.as_string_mapping_type().target());
    } else if flags.intersects(TypeFlags::TYPE_PARAMETER) {
        resp.is_this_type = t.as_type_parameter().is_this_type();
    } else if flags.intersects(TypeFlags::INTRINSIC) {
        resp.intrinsic_name = t.as_intrinsic_type().name().to_string();
    }

    resp
}

// Go: proto.go:1283 typeHandles
pub fn type_handles(types: &[TypeId]) -> Vec<TypeID> {
    if types.is_empty() {
        return Vec::new();
    }
    let mut handles = Vec::with_capacity(types.len());
    for &t in types {
        handles.push(type_handle(t));
    }
    handles
}

// Go: proto.go:1294 literalValueToJSON
// PORT: the Go `any` value is `Option<&LiteralValue>` (nil is `None`); the
// result holds the same JSON primitive as `LspAny`.
pub fn literal_value_to_json(value: Option<&LiteralValue>) -> LspAny {
    match value {
        Some(LiteralValue::String(v)) => LspAny::String(v.to_string()),
        Some(LiteralValue::Number(v)) => {
            // ts#64241
            if v.is_infinite() {
                if v.0 > 0.0 {
                    return LspAny::String("+Infinity".to_string());
                }
                return LspAny::String("-Infinity".to_string());
            }
            if v.is_nan() {
                return LspAny::String("NaN".to_string());
            }
            LspAny::Number(v.0)
        }
        Some(LiteralValue::Bool(v)) => LspAny::Bool(*v),
        // Encode bigint literals as a signed decimal string (e.g. "-123"); the
        // API client decodes this back into a real bigint. JSON has no bigint.
        Some(LiteralValue::PseudoBigInt(v)) => LspAny::String(v.to_string()),
        None => LspAny::Null,
    }
}

// Go: proto.go:1503 numberLiteralValueFromJSON
// numberLiteralValueFromJSON decodes a request-direction number literal value
// encoded by the API client, reversing literalValueToJSON's NaN/Infinity string
// encoding for the number case (JSON itself cannot represent those values).
pub fn number_literal_value_from_json(value: &LspAny) -> Result<Number, GoError> {
    let invalid = |value: &str| {
        errors::errorf(
            format!(
                "{}: invalid number literal value {value}",
                *ERR_INVALID_REQUEST
            ),
            vec![ERR_INVALID_REQUEST.clone()],
        )
    };
    match value {
        LspAny::Number(v) => Ok(Number(*v)),
        LspAny::String(v) => match v.as_str() {
            "+Infinity" => Ok(Number(f64::INFINITY)),
            "-Infinity" => Ok(Number(f64::NEG_INFINITY)),
            "NaN" => Ok(Number(f64::NAN)),
            _ => Err(invalid(&strconv::quote(v))),
        },
        LspAny::Null => Err(invalid("<nil>")),
        LspAny::Bool(v) => Err(invalid(&v.to_string())),
        // PORT: Go writes the elements.
        LspAny::Array(_) => Err(invalid("[]")),
        LspAny::Object(_) => Err(invalid("map[]")),
    }
}

// Go: proto.go ConstantValueResponse (ts#64241)
// PORT: Go `Value any` holds a JSON primitive (`literalValueToJSON`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConstantValueResponse {
    pub is_number: bool,
    pub value: LspAny,
}

json_struct!("api" ConstantValueResponse {
    is_number: "isNumber" plain,
    value: "value" plain,
});

// Go: proto.go:1364 SignatureResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignatureResponse {
    pub id: SignatureID,
    pub flags: u32,
    pub declaration: NodeHandle,
    pub type_parameters: Vec<TypeID>,
    // ts#64518
    pub parameters: Vec<CompactSymbolReference>,
    pub this_parameter: Option<CompactSymbolReference>,
    pub target: SignatureID,
}

json_struct!("api" SignatureResponse {
    id: "id" plain,
    flags: "flags" omitzero,
    declaration: "declaration" omitempty,
    type_parameters: "typeParameters" omitempty,
    parameters: "parameters" omitempty,
    this_parameter: "thisParameter" omitempty,
    target: "target" omitzero,
});

// Go: proto.go:1335 GetSourceFileParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSourceFileParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
}

json_struct!("api" GetSourceFileParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
});

// Go: proto.go:1341 GetSourceFileNamesParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSourceFileNamesParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
}

json_struct!("api" GetSourceFileNamesParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
});

// Go: proto.go GetModeForUsageLocationParams (ts#64292)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetModeForUsageLocationParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub usage: NodeHandle,
}

json_struct!("api" GetModeForUsageLocationParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    usage: "usage" plain,
});

// Go: proto.go GetModeForResolutionAtIndexParams (ts#64292)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetModeForResolutionAtIndexParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub index: i32,
}

json_struct!("api" GetModeForResolutionAtIndexParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    index: "index" plain,
});

// Go: proto.go GetResolvedModuleParams (ts#64247)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetResolvedModuleParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub module_name: String,
    pub mode: ModuleKind, // Go core.ResolutionMode
}

json_struct!("api" GetResolvedModuleParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    module_name: "moduleName" plain,
    mode: "mode" plain,
});

// Go: proto.go GetResolvedModuleFromModuleSpecifierParams (ts#64247)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetResolvedModuleFromModuleSpecifierParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub module_specifier: NodeHandle,
    pub source_file: Option<DocumentIdentifier>,
}

json_struct!("api" GetResolvedModuleFromModuleSpecifierParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    module_specifier: "moduleSpecifier" plain,
    source_file: "sourceFile" omitempty,
});

// Go: proto.go GetResolvedTypeReferenceDirectiveParams (ts#64247)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetResolvedTypeReferenceDirectiveParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub type_directive_name: String,
    pub mode: ModuleKind, // Go core.ResolutionMode
}

json_struct!("api" GetResolvedTypeReferenceDirectiveParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    type_directive_name: "typeDirectiveName" plain,
    mode: "mode" plain,
});

// Go: proto.go GetResolvedTypeReferenceDirectiveFromReferenceParams (ts#64247)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetResolvedTypeReferenceDirectiveFromReferenceParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub source_file: DocumentIdentifier,
    pub type_directive_name: String,
    pub resolution_mode: ModuleKind, // Go core.ResolutionMode
}

json_struct!("api" GetResolvedTypeReferenceDirectiveFromReferenceParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    source_file: "sourceFile" plain,
    type_directive_name: "typeDirectiveName" plain,
    resolution_mode: "resolutionMode" plain,
});

// Go: proto.go PackageId (ts#64247)
// PORT: `crate::program::PackageId` is Go `module.PackageId`; code outside
// this file names the api one `proto::PackageId`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PackageId {
    pub name: String,
    pub sub_module_name: String,
    pub version: String,
    pub peer_dependencies: String,
}

json_struct!("api" PackageId {
    name: "name" plain,
    sub_module_name: "subModuleName" plain,
    version: "version" plain,
    peer_dependencies: "peerDependencies" plain,
});

// Go: proto.go NewPackageId (ts#64247)
pub fn new_package_id(package_id: &crate::program::PackageId) -> Option<PackageId> {
    if package_id.name.is_empty() {
        return None;
    }
    Some(PackageId {
        name: package_id.name.clone(),
        sub_module_name: package_id.sub_module_name.clone(),
        version: package_id.version.clone(),
        peer_dependencies: package_id.peer_dependencies.clone(),
    })
}

// Go: proto.go ResolvedModule (ts#64247)
// PORT: `crate::program::ResolvedModule` is Go `module.ResolvedModule`; code
// outside this file names the api one `proto::ResolvedModule`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedModule {
    pub resolved_file_name: String,
    pub original_path: String,
    pub extension: String,
    pub resolved_using_ts_extension: bool,
    pub resolved_using_extra_extensions: bool,
    pub package_id: Option<PackageId>,
    pub is_external_library_import: bool,
    pub alternate_result: String,
}

json_struct!("api" ResolvedModule {
    resolved_file_name: "resolvedFileName" plain,
    original_path: "originalPath" omitempty,
    extension: "extension" plain,
    resolved_using_ts_extension: "resolvedUsingTsExtension" omitempty,
    resolved_using_extra_extensions: "resolvedUsingExtraExtensions" omitempty,
    package_id: "packageId" omitempty,
    is_external_library_import: "isExternalLibraryImport" omitempty,
    alternate_result: "alternateResult" omitempty,
});

// Go: proto.go ResolvedTypeReferenceDirective (ts#64247)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedTypeReferenceDirective {
    pub primary: bool,
    pub resolved_file_name: String,
    pub original_path: String,
    pub package_id: Option<PackageId>,
    pub is_external_library_import: bool,
}

json_struct!("api" ResolvedTypeReferenceDirective {
    primary: "primary" plain,
    resolved_file_name: "resolvedFileName" plain,
    original_path: "originalPath" omitempty,
    package_id: "packageId" omitempty,
    is_external_library_import: "isExternalLibraryImport" omitempty,
});

// SourceFileMetadata carries program-stored metadata about a single source file.
// Go: proto.go:1430 SourceFileMetadata
// PORT: Go `core.ResolutionMode` marshals as its int32 value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceFileMetadata {
    pub is_default_library: bool,
    pub is_from_external_library: bool,
    pub package_json_type: String,
    pub package_json_directory: String,
    pub implied_node_format: i32,
}

json_struct!("api" SourceFileMetadata {
    is_default_library: "isDefaultLibrary" plain,
    is_from_external_library: "isFromExternalLibrary" plain,
    package_json_type: "packageJsonType" plain,
    package_json_directory: "packageJsonDirectory" plain,
    implied_node_format: "impliedNodeFormat" plain,
});

// Go: proto.go:1438 ResolveNameParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolveNameParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub name: String,
    pub location: NodeHandle, // Optional: node handle for location context
    pub file: Option<DocumentIdentifier>, // Optional: file for location context (alternative to Location)
    pub position: Option<u32>, // Optional: position in file for location context (with File)
    pub meaning: u32,          // SymbolFlags for what kind of symbol to find
    pub exclude_globals: bool, // Whether to exclude global symbols
}

json_struct!("api" ResolveNameParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    name: "name" plain,
    location: "location" omitempty,
    file: "file" omitempty,
    position: "position" omitempty,
    meaning: "meaning" plain,
    exclude_globals: "excludeGlobals" omitempty,
});

// GetSymbolsInScopeParams are parameters for getSymbolsInScope, which returns
// all symbols visible at a given location.
// Go: proto.go:1451 GetSymbolsInScopeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSymbolsInScopeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle, // Optional: node handle for location context
    pub file: Option<DocumentIdentifier>, // Optional: file for location context (alternative to Location)
    pub position: Option<u32>, // Optional: position in file for location context (with File)
    pub meaning: u32,          // SymbolFlags for what kind of symbols to find
}

json_struct!("api" GetSymbolsInScopeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" omitempty,
    file: "file" omitempty,
    position: "position" omitempty,
    meaning: "meaning" plain,
});

// GetTypePropertyParams is used for all type sub-property endpoints.
// Go: proto.go:1461 GetTypePropertyParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypePropertyParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
}

json_struct!("api" GetTypePropertyParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "objectId" plain,
});

// GetSymbolPropertyParams is used for all symbol sub-property endpoints.
// Go: proto.go:1507 GetSymbolPropertyParams
#[derive(Clone, Debug, Default, PartialEq)]
// ts#64518: only the symbol reference, which names its snapshot and project.
pub struct GetSymbolPropertyParams {
    pub symbol: SymbolReference,
}

json_struct!("api" GetSymbolPropertyParams {
    symbol: "symbol" plain,
});

// GetSignaturePropertyParams is used for all signature sub-property endpoints.
// Go: proto.go:1475 GetSignaturePropertyParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSignaturePropertyParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub signature: SignatureID,
}

json_struct!("api" GetSignaturePropertyParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    signature: "objectId" plain,
});

// GetContextualTypeParams returns the contextual type for a node.
// Go: proto.go:1482 GetContextualTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetContextualTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
}

json_struct!("api" GetContextualTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
});

// Go: proto.go GetContextualTypeForArgumentParams (ts#64264)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetContextualTypeForArgumentParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
    pub index: i32,
}

json_struct!("api" GetContextualTypeForArgumentParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
    index: "index" plain,
});

// GetTypeOfSymbolAtLocationParams returns the narrowed type of a symbol at a specific location.
// Go: proto.go:1533 GetTypeOfSymbolAtLocationParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypeOfSymbolAtLocationParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub symbol: SymbolReference,
    pub location: NodeHandle,
}

json_struct!("api" GetTypeOfSymbolAtLocationParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbol: "symbol" plain,
    location: "location" plain,
});

// GetReferencesToSymbolInFileParams are the parameters for the getReferencesToSymbolInFile method.
// Go: proto.go:1541 GetReferencesToSymbolInFileParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetReferencesToSymbolInFileParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub symbol: SymbolReference,
}

json_struct!("api" GetReferencesToSymbolInFileParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    symbol: "symbol" plain,
});

// GetReferencedSymbolsForNodeParams are the parameters for the getReferencedSymbolsForNode method.
// Go: proto.go:1512 GetReferencedSymbolsForNodeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetReferencedSymbolsForNodeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub node: NodeHandle,
    pub position: i32,
}

json_struct!("api" GetReferencedSymbolsForNodeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    node: "node" plain,
    position: "position" plain,
});

// ReferencedSymbolEntry represents a symbol definition and its references.
// Go: proto.go:1520 ReferencedSymbolEntry
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReferencedSymbolEntry {
    pub definition: NodeHandle,
    pub symbol: Option<SymbolResponse>,
    pub references: Vec<NodeHandle>,
}

json_struct!("api" ReferencedSymbolEntry {
    definition: "definition" plain,
    symbol: "symbol" omitempty,
    references: "references" plain,
});

// GetSignatureUsagesParams are the parameters for the getSignatureUsages method.
// Go: proto.go:1527 GetSignatureUsagesParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSignatureUsagesParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub signature_decl: NodeHandle,
}

json_struct!("api" GetSignatureUsagesParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    signature_decl: "signatureDecl" plain,
});

// SignatureUsageResponse represents a single usage of a signature as a name-call pair.
// Go: proto.go:1534 SignatureUsageResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignatureUsageResponse {
    pub name: NodeHandle,
    pub call: NodeHandle,
}

json_struct!("api" SignatureUsageResponse {
    name: "name" plain,
    call: "call" omitempty,
});

// GetCompletionsAtPositionParams are the parameters for the getCompletionsAtPosition method.
// Go: proto.go:1577 GetCompletionsAtPositionParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetCompletionsAtPositionParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub position: u32,
    pub trigger_character: Option<String>,
    pub include_symbol: bool,
}

json_struct!("api" GetCompletionsAtPositionParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    position: "position" plain,
    trigger_character: "triggerCharacter" omitempty,
    include_symbol: "includeSymbol" omitempty,
});

// FormatNodeForInsertionParams are the parameters for the formatNodeForInsertion method.
// Go: proto.go:1587 FormatNodeForInsertionParams (ts#64681)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormatNodeForInsertionParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier, // target file where the node will be inserted
    pub position: u32, // UTF-16 code-unit offset of the insertion position in the target file
    pub data: String,  // base64-encoded binary AST data for the synthesized node
}

json_struct!("api" FormatNodeForInsertionParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    position: "position" plain,
    data: "data" plain,
});

// CompletionEntryLabelDetailsResponse holds additional label display text for a completion entry.
// Go: proto.go:1550 CompletionEntryLabelDetailsResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompletionEntryLabelDetailsResponse {
    pub detail: Option<String>,
    pub description: Option<String>,
}

json_struct!("api" CompletionEntryLabelDetailsResponse {
    detail: "detail" omitempty,
    description: "description" omitempty,
});

// CompletionEntryResponse represents a single completion item.
// Go: proto.go:1556 CompletionEntryResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompletionEntryResponse {
    pub name: String,
    pub kind: u32,
    pub sort_text: Option<String>,
    pub insert_text: Option<String>,
    pub filter_text: Option<String>,
    pub detail: Option<String>,
    pub label_details: Option<CompletionEntryLabelDetailsResponse>,
    pub symbol: Option<SymbolResponse>,
}

json_struct!("api" CompletionEntryResponse {
    name: "name" plain,
    kind: "kind" omitempty,
    sort_text: "sortText" omitempty,
    insert_text: "insertText" omitempty,
    filter_text: "filterText" omitempty,
    detail: "detail" omitempty,
    label_details: "labelDetails" omitempty,
    symbol: "symbol" omitempty,
});

// CompletionInfoResponse wraps a list of completion entries.
// Go: proto.go:1568 CompletionInfoResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompletionInfoResponse {
    pub is_incomplete: bool,
    pub entries: Vec<CompletionEntryResponse>,
}

json_struct!("api" CompletionInfoResponse {
    is_incomplete: "isIncomplete" plain,
    entries: "entries" plain,
});

// GetIntrinsicTypeParams is used for intrinsic type getters (anyType, stringType, etc.).
// Go: proto.go:1574 GetIntrinsicTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetIntrinsicTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
}

json_struct!("api" GetIntrinsicTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
});

// WellKnownSymbolsResponse carries the handle ids of the per-checker singleton
// symbols (unknown, undefined, arguments) so the client can identify them by id
// without a round-trip on every check.
// Go: proto.go:1582 WellKnownSymbolsResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WellKnownSymbolsResponse {
    pub unknown: SymbolID,
    pub undefined: SymbolID,
    pub arguments: SymbolID,
}

json_struct!("api" WellKnownSymbolsResponse {
    unknown: "unknown" plain,
    undefined: "undefined" plain,
    arguments: "arguments" plain,
});

// WellKnownSignaturesResponse carries the handle id of the per-checker singleton
// unknown signature (the signature the checker yields when a call cannot be
// resolved) so the client can identify it by id without a round-trip on every check.
// Go: proto.go:1591 WellKnownSignaturesResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WellKnownSignaturesResponse {
    pub unknown: SignatureID,
}

json_struct!("api" WellKnownSignaturesResponse {
    unknown: "unknown" plain,
});

// GetBaseTypeOfLiteralTypeParams returns the base type of a literal type.
// Go: proto.go:1596 GetBaseTypeOfLiteralTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetBaseTypeOfLiteralTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
}

json_struct!("api" GetBaseTypeOfLiteralTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
});

// GetNonNullableTypeParams are the parameters for the getNonNullableType method.
// Go: proto.go:1603 GetNonNullableTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetNonNullableTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
}

json_struct!("api" GetNonNullableTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
});

// Go: proto.go:1819 GetNullableTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetNullableTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
    pub flags: i32,
}

json_struct!("api" GetNullableTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
    flags: "flags" plain,
});

// Go: proto.go:1826 GetStringLiteralTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetStringLiteralTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub value: String,
}

json_struct!("api" GetStringLiteralTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    value: "value" plain,
});

// Go: proto.go:1832 GetNumberLiteralTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetNumberLiteralTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    // Value is a JSON number, except JSON cannot represent NaN/Infinity/-Infinity,
    // so the client encodes those as the strings "NaN"/"+Infinity"/"-Infinity"
    // (mirroring literalValueToJSON's response-direction encoding).
    pub value: LspAny,
}

json_struct!("api" GetNumberLiteralTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    value: "value" plain,
});

// Base10Value is the absolute value in base 10 with no leading zeros (empty for zero).
// Go: proto.go:1842 GetBigIntLiteralTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetBigIntLiteralTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub negative: bool,
    pub base10_value: String,
}

json_struct!("api" GetBigIntLiteralTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    negative: "negative" omitempty,
    base10_value: "base10Value" omitempty,
});

// Go: proto.go:1849 GetPrivateIdentifierPropertyOfTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetPrivateIdentifierPropertyOfTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
    pub name: String,
    pub location: NodeHandle,
}

json_struct!("api" GetPrivateIdentifierPropertyOfTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
    name: "name" plain,
    location: "location" plain,
});

// GetTypeFromTypeNodeParams are the parameters for the getTypeFromTypeNode method.
// Go: proto.go:1610 GetTypeFromTypeNodeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypeFromTypeNodeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
}

json_struct!("api" GetTypeFromTypeNodeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
});

// GetWidenedTypeParams are the parameters for the getWidenedType method.
// Go: proto.go:1617 GetWidenedTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetWidenedTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
}

json_struct!("api" GetWidenedTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
});

// GetParameterTypeParams are the parameters for the getParameterType method.
// Go: proto.go:1624 GetParameterTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetParameterTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub signature: SignatureID,
    pub index: i32,
}

json_struct!("api" GetParameterTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    signature: "signature" plain,
    index: "index" plain,
});

// IsArrayLikeTypeParams checks whether a type is array-like.
// Go: proto.go:1632 IsArrayLikeTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IsArrayLikeTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
}

json_struct!("api" IsArrayLikeTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
});

// IsTypeAssignableToParams checks assignability between two types.
// Go: proto.go:1639 IsTypeAssignableToParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IsTypeAssignableToParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub source: TypeID,
    pub target: TypeID,
}

json_struct!("api" IsTypeAssignableToParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    source: "source" plain,
    target: "target" plain,
});

// Go: proto.go:1646 GetSignaturesOfTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetSignaturesOfTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
    pub kind: i32,
}

json_struct!("api" GetSignaturesOfTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
    kind: "kind" plain,
});

// Go: proto.go:1653 GetResolvedSignatureParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetResolvedSignatureParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
}

json_struct!("api" GetResolvedSignatureParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
});

// Go: proto.go:1659 GetTypeAtLocationParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypeAtLocationParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
}

json_struct!("api" GetTypeAtLocationParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
});

// Go: proto.go:1665 GetTypeAtLocationsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypeAtLocationsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub locations: Vec<NodeHandle>,
}

json_struct!("api" GetTypeAtLocationsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    locations: "locations" plain,
});

// Go: proto.go:1671 GetTypeAtPositionParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypeAtPositionParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub position: u32,
}

json_struct!("api" GetTypeAtPositionParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    position: "position" plain,
});

// Go: proto.go:1678 GetTypesAtPositionsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetTypesAtPositionsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub positions: Vec<u32>,
}

json_struct!("api" GetTypesAtPositionsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    positions: "positions" plain,
});

// Go: proto.go:1685 ImportAdderActionKind (tsgo#3881)
// PORT: a Go string type, a newtype as the handles are (see `handle_json!`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImportAdderActionKind(pub String);

handle_json!(ImportAdderActionKind "api.ImportAdderActionKind");

// Go: proto.go:1688 ImportAdderActionKindImportSymbol (tsgo#3881)
pub const IMPORT_ADDER_ACTION_KIND_IMPORT_SYMBOL: &str = "importSymbol";

// Go: proto.go:1737 ImportAdderAction (tsgo#3881)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportAdderAction {
    pub kind: ImportAdderActionKind,
    // ts#64518
    pub symbol: Option<SymbolReference>,
    pub is_valid_type_only_use_site: Option<bool>,
}

json_struct!("api" ImportAdderAction {
    kind: "kind" plain,
    symbol: "symbol" omitempty,
    is_valid_type_only_use_site: "isValidTypeOnlyUseSite" omitempty,
});

// Go: proto.go:1697 GetImportAdderEditsParams (tsgo#3881)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetImportAdderEditsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub file: DocumentIdentifier,
    pub actions: Vec<ImportAdderAction>,
}

json_struct!("api" GetImportAdderEditsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    file: "file" plain,
    actions: "actions" plain,
});

// Go: proto.go:1704 TextEdit (tsgo#3881)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextEdit {
    pub pos: i32,
    pub end: i32,
    pub new_text: String,
}

json_struct!("api" TextEdit {
    pos: "pos" plain,
    end: "end" plain,
    new_text: "newText" plain,
});

// TypeToTypeNodeParams are the parameters for the typeToTypeNode method.
// Go: proto.go:1711 TypeToTypeNodeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TypeToTypeNodeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
    pub location: NodeHandle,
    pub flags: i32,
}

json_struct!("api" TypeToTypeNodeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
    location: "location" omitempty,
    flags: "flags" omitempty,
});

// Go: proto.go:1962 SymbolToStringParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolToStringParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub symbol: SymbolReference,
    pub location: NodeHandle,
    pub meaning: Option<u32>,
    pub flags: Option<u32>,
}

json_struct!("api" SymbolToStringParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbol: "symbol" plain,
    location: "location" omitempty,
    meaning: "meaning" omitempty,
    flags: "flags" omitempty,
});

// Go: proto.go:1971 SymbolToNodeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolToNodeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub symbol: SymbolReference,
    pub meaning: u32,
    pub location: NodeHandle,
    pub flags: u32,
}

json_struct!("api" SymbolToNodeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbol: "symbol" plain,
    meaning: "meaning" plain,
    location: "location" omitempty,
    flags: "flags" omitempty,
});

// Go: proto.go:1980 SignatureToStringParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignatureToStringParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub signature: SignatureID,
    pub location: NodeHandle,
    pub flags: u32,
}

json_struct!("api" SignatureToStringParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    signature: "signature" plain,
    location: "location" omitempty,
    flags: "flags" omitempty,
});

// Go: proto.go:1988 SymbolToDeclarationParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolToDeclarationParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub symbol: SymbolReference,
    pub location: NodeHandle,
    pub flags: u32,
}

json_struct!("api" SymbolToDeclarationParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbol: "symbol" plain,
    location: "location" omitempty,
    flags: "flags" omitempty,
});

// Go: proto.go:1996 IndexInfoToIndexSignatureDeclarationParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexInfoToIndexSignatureDeclarationParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub key_type: TypeID,
    pub value_type: TypeID,
    pub is_readonly: bool,
    pub declaration: NodeHandle,
    pub location: NodeHandle,
    pub flags: u32,
}

json_struct!("api" IndexInfoToIndexSignatureDeclarationParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    key_type: "keyType" plain,
    value_type: "valueType" plain,
    is_readonly: "isReadonly" omitempty,
    declaration: "declaration" omitempty,
    location: "location" omitempty,
    flags: "flags" omitempty,
});

// Go: proto.go:2007 TypePredicateToStringParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TypePredicateToStringParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub kind: i32,
    pub parameter_name: String,
    pub parameter_index: i32,
    pub type_: TypeID,
    pub location: NodeHandle,
    pub flags: Option<u32>,
}

json_struct!("api" TypePredicateToStringParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    kind: "kind" plain,
    parameter_name: "parameterName" omitempty,
    parameter_index: "parameterIndex" omitempty,
    type_: "type" omitempty,
    location: "location" omitempty,
    flags: "flags" omitempty,
});

// SignatureToSignatureDeclarationParams are the parameters for the signatureToSignatureDeclaration method.
// Go: proto.go:1720 SignatureToSignatureDeclarationParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignatureToSignatureDeclarationParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub signature: SignatureID,
    pub kind: i32,
    pub location: NodeHandle,
    pub flags: i32,
}

json_struct!("api" SignatureToSignatureDeclarationParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    signature: "signature" plain,
    kind: "kind" plain,
    location: "location" omitempty,
    flags: "flags" omitempty,
});

// PrintNodeParams are the parameters for the printNode method.
// Go: proto.go:1730 PrintNodeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrintNodeParams {
    pub data: String, // base64-encoded binary AST data
    pub preserve_source_newlines: bool,
    pub never_ascii_escape: bool,
    pub terminate_unterminated_literals: bool,
    // PORT: Go `map[int]*T`. A name that is no number is an error in
    // `node_index_map`, not in the JSON reader.
    pub emit_nodes: IndexMap<String, Option<PrintEmitNode>>,
    // OriginalFiles are the source files containing the nodes referenced by OriginalNodes.
    pub original_files: Vec<SourceFileDescriptor>,
    // OriginalNodes maps encoded node indices to the parsed nodes they were created from.
    pub original_nodes: IndexMap<String, Option<PrintOriginalNode>>,
}

json_struct!("api" PrintNodeParams {
    data: "data" plain,
    preserve_source_newlines: "preserveSourceNewlines" omitempty,
    never_ascii_escape: "neverAsciiEscape" omitempty,
    terminate_unterminated_literals: "terminateUnterminatedLiterals" omitempty,
    emit_nodes: "emitNodes" omitempty,
    original_files: "originalFiles" omitempty,
    original_nodes: "originalNodes" omitempty,
});

// PrintOriginalNode identifies a parsed node by the index of its source file in
// PrintNodeParams.OriginalFiles and its index within that file.
// Go: proto.go:2059 PrintOriginalNode
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrintOriginalNode {
    pub file: u32,
    pub index: u32,
}

json_struct!("api" PrintOriginalNode {
    file: "file" plain,
    index: "index" plain,
});

// PrintEmitNode carries the EmitFlags and synthetic comments a client attaches to a
// specific node (by index) via EmitContext before printing.
// Go: proto.go:2030 PrintEmitNode
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrintEmitNode {
    pub emit_flags: u32,
    pub leading_comments: Vec<PrintSynthesizedComment>,
    pub trailing_comments: Vec<PrintSynthesizedComment>,
}

json_struct!("api" PrintEmitNode {
    emit_flags: "emitFlags" omitempty,
    leading_comments: "leadingComments" omitempty,
    trailing_comments: "trailingComments" omitempty,
});

// PrintSynthesizedComment is a synthetic comment attached to a node via EmitContext
// Go: proto.go:2037 PrintSynthesizedComment
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrintSynthesizedComment {
    pub kind: i32,
    pub text: String,
    pub has_trailing_new_line: bool,
    pub has_leading_new_line: bool,
}

json_struct!("api" PrintSynthesizedComment {
    kind: "kind" plain,
    text: "text" plain,
    has_trailing_new_line: "hasTrailingNewLine" omitempty,
    has_leading_new_line: "hasLeadingNewLine" omitempty,
});

// Go: proto.go:1737 EmitParams (tsgo#4699)
// PORT: Go `*uint32` is `Option<u32>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmitParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub emit_only: Option<u32>,
}

json_struct!("api" EmitParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    emit_only: "emitOnly" omitempty,
});

// Go: proto.go:1743 SelectedFilesEmitParams (tsgo#4699)
// PORT: Go tells a nil `Files` (absent or `null`) from an empty one, so it
// is `Option<Vec>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectedFilesEmitParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub files: Option<Vec<DocumentIdentifier>>,
}

json_struct!("api" SelectedFilesEmitParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    files: "files" plain,
});

// Go: proto.go:1749 EmitResponse (tsgo#4699)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmitResponse {
    pub emit_skipped: bool,
    pub diagnostics: Vec<DiagnosticResponse>,
    pub emitted_files: Vec<String>,
    // EmittedFilesContents contains contents parallel to EmittedFiles when the
    // source snapshot uses a full filesystem. It is empty for write-through emits.
    // ts#64115
    pub emitted_files_contents: Vec<String>,
}

json_struct!("api" EmitResponse {
    emit_skipped: "emitSkipped" plain,
    diagnostics: "diagnostics" plain,
    emitted_files: "emittedFiles" plain,
    emitted_files_contents: "emittedFilesContents" plain,
});

// Go: proto.go:1758 EmitOutputFile (tsgo#4699)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmitOutputFile {
    pub file_name: String,
    pub text: String,
    pub source_file_name: Option<String>,
}

json_struct!("api" EmitOutputFile {
    file_name: "fileName" plain,
    text: "text" plain,
    source_file_name: "sourceFileName" omitempty,
});

// Go: proto.go:1764 EmitOutputResponse (tsgo#4699)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmitOutputResponse {
    pub emit_skipped: bool,
    pub diagnostics: Vec<DiagnosticResponse>,
    pub output_files: Vec<EmitOutputFile>,
}

json_struct!("api" EmitOutputResponse {
    emit_skipped: "emitSkipped" plain,
    diagnostics: "diagnostics" plain,
    output_files: "outputFiles" plain,
});

// CheckerTypeParams are parameters for checker methods that operate on a type.
// Go: proto.go:1780 CheckerTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckerTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
}

json_struct!("api" CheckerTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
});

// GetPropertyOfTypeParams are parameters for getPropertyOfType (a named property of a type).
// Go: proto.go:1787 GetPropertyOfTypeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetPropertyOfTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
    pub name: String,
}

json_struct!("api" GetPropertyOfTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
    name: "name" plain,
});

// Go: proto.go GetIndexInfoOfTypeParams (ts#64264)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetIndexInfoOfTypeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub type_: TypeID,
    pub kind: i32,
}

json_struct!("api" GetIndexInfoOfTypeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    type_: "type" plain,
    kind: "kind" plain,
});

// CheckerNodeParams are parameters for checker methods that operate on a node location.
// Go: proto.go:1810 CheckerNodeParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckerNodeParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
}

json_struct!("api" CheckerNodeParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
});

// Go: proto.go:2134 IsValidPropertyAccessParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IsValidPropertyAccessParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub location: NodeHandle,
    pub property_name: String,
}

json_struct!("api" IsValidPropertyAccessParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    location: "location" plain,
    property_name: "propertyName" plain,
});

// Go: proto.go:2141 ParameterPropertySymbolsResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParameterPropertySymbolsResponse {
    pub parameter: Option<SymbolResponse>,
    pub property: Option<SymbolResponse>,
}

json_struct!("api" ParameterPropertySymbolsResponse {
    parameter: "parameter" plain,
    property: "property" plain,
});

// GetMemberInModuleExportsParams are parameters for getMemberInModuleExports.
// Go: proto.go:1839 GetMemberInModuleExportsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetMemberInModuleExportsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub symbol: SymbolReference,
    pub name: String,
}

json_struct!("api" GetMemberInModuleExportsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbol: "symbol" plain,
    name: "name" plain,
});

// CheckerSymbolParams are parameters for checker methods that operate on a symbol.
// Go: proto.go:1854 CheckerSymbolParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckerSymbolParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub symbol: SymbolReference,
}

json_struct!("api" CheckerSymbolParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    symbol: "symbol" plain,
});

// JSDocTagInfo is a single JSDoc tag, mirroring Strada's JSDocTagInfo but with the tag text
// rendered as a plain string rather than SymbolDisplayPart[].
// Go: proto.go:1825 JSDocTagInfo
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JSDocTagInfo {
    pub name: String,
    pub text: String,
}

json_struct!("api" JSDocTagInfo {
    name: "name" plain,
    text: "text" omitempty,
});

// CheckerSignatureParams are parameters for checker methods that operate on a signature.
// Go: proto.go:1831 CheckerSignatureParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckerSignatureParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub signature: SignatureID,
}

json_struct!("api" CheckerSignatureParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    signature: "signature" plain,
});

// TypePredicateResponse is the response for getTypePredicateOfSignature.
// Go: proto.go:1838 TypePredicateResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TypePredicateResponse {
    pub kind: i32,
    pub parameter_index: i32,
    pub parameter_name: String,
    pub type_: Option<TypeResponse>,
}

json_struct!("api" TypePredicateResponse {
    kind: "kind" plain,
    parameter_index: "parameterIndex" plain,
    parameter_name: "parameterName" omitempty,
    type_: "type" omitempty,
});

// IndexInfoResponse represents a single index signature.
// Go: proto.go:1846 IndexInfoResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexInfoResponse {
    pub key_type: TypeResponse,
    pub value_type: TypeResponse,
    pub is_readonly: bool,
    pub declaration: NodeHandle,
}

json_struct!("api" IndexInfoResponse {
    key_type: "keyType" plain,
    value_type: "valueType" plain,
    is_readonly: "isReadonly" omitempty,
    declaration: "declaration" omitempty,
});

// SourceFileResponse contains the binary-encoded AST data for a source file.
// The Data field is base64-encoded binary data in the encoder's format.
// Go: proto.go:1855 SourceFileResponse
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceFileResponse {
    // Data is the base64-encoded binary AST data in the encoder's format.
    pub data: String,
}

json_struct!("api" SourceFileResponse {
    data: "data" plain,
});

// GetDiagnosticsParams are parameters for per-file diagnostic methods.
// Go: proto.go:1861 GetDiagnosticsParams
#[derive(Clone, Debug, Default, PartialEq)]
// PORT: Go `Files []DocumentIdentifier` is `Option`: `None` is a nil slice
// (no `files`, or `null`) and `Some(vec![])` is `[]`. `getDiagnostics`
// tells them apart.
pub struct GetDiagnosticsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
    pub files: Option<Vec<DocumentIdentifier>>,
}

json_struct!("api" GetDiagnosticsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
    files: "files" omitempty,
});

// GetProjectDiagnosticsParams are parameters for project-wide diagnostic methods.
// Go: proto.go:1868 GetProjectDiagnosticsParams
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GetProjectDiagnosticsParams {
    pub snapshot: SnapshotID,
    pub project: project::Handle,
}

json_struct!("api" GetProjectDiagnosticsParams {
    snapshot: "snapshot" plain,
    project: "project" plain,
});

// DiagnosticResponse is the API response for a single diagnostic.
// Go: proto.go:1874 DiagnosticResponse
// PORT: `Default` is written below; `diagnostics.Category` has none in the
// port.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiagnosticResponse {
    // FileName is the path of the file this diagnostic belongs to, if any.
    pub file_name: String,
    // Pos is the start position of the diagnostic in the source file.
    pub pos: i32,
    // End is the end position of the diagnostic in the source file.
    pub end: i32,
    // StartPosition is the zero-based line and UTF-16 character position of Pos.
    pub start_position: Option<DiagnosticPositionResponse>,
    // EndPosition is the zero-based line and UTF-16 character position of End.
    pub end_position: Option<DiagnosticPositionResponse>,
    // SourceLines contains the source lines needed to render this diagnostic with context.
    pub source_lines: Vec<DiagnosticSourceLineResponse>,
    // Code is the diagnostic error code.
    pub code: i32,
    // Category is the diagnostic category (error, warning, suggestion, message).
    pub category: crate::diagnostics::Category,
    // Source is a custom diagnostic-code prefix. An empty value uses the default "TS".
    pub source: String,
    // Text is the localized diagnostic message text.
    pub text: String,
    // ReportsUnnecessary indicates this diagnostic highlights unnecessary code.
    pub reports_unnecessary: bool,
    // ReportsDeprecated indicates this diagnostic highlights deprecated code.
    pub reports_deprecated: bool,
    // MessageChain contains chained diagnostic messages, if any.
    pub message_chain: Vec<DiagnosticResponse>,
    // RelatedInformation contains related diagnostic information, if any.
    pub related_information: Vec<DiagnosticResponse>,
}

json_struct!("api" DiagnosticResponse {
    file_name: "fileName" omitempty,
    pos: "pos" plain,
    end: "end" plain,
    start_position: "startPosition" omitempty,
    end_position: "endPosition" omitempty,
    source_lines: "sourceLines" omitempty,
    code: "code" plain,
    category: "category" plain,
    source: "source" omitempty,
    text: "text" plain,
    reports_unnecessary: "reportsUnnecessary" omitzero,
    reports_deprecated: "reportsDeprecated" omitzero,
    message_chain: "messageChain" omitempty,
    related_information: "relatedInformation" omitempty,
});

// Go: proto.go DiagnosticResponse.ToDiagnostic (ts#63950)
impl DiagnosticResponse {
    pub fn to_diagnostic(&self) -> Diagnostic {
        new_diagnostic_from_text(
            Node::NIL,
            TextRange::new(self.pos, self.end),
            self.code,
            self.category,
            &self.text,
            self.message_chain
                .iter()
                .map(DiagnosticResponse::to_diagnostic)
                .collect(),
            self.related_information
                .iter()
                .map(DiagnosticResponse::to_diagnostic)
                .collect(),
            self.reports_unnecessary,
            self.reports_deprecated,
        )
    }
}

// Go: proto.go DiagnosticPositionResponse (ts#63935)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiagnosticPositionResponse {
    pub line: i32,
    // PORT: Go `core.UTF16Offset`.
    pub character: i32,
}

json_struct!("api" DiagnosticPositionResponse {
    line: "line" plain,
    character: "character" plain,
});

// Go: proto.go DiagnosticSourceLineResponse (ts#63935)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiagnosticSourceLineResponse {
    pub line: i32,
    pub text: String,
}

json_struct!("api" DiagnosticSourceLineResponse {
    line: "line" plain,
    text: "text" plain,
});

// Go: proto.go diagnosticSourceLines (ts#63935)
// PORT: Go returns nil for an empty line map; the field is `omitempty`, so
// an empty `Vec` writes the same JSON.
fn diagnostic_source_lines(
    file: &diagnosticwriter::FileLike,
    first_line: i32,
    last_line: i32,
) -> Vec<DiagnosticSourceLineResponse> {
    let line_map = file.ecma_line_map();
    if line_map.is_empty() {
        return Vec::new();
    }

    let mut lines: Vec<i32> = Vec::with_capacity((last_line - first_line + 1).clamp(0, 4) as usize);
    if last_line - first_line >= 4 {
        lines.extend([first_line, first_line + 1, last_line - 1, last_line]);
    } else {
        for line in first_line..=last_line {
            lines.push(line);
        }
    }

    let text = file.text();
    let mut result = Vec::with_capacity(lines.len());
    for line in lines {
        let start = line_map[line as usize] as usize;
        let mut end = text.len();
        if ((line + 1) as usize) < line_map.len() {
            end = line_map[(line + 1) as usize] as usize;
        }
        result.push(DiagnosticSourceLineResponse {
            line,
            text: text[start..end].to_string(),
        });
    }
    result
}

// Go: proto.go:1944 NewDiagnosticResponse
// NewDiagnosticResponse converts an ast.Diagnostic to a DiagnosticResponse.
pub fn new_diagnostic_response(d: &Diagnostic) -> DiagnosticResponse {
    new_diagnostic_response_wrapped(diagnosticwriter::wrap_ast_diagnostic(d))
}

// Go: proto.go newDiagnosticResponse (ts#63935)
// PORT: Go names it `newDiagnosticResponse`, which snakes to the name of the
// exported function; the wrapped form gets the `_wrapped` suffix.
fn new_diagnostic_response_wrapped(d: diagnosticwriter::AstDiagnostic<'_>) -> DiagnosticResponse {
    let file = d.file();
    let (mut pos, mut end) = (d.pos(), d.end());
    if let Some(file) = &file {
        let text_len = file.text().len() as i32;
        pos = 0.max(pos.min(text_len));
        end = pos.max(end.min(text_len));
    }
    let mut resp = DiagnosticResponse {
        file_name: String::new(),
        pos,
        end,
        start_position: None,
        end_position: None,
        source_lines: Vec::new(),
        code: d.0.code,
        category: d.0.category,
        source: d.source().to_string(),
        text: d.0.localize(&crate::locale::DEFAULT),
        reports_unnecessary: d.0.reports_unnecessary,
        reports_deprecated: d.0.reports_deprecated,
        message_chain: Vec::new(),
        related_information: Vec::new(),
    };

    if let Some(file) = &file {
        resp.file_name = file.file_name().to_string();
        if let diagnosticwriter::FileLike::Source(source_file) = file {
            let position_map = source_file_get_position_map(*source_file);
            resp.pos = position_map.utf8_to_utf16(pos);
            resp.end = position_map.utf8_to_utf16(end);
        } else {
            // Go `int(core.UTF16Len(text[:pos]))`.
            let text = file.text();
            resp.pos = utf16_len_of_range(&text, 0, pos as usize);
            resp.end = utf16_len_of_range(&text, 0, end as usize);
        }
        let (start_line, start_character) =
            diagnosticwriter::get_ecma_line_and_utf16_character_of_file_position(file, pos);
        let (end_line, end_character) =
            diagnosticwriter::get_ecma_line_and_utf16_character_of_file_position(file, end);
        resp.start_position = Some(DiagnosticPositionResponse {
            line: start_line,
            character: start_character,
        });
        resp.end_position = Some(DiagnosticPositionResponse {
            line: end_line,
            character: end_character,
        });
        resp.source_lines = diagnostic_source_lines(file, start_line, end_line);
    }

    let chain = d.message_chain();
    if !chain.is_empty() {
        resp.message_chain = Vec::with_capacity(chain.len());
        for c in &chain {
            resp.message_chain.push(new_diagnostic_response_wrapped(
                diagnosticwriter::wrap_ast_diagnostic(c),
            ));
        }
    }

    let related: Vec<_> = d.related_information().collect();
    if !related.is_empty() {
        resp.related_information = Vec::with_capacity(related.len());
        for r in related {
            resp.related_information
                .push(new_diagnostic_response_wrapped(r));
        }
    }

    resp
}

// Go: proto.go:2015 NewDiagnosticResponses
// NewDiagnosticResponses converts a slice of ast.Diagnostics to DiagnosticResponses.
pub fn new_diagnostic_responses(diags: &[Diagnostic]) -> Vec<DiagnosticResponse> {
    if diags.is_empty() {
        return Vec::new();
    }
    let mut result = Vec::with_capacity(diags.len());
    for d in diags {
        result.push(new_diagnostic_response(d));
    }
    result
}

// Go: proto.go:2026 unmarshalPayload
pub fn unmarshal_payload(
    method: &str,
    payload: impl AsRef<[u8]>,
) -> Result<Option<AnyValue>, GoError> {
    let Some((_, params)) = PARAMS.iter().find(|(m, _)| m.0 == method) else {
        return Err(errors::new(format!(
            "unknown API method {}",
            strconv::quote(method)
        )));
    };
    match params {
        Some(ty) => unmarshal_params(payload.as_ref(), ty.default_value()).map(Some),
        None => Ok(None),
    }
}

// Go: proto.go:2034 unmarshallerFor
// `unmarshal_root` is Go `json.Unmarshal` with the v2 error text.
fn unmarshal_params(data: &[u8], mut params: AnyValue) -> Result<AnyValue, GoError> {
    if let Err(err) = unmarshal_root_dyn(data, params.as_mut()) {
        let err = errors::from_value(err);
        return Err(errors::errorf(
            format!(
                "failed to unmarshal *{}: {}",
                json_shape::go_type(params.as_ref().shape()),
                err.error()
            ),
            vec![err],
        ));
    }
    Ok(params)
}

#[cfg(test)]
mod source_file_response_tests {
    use super::*;
    use crate::frontend::json::json_marshal;

    // apiperf1: the marshal of `SourceFileResponse` is the v2 struct marshal
    // of its string, for base64 text (copied as it is) and for text with
    // bytes that JSON escapes or that are not ASCII (the string marshal).
    #[test]
    fn data_is_the_string_marshal() {
        for data in ["", "Zm9vYmE=", "ab+/09==", "a\"b\\c\n\u{1}", "\u{7f}é"] {
            let response = SourceFileResponse {
                data: data.to_string(),
            };
            let want = format!(
                "{{\"data\":{}}}",
                json_marshal(&data.to_string(), &[]).expect("a string marshals")
            );
            assert_eq!(json_marshal(&response, &[]).expect("it marshals"), want);
        }
    }
}

#[cfg(test)]
mod config_file_response_tests {
    use super::*;
    use crate::frontend::tsoptions::new_parsed_command_line;
    use crate::frontend::tspath::ComparePathsOptions;
    use std::rc::Rc;

    // Go NewConfigFileResponse reads `p.Errors` (api/proto.go:996), where
    // checkSourceFilesBelongToPath (tsoptions/parsedcommandline.go:181)
    // appended TS6059 when the project's program read
    // `CommonSourceDirectory` (projfix1 skeptic: a referenced project with
    // outDir, `rootDir: src` and a file outside src gives
    // `parsedCommandLine.errors: [TS6059]` in Go N's createSnapshot).
    #[test]
    fn errors_hold_the_common_source_directory_errors_like_go() {
        let command_line = new_parsed_command_line(
            Arc::new(CompilerOptions {
                root_dir: "/p/src".to_string(),
                out_dir: "/p/out".to_string(),
                ..Default::default()
            }),
            vec!["/p/src/a.ts".to_string(), "/p/extra.ts".to_string()],
            None,
            ComparePathsOptions {
                use_case_sensitive_file_names: true,
                current_directory: "/p".to_string(),
            },
        );
        let codes = |command_line| {
            new_config_file_response(Some(command_line))
                .expect("a response")
                .errors
                .iter()
                .map(|error| error.code)
                .collect::<Vec<_>>()
        };
        assert!(codes(&command_line).is_empty());
        assert_eq!(command_line.common_source_directory(), "/p/src/");
        assert_eq!(codes(&command_line), [6059]);
    }
}

#[cfg(test)]
mod unmarshal_error_tests {
    use super::*;
    use crate::frontend::json_shape::Shaped;

    fn err_text<T: Shaped<Json> + Send + 'static>(data: &str) -> String {
        unmarshal_params(data.as_bytes(), AnyValue::default_of::<T>())
            .expect_err("want an error")
            .error()
    }

    // Expected texts come from the pinned Go API (tests2 S5-003 goldens and
    // Go JSON v2); Go writes "cannot" or "unable to".
    #[test]
    fn decode_errors_match_go() {
        assert_eq!(
            err_text::<GetSymbolAtPositionParams>(
                r#"{"snapshot":1,"project":"p","file":"a.ts","position":"x"}"#
            ),
            r#"failed to unmarshal *api.GetSymbolAtPositionParams: json: cannot unmarshal JSON string into Go project.Handle within "/project""#
        );
        assert_eq!(
            err_text::<GetSymbolAtPositionParams>(
                r#"{"snapshot":1,"project":1,"file":"a.ts","position":"x"}"#
            ),
            r#"failed to unmarshal *api.GetSymbolAtPositionParams: json: cannot unmarshal JSON string into Go uint32 within "/position""#
        );
        assert_eq!(
            err_text::<ReleaseParams>(r#"{"snapshot":"x"}"#),
            r#"failed to unmarshal *api.ReleaseParams: json: cannot unmarshal JSON string into Go api.SnapshotID within "/snapshot""#
        );
        assert_eq!(
            err_text::<GetSymbolsAtPositionsParams>(r#"{"snapshot":1,"positions":[1,"x"]}"#),
            r#"failed to unmarshal *api.GetSymbolsAtPositionsParams: json: cannot unmarshal JSON string into Go uint32 within "/positions/1""#
        );
        assert_eq!(
            err_text::<GetSourceFileParams>(r#"{"snapshot":1,"file":5}"#),
            r#"failed to unmarshal *api.GetSourceFileParams: json: cannot unmarshal into Go api.DocumentIdentifier within "/file": DocumentIdentifier: expected string or object, got number"#
        );
    }

    // Go `diagnostics.Category` is `type Category int32`
    // (diagnostics/diagnostics.go:18): a config file parsing diagnostic that
    // the client sends keeps any int32 category, and a number out of range
    // names that type. The error text is Go N's for the same
    // `updateSnapshot` request.
    #[test]
    fn a_sent_diagnostic_category_is_any_int32() {
        let decode = |category: &str| {
            let data = format!(
                r#"{{"configFileParsingDiagnostics":[{{"code":1,"category":{category},"text":"x"}}]}}"#
            );
            let mut options = CreateProgramOptions::default();
            crate::frontend::json_ext::unmarshal_root(data.as_bytes(), &mut options)
                .map(|()| options.config_file_parsing_diagnostics[0].category)
                .map_err(|err| err.to_string())
        };
        assert_eq!(decode("1"), Ok(crate::diagnostics::Category::Error));
        assert_eq!(decode("999"), Ok(crate::diagnostics::Category(999)));
        assert_eq!(
            decode("-2147483648"),
            Ok(crate::diagnostics::Category(i32::MIN))
        );
        assert_eq!(
            decode("3000000000"),
            Err(r#"json: cannot unmarshal JSON number 3000000000 into Go diagnostics.Category within "/configFileParsingDiagnostics/0/category": value out of range"#.to_string())
        );
    }

    // tsgo#4849: the client sends back the `compilerOptions` that the API
    // wrote . Decoding them and writing them again
    // gives the same text. The options are those of the hono-ext traces.
    // ts#64159: they decode as `RawCompilerOptions`; the finalized options
    // (absolute paths here) also write the same text.
    #[test]
    fn transpile_compiler_options_round_trip() {
        let options = r#"{"composite":true,"declaration":true,"forceConsistentCasingInFileNames":true,"module":6,"moduleResolution":100,"noUnusedLocals":true,"noUnusedParameters":true,"outDir":"/p/dist/types","paths":{"a/*":["b/*"],"c":["d"]},"rootDir":"/p/src","skipLibCheck":true,"strict":true,"target":9,"types":["node"],"esModuleInterop":true,"configFilePath":"/p/tsconfig.build.json"}"#;
        let data = format!(
            r#"{{"fileName":"/p/src/a.ts","options":{{"compilerOptions":{options},"reportDiagnostics":true}}}}"#
        );
        let parsed = unmarshal_params(
            data.as_bytes(),
            AnyValue::default_of::<TranspileFromFileParams>(),
        )
        .expect("valid params");
        let params = parsed
            .downcast_ref::<TranspileFromFileParams>()
            .expect("TranspileFromFileParams");
        assert!(params.options.report_diagnostics);
        assert_eq!(params.options.compiler_options, None);
        let input = params
            .options
            .compiler_options_input
            .as_ref()
            .expect("compilerOptions");
        let written = crate::frontend::json::json_marshal(input, &[]).expect("marshal");
        assert_eq!(written, options);
        let compiler_options = tsoptions::finalize_raw_compiler_options(&input.values, "/cwd");
        assert_eq!(compiler_options.module, ModuleKind(6));
        assert_eq!(compiler_options.strict, Tristate::True);
        let written = crate::frontend::json::json_marshal(&compiler_options, &[]).expect("marshal");
        assert_eq!(written, options);
    }

    // ts#64159: a raw value is the Go `any` of its JSON, so an object is a
    // `map[string]any` (`GoMap`), but a "paths" object is an ordered map (Go
    // N' tsoptions/rawcompileroptions.go:51-61). Go `ParseCompilerOptions`
    // reads a "plugins" entry name only from an ordered map
    // (tsoptions/options_generated.go:154-161), so each raw entry gets an
    // empty name. Expected values are from a Go N' probe (`json.Unmarshal`,
    // `%T` of each value, `json.Marshal`, `Finalize("/project")`).
    #[test]
    fn raw_compiler_options_decode_objects_as_go_maps() {
        use crate::options::PluginImport;
        use tsoptions::CompilerOptionsValue as V;
        let decode = |text: &str| {
            let mut raw = RawCompilerOptions::default();
            crate::frontend::json::json_unmarshal(text.as_bytes(), &mut raw, &[])
                .unwrap_or_else(|err| panic!("decode: {err:?}"));
            assert_eq!(
                crate::frontend::json::json_marshal(&raw, &[]).expect("marshal"),
                text
            );
            raw
        };

        let text = r#"{"plugins":[{"name":"x"},{"name":"@effect/language-service","diagnostics":false}],"paths":{"a":["b",{"k":1}],"c":{"d":["e"]}},"module":1}"#;
        let raw = decode(text);
        // Go: plugins []interface {} [map[string]interface {}] (twice); paths
        // *collections.OrderedMap; paths.a []interface {} [string]
        // [map[string]interface {}]; paths.c map[string]interface {}.
        let Some(V::List(plugins)) = raw.values.get("plugins") else {
            panic!("plugins: {:?}", raw.values.get("plugins"));
        };
        assert!(plugins.iter().all(|plugin| matches!(plugin, V::GoMap(_))));
        let Some(V::Map(paths)) = raw.values.get("paths") else {
            panic!("paths: {:?}", raw.values.get("paths"));
        };
        assert!(matches!(&paths["a"], V::List(a) if matches!(a[1], V::GoMap(_))));
        assert!(matches!(paths["c"], V::GoMap(_)));
        let options = tsoptions::finalize_raw_compiler_options(&raw.values, "/project");
        assert_eq!(options.plugins, Some(vec![PluginImport::default(); 2]));
        // Effect-TS/tsgo reads its plugin from a `map[string]any` too
        // (`@effect/tsgo@0.46.1` etscore/options_parser.go:23).
        assert!(options.effect.is_some());

        let raw = decode(r#"{"plugins":[{"name":"x"},"y",5,null,[]]}"#);
        let options = tsoptions::finalize_raw_compiler_options(&raw.values, "/project");
        assert_eq!(
            crate::frontend::json::json_marshal(&options, &[]).expect("marshal"),
            r#"{"plugins":[{"name":""},{"name":""},{"name":""},{"name":""},{"name":""}]}"#
        );

        // Go `floatOrInt32ToFlag` (tsoptions/parsinghelpers.go:325) panics
        // with the dynamic type of the raw object.
        let raw = decode(r#"{"module":{"a":1}}"#);
        assert_eq!(
            crate::core::go_panic_text(|| {
                tsoptions::finalize_raw_compiler_options(&raw.values, "/project");
            }),
            "interface conversion: interface {} is map[string]interface {}, not float64"
        );
    }
}

// ---- the response of getDefaultFormatCodeSettings --------------------------

// Go: ls/lsutil/userpreferences_generated.go:43 EditorSettings
json_struct!("lsutil" EditorSettings {
    base_indent_size: "baseIndentSize" omitempty goint,
    convert_tabs_to_spaces: "convertTabsToSpaces" omitempty,
    indent_size: "indentSize" omitempty goint,
    indent_style: "indentStyle" omitempty,
    new_line_character: "newLineCharacter" omitempty,
    tab_size: "tabSize" omitempty goint,
    trim_trailing_whitespace: "trimTrailingWhitespace" omitempty,
});

// Go: ls/lsutil/userpreferences_generated.go:53 FormatCodeSettings
json_struct!("lsutil" FormatCodeSettings {
    editor_settings: "" inline,
    indent_multi_line_object_literal_beginning_on_blank_line:
        "indentMultiLineObjectLiteralBeginningOnBlankLine" omitempty,
    indent_switch_case: "indentSwitchCase" omitempty,
    insert_space_after_comma_delimiter: "insertSpaceAfterCommaDelimiter" omitempty,
    insert_space_after_constructor: "insertSpaceAfterConstructor" omitempty,
    insert_space_after_function_keyword_for_anonymous_functions:
        "insertSpaceAfterFunctionKeywordForAnonymousFunctions" omitempty,
    insert_space_after_keywords_in_control_flow_statements:
        "insertSpaceAfterKeywordsInControlFlowStatements" omitempty,
    insert_space_after_opening_and_before_closing_empty_braces:
        "insertSpaceAfterOpeningAndBeforeClosingEmptyBraces" omitempty,
    insert_space_after_opening_and_before_closing_jsx_expression_braces:
        "insertSpaceAfterOpeningAndBeforeClosingJsxExpressionBraces" omitempty,
    insert_space_after_opening_and_before_closing_nonempty_braces:
        "insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces" omitempty,
    insert_space_after_opening_and_before_closing_nonempty_brackets:
        "insertSpaceAfterOpeningAndBeforeClosingNonemptyBrackets" omitempty,
    insert_space_after_opening_and_before_closing_nonempty_parenthesis:
        "insertSpaceAfterOpeningAndBeforeClosingNonemptyParenthesis" omitempty,
    insert_space_after_opening_and_before_closing_template_string_braces:
        "insertSpaceAfterOpeningAndBeforeClosingTemplateStringBraces" omitempty,
    insert_space_after_semicolon_in_for_statements:
        "insertSpaceAfterSemicolonInForStatements" omitempty,
    insert_space_after_type_assertion: "insertSpaceAfterTypeAssertion" omitempty,
    insert_space_before_and_after_binary_operators:
        "insertSpaceBeforeAndAfterBinaryOperators" omitempty,
    insert_space_before_function_parenthesis: "insertSpaceBeforeFunctionParenthesis" omitempty,
    insert_space_before_type_annotation: "insertSpaceBeforeTypeAnnotation" omitempty,
    place_open_brace_on_new_line_for_control_blocks:
        "placeOpenBraceOnNewLineForControlBlocks" omitempty,
    place_open_brace_on_new_line_for_functions:
        "placeOpenBraceOnNewLineForFunctions" omitempty,
    semicolons: "semicolons" omitempty,
});

/// A preference that Go keeps as a string. The API only writes it.
macro_rules! written_as_text {
    ($ty:ident, $name:literal, |$value:ident| $text:expr) => {
        impl Custom<Json> for $ty {
            const NAME: &'static str = $name;
            fn write(&self, enc: &mut String) -> Result<(), JsonError> {
                let $value = *self;
                append_json_quote(enc, $text);
                Ok(())
            }
            fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
                dec.skip_value()
            }
        }
        goport_cell::shape_custom!(Json, $ty);
    };
}

written_as_text!(IndentStyle, "lsutil.IndentStyle", |style| {
    if style == IndentStyle::NONE {
        "none"
    } else if style == IndentStyle::BLOCK {
        "block"
    } else {
        "smart"
    }
});
written_as_text!(
    SemicolonPreference,
    "lsutil.SemicolonPreference",
    |semicolons| semicolons.0
);
