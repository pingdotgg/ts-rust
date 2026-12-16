// The Go integer flag and enum consts of microsoft/TypeScript (tsc/internal:
// ast, binder, checker and core), ported 1:1. UPSTREAM.md names the pin. The
// file is kept in step with Go by hand at each pin bump. Change a value only
// to follow Go.
// scripts/goport/genflags.py made the first copy; it cannot parse the Go
// source at this pin (multi-line const expressions).

use crate::flags_macros::{go_enum, go_flags};

go_flags!(CheckFlags, u32 {
    NONE = 0; // CheckFlagsNone
    INSTANTIATED = 1; // CheckFlagsInstantiated
    SYNTHETIC_PROPERTY = 2; // CheckFlagsSyntheticProperty
    SYNTHETIC_METHOD = 4; // CheckFlagsSyntheticMethod
    READONLY = 8; // CheckFlagsReadonly
    READ_PARTIAL = 0x10; // CheckFlagsReadPartial
    WRITE_PARTIAL = 0x20; // CheckFlagsWritePartial
    HAS_NON_UNIFORM_TYPE = 0x40; // CheckFlagsHasNonUniformType
    HAS_LITERAL_TYPE = 0x80; // CheckFlagsHasLiteralType
    CONTAINS_PUBLIC = 0x100; // CheckFlagsContainsPublic
    CONTAINS_PROTECTED = 0x200; // CheckFlagsContainsProtected
    CONTAINS_PRIVATE = 0x400; // CheckFlagsContainsPrivate
    CONTAINS_WRITE_PUBLIC = 0x800; // CheckFlagsContainsWritePublic
    CONTAINS_WRITE_PROTECTED = 0x1000; // CheckFlagsContainsWriteProtected
    CONTAINS_WRITE_PRIVATE = 0x2000; // CheckFlagsContainsWritePrivate
    CONTAINS_STATIC = 0x4000; // CheckFlagsContainsStatic
    LATE = 0x8000; // CheckFlagsLate
    REVERSE_MAPPED = 0x10000; // CheckFlagsReverseMapped
    OPTIONAL_PARAMETER = 0x20000; // CheckFlagsOptionalParameter
    REST_PARAMETER = 0x40000; // CheckFlagsRestParameter
    DEFERRED_TYPE = 0x80000; // CheckFlagsDeferredType
    HAS_NEVER_TYPE = 0x100000; // CheckFlagsHasNeverType
    MAPPED = 0x200000; // CheckFlagsMapped
    STRIP_OPTIONAL = 0x400000; // CheckFlagsStripOptional
    UNRESOLVED = 0x800000; // CheckFlagsUnresolved
    IS_DISCRIMINANT_COMPUTED = 0x1000000; // CheckFlagsIsDiscriminantComputed
    IS_DISCRIMINANT = 0x2000000; // CheckFlagsIsDiscriminant
    INDEX_SYMBOL = 0x4000000; // CheckFlagsIndexSymbol
    // PORT: not in Go. Property of a union: each object constituent that has
    // it accepts `undefined` (`get_optional_discriminants`).
    ACCEPTS_UNDEFINED = 0x8000000;
    // Not in Go: what the binder knows of all declarations of a symbol. A symbol
    // without the bit can still have such declarations only.
    NO_MODIFIERS = 0x10000000; // no declaration has combined modifier flags or a private name
    NO_DEPRECATION = 0x20000000; // no declaration has NodeFlags::POSSIBLY_CONTAINS_DEPRECATED_TAG
    PLAIN_DECLARATIONS = 0x30000000;
    HAS_ID = 0x40000000; // not in Go: `get_merged_symbol` saw the symbol, so it has an id
    MAYBE_MERGED = 0x80000000; // not in Go: a checker merged the symbol into another one
    NOT_IN_GO = 0xf8000000;
    SYNTHETIC = 6; // CheckFlagsSynthetic
    NON_UNIFORM_AND_LITERAL = 0xc0; // CheckFlagsNonUniformAndLiteral
    PARTIAL = 0x30; // CheckFlagsPartial
});

go_flags!(FlowFlags, u32 {
    UNREACHABLE = 1; // FlowFlagsUnreachable
    START = 2; // FlowFlagsStart
    BRANCH_LABEL = 4; // FlowFlagsBranchLabel
    LOOP_LABEL = 8; // FlowFlagsLoopLabel
    ASSIGNMENT = 0x10; // FlowFlagsAssignment
    TRUE_CONDITION = 0x20; // FlowFlagsTrueCondition
    FALSE_CONDITION = 0x40; // FlowFlagsFalseCondition
    SWITCH_CLAUSE = 0x80; // FlowFlagsSwitchClause
    ARRAY_MUTATION = 0x100; // FlowFlagsArrayMutation
    CALL = 0x200; // FlowFlagsCall
    REDUCE_LABEL = 0x400; // FlowFlagsReduceLabel
    REFERENCED = 0x800; // FlowFlagsReferenced
    SHARED = 0x1000; // FlowFlagsShared
    NON_NULLISH = 0x2000; // FlowFlagsNonNullish
    LABEL = 0xc; // FlowFlagsLabel
    CONDITION = 0x60; // FlowFlagsCondition
});

go_flags!(FunctionFlags, u32 {
    NORMAL = 0; // FunctionFlagsNormal
    GENERATOR = 1; // FunctionFlagsGenerator
    ASYNC = 2; // FunctionFlagsAsync
    INVALID = 4; // FunctionFlagsInvalid
    ASYNC_GENERATOR = 3; // FunctionFlagsAsyncGenerator
});

go_flags!(ModifierFlags, u32 {
    NONE = 0; // ModifierFlagsNone
    PUBLIC = 1; // ModifierFlagsPublic
    PRIVATE = 2; // ModifierFlagsPrivate
    PROTECTED = 4; // ModifierFlagsProtected
    READONLY = 8; // ModifierFlagsReadonly
    OVERRIDE = 0x10; // ModifierFlagsOverride
    EXPORT = 0x20; // ModifierFlagsExport
    ABSTRACT = 0x40; // ModifierFlagsAbstract
    AMBIENT = 0x80; // ModifierFlagsAmbient
    STATIC = 0x100; // ModifierFlagsStatic
    ACCESSOR = 0x200; // ModifierFlagsAccessor
    ASYNC = 0x400; // ModifierFlagsAsync
    DEFAULT = 0x800; // ModifierFlagsDefault
    CONST = 0x1000; // ModifierFlagsConst
    IN = 0x2000; // ModifierFlagsIn
    OUT = 0x4000; // ModifierFlagsOut
    DECORATOR = 0x8000; // ModifierFlagsDecorator
    DEPRECATED = 0x10000; // ModifierFlagsDeprecated
    JS_DOC_PUBLIC = 0x800000; // ModifierFlagsJSDocPublic
    JS_DOC_PRIVATE = 0x1000000; // ModifierFlagsJSDocPrivate
    JS_DOC_PROTECTED = 0x2000000; // ModifierFlagsJSDocProtected
    JS_DOC_READONLY = 0x4000000; // ModifierFlagsJSDocReadonly
    JS_DOC_OVERRIDE = 0x8000000; // ModifierFlagsJSDocOverride
    HAS_COMPUTED_JS_DOC_MODIFIERS = 0x10000000; // ModifierFlagsHasComputedJSDocModifiers
    HAS_COMPUTED_FLAGS = 0x20000000; // ModifierFlagsHasComputedFlags
    SYNTACTIC_OR_JS_DOC_MODIFIERS = 0x1f; // ModifierFlagsSyntacticOrJSDocModifiers
    SYNTACTIC_ONLY_MODIFIERS = 0xffe0; // ModifierFlagsSyntacticOnlyModifiers
    SYNTACTIC_MODIFIERS = 0xffff; // ModifierFlagsSyntacticModifiers
    JS_DOC_CACHE_ONLY_MODIFIERS = 0xf800000; // ModifierFlagsJSDocCacheOnlyModifiers
    JS_DOC_ONLY_MODIFIERS = 0x10000; // ModifierFlagsJSDocOnlyModifiers
    NON_CACHE_ONLY_MODIFIERS = 0x1ffff; // ModifierFlagsNonCacheOnlyModifiers
    ACCESSIBILITY_MODIFIER = 7; // ModifierFlagsAccessibilityModifier
    PARAMETER_PROPERTY_MODIFIER = 0x1f; // ModifierFlagsParameterPropertyModifier
    NON_PUBLIC_ACCESSIBILITY_MODIFIER = 6; // ModifierFlagsNonPublicAccessibilityModifier
    TYPE_SCRIPT_MODIFIER = 0x70df; // ModifierFlagsTypeScriptModifier
    EXPORT_DEFAULT = 0x820; // ModifierFlagsExportDefault
    ALL = 0x1ffff; // ModifierFlagsAll
    MODIFIER = 0x17fff; // ModifierFlagsModifier
    JAVA_SCRIPT = 0xf20; // ModifierFlagsJavaScript
});

go_flags!(NodeFlags, u32 {
    NONE = 0; // NodeFlagsNone
    LET = 1; // NodeFlagsLet
    CONST = 2; // NodeFlagsConst
    USING = 4; // NodeFlagsUsing
    REPARSED = 8; // NodeFlagsReparsed
    SYNTHESIZED = 0x10; // NodeFlagsSynthesized
    OPTIONAL_CHAIN = 0x20; // NodeFlagsOptionalChain
    EXPORT_CONTEXT = 0x40; // NodeFlagsExportContext
    CONTAINS_THIS = 0x80; // NodeFlagsContainsThis
    HAS_IMPLICIT_RETURN = 0x100; // NodeFlagsHasImplicitReturn
    HAS_EXPLICIT_RETURN = 0x200; // NodeFlagsHasExplicitReturn
    DISALLOW_IN_CONTEXT = 0x400; // NodeFlagsDisallowInContext
    YIELD_CONTEXT = 0x800; // NodeFlagsYieldContext
    DECORATOR_CONTEXT = 0x1000; // NodeFlagsDecoratorContext
    AWAIT_CONTEXT = 0x2000; // NodeFlagsAwaitContext
    DISALLOW_CONDITIONAL_TYPES_CONTEXT = 0x4000; // NodeFlagsDisallowConditionalTypesContext
    THIS_NODE_HAS_ERROR = 0x8000; // NodeFlagsThisNodeHasError
    JAVA_SCRIPT_FILE = 0x10000; // NodeFlagsJavaScriptFile
    THIS_NODE_OR_ANY_SUB_NODES_HAS_ERROR = 0x20000; // NodeFlagsThisNodeOrAnySubNodesHasError
    HAS_ASYNC_FUNCTIONS = 0x40000; // NodeFlagsHasAsyncFunctions
    POSSIBLY_CONTAINS_DYNAMIC_IMPORT = 0x80000; // NodeFlagsPossiblyContainsDynamicImport
    POSSIBLY_CONTAINS_IMPORT_META = 0x100000; // NodeFlagsPossiblyContainsImportMeta
    HAS_JS_DOC = 0x200000; // NodeFlagsHasJSDoc
    JS_DOC = 0x400000; // NodeFlagsJSDoc
    AMBIENT = 0x800000; // NodeFlagsAmbient
    IN_WITH_STATEMENT = 0x1000000; // NodeFlagsInWithStatement
    JSON_FILE = 0x2000000; // NodeFlagsJsonFile
    POSSIBLY_CONTAINS_DEPRECATED_TAG = 0x4000000; // NodeFlagsPossiblyContainsDeprecatedTag
    UNREACHABLE = 0x8000000; // NodeFlagsUnreachable
    REPARSER_TRANSFORMED_LITERAL = 0x10000000; // NodeFlagsReparserTransformedLiteral
    // PERF (not in Go): parser context of the nodes in a type literal, an interface, a type
    // alias, a class property, a static block, a computed name or a decorator.
    IN_TYPE_OR_PROPERTY = 0x20000000;
    // PERF (not in Go): parser context of the true type of a conditional type and of the type of
    // a mapped type.
    IN_TRUE_OR_MAPPED_TYPE = 0x40000000;
    NOT_IN_GO = 0x60000000;
    BLOCK_SCOPED = 7; // NodeFlagsBlockScoped
    CONSTANT = 6; // NodeFlagsConstant
    AWAIT_USING = 6; // NodeFlagsAwaitUsing
    REACHABILITY_CHECK_FLAGS = 0x300; // NodeFlagsReachabilityCheckFlags
    REACHABILITY_AND_EMIT_FLAGS = 0x40300; // NodeFlagsReachabilityAndEmitFlags
    CONTEXT_FLAGS = 0x1817c00; // NodeFlagsContextFlags
    TYPE_EXCLUDES_FLAGS = 0x2800; // NodeFlagsTypeExcludesFlags
    PERMANENTLY_SET_INCREMENTAL_FLAGS = 0x180000; // NodeFlagsPermanentlySetIncrementalFlags
    IDENTIFIER_HAS_EXTENDED_UNICODE_ESCAPE = 0x80; // NodeFlagsIdentifierHasExtendedUnicodeEscape
    IDENTIFIER_IS_IN_JS_DOC_NAMESPACE = 0x40000; // NodeFlagsIdentifierIsInJSDocNamespace
    NESTED_NAMESPACE = 0x20; // NodeFlagsNestedNamespace
});

go_flags!(SubtreeFacts, u32 {
    SUBTREE_CONTAINS_TYPE_SCRIPT = 1; // SubtreeContainsTypeScript
    SUBTREE_CONTAINS_JSX = 2; // SubtreeContainsJsx
    SUBTREE_CONTAINS_ES_DECORATORS = 4; // SubtreeContainsESDecorators
    SUBTREE_CONTAINS_USING = 8; // SubtreeContainsUsing
    SUBTREE_CONTAINS_CLASS_STATIC_BLOCKS = 0x10; // SubtreeContainsClassStaticBlocks
    SUBTREE_CONTAINS_ES_CLASS_FIELDS = 0x20; // SubtreeContainsESClassFields
    SUBTREE_CONTAINS_LOGICAL_ASSIGNMENTS = 0x40; // SubtreeContainsLogicalAssignments
    SUBTREE_CONTAINS_NULLISH_COALESCING = 0x80; // SubtreeContainsNullishCoalescing
    SUBTREE_CONTAINS_OPTIONAL_CHAINING = 0x100; // SubtreeContainsOptionalChaining
    SUBTREE_CONTAINS_MISSING_CATCH_CLAUSE_VARIABLE = 0x200; // SubtreeContainsMissingCatchClauseVariable
    SUBTREE_CONTAINS_ES_OBJECT_REST_OR_SPREAD = 0x400; // SubtreeContainsESObjectRestOrSpread
    SUBTREE_CONTAINS_FOR_AWAIT_OR_ASYNC_GENERATOR = 0x800; // SubtreeContainsForAwaitOrAsyncGenerator
    SUBTREE_CONTAINS_ANY_AWAIT = 0x1000; // SubtreeContainsAnyAwait
    SUBTREE_CONTAINS_EXPONENTIATION_OPERATOR = 0x2000; // SubtreeContainsExponentiationOperator
    SUBTREE_CONTAINS_LEXICAL_THIS = 0x4000; // SubtreeContainsLexicalThis
    SUBTREE_CONTAINS_LEXICAL_SUPER = 0x8000; // SubtreeContainsLexicalSuper
    SUBTREE_CONTAINS_REST_OR_SPREAD = 0x10000; // SubtreeContainsRestOrSpread
    SUBTREE_CONTAINS_OBJECT_REST_OR_SPREAD = 0x20000; // SubtreeContainsObjectRestOrSpread
    SUBTREE_CONTAINS_AWAIT = 0x40000; // SubtreeContainsAwait
    SUBTREE_CONTAINS_DYNAMIC_IMPORT = 0x80000; // SubtreeContainsDynamicImport
    SUBTREE_CONTAINS_CLASS_FIELDS = 0x100000; // SubtreeContainsClassFields
    SUBTREE_CONTAINS_DECORATORS = 0x200000; // SubtreeContainsDecorators
    SUBTREE_CONTAINS_IDENTIFIER = 0x400000; // SubtreeContainsIdentifier
    SUBTREE_CONTAINS_PRIVATE_IDENTIFIER_IN_EXPRESSION = 0x800000; // SubtreeContainsPrivateIdentifierInExpression
    SUBTREE_CONTAINS_INVALID_TEMPLATE_ESCAPE = 0x1000000; // SubtreeContainsInvalidTemplateEscape
    COMPUTED = 0x2000000; // SubtreeFactsComputed
    NONE = 0; // SubtreeFactsNone
});

go_flags!(SymbolFlags, u32 {
    NONE = 0; // SymbolFlagsNone
    FUNCTION_SCOPED_VARIABLE = 1; // SymbolFlagsFunctionScopedVariable
    BLOCK_SCOPED_VARIABLE = 2; // SymbolFlagsBlockScopedVariable
    PROPERTY = 4; // SymbolFlagsProperty
    ENUM_MEMBER = 8; // SymbolFlagsEnumMember
    FUNCTION = 0x10; // SymbolFlagsFunction
    CLASS = 0x20; // SymbolFlagsClass
    INTERFACE = 0x40; // SymbolFlagsInterface
    CONST_ENUM = 0x80; // SymbolFlagsConstEnum
    REGULAR_ENUM = 0x100; // SymbolFlagsRegularEnum
    VALUE_MODULE = 0x200; // SymbolFlagsValueModule
    NAMESPACE_MODULE = 0x400; // SymbolFlagsNamespaceModule
    TYPE_LITERAL = 0x800; // SymbolFlagsTypeLiteral
    OBJECT_LITERAL = 0x1000; // SymbolFlagsObjectLiteral
    METHOD = 0x2000; // SymbolFlagsMethod
    CONSTRUCTOR = 0x4000; // SymbolFlagsConstructor
    GET_ACCESSOR = 0x8000; // SymbolFlagsGetAccessor
    SET_ACCESSOR = 0x10000; // SymbolFlagsSetAccessor
    SIGNATURE = 0x20000; // SymbolFlagsSignature
    TYPE_PARAMETER = 0x40000; // SymbolFlagsTypeParameter
    TYPE_ALIAS = 0x80000; // SymbolFlagsTypeAlias
    EXPORT_VALUE = 0x100000; // SymbolFlagsExportValue
    ALIAS = 0x200000; // SymbolFlagsAlias
    PROTOTYPE = 0x400000; // SymbolFlagsPrototype
    EXPORT_STAR = 0x800000; // SymbolFlagsExportStar
    OPTIONAL = 0x1000000; // SymbolFlagsOptional
    TRANSIENT = 0x2000000; // SymbolFlagsTransient
    ASSIGNMENT = 0x4000000; // SymbolFlagsAssignment
    MODULE_EXPORTS = 0x8000000; // SymbolFlagsModuleExports
    CONST_ENUM_ONLY_MODULE = 0x10000000; // SymbolFlagsConstEnumOnlyModule
    REPLACEABLE_BY_METHOD = 0x20000000; // SymbolFlagsReplaceableByMethod
    GLOBAL_LOOKUP = 0x40000000; // SymbolFlagsGlobalLookup
    NAME_PROXY = 0x40000000; // SymbolFlagsNameProxy
    ALL = 0x3fffffff; // SymbolFlagsAll
    ENUM = 0x180; // SymbolFlagsEnum
    VARIABLE = 3; // SymbolFlagsVariable
    VALUE = 0x1b3bf; // SymbolFlagsValue
    TYPE = 0xc09e8; // SymbolFlagsType
    NAMESPACE = 0x780; // SymbolFlagsNamespace
    MODULE = 0x600; // SymbolFlagsModule
    ACCESSOR = 0x18000; // SymbolFlagsAccessor
    FUNCTION_SCOPED_VARIABLE_EXCLUDES = 0x1b3be; // SymbolFlagsFunctionScopedVariableExcludes
    BLOCK_SCOPED_VARIABLE_EXCLUDES = 0x1b3bf; // SymbolFlagsBlockScopedVariableExcludes
    PARAMETER_EXCLUDES = 0x1b3bf; // SymbolFlagsParameterExcludes
    PROPERTY_EXCLUDES = 0x33bb; // SymbolFlagsPropertyExcludes
    ENUM_MEMBER_EXCLUDES = 0xdbbff; // SymbolFlagsEnumMemberExcludes
    FUNCTION_EXCLUDES = 0x1b18f; // SymbolFlagsFunctionExcludes
    CLASS_EXCLUDES = 0xdb9af; // SymbolFlagsClassExcludes
    INTERFACE_EXCLUDES = 0xc0988; // SymbolFlagsInterfaceExcludes
    REGULAR_ENUM_EXCLUDES = 0xdb8ff; // SymbolFlagsRegularEnumExcludes
    CONST_ENUM_EXCLUDES = 0xdbb7f; // SymbolFlagsConstEnumExcludes
    VALUE_MODULE_EXCLUDES = 0x1b08f; // SymbolFlagsValueModuleExcludes
    NAMESPACE_MODULE_EXCLUDES = 0; // SymbolFlagsNamespaceModuleExcludes
    METHOD_EXCLUDES = 0x193bf; // SymbolFlagsMethodExcludes
    GET_ACCESSOR_EXCLUDES = 0xb3bb; // SymbolFlagsGetAccessorExcludes
    SET_ACCESSOR_EXCLUDES = 0x133bb; // SymbolFlagsSetAccessorExcludes
    ACCESSOR_EXCLUDES = 0x1b3bb; // SymbolFlagsAccessorExcludes
    TYPE_PARAMETER_EXCLUDES = 0x809e8; // SymbolFlagsTypeParameterExcludes
    TYPE_ALIAS_EXCLUDES = 0xc09e8; // SymbolFlagsTypeAliasExcludes
    ALIAS_EXCLUDES = 0x200000; // SymbolFlagsAliasExcludes
    MODULE_MEMBER = 0x2807f3; // SymbolFlagsModuleMember
    EXPORT_HAS_LOCAL = 0x3b0; // SymbolFlagsExportHasLocal
    BLOCK_SCOPED = 0x1a2; // SymbolFlagsBlockScoped
    PROPERTY_OR_ACCESSOR = 0x18004; // SymbolFlagsPropertyOrAccessor
    CLASS_MEMBER = 0x1a004; // SymbolFlagsClassMember
    EXPORT_SUPPORTS_DEFAULT_MODIFIER = 0x70; // SymbolFlagsExportSupportsDefaultModifier
    EXPORT_DOES_NOT_SUPPORT_DEFAULT_MODIFIER = 0xffffff8f; // SymbolFlagsExportDoesNotSupportDefaultModifier
    LATE_BINDING_CONTAINER = 0x1870; // SymbolFlagsLateBindingContainer
});

go_flags!(TokenFlags, i32 {
    NONE = 0; // TokenFlagsNone
    PRECEDING_LINE_BREAK = 1; // TokenFlagsPrecedingLineBreak
    PRECEDING_JS_DOC_COMMENT = 2; // TokenFlagsPrecedingJSDocComment
    UNTERMINATED = 4; // TokenFlagsUnterminated
    EXTENDED_UNICODE_ESCAPE = 8; // TokenFlagsExtendedUnicodeEscape
    SCIENTIFIC = 16; // TokenFlagsScientific
    OCTAL = 32; // TokenFlagsOctal
    HEX_SPECIFIER = 64; // TokenFlagsHexSpecifier
    BINARY_SPECIFIER = 128; // TokenFlagsBinarySpecifier
    OCTAL_SPECIFIER = 256; // TokenFlagsOctalSpecifier
    CONTAINS_SEPARATOR = 512; // TokenFlagsContainsSeparator
    UNICODE_ESCAPE = 1024; // TokenFlagsUnicodeEscape
    CONTAINS_INVALID_ESCAPE = 2048; // TokenFlagsContainsInvalidEscape
    HEX_ESCAPE = 4096; // TokenFlagsHexEscape
    CONTAINS_LEADING_ZERO = 8192; // TokenFlagsContainsLeadingZero
    CONTAINS_INVALID_SEPARATOR = 16384; // TokenFlagsContainsInvalidSeparator
    PRECEDING_JS_DOC_LEADING_ASTERISKS = 32768; // TokenFlagsPrecedingJSDocLeadingAsterisks
    SINGLE_QUOTE = 65536; // TokenFlagsSingleQuote
    PRECEDING_JS_DOC_WITH_DEPRECATED = 131072; // TokenFlagsPrecedingJSDocWithDeprecated
    PRECEDING_JS_DOC_WITH_SEE_OR_LINK = 262144; // TokenFlagsPrecedingJSDocWithSeeOrLink
    BINARY_OR_OCTAL_SPECIFIER = 384; // TokenFlagsBinaryOrOctalSpecifier
    WITH_SPECIFIER = 448; // TokenFlagsWithSpecifier
    STRING_LITERAL_FLAGS = 72716; // TokenFlagsStringLiteralFlags
    NUMERIC_LITERAL_FLAGS = 25584; // TokenFlagsNumericLiteralFlags
    TEMPLATE_LITERAL_LIKE_FLAGS = 7180; // TokenFlagsTemplateLiteralLikeFlags
    REGULAR_EXPRESSION_LITERAL_FLAGS = 4; // TokenFlagsRegularExpressionLiteralFlags
    IS_INVALID = 26656; // TokenFlagsIsInvalid
});

go_flags!(OuterExpressionKinds, u16 {
    OEK_PARENTHESES = 1; // OEKParentheses
    OEK_TYPE_ASSERTIONS = 2; // OEKTypeAssertions
    OEK_NON_NULL_ASSERTIONS = 4; // OEKNonNullAssertions
    OEK_PARTIALLY_EMITTED_EXPRESSIONS = 8; // OEKPartiallyEmittedExpressions
    OEK_EXPRESSIONS_WITH_TYPE_ARGUMENTS = 0x10; // OEKExpressionsWithTypeArguments
    OEK_SATISFIES = 0x20; // OEKSatisfies
    OEK_EXCLUDE_JS_DOC_TYPE_ASSERTION = 0x40; // OEKExcludeJSDocTypeAssertion
    OEK_ASSIGNMENTS = 0x80; // OEKAssignments
    OEK_COMMA = 0x100; // OEKComma
});

go_enum!(FindAncestorResult, i32 {
    FIND_ANCESTOR_FALSE = 0; // FindAncestorFalse
    FIND_ANCESTOR_TRUE = 1; // FindAncestorTrue
    FIND_ANCESTOR_QUIT = 2; // FindAncestorQuit
});

go_enum!(JSDeclarationKind, i64 {
    NONE = 0; // JSDeclarationKindNone
    MODULE_EXPORTS = 1; // JSDeclarationKindModuleExports
    EXPORTS_PROPERTY = 2; // JSDeclarationKindExportsProperty
    THIS_PROPERTY = 3; // JSDeclarationKindThisProperty
    PROPERTY = 4; // JSDeclarationKindProperty
    OBJECT_DEFINE_PROPERTY_VALUE = 5; // JSDeclarationKindObjectDefinePropertyValue
    OBJECT_DEFINE_PROPERTY_EXPORTS = 6; // JSDeclarationKindObjectDefinePropertyExports
});

go_flags!(SemanticMeaning, i32 {
    NONE = 0; // SemanticMeaningNone
    VALUE = 1; // SemanticMeaningValue
    TYPE = 2; // SemanticMeaningType
    NAMESPACE = 4; // SemanticMeaningNamespace
    ALL = 7; // SemanticMeaningAll
});

go_enum!(ModuleInstanceState, i32 {
    UNKNOWN = 0; // ModuleInstanceStateUnknown
    NON_INSTANTIATED = 1; // ModuleInstanceStateNonInstantiated
    INSTANTIATED = 2; // ModuleInstanceStateInstantiated
    CONST_ENUM_ONLY = 3; // ModuleInstanceStateConstEnumOnly
});

go_enum!(AccessKind, i32 {
    READ = 0; // AccessKindRead
    WRITE = 1; // AccessKindWrite
    READ_WRITE = 2; // AccessKindReadWrite
});

go_enum!(CommentDirectiveKind, i32 {
    UNKNOWN = 0; // CommentDirectiveKindUnknown
    EXPECT_ERROR = 1; // CommentDirectiveKindExpectError
    IGNORE = 2; // CommentDirectiveKindIgnore
});

go_enum!(OperatorPrecedence, i64 {
    COMMA = 0; // OperatorPrecedenceComma
    SPREAD = 1; // OperatorPrecedenceSpread
    YIELD = 2; // OperatorPrecedenceYield
    ASSIGNMENT = 3; // OperatorPrecedenceAssignment
    CONDITIONAL = 4; // OperatorPrecedenceConditional
    LOGICAL_OR = 5; // OperatorPrecedenceLogicalOR
    LOGICAL_AND = 6; // OperatorPrecedenceLogicalAND
    BITWISE_OR = 7; // OperatorPrecedenceBitwiseOR
    BITWISE_XOR = 8; // OperatorPrecedenceBitwiseXOR
    BITWISE_AND = 9; // OperatorPrecedenceBitwiseAND
    EQUALITY = 10; // OperatorPrecedenceEquality
    RELATIONAL = 11; // OperatorPrecedenceRelational
    SHIFT = 12; // OperatorPrecedenceShift
    ADDITIVE = 13; // OperatorPrecedenceAdditive
    MULTIPLICATIVE = 14; // OperatorPrecedenceMultiplicative
    EXPONENTIATION = 15; // OperatorPrecedenceExponentiation
    UNARY = 16; // OperatorPrecedenceUnary
    UPDATE = 17; // OperatorPrecedenceUpdate
    LEFT_HAND_SIDE = 18; // OperatorPrecedenceLeftHandSide
    OPTIONAL_CHAIN = 19; // OperatorPrecedenceOptionalChain
    MEMBER = 20; // OperatorPrecedenceMember
    PRIMARY = 21; // OperatorPrecedencePrimary
    PARENTHESES = 22; // OperatorPrecedenceParentheses
    LOWEST = 0; // OperatorPrecedenceLowest
    HIGHEST = 22; // OperatorPrecedenceHighest
    DISALLOW_COMMA = 2; // OperatorPrecedenceDisallowComma
    COALESCE = 5; // OperatorPrecedenceCoalesce
    INVALID = -1; // OperatorPrecedenceInvalid
});

go_flags!(OperatorPrecedenceFlags, i64 {
    NONE = 0; // OperatorPrecedenceFlagsNone
    NEW_WITHOUT_ARGUMENTS = 1; // OperatorPrecedenceFlagsNewWithoutArguments
    OPTIONAL_CHAIN = 2; // OperatorPrecedenceFlagsOptionalChain
});

go_enum!(TypePrecedence, i32 {
    CONDITIONAL = 0; // TypePrecedenceConditional
    JS_DOC = 1; // TypePrecedenceJSDoc
    FUNCTION = 2; // TypePrecedenceFunction
    UNION = 3; // TypePrecedenceUnion
    INTERSECTION = 4; // TypePrecedenceIntersection
    TYPE_OPERATOR = 5; // TypePrecedenceTypeOperator
    POSTFIX = 6; // TypePrecedencePostfix
    NON_ARRAY = 7; // TypePrecedenceNonArray
    LOWEST = 0; // TypePrecedenceLowest
    HIGHEST = 7; // TypePrecedenceHighest
});

go_flags!(ContainerFlags, i32 {
    NONE = 0; // ContainerFlagsNone
    IS_CONTAINER = 1; // ContainerFlagsIsContainer
    IS_BLOCK_SCOPED_CONTAINER = 2; // ContainerFlagsIsBlockScopedContainer
    IS_CONTROL_FLOW_CONTAINER = 4; // ContainerFlagsIsControlFlowContainer
    IS_FUNCTION_LIKE = 8; // ContainerFlagsIsFunctionLike
    IS_FUNCTION_EXPRESSION = 16; // ContainerFlagsIsFunctionExpression
    HAS_LOCALS = 32; // ContainerFlagsHasLocals
    IS_INTERFACE = 64; // ContainerFlagsIsInterface
    IS_OBJECT_LITERAL_OR_CLASS_EXPRESSION_METHOD_OR_ACCESSOR = 128; // ContainerFlagsIsObjectLiteralOrClassExpressionMethodOrAccessor
    IS_THIS_CONTAINER = 256; // ContainerFlagsIsThisContainer
    PROPAGATES_THIS_KEYWORD = 512; // ContainerFlagsPropagatesThisKeyword
});

go_flags!(CheckMode, u32 {
    NORMAL = 0; // CheckModeNormal
    CONTEXTUAL = 1; // CheckModeContextual
    INFERENTIAL = 2; // CheckModeInferential
    SKIP_CONTEXT_SENSITIVE = 4; // CheckModeSkipContextSensitive
    SKIP_GENERIC_FUNCTIONS = 8; // CheckModeSkipGenericFunctions
    IS_FOR_SIGNATURE_HELP = 0x10; // CheckModeIsForSignatureHelp
    REST_BINDING_ELEMENT = 0x20; // CheckModeRestBindingElement
    TYPE_ONLY = 0x40; // CheckModeTypeOnly
    FORCE_TUPLE = 0x80; // CheckModeForceTuple
});

go_enum!(TypeSystemPropertyName, i32 {
    TYPE = 0; // TypeSystemPropertyNameType
    RESOLVED_BASE_CONSTRUCTOR_TYPE = 1; // TypeSystemPropertyNameResolvedBaseConstructorType
    DECLARED_TYPE = 2; // TypeSystemPropertyNameDeclaredType
    RESOLVED_RETURN_TYPE = 3; // TypeSystemPropertyNameResolvedReturnType
    RESOLVED_BASE_CONSTRAINT = 4; // TypeSystemPropertyNameResolvedBaseConstraint
    RESOLVED_TYPE_ARGUMENTS = 5; // TypeSystemPropertyNameResolvedTypeArguments
    RESOLVED_BASE_TYPES = 6; // TypeSystemPropertyNameResolvedBaseTypes
    WRITE_TYPE = 7; // TypeSystemPropertyNameWriteType
    INITIALIZER_IS_UNDEFINED = 8; // TypeSystemPropertyNameInitializerIsUndefined
    ALIAS_TARGET = 9; // TypeSystemPropertyNameAliasTarget
});

go_enum!(WideningKind, i32 {
    NORMAL = 0; // WideningKindNormal
    FUNCTION_RETURN = 1; // WideningKindFunctionReturn
    GENERATOR_NEXT = 2; // WideningKindGeneratorNext
    GENERATOR_YIELD = 3; // WideningKindGeneratorYield
});

go_enum!(CachedTypeKind, i32 {
    LITERAL_UNION_BASE_TYPE = 0; // CachedTypeKindLiteralUnionBaseType
    INDEX_TYPE = 1; // CachedTypeKindIndexType
    STRING_INDEX_TYPE = 2; // CachedTypeKindStringIndexType
    EQUIVALENT_BASE_TYPE = 3; // CachedTypeKindEquivalentBaseType
    APPARENT_TYPE = 4; // CachedTypeKindApparentType
    AWAITED_TYPE = 5; // CachedTypeKindAwaitedType
    EVOLVING_ARRAY_TYPE = 6; // CachedTypeKindEvolvingArrayType
    ARRAY_LITERAL_TYPE = 7; // CachedTypeKindArrayLiteralType
    PERMISSIVE_INSTANTIATION = 8; // CachedTypeKindPermissiveInstantiation
    RESTRICTIVE_INSTANTIATION = 9; // CachedTypeKindRestrictiveInstantiation
    RESTRICTIVE_TYPE_PARAMETER = 10; // CachedTypeKindRestrictiveTypeParameter
    INDEXED_ACCESS_FOR_READING = 11; // CachedTypeKindIndexedAccessForReading
    INDEXED_ACCESS_FOR_WRITING = 12; // CachedTypeKindIndexedAccessForWriting
    WIDENED = 13; // CachedTypeKindWidened
    REGULAR_OBJECT_LITERAL = 14; // CachedTypeKindRegularObjectLiteral
    PROMISED_TYPE_OF_PROMISE = 15; // CachedTypeKindPromisedTypeOfPromise
    DEFAULT_ONLY_TYPE = 16; // CachedTypeKindDefaultOnlyType
    SYNTHETIC_TYPE = 17; // CachedTypeKindSyntheticType
    DECORATOR_CONTEXT = 18; // CachedTypeKindDecoratorContext
    DECORATOR_CONTEXT_STATIC = 19; // CachedTypeKindDecoratorContextStatic
    DECORATOR_CONTEXT_PRIVATE = 20; // CachedTypeKindDecoratorContextPrivate
    DECORATOR_CONTEXT_PRIVATE_STATIC = 21; // CachedTypeKindDecoratorContextPrivateStatic
    NON_DISTRIBUTED_CONDITIONAL_TYPE = 22; // CachedTypeKindNonDistributedConditionalType
    SIMPLIFIED_CONDITIONAL_TYPE_FOR_READING = 23; // CachedTypeKindSimplifiedConditionalTypeForReading
    SIMPLIFIED_CONDITIONAL_TYPE_FOR_WRITING = 24; // CachedTypeKindSimplifiedConditionalTypeForWriting
});

go_flags!(InferenceFlags, u32 {
    NONE = 0; // InferenceFlagsNone
    NO_DEFAULT = 1; // InferenceFlagsNoDefault
    ANY_DEFAULT = 2; // InferenceFlagsAnyDefault
    SKIPPED_GENERIC_FUNCTION = 4; // InferenceFlagsSkippedGenericFunction
    NO_CONSTRAINT_CHECKS = 8; // InferenceFlagsNoConstraintChecks
});

go_flags!(InferencePriority, i32 {
    NONE = 0; // InferencePriorityNone
    NAKED_TYPE_VARIABLE = 1; // InferencePriorityNakedTypeVariable
    SPECULATIVE_TUPLE = 2; // InferencePrioritySpeculativeTuple
    SUBSTITUTE_SOURCE = 4; // InferencePrioritySubstituteSource
    HOMOMORPHIC_MAPPED_TYPE = 8; // InferencePriorityHomomorphicMappedType
    PARTIAL_HOMOMORPHIC_MAPPED_TYPE = 16; // InferencePriorityPartialHomomorphicMappedType
    MAPPED_TYPE_CONSTRAINT = 32; // InferencePriorityMappedTypeConstraint
    CONTRAVARIANT_CONDITIONAL = 64; // InferencePriorityContravariantConditional
    RETURN_TYPE = 128; // InferencePriorityReturnType
    LITERAL_KEYOF = 256; // InferencePriorityLiteralKeyof
    NO_CONSTRAINTS = 512; // InferencePriorityNoConstraints
    ALWAYS_STRICT = 1024; // InferencePriorityAlwaysStrict
    MAX_VALUE = 2048; // InferencePriorityMaxValue
    CIRCULARITY = -1; // InferencePriorityCircularity
    PRIORITY_IMPLIES_COMBINATION = 416; // InferencePriorityPriorityImpliesCombination
});

go_flags!(DeclarationMeaning, u32 {
    GET_ACCESSOR = 1; // DeclarationMeaningGetAccessor
    SET_ACCESSOR = 2; // DeclarationMeaningSetAccessor
    PROPERTY_ASSIGNMENT = 4; // DeclarationMeaningPropertyAssignment
    METHOD = 8; // DeclarationMeaningMethod
    PRIVATE_STATIC = 0x10; // DeclarationMeaningPrivateStatic
    GET_OR_SET_ACCESSOR = 3; // DeclarationMeaningGetOrSetAccessor
    PROPERTY_ASSIGNMENT_OR_METHOD = 0xc; // DeclarationMeaningPropertyAssignmentOrMethod
});

go_enum!(DeclarationSpaces, i32 {
    NONE = 0; // DeclarationSpacesNone
    EXPORT_VALUE = 1; // DeclarationSpacesExportValue
    EXPORT_TYPE = 2; // DeclarationSpacesExportType
    EXPORT_NAMESPACE = 4; // DeclarationSpacesExportNamespace
});

go_enum!(IntrinsicTypeKind, i32 {
    UNKNOWN = 0; // IntrinsicTypeKindUnknown
    UPPERCASE = 1; // IntrinsicTypeKindUppercase
    LOWERCASE = 2; // IntrinsicTypeKindLowercase
    CAPITALIZE = 3; // IntrinsicTypeKindCapitalize
    UNCAPITALIZE = 4; // IntrinsicTypeKindUncapitalize
    NO_INFER = 5; // IntrinsicTypeKindNoInfer
});

go_flags!(MappedTypeModifiers, u32 {
    INCLUDE_READONLY = 1; // MappedTypeModifiersIncludeReadonly
    EXCLUDE_READONLY = 2; // MappedTypeModifiersExcludeReadonly
    INCLUDE_OPTIONAL = 4; // MappedTypeModifiersIncludeOptional
    EXCLUDE_OPTIONAL = 8; // MappedTypeModifiersExcludeOptional
});

go_enum!(MappedTypeNameTypeKind, i32 {
    NONE = 0; // MappedTypeNameTypeKindNone
    FILTERING = 1; // MappedTypeNameTypeKindFiltering
    REMAPPING = 2; // MappedTypeNameTypeKindRemapping
});

go_enum!(ReferenceHint, i32 {
    UNSPECIFIED = 0; // ReferenceHintUnspecified
    IDENTIFIER = 1; // ReferenceHintIdentifier
    PROPERTY = 2; // ReferenceHintProperty
    EXPORT_ASSIGNMENT = 3; // ReferenceHintExportAssignment
    JSX = 4; // ReferenceHintJsx
    EXPORT_IMPORT_EQUALS = 5; // ReferenceHintExportImportEquals
    EXPORT_SPECIFIER = 6; // ReferenceHintExportSpecifier
    DECORATOR = 7; // ReferenceHintDecorator
});

go_flags!(TypeFacts, u32 {
    NONE = 0; // TypeFactsNone
    TYPEOF_EQ_STRING = 1; // TypeFactsTypeofEQString
    TYPEOF_EQ_NUMBER = 2; // TypeFactsTypeofEQNumber
    TYPEOF_EQ_BIG_INT = 4; // TypeFactsTypeofEQBigInt
    TYPEOF_EQ_BOOLEAN = 8; // TypeFactsTypeofEQBoolean
    TYPEOF_EQ_SYMBOL = 0x10; // TypeFactsTypeofEQSymbol
    TYPEOF_EQ_OBJECT = 0x20; // TypeFactsTypeofEQObject
    TYPEOF_EQ_FUNCTION = 0x40; // TypeFactsTypeofEQFunction
    TYPEOF_EQ_HOST_OBJECT = 0x80; // TypeFactsTypeofEQHostObject
    TYPEOF_NE_STRING = 0x100; // TypeFactsTypeofNEString
    TYPEOF_NE_NUMBER = 0x200; // TypeFactsTypeofNENumber
    TYPEOF_NE_BIG_INT = 0x400; // TypeFactsTypeofNEBigInt
    TYPEOF_NE_BOOLEAN = 0x800; // TypeFactsTypeofNEBoolean
    TYPEOF_NE_SYMBOL = 0x1000; // TypeFactsTypeofNESymbol
    TYPEOF_NE_OBJECT = 0x2000; // TypeFactsTypeofNEObject
    TYPEOF_NE_FUNCTION = 0x4000; // TypeFactsTypeofNEFunction
    TYPEOF_NE_HOST_OBJECT = 0x8000; // TypeFactsTypeofNEHostObject
    EQ_UNDEFINED = 0x10000; // TypeFactsEQUndefined
    EQ_NULL = 0x20000; // TypeFactsEQNull
    EQ_UNDEFINED_OR_NULL = 0x40000; // TypeFactsEQUndefinedOrNull
    NE_UNDEFINED = 0x80000; // TypeFactsNEUndefined
    NE_NULL = 0x100000; // TypeFactsNENull
    NE_UNDEFINED_OR_NULL = 0x200000; // TypeFactsNEUndefinedOrNull
    TRUTHY = 0x400000; // TypeFactsTruthy
    FALSY = 0x800000; // TypeFactsFalsy
    IS_UNDEFINED = 0x1000000; // TypeFactsIsUndefined
    IS_NULL = 0x2000000; // TypeFactsIsNull
    IS_UNDEFINED_OR_NULL = 0x3000000; // TypeFactsIsUndefinedOrNull
    ALL = 0x7ffffff; // TypeFactsAll
    BASE_STRING_STRICT_FACTS = 0x38fe01; // TypeFactsBaseStringStrictFacts
    BASE_STRING_FACTS = 0xbffe01; // TypeFactsBaseStringFacts
    STRING_STRICT_FACTS = 0xf8fe01; // TypeFactsStringStrictFacts
    STRING_FACTS = 0xfffe01; // TypeFactsStringFacts
    EMPTY_STRING_STRICT_FACTS = 0xb8fe01; // TypeFactsEmptyStringStrictFacts
    EMPTY_STRING_FACTS = 0xbffe01; // TypeFactsEmptyStringFacts
    NON_EMPTY_STRING_STRICT_FACTS = 0x78fe01; // TypeFactsNonEmptyStringStrictFacts
    NON_EMPTY_STRING_FACTS = 0xfffe01; // TypeFactsNonEmptyStringFacts
    BASE_NUMBER_STRICT_FACTS = 0x38fd02; // TypeFactsBaseNumberStrictFacts
    BASE_NUMBER_FACTS = 0xbffd02; // TypeFactsBaseNumberFacts
    NUMBER_STRICT_FACTS = 0xf8fd02; // TypeFactsNumberStrictFacts
    NUMBER_FACTS = 0xfffd02; // TypeFactsNumberFacts
    ZERO_NUMBER_STRICT_FACTS = 0xb8fd02; // TypeFactsZeroNumberStrictFacts
    ZERO_NUMBER_FACTS = 0xbffd02; // TypeFactsZeroNumberFacts
    NON_ZERO_NUMBER_STRICT_FACTS = 0x78fd02; // TypeFactsNonZeroNumberStrictFacts
    NON_ZERO_NUMBER_FACTS = 0xfffd02; // TypeFactsNonZeroNumberFacts
    BASE_BIG_INT_STRICT_FACTS = 0x38fb04; // TypeFactsBaseBigIntStrictFacts
    BASE_BIG_INT_FACTS = 0xbffb04; // TypeFactsBaseBigIntFacts
    BIG_INT_STRICT_FACTS = 0xf8fb04; // TypeFactsBigIntStrictFacts
    BIG_INT_FACTS = 0xfffb04; // TypeFactsBigIntFacts
    ZERO_BIG_INT_STRICT_FACTS = 0xb8fb04; // TypeFactsZeroBigIntStrictFacts
    ZERO_BIG_INT_FACTS = 0xbffb04; // TypeFactsZeroBigIntFacts
    NON_ZERO_BIG_INT_STRICT_FACTS = 0x78fb04; // TypeFactsNonZeroBigIntStrictFacts
    NON_ZERO_BIG_INT_FACTS = 0xfffb04; // TypeFactsNonZeroBigIntFacts
    BASE_BOOLEAN_STRICT_FACTS = 0x38f708; // TypeFactsBaseBooleanStrictFacts
    BASE_BOOLEAN_FACTS = 0xbff708; // TypeFactsBaseBooleanFacts
    BOOLEAN_STRICT_FACTS = 0xf8f708; // TypeFactsBooleanStrictFacts
    BOOLEAN_FACTS = 0xfff708; // TypeFactsBooleanFacts
    FALSE_STRICT_FACTS = 0xb8f708; // TypeFactsFalseStrictFacts
    FALSE_FACTS = 0xbff708; // TypeFactsFalseFacts
    TRUE_STRICT_FACTS = 0x78f708; // TypeFactsTrueStrictFacts
    TRUE_FACTS = 0xfff708; // TypeFactsTrueFacts
    SYMBOL_STRICT_FACTS = 0x78ef10; // TypeFactsSymbolStrictFacts
    SYMBOL_FACTS = 0xffef10; // TypeFactsSymbolFacts
    OBJECT_STRICT_FACTS = 0x785fa0; // TypeFactsObjectStrictFacts
    OBJECT_FACTS = 0xff5fa0; // TypeFactsObjectFacts
    FUNCTION_STRICT_FACTS = 0x783fc0; // TypeFactsFunctionStrictFacts
    FUNCTION_FACTS = 0xff3fc0; // TypeFactsFunctionFacts
    VOID_FACTS = 0x95ff00; // TypeFactsVoidFacts
    UNDEFINED_FACTS = 0x195ff00; // TypeFactsUndefinedFacts
    NULL_FACTS = 0x28edf20; // TypeFactsNullFacts
    EMPTY_OBJECT_STRICT_FACTS = 0x4f8ffff; // TypeFactsEmptyObjectStrictFacts
    EMPTY_OBJECT_FACTS = 0x4ffffff; // TypeFactsEmptyObjectFacts
    UNKNOWN_FACTS = 0x4ffffff; // TypeFactsUnknownFacts
    ALL_TYPEOF_NE = 0x87f00; // TypeFactsAllTypeofNE
    OR_FACTS_MASK = 0x2040; // TypeFactsOrFactsMask
    AND_FACTS_MASK = 0x7ffdfbf; // TypeFactsAndFactsMask
});

go_flags!(IterationUse, u32 {
    ALLOWS_SYNC_ITERABLES_FLAG = 1; // IterationUseAllowsSyncIterablesFlag
    ALLOWS_ASYNC_ITERABLES_FLAG = 2; // IterationUseAllowsAsyncIterablesFlag
    ALLOWS_STRING_INPUT_FLAG = 4; // IterationUseAllowsStringInputFlag
    FOR_OF_FLAG = 8; // IterationUseForOfFlag
    YIELD_STAR_FLAG = 0x10; // IterationUseYieldStarFlag
    SPREAD_FLAG = 0x20; // IterationUseSpreadFlag
    DESTRUCTURING_FLAG = 0x40; // IterationUseDestructuringFlag
    POSSIBLY_OUT_OF_BOUNDS = 0x80; // IterationUsePossiblyOutOfBounds
    ELEMENT = 1; // IterationUseElement
    SPREAD = 0x21; // IterationUseSpread
    DESTRUCTURING = 0x41; // IterationUseDestructuring
    FOR_OF = 0xd; // IterationUseForOf
    FOR_AWAIT_OF = 0xf; // IterationUseForAwaitOf
    YIELD_STAR = 0x11; // IterationUseYieldStar
    ASYNC_YIELD_STAR = 0x13; // IterationUseAsyncYieldStar
    GENERATOR_RETURN_TYPE = 1; // IterationUseGeneratorReturnType
    ASYNC_GENERATOR_RETURN_TYPE = 2; // IterationUseAsyncGeneratorReturnType
    CACHE_FLAGS = 0xb; // IterationUseCacheFlags
});

go_enum!(IterationTypeKind, i32 {
    YIELD = 0; // IterationTypeKindYield
    RETURN = 1; // IterationTypeKindReturn
    NEXT = 2; // IterationTypeKindNext
});

go_flags!(UnusedKind, i32 {
    LOCAL = 0; // UnusedKindLocal
    PARAMETER = 1; // UnusedKindParameter
});

go_flags!(PredicateSemantics, u32 {
    NONE = 0; // PredicateSemanticsNone
    ALWAYS = 1; // PredicateSemanticsAlways
    NEVER = 2; // PredicateSemanticsNever
    SOMETIMES = 3; // PredicateSemanticsSometimes
});

go_enum!(ThisAssignmentDeclarationKind, i32 {
    THIS_ASSIGNMENT_DECLARATION_NONE = 0; // thisAssignmentDeclarationNone
    THIS_ASSIGNMENT_DECLARATION_TYPED = 1; // thisAssignmentDeclarationTyped
    THIS_ASSIGNMENT_DECLARATION_CONSTRUCTOR = 2; // thisAssignmentDeclarationConstructor
    THIS_ASSIGNMENT_DECLARATION_METHOD = 3; // thisAssignmentDeclarationMethod
});

go_enum!(UnionReduction, i32 {
    NONE = 0; // UnionReductionNone
    LITERAL = 1; // UnionReductionLiteral
    SUBTYPE = 2; // UnionReductionSubtype
});

go_flags!(IntersectionFlags, u32 {
    NONE = 0; // IntersectionFlagsNone
    NO_SUPERTYPE_REDUCTION = 1; // IntersectionFlagsNoSupertypeReduction
    NO_CONSTRAINT_REDUCTION = 2; // IntersectionFlagsNoConstraintReduction
});

go_flags!(ParseFlags, u32 {
    NONE = 0; // ParseFlagsNone
    YIELD = 1; // ParseFlagsYield
    AWAIT = 2; // ParseFlagsAwait
    TYPE = 4; // ParseFlagsType
    IGNORE_MISSING_OPEN_BRACE = 0x10; // ParseFlagsIgnoreMissingOpenBrace
    JS_DOC = 0x20; // ParseFlagsJSDoc
});

go_enum!(SignatureKind, i32 {
    CALL = 0; // SignatureKindCall
    CONSTRUCT = 1; // SignatureKindConstruct
});

go_enum!(MemberOverrideStatus, i32 {
    NONE = 0; // MemberOverrideStatusNone
    NEEDS_OVERRIDE = 1; // MemberOverrideStatusNeedsOverride
    HAS_INVALID_OVERRIDE = 2; // MemberOverrideStatusHasInvalidOverride
});

go_flags!(ContextFlags, u32 {
    NONE = 0; // ContextFlagsNone
    SIGNATURE = 1; // ContextFlagsSignature
    NO_CONSTRAINTS = 2; // ContextFlagsNoConstraints
    IGNORE_NODE_INFERENCES = 4; // ContextFlagsIgnoreNodeInferences
    SKIP_BINDING_PATTERNS = 8; // ContextFlagsSkipBindingPatterns
});

go_flags!(TypeFormatFlags, u32 {
    NONE = 0; // TypeFormatFlagsNone
    NO_TRUNCATION = 1; // TypeFormatFlagsNoTruncation
    WRITE_ARRAY_AS_GENERIC_TYPE = 2; // TypeFormatFlagsWriteArrayAsGenericType
    GENERATE_NAMES_FOR_SHADOWED_TYPE_PARAMS = 4; // TypeFormatFlagsGenerateNamesForShadowedTypeParams
    USE_STRUCTURAL_FALLBACK = 8; // TypeFormatFlagsUseStructuralFallback
    WRITE_TYPE_ARGUMENTS_OF_SIGNATURE = 0x20; // TypeFormatFlagsWriteTypeArgumentsOfSignature
    USE_FULLY_QUALIFIED_TYPE = 0x40; // TypeFormatFlagsUseFullyQualifiedType
    SUPPRESS_ANY_RETURN_TYPE = 0x100; // TypeFormatFlagsSuppressAnyReturnType
    MULTILINE_OBJECT_LITERALS = 0x400; // TypeFormatFlagsMultilineObjectLiterals
    WRITE_CLASS_EXPRESSION_AS_TYPE_LITERAL = 0x800; // TypeFormatFlagsWriteClassExpressionAsTypeLiteral
    USE_TYPE_OF_FUNCTION = 0x1000; // TypeFormatFlagsUseTypeOfFunction
    OMIT_PARAMETER_MODIFIERS = 0x2000; // TypeFormatFlagsOmitParameterModifiers
    USE_ALIAS_DEFINED_OUTSIDE_CURRENT_SCOPE = 0x4000; // TypeFormatFlagsUseAliasDefinedOutsideCurrentScope
    USE_SINGLE_QUOTES_FOR_STRING_LITERAL_TYPE = 0x10000000; // TypeFormatFlagsUseSingleQuotesForStringLiteralType
    NO_TYPE_REDUCTION = 0x20000000; // TypeFormatFlagsNoTypeReduction
    USE_INSTANTIATION_EXPRESSIONS = 0x40000000; // TypeFormatFlagsUseInstantiationExpressions
    OMIT_THIS_PARAMETER = 0x2000000; // TypeFormatFlagsOmitThisParameter
    WRITE_CALL_STYLE_SIGNATURE = 0x8000000; // TypeFormatFlagsWriteCallStyleSignature
    ALLOW_UNIQUE_ES_SYMBOL_TYPE = 0x100000; // TypeFormatFlagsAllowUniqueESSymbolType
    ADD_UNDEFINED = 0x20000; // TypeFormatFlagsAddUndefined
    WRITE_ARROW_STYLE_SIGNATURE = 0x40000; // TypeFormatFlagsWriteArrowStyleSignature
    IN_ARRAY_TYPE = 0x80000; // TypeFormatFlagsInArrayType
    IN_ELEMENT_TYPE = 0x200000; // TypeFormatFlagsInElementType
    IN_FIRST_TYPE_ARGUMENT = 0x400000; // TypeFormatFlagsInFirstTypeArgument
    IN_TYPE_ALIAS = 0x800000; // TypeFormatFlagsInTypeAlias
});

go_flags!(SymbolFormatFlags, u32 {
    NONE = 0; // SymbolFormatFlagsNone
    WRITE_TYPE_PARAMETERS_OR_ARGUMENTS = 1; // SymbolFormatFlagsWriteTypeParametersOrArguments
    USE_ONLY_EXTERNAL_ALIASING = 2; // SymbolFormatFlagsUseOnlyExternalAliasing
    ALLOW_ANY_NODE_KIND = 4; // SymbolFormatFlagsAllowAnyNodeKind
    USE_ALIAS_DEFINED_OUTSIDE_CURRENT_SCOPE = 8; // SymbolFormatFlagsUseAliasDefinedOutsideCurrentScope
    WRITE_COMPUTED_PROPS = 0x10; // SymbolFormatFlagsWriteComputedProps
    DO_NOT_INCLUDE_SYMBOL_CHAIN = 0x20; // SymbolFormatFlagsDoNotIncludeSymbolChain
});

go_flags!(ExternalEmitHelpers, u32 {
    REST = 1; // ExternalEmitHelpersRest
    DECORATE = 2; // ExternalEmitHelpersDecorate
    METADATA = 4; // ExternalEmitHelpersMetadata
    PARAM = 8; // ExternalEmitHelpersParam
    AWAITER = 0x10; // ExternalEmitHelpersAwaiter
    AWAIT = 0x20; // ExternalEmitHelpersAwait
    ASYNC_GENERATOR = 0x40; // ExternalEmitHelpersAsyncGenerator
    ASYNC_DELEGATOR = 0x80; // ExternalEmitHelpersAsyncDelegator
    ASYNC_VALUES = 0x100; // ExternalEmitHelpersAsyncValues
    EXPORT_STAR = 0x200; // ExternalEmitHelpersExportStar
    IMPORT_STAR = 0x400; // ExternalEmitHelpersImportStar
    IMPORT_DEFAULT = 0x800; // ExternalEmitHelpersImportDefault
    MAKE_TEMPLATE_OBJECT = 0x1000; // ExternalEmitHelpersMakeTemplateObject
    CLASS_PRIVATE_FIELD_GET = 0x2000; // ExternalEmitHelpersClassPrivateFieldGet
    CLASS_PRIVATE_FIELD_SET = 0x4000; // ExternalEmitHelpersClassPrivateFieldSet
    CLASS_PRIVATE_FIELD_IN = 0x8000; // ExternalEmitHelpersClassPrivateFieldIn
    SET_FUNCTION_NAME = 0x10000; // ExternalEmitHelpersSetFunctionName
    PROP_KEY = 0x20000; // ExternalEmitHelpersPropKey
    ADD_DISPOSABLE_RESOURCE_AND_DISPOSE_RESOURCES = 0x40000; // ExternalEmitHelpersAddDisposableResourceAndDisposeResources
    REWRITE_RELATIVE_IMPORT_EXTENSION = 0x80000; // ExternalEmitHelpersRewriteRelativeImportExtension
    ES_DECORATE_AND_RUN_INITIALIZERS = 2; // ExternalEmitHelpersESDecorateAndRunInitializers
    FIRST_EMIT_HELPER = 1; // ExternalEmitHelpersFirstEmitHelper
    LAST_EMIT_HELPER = 0x80000; // ExternalEmitHelpersLastEmitHelper
    FOR_AWAIT_OF_INCLUDES = 0x100; // ExternalEmitHelpersForAwaitOfIncludes
    ASYNC_GENERATOR_INCLUDES = 0x60; // ExternalEmitHelpersAsyncGeneratorIncludes
    ASYNC_DELEGATOR_INCLUDES = 0x1a0; // ExternalEmitHelpersAsyncDelegatorIncludes
});

go_enum!(MembersOrExportsResolutionKind, i64 {
    RESOLVED_EXPORTS = 0; // MembersOrExportsResolutionKindResolvedExports
    RESOLVED_MEMBERS = 1; // MembersOrExportsResolutionKindResolvedMembers
});

go_flags!(VarianceFlags, u32 {
    INVARIANT = 0; // VarianceFlagsInvariant
    COVARIANT = 1; // VarianceFlagsCovariant
    CONTRAVARIANT = 2; // VarianceFlagsContravariant
    BIVARIANT = 3; // VarianceFlagsBivariant
    INDEPENDENT = 4; // VarianceFlagsIndependent
    VARIANCE_MASK = 7; // VarianceFlagsVarianceMask
    UNMEASURABLE = 8; // VarianceFlagsUnmeasurable
    UNRELIABLE = 0x10; // VarianceFlagsUnreliable
    ALLOWS_STRUCTURAL_FALLBACK = 0x18; // VarianceFlagsAllowsStructuralFallback
});

go_flags!(AccessFlags, u32 {
    NONE = 0; // AccessFlagsNone
    INCLUDE_UNDEFINED = 1; // AccessFlagsIncludeUndefined
    NO_INDEX_SIGNATURES = 2; // AccessFlagsNoIndexSignatures
    WRITING = 4; // AccessFlagsWriting
    CACHE_SYMBOL = 8; // AccessFlagsCacheSymbol
    ALLOW_MISSING = 0x10; // AccessFlagsAllowMissing
    EXPRESSION_POSITION = 0x20; // AccessFlagsExpressionPosition
    REPORT_DEPRECATED = 0x40; // AccessFlagsReportDeprecated
    SUPPRESS_NO_IMPLICIT_ANY_ERROR = 0x80; // AccessFlagsSuppressNoImplicitAnyError
    CONTEXTUAL = 0x100; // AccessFlagsContextual
    PERSISTENT = 1; // AccessFlagsPersistent
});

go_flags!(NodeCheckFlags, u32 {
    NONE = 0; // NodeCheckFlagsNone
    TYPE_CHECKED = 1; // NodeCheckFlagsTypeChecked
    CONTEXT_CHECKED = 0x40; // NodeCheckFlagsContextChecked
    ENUM_VALUES_COMPUTED = 0x400; // NodeCheckFlagsEnumValuesComputed
    ASSIGNMENTS_MARKED = 0x20000; // NodeCheckFlagsAssignmentsMarked
    CONTAINS_CLASS_WITH_PRIVATE_IDENTIFIERS = 0x100000; // NodeCheckFlagsContainsClassWithPrivateIdentifiers
    CONTAINS_SUPER_PROPERTY_IN_STATIC_INITIALIZER = 0x200000; // NodeCheckFlagsContainsSuperPropertyInStaticInitializer
    IN_CHECK_IDENTIFIER = 0x400000; // NodeCheckFlagsInCheckIdentifier
    INITIALIZER_IS_UNDEFINED = 0x1000000; // NodeCheckFlagsInitializerIsUndefined
    INITIALIZER_IS_UNDEFINED_COMPUTED = 0x2000000; // NodeCheckFlagsInitializerIsUndefinedComputed
});

go_flags!(TypeFlags, u32 {
    NONE = 0; // TypeFlagsNone
    ANY = 1; // TypeFlagsAny
    UNKNOWN = 2; // TypeFlagsUnknown
    UNDEFINED = 4; // TypeFlagsUndefined
    NULL = 8; // TypeFlagsNull
    VOID = 0x10; // TypeFlagsVoid
    STRING = 0x20; // TypeFlagsString
    NUMBER = 0x40; // TypeFlagsNumber
    BIG_INT = 0x80; // TypeFlagsBigInt
    BOOLEAN = 0x100; // TypeFlagsBoolean
    ES_SYMBOL = 0x200; // TypeFlagsESSymbol
    STRING_LITERAL = 0x400; // TypeFlagsStringLiteral
    NUMBER_LITERAL = 0x800; // TypeFlagsNumberLiteral
    BIG_INT_LITERAL = 0x1000; // TypeFlagsBigIntLiteral
    BOOLEAN_LITERAL = 0x2000; // TypeFlagsBooleanLiteral
    UNIQUE_ES_SYMBOL = 0x4000; // TypeFlagsUniqueESSymbol
    ENUM_LITERAL = 0x8000; // TypeFlagsEnumLiteral
    ENUM = 0x10000; // TypeFlagsEnum
    NON_PRIMITIVE = 0x20000; // TypeFlagsNonPrimitive
    NEVER = 0x40000; // TypeFlagsNever
    TYPE_PARAMETER = 0x80000; // TypeFlagsTypeParameter
    OBJECT = 0x100000; // TypeFlagsObject
    INDEX = 0x200000; // TypeFlagsIndex
    TEMPLATE_LITERAL = 0x400000; // TypeFlagsTemplateLiteral
    STRING_MAPPING = 0x800000; // TypeFlagsStringMapping
    SUBSTITUTION = 0x1000000; // TypeFlagsSubstitution
    INDEXED_ACCESS = 0x2000000; // TypeFlagsIndexedAccess
    CONDITIONAL = 0x4000000; // TypeFlagsConditional
    UNION = 0x8000000; // TypeFlagsUnion
    INTERSECTION = 0x10000000; // TypeFlagsIntersection
    RESERVED1 = 0x20000000; // TypeFlagsReserved1
    RESERVED2 = 0x40000000; // TypeFlagsReserved2
    RESERVED3 = 0x80000000; // TypeFlagsReserved3
    ANY_OR_UNKNOWN = 3; // TypeFlagsAnyOrUnknown
    NULLABLE = 0xc; // TypeFlagsNullable
    LITERAL = 0x3c00; // TypeFlagsLiteral
    UNIT = 0x17c0c; // TypeFlagsUnit
    FRESHABLE = 0x13c00; // TypeFlagsFreshable
    STRING_OR_NUMBER_LITERAL = 0xc00; // TypeFlagsStringOrNumberLiteral
    STRING_OR_NUMBER_LITERAL_OR_UNIQUE = 0x4c00; // TypeFlagsStringOrNumberLiteralOrUnique
    DEFINITELY_FALSY = 0x3c1c; // TypeFlagsDefinitelyFalsy
    POSSIBLY_FALSY = 0x3dfc; // TypeFlagsPossiblyFalsy
    INTRINSIC = 0x602ff; // TypeFlagsIntrinsic
    STRING_LIKE = 0xc00420; // TypeFlagsStringLike
    NUMBER_LIKE = 0x10840; // TypeFlagsNumberLike
    BIG_INT_LIKE = 0x1080; // TypeFlagsBigIntLike
    BOOLEAN_LIKE = 0x2100; // TypeFlagsBooleanLike
    ENUM_LIKE = 0x18000; // TypeFlagsEnumLike
    ES_SYMBOL_LIKE = 0x4200; // TypeFlagsESSymbolLike
    VOID_LIKE = 0x14; // TypeFlagsVoidLike
    PRIMITIVE = 0xc1fffc; // TypeFlagsPrimitive
    DEFINITELY_NON_NULLABLE = 0xd3ffe0; // TypeFlagsDefinitelyNonNullable
    DISJOINT_DOMAINS = 0xc37ffc; // TypeFlagsDisjointDomains
    UNION_OR_INTERSECTION = 0x18000000; // TypeFlagsUnionOrIntersection
    STRUCTURED_TYPE = 0x18100000; // TypeFlagsStructuredType
    TYPE_VARIABLE = 0x2080000; // TypeFlagsTypeVariable
    INSTANTIABLE_NON_PRIMITIVE = 0x7080000; // TypeFlagsInstantiableNonPrimitive
    INSTANTIABLE_PRIMITIVE = 0xe00000; // TypeFlagsInstantiablePrimitive
    INSTANTIABLE = 0x7e80000; // TypeFlagsInstantiable
    STRUCTURED_OR_INSTANTIABLE = 0x1ff80000; // TypeFlagsStructuredOrInstantiable
    OBJECT_FLAGS_TYPE = 0x1814000d; // TypeFlagsObjectFlagsType
    SIMPLIFIABLE = 0x6200000; // TypeFlagsSimplifiable
    SINGLETON = 0x603ff; // TypeFlagsSingleton
    NARROWABLE = 0x1ffb7fe3; // TypeFlagsNarrowable
    INCLUDES_MASK = 0x18d7ffff; // TypeFlagsIncludesMask
    INCLUDES_MISSING_TYPE = 0x80000; // TypeFlagsIncludesMissingType
    INCLUDES_NON_WIDENING_TYPE = 0x200000; // TypeFlagsIncludesNonWideningType
    INCLUDES_WILDCARD = 0x2000000; // TypeFlagsIncludesWildcard
    INCLUDES_EMPTY_OBJECT = 0x4000000; // TypeFlagsIncludesEmptyObject
    INCLUDES_INSTANTIABLE = 0x1000000; // TypeFlagsIncludesInstantiable
    INCLUDES_CONSTRAINED_TYPE_VARIABLE = 0x20000000; // TypeFlagsIncludesConstrainedTypeVariable
    INCLUDES_ERROR = 0x40000000; // TypeFlagsIncludesError
    NOT_PRIMITIVE_UNION = 0x11140013; // TypeFlagsNotPrimitiveUnion
});

go_flags!(ObjectFlags, u32 {
    NONE = 0; // ObjectFlagsNone
    CLASS = 1; // ObjectFlagsClass
    INTERFACE = 2; // ObjectFlagsInterface
    REFERENCE = 4; // ObjectFlagsReference
    TUPLE = 8; // ObjectFlagsTuple
    ANONYMOUS = 0x10; // ObjectFlagsAnonymous
    MAPPED = 0x20; // ObjectFlagsMapped
    INSTANTIATED = 0x40; // ObjectFlagsInstantiated
    OBJECT_LITERAL = 0x80; // ObjectFlagsObjectLiteral
    EVOLVING_ARRAY = 0x100; // ObjectFlagsEvolvingArray
    OBJECT_LITERAL_PATTERN_WITH_COMPUTED_PROPERTIES = 0x200; // ObjectFlagsObjectLiteralPatternWithComputedProperties
    REVERSE_MAPPED = 0x400; // ObjectFlagsReverseMapped
    JSX_ATTRIBUTES = 0x800; // ObjectFlagsJsxAttributes
    JS_LITERAL = 0x1000; // ObjectFlagsJSLiteral
    FRESH_LITERAL = 0x2000; // ObjectFlagsFreshLiteral
    ARRAY_LITERAL = 0x4000; // ObjectFlagsArrayLiteral
    PRIMITIVE_UNION = 0x8000; // ObjectFlagsPrimitiveUnion
    CONTAINS_WIDENING_TYPE = 0x10000; // ObjectFlagsContainsWideningType
    CONTAINS_OBJECT_OR_ARRAY_LITERAL = 0x20000; // ObjectFlagsContainsObjectOrArrayLiteral
    NON_INFERRABLE_TYPE = 0x40000; // ObjectFlagsNonInferrableType
    COULD_CONTAIN_TYPE_VARIABLES_COMPUTED = 0x80000; // ObjectFlagsCouldContainTypeVariablesComputed
    COULD_CONTAIN_TYPE_VARIABLES = 0x100000; // ObjectFlagsCouldContainTypeVariables
    MEMBERS_RESOLVED = 0x200000; // ObjectFlagsMembersResolved
    CLASS_OR_INTERFACE = 3; // ObjectFlagsClassOrInterface
    REQUIRES_WIDENING = 0x30000; // ObjectFlagsRequiresWidening
    PROPAGATING_FLAGS = 0x70000; // ObjectFlagsPropagatingFlags
    INSTANTIATED_MAPPED = 0x60; // ObjectFlagsInstantiatedMapped
    OBJECT_TYPE_KIND_MASK = 0x300053f; // ObjectFlagsObjectTypeKindMask
    CONTAINS_SPREAD = 0x400000; // ObjectFlagsContainsSpread
    OBJECT_REST_TYPE = 0x800000; // ObjectFlagsObjectRestType
    INSTANTIATION_EXPRESSION_TYPE = 0x1000000; // ObjectFlagsInstantiationExpressionType
    SINGLE_SIGNATURE_TYPE = 0x2000000; // ObjectFlagsSingleSignatureType
    IS_CLASS_INSTANCE_CLONE = 0x4000000; // ObjectFlagsIsClassInstanceClone
    IDENTICAL_BASE_TYPE_CALCULATED = 0x8000000; // ObjectFlagsIdenticalBaseTypeCalculated
    IDENTICAL_BASE_TYPE_EXISTS = 0x10000000; // ObjectFlagsIdenticalBaseTypeExists
    FROM_TYPE_NODE = 0x20000000; // ObjectFlagsFromTypeNode
    IS_GENERIC_TYPE_COMPUTED = 0x400000; // ObjectFlagsIsGenericTypeComputed
    IS_GENERIC_OBJECT_TYPE = 0x800000; // ObjectFlagsIsGenericObjectType
    IS_GENERIC_INDEX_TYPE = 0x1000000; // ObjectFlagsIsGenericIndexType
    IS_GENERIC_TYPE = 0x1800000; // ObjectFlagsIsGenericType
    CONTAINS_INTERSECTIONS = 0x2000000; // ObjectFlagsContainsIntersections
    IS_UNKNOWN_LIKE_UNION_COMPUTED = 0x4000000; // ObjectFlagsIsUnknownLikeUnionComputed
    IS_UNKNOWN_LIKE_UNION = 0x8000000; // ObjectFlagsIsUnknownLikeUnion
    IS_UNIFORM_ENUM_COMPUTED = 0x10000000; // ObjectFlagsIsUniformEnumComputed
    IS_UNIFORM_ENUM = 0x20000000; // ObjectFlagsIsUniformEnum
    IS_NEVER_INTERSECTION_COMPUTED = 0x2000000; // ObjectFlagsIsNeverIntersectionComputed
    IS_NEVER_INTERSECTION = 0x4000000; // ObjectFlagsIsNeverIntersection
    IS_CONSTRAINED_TYPE_VARIABLE = 0x8000000; // ObjectFlagsIsConstrainedTypeVariable
});

go_flags!(ElementFlags, u32 {
    NONE = 0; // ElementFlagsNone
    REQUIRED = 1; // ElementFlagsRequired
    OPTIONAL = 2; // ElementFlagsOptional
    REST = 4; // ElementFlagsRest
    VARIADIC = 8; // ElementFlagsVariadic
    FIXED = 3; // ElementFlagsFixed
    VARIABLE = 0xc; // ElementFlagsVariable
    NON_REQUIRED = 0xe; // ElementFlagsNonRequired
    NON_REST = 0xb; // ElementFlagsNonRest
});

go_flags!(IndexFlags, u32 {
    NONE = 0; // IndexFlagsNone
    STRINGS_ONLY = 1; // IndexFlagsStringsOnly
    NO_INDEX_SIGNATURES = 2; // IndexFlagsNoIndexSignatures
    NO_REDUCIBLE_CHECK = 4; // IndexFlagsNoReducibleCheck
});

go_flags!(SignatureFlags, u32 {
    NONE = 0; // SignatureFlagsNone
    HAS_REST_PARAMETER = 1; // SignatureFlagsHasRestParameter
    HAS_LITERAL_TYPES = 2; // SignatureFlagsHasLiteralTypes
    CONSTRUCT = 4; // SignatureFlagsConstruct
    ABSTRACT = 8; // SignatureFlagsAbstract
    IS_INNER_CALL_CHAIN = 0x10; // SignatureFlagsIsInnerCallChain
    IS_OUTER_CALL_CHAIN = 0x20; // SignatureFlagsIsOuterCallChain
    IS_UNTYPED_SIGNATURE_IN_JS_FILE = 0x40; // SignatureFlagsIsUntypedSignatureInJSFile
    IS_NON_INFERRABLE = 0x80; // SignatureFlagsIsNonInferrable
    IS_SIGNATURE_CANDIDATE_FOR_OVERLOAD_FAILURE = 0x100; // SignatureFlagsIsSignatureCandidateForOverloadFailure
    PROPAGATING_FLAGS = 0x14f; // SignatureFlagsPropagatingFlags
    CALL_CHAIN_FLAGS = 0x30; // SignatureFlagsCallChainFlags
});

go_enum!(TypePredicateKind, i32 {
    THIS = 0; // TypePredicateKindThis
    IDENTIFIER = 1; // TypePredicateKindIdentifier
    ASSERTS_THIS = 2; // TypePredicateKindAssertsThis
    ASSERTS_IDENTIFIER = 3; // TypePredicateKindAssertsIdentifier
});

go_enum!(Ternary, i8 {
    FALSE = 0; // TernaryFalse
    UNKNOWN = 1; // TernaryUnknown
    MAYBE = 3; // TernaryMaybe
    TRUE = -1; // TernaryTrue
});

go_flags!(SignatureCheckMode, u32 {
    NONE = 0; // SignatureCheckModeNone
    BIVARIANT_CALLBACK = 1; // SignatureCheckModeBivariantCallback
    STRICT_CALLBACK = 2; // SignatureCheckModeStrictCallback
    IGNORE_RETURN_TYPES = 4; // SignatureCheckModeIgnoreReturnTypes
    STRICT_ARITY = 8; // SignatureCheckModeStrictArity
    STRICT_TOP_SIGNATURE = 0x10; // SignatureCheckModeStrictTopSignature
    CALLBACK = 3; // SignatureCheckModeCallback
});

go_flags!(MinArgumentCountFlags, u32 {
    NONE = 0; // MinArgumentCountFlagsNone
    STRONG_ARITY_FOR_UNTYPED_JS = 1; // MinArgumentCountFlagsStrongArityForUntypedJS
    VOID_IS_NON_OPTIONAL = 2; // MinArgumentCountFlagsVoidIsNonOptional
});

go_flags!(IntersectionState, u32 {
    NONE = 0; // IntersectionStateNone
    SOURCE = 1; // IntersectionStateSource
    TARGET = 2; // IntersectionStateTarget
});

go_flags!(RecursionFlags, u32 {
    NONE = 0; // RecursionFlagsNone
    SOURCE = 1; // RecursionFlagsSource
    TARGET = 2; // RecursionFlagsTarget
    BOTH = 3; // RecursionFlagsBoth
});

go_flags!(ExpandingFlags, u8 {
    NONE = 0; // ExpandingFlagsNone
    SOURCE = 1; // ExpandingFlagsSource
    TARGET = 2; // ExpandingFlagsTarget
    BOTH = 3; // ExpandingFlagsBoth
});

go_flags!(RelationComparisonResult, u32 {
    NONE = 0; // RelationComparisonResultNone
    SUCCEEDED = 1; // RelationComparisonResultSucceeded
    FAILED = 2; // RelationComparisonResultFailed
    REPORTS_UNMEASURABLE = 8; // RelationComparisonResultReportsUnmeasurable
    REPORTS_UNRELIABLE = 0x10; // RelationComparisonResultReportsUnreliable
    COMPLEXITY_OVERFLOW = 0x20; // RelationComparisonResultComplexityOverflow
    REPORTS_MASK = 0x18; // RelationComparisonResultReportsMask
    OVERFLOW = 0x20; // RelationComparisonResultOverflow
});

go_flags!(JsxFlags, u32 {
    NONE = 0; // JsxFlagsNone
    INTRINSIC_NAMED_ELEMENT = 1; // JsxFlagsIntrinsicNamedElement
    INTRINSIC_INDEXED_ELEMENT = 2; // JsxFlagsIntrinsicIndexedElement
    INTRINSIC_ELEMENT = 3; // JsxFlagsIntrinsicElement
});

go_enum!(JsxReferenceKind, i32 {
    COMPONENT = 0; // JsxReferenceKindComponent
    FUNCTION = 1; // JsxReferenceKindFunction
    MIXED = 2; // JsxReferenceKindMixed
});

go_enum!(TypeMapperKind, i32 {
    UNKNOWN = 0; // TypeMapperKindUnknown
    SIMPLE = 1; // TypeMapperKindSimple
    ARRAY = 2; // TypeMapperKindArray
    MERGED = 3; // TypeMapperKindMerged
});

go_enum!(AssignmentKind, i32 {
    NONE = 0; // AssignmentKindNone
    DEFINITE = 1; // AssignmentKindDefinite
    COMPOUND = 2; // AssignmentKindCompound
});

go_enum!(PropertyNameNodeKind, i64 {
    IDENTIFIER = 0; // PropertyNameNodeKindIdentifier
    NUMERIC_LITERAL = 1; // PropertyNameNodeKindNumericLiteral
    STRING_LITERAL = 2; // PropertyNameNodeKindStringLiteral
});

go_enum!(ModuleDetectionKind, i32 {
    NONE = 0; // ModuleDetectionKindNone
    AUTO = 1; // ModuleDetectionKindAuto
    LEGACY = 2; // ModuleDetectionKindLegacy
    FORCE = 3; // ModuleDetectionKindForce
});

go_enum!(ModuleKind, i32 {
    NONE = 0; // ModuleKindNone
    COMMON_JS = 1; // ModuleKindCommonJS
    AMD = 2; // ModuleKindAMD
    UMD = 3; // ModuleKindUMD
    SYSTEM = 4; // ModuleKindSystem
    ES2015 = 5; // ModuleKindES2015
    ES2020 = 6; // ModuleKindES2020
    ES2022 = 7; // ModuleKindES2022
    ES_NEXT = 99; // ModuleKindESNext
    NODE16 = 100; // ModuleKindNode16
    NODE18 = 101; // ModuleKindNode18
    NODE20 = 102; // ModuleKindNode20
    NODE_NEXT = 199; // ModuleKindNodeNext
    PRESERVE = 200; // ModuleKindPreserve
});

go_enum!(ModuleResolutionKind, i32 {
    UNKNOWN = 0; // ModuleResolutionKindUnknown
    CLASSIC = 1; // ModuleResolutionKindClassic
    NODE10 = 2; // ModuleResolutionKindNode10
    NODE16 = 3; // ModuleResolutionKindNode16
    NODE_NEXT = 99; // ModuleResolutionKindNodeNext
    BUNDLER = 100; // ModuleResolutionKindBundler
});

go_enum!(NewLineKind, i32 {
    NONE = 0; // NewLineKindNone
    CRLF = 1; // NewLineKindCRLF
    LF = 2; // NewLineKindLF
});

go_enum!(ScriptTarget, i32 {
    NONE = 0; // ScriptTargetNone
    ES5 = 1; // ScriptTargetES5
    ES2015 = 2; // ScriptTargetES2015
    ES2016 = 3; // ScriptTargetES2016
    ES2017 = 4; // ScriptTargetES2017
    ES2018 = 5; // ScriptTargetES2018
    ES2019 = 6; // ScriptTargetES2019
    ES2020 = 7; // ScriptTargetES2020
    ES2021 = 8; // ScriptTargetES2021
    ES2022 = 9; // ScriptTargetES2022
    ES2023 = 10; // ScriptTargetES2023
    ES2024 = 11; // ScriptTargetES2024
    ES2025 = 12; // ScriptTargetES2025
    ES2026 = 13; // ScriptTargetES2026
    ES_NEXT = 99; // ScriptTargetESNext
    JSON = 100; // ScriptTargetJSON
    LATEST = 99; // ScriptTargetLatest
    LATEST_STANDARD = 13; // ScriptTargetLatestStandard
});

go_enum!(JsxEmit, i32 {
    NONE = 0; // JsxEmitNone
    PRESERVE = 1; // JsxEmitPreserve
    REACT = 2; // JsxEmitReact
    REACT_NATIVE = 3; // JsxEmitReactNative
    REACT_JSX = 4; // JsxEmitReactJSX
    REACT_JSX_DEV = 5; // JsxEmitReactJSXDev
});

go_enum!(LanguageVariant, i32 {
    STANDARD = 0; // LanguageVariantStandard
    JSX = 1; // LanguageVariantJSX
});

go_enum!(ScriptKind, i32 {
    UNKNOWN = 0; // ScriptKindUnknown
    JS = 1; // ScriptKindJS
    JSX = 2; // ScriptKindJSX
    TS = 3; // ScriptKindTS
    TSX = 4; // ScriptKindTSX
    // Value 5 is reserved (formerly ScriptKindExternal).
    JSON = 6; // ScriptKindJSON
    // Value 7 is reserved (formerly ScriptKindDeferred).
});
