//! Kind tests (Go `IsX(node)` and `IsXKind(kind)` of `ast_generated.go`).

use crate::prelude::*;

/// `is_x(node)`: the node is of the kind, or of one of the kinds.
macro_rules! node_kinds {
    ($($name:ident = $($kind:ident)|+;)*) => {$(
        #[inline]
        #[must_use]
        pub fn $name(node: Node) -> bool {
            matches!(node.kind(), $(SyntaxKind::$kind)|+)
        }
    )*};
}

/// `is_x(kind)`: the kind is one of the kinds.
macro_rules! kinds {
    ($($name:ident = $($kind:ident)|+;)*) => {$(
        #[inline]
        #[must_use]
        pub fn $name(kind: SyntaxKind) -> bool {
            matches!(kind, $(SyntaxKind::$kind)|+)
        }
    )*};
}

/// `is_x(kind)`: the kind is from the first to the last kind.
macro_rules! kind_ranges {
    ($($name:ident = $first:ident ..= $last:ident;)*) => {$(
        #[inline]
        #[must_use]
        pub fn $name(kind: SyntaxKind) -> bool {
            (SyntaxKind::$first.0..=SyntaxKind::$last.0).contains(&kind.0)
        }
    )*};
}

/// `is_x(kind)`: one of the two tests is true.
macro_rules! kind_unions {
    ($($name:ident = $a:ident | $b:ident;)*) => {$(
        #[inline]
        #[must_use]
        pub fn $name(kind: SyntaxKind) -> bool {
            $a(kind) || $b(kind)
        }
    )*};
}

// Go: ast/ast_generated.go:655 IsToken
#[inline]
#[must_use]
pub fn is_token(node: Node) -> bool {
    is_token_kind(node.kind())
}

node_kinds! {
    is_identifier = Identifier;
    is_private_identifier = PrivateIdentifier;
    is_qualified_name = QualifiedName;
    is_computed_property_name = ComputedPropertyName;
    is_decorator = Decorator;
    is_empty_statement = EmptyStatement;
    is_if_statement = IfStatement;
    is_do_statement = DoStatement;
    is_while_statement = WhileStatement;
    is_for_statement = ForStatement;
    is_for_in_statement = ForInStatement;
    is_for_of_statement = ForOfStatement;
    is_break_statement = BreakStatement;
    is_continue_statement = ContinueStatement;
    is_return_statement = ReturnStatement;
    is_with_statement = WithStatement;
    is_switch_statement = SwitchStatement;
    is_case_block = CaseBlock;
    is_case_clause = CaseClause;
    is_default_clause = DefaultClause;
    is_throw_statement = ThrowStatement;
    is_try_statement = TryStatement;
    is_catch_clause = CatchClause;
    is_debugger_statement = DebuggerStatement;
    is_labeled_statement = LabeledStatement;
    is_expression_statement = ExpressionStatement;
    is_block = Block;
    is_variable_statement = VariableStatement;
    is_variable_declaration = VariableDeclaration;
    is_variable_declaration_list = VariableDeclarationList;
    is_object_binding_pattern = ObjectBindingPattern;
    is_array_binding_pattern = ArrayBindingPattern;
    is_parameter_declaration = Parameter;
    is_binding_element = BindingElement;
    is_missing_declaration = MissingDeclaration;
    is_function_declaration = FunctionDeclaration;
    is_class_declaration = ClassDeclaration;
    is_class_expression = ClassExpression;
    is_heritage_clause = HeritageClause;
    is_interface_declaration = InterfaceDeclaration;
    is_type_alias_declaration = TypeAliasDeclaration;
    is_js_type_alias_declaration = JsTypeAliasDeclaration;
    is_enum_member = EnumMember;
    is_enum_declaration = EnumDeclaration;
    is_module_block = ModuleBlock;
    is_not_emitted_statement = NotEmittedStatement;
    is_not_emitted_type_element = NotEmittedTypeElement;
    is_import_declaration = ImportDeclaration;
    is_js_import_declaration = JsImportDeclaration;
    is_external_module_reference = ExternalModuleReference;
    is_namespace_import = NamespaceImport;
    is_named_imports = NamedImports;
    is_export_assignment = ExportAssignment;
    is_namespace_export_declaration = NamespaceExportDeclaration;
    is_namespace_export = NamespaceExport;
    is_named_exports = NamedExports;
    is_export_specifier = ExportSpecifier;
    is_call_signature_declaration = CallSignature;
    is_construct_signature_declaration = ConstructSignature;
    is_constructor_declaration = Constructor;
    is_get_accessor_declaration = GetAccessor;
    is_set_accessor_declaration = SetAccessor;
    is_index_signature_declaration = IndexSignature;
    is_method_signature_declaration = MethodSignature;
    is_method_declaration = MethodDeclaration;
    is_property_signature_declaration = PropertySignature;
    is_property_declaration = PropertyDeclaration;
    is_semicolon_class_element = SemicolonClassElement;
    is_class_static_block_declaration = ClassStaticBlockDeclaration;
    is_omitted_expression = OmittedExpression;
    is_keyword_expression =
        NullKeyword | TrueKeyword | FalseKeyword | ThisKeyword | SuperKeyword | ImportKeyword;
    is_string_literal = StringLiteral;
    is_numeric_literal = NumericLiteral;
    is_big_int_literal = BigIntLiteral;
    is_regular_expression_literal = RegularExpressionLiteral;
    is_no_substitution_template_literal = NoSubstitutionTemplateLiteral;
    is_binary_expression = BinaryExpression;
    is_prefix_unary_expression = PrefixUnaryExpression;
    is_postfix_unary_expression = PostfixUnaryExpression;
    is_yield_expression = YieldExpression;
    is_arrow_function = ArrowFunction;
    is_function_expression = FunctionExpression;
    is_as_expression = AsExpression;
    is_satisfies_expression = SatisfiesExpression;
    is_conditional_expression = ConditionalExpression;
    is_property_access_expression = PropertyAccessExpression;
    is_element_access_expression = ElementAccessExpression;
    is_call_expression = CallExpression;
    is_new_expression = NewExpression;
    is_meta_property = MetaProperty;
    is_non_null_expression = NonNullExpression;
    is_spread_element = SpreadElement;
    is_template_expression = TemplateExpression;
    is_template_span = TemplateSpan;
    is_tagged_template_expression = TaggedTemplateExpression;
    is_parenthesized_expression = ParenthesizedExpression;
    is_array_literal_expression = ArrayLiteralExpression;
    is_object_literal_expression = ObjectLiteralExpression;
    is_spread_assignment = SpreadAssignment;
    is_property_assignment = PropertyAssignment;
    is_shorthand_property_assignment = ShorthandPropertyAssignment;
    is_delete_expression = DeleteExpression;
    is_type_of_expression = TypeOfExpression;
    is_void_expression = VoidExpression;
    is_await_expression = AwaitExpression;
    is_type_assertion = TypeAssertionExpression;
    is_keyword_type_node =
        AnyKeyword | BigIntKeyword | BooleanKeyword | IntrinsicKeyword | NeverKeyword
        | NumberKeyword | ObjectKeyword | StringKeyword | SymbolKeyword | UndefinedKeyword
        | UnknownKeyword | VoidKeyword;
    is_union_type_node = UnionType;
    is_intersection_type_node = IntersectionType;
    is_conditional_type_node = ConditionalType;
    is_type_operator_node = TypeOperator;
    is_infer_type_node = InferType;
    is_array_type_node = ArrayType;
    is_indexed_access_type_node = IndexedAccessType;
    is_type_reference_node = TypeReference;
    is_expression_with_type_arguments = ExpressionWithTypeArguments;
    is_literal_type_node = LiteralType;
    is_this_type_node = ThisType;
    is_type_predicate_node = TypePredicate;
    is_import_attribute = ImportAttribute;
    is_import_attributes = ImportAttributes;
    is_type_query_node = TypeQuery;
    is_mapped_type_node = MappedType;
    is_type_literal_node = TypeLiteral;
    is_tuple_type_node = TupleType;
    is_named_tuple_member = NamedTupleMember;
    is_optional_type_node = OptionalType;
    is_rest_type_node = RestType;
    is_parenthesized_type_node = ParenthesizedType;
    is_function_type_node = FunctionType;
    is_constructor_type_node = ConstructorType;
    is_template_head = TemplateHead;
    is_template_middle = TemplateMiddle;
    is_template_tail = TemplateTail;
    is_template_literal_type_node = TemplateLiteralType;
    is_template_literal_type_span = TemplateLiteralTypeSpan;
    is_synthetic_expression = SyntheticExpression;
    is_partially_emitted_expression = PartiallyEmittedExpression;
    is_jsx_element = JsxElement;
    is_jsx_attributes = JsxAttributes;
    is_jsx_namespaced_name = JsxNamespacedName;
    is_jsx_opening_element = JsxOpeningElement;
    is_jsx_self_closing_element = JsxSelfClosingElement;
    is_jsx_fragment = JsxFragment;
    is_jsx_opening_fragment = JsxOpeningFragment;
    is_jsx_closing_fragment = JsxClosingFragment;
    is_jsx_attribute = JsxAttribute;
    is_jsx_spread_attribute = JsxSpreadAttribute;
    is_jsx_closing_element = JsxClosingElement;
    is_jsx_expression = JsxExpression;
    is_jsx_text = JsxText;
    is_syntax_list = SyntaxList;
    is_js_doc = JsDoc;
    is_js_doc_type_expression = JsDocTypeExpression;
    is_js_doc_non_nullable_type = JsDocNonNullableType;
    is_js_doc_nullable_type = JsDocNullableType;
    is_js_doc_all_type = JsDocAllType;
    is_js_doc_variadic_type = JsDocVariadicType;
    is_js_doc_optional_type = JsDocOptionalType;
    is_js_doc_type_tag = JsDocTypeTag;
    is_js_doc_unknown_tag = JsDocUnknownTag;
    is_js_doc_template_tag = JsDocTemplateTag;
    is_js_doc_return_tag = JsDocReturnTag;
    is_js_doc_public_tag = JsDocPublicTag;
    is_js_doc_private_tag = JsDocPrivateTag;
    is_js_doc_protected_tag = JsDocProtectedTag;
    is_js_doc_readonly_tag = JsDocReadonlyTag;
    is_js_doc_override_tag = JsDocOverrideTag;
    is_js_doc_deprecated_tag = JsDocDeprecatedTag;
    is_js_doc_see_tag = JsDocSeeTag;
    is_js_doc_implements_tag = JsDocImplementsTag;
    is_js_doc_augments_tag = JsDocAugmentsTag;
    is_js_doc_satisfies_tag = JsDocSatisfiesTag;
    is_js_doc_throws_tag = JsDocThrowsTag;
    is_js_doc_this_tag = JsDocThisTag;
    is_js_doc_import_tag = JsDocImportTag;
    is_js_doc_callback_tag = JsDocCallbackTag;
    is_js_doc_overload_tag = JsDocOverloadTag;
    is_js_doc_typedef_tag = JsDocTypedefTag;
    is_js_doc_signature = JsDocSignature;
    is_js_doc_name_reference = JsDocNameReference;
    is_source_file = SourceFile;
    is_module_declaration = ModuleDeclaration;
    is_import_equals_declaration = ImportEqualsDeclaration;
    is_export_declaration = ExportDeclaration;
    is_import_type_node = ImportType;
    is_import_clause = ImportClause;
    is_import_specifier = ImportSpecifier;
    is_js_doc_text = JsDocText;
    is_js_doc_link = JsDocLink;
    is_js_doc_link_plain = JsDocLinkPlain;
    is_js_doc_link_code = JsDocLinkCode;
    is_type_parameter_declaration = TypeParameter;
    is_synthetic_reference_expression = SyntheticReferenceExpression;
    is_js_doc_type_literal = JsDocTypeLiteral;
    is_js_doc_parameter_tag = JsDocParameterTag;
    is_js_doc_property_tag = JsDocPropertyTag;
}

kinds! {
    is_trivia_kind =
        SingleLineCommentTrivia | MultiLineCommentTrivia | NewLineTrivia | WhitespaceTrivia
        | ConflictMarkerTrivia;
    is_pseudo_literal_kind = TemplateHead | TemplateMiddle | TemplateTail;
    is_modifier_kind =
        AbstractKeyword | AccessorKeyword | AsyncKeyword | ConstKeyword | DeclareKeyword
        | DefaultKeyword | ExportKeyword | InKeyword | PrivateKeyword | ProtectedKeyword
        | PublicKeyword | ReadonlyKeyword | OutKeyword | OverrideKeyword | StaticKeyword;
    is_keyword_type_kind =
        AnyKeyword | BigIntKeyword | BooleanKeyword | IntrinsicKeyword | NeverKeyword
        | NumberKeyword | ObjectKeyword | StringKeyword | SymbolKeyword | UndefinedKeyword
        | UnknownKeyword | VoidKeyword;
    is_keyword_expression_kind =
        NullKeyword | TrueKeyword | FalseKeyword | ThisKeyword | SuperKeyword | ImportKeyword;
    is_jsx_token_kind =
        LessThanSlashToken | EndOfFile | ConflictMarkerTrivia | JsxText | JsxTextAllWhiteSpaces
        | OpenBraceToken | LessThanToken;
    is_import_phase_modifier_kind = TypeKeyword | DeferKeyword | SourceKeyword;
    is_postfix_unary_operator = PlusPlusToken | MinusMinusToken;
    is_prefix_unary_operator =
        PlusToken | MinusToken | TildeToken | ExclamationToken | PlusPlusToken | MinusMinusToken;
    is_assignment_operator =
        EqualsToken | PlusEqualsToken | MinusEqualsToken | AsteriskAsteriskEqualsToken
        | AsteriskEqualsToken | SlashEqualsToken | PercentEqualsToken | AmpersandEqualsToken
        | BarEqualsToken | CaretEqualsToken | LessThanLessThanEqualsToken
        | GreaterThanGreaterThanGreaterThanEqualsToken | GreaterThanGreaterThanEqualsToken
        | BarBarEqualsToken | AmpersandAmpersandEqualsToken | QuestionQuestionEqualsToken;
    is_exponentiation_operator = AsteriskAsteriskToken;
    is_multiplicative_operator = AsteriskToken | SlashToken | PercentToken;
    is_additive_operator = PlusToken | MinusToken;
    is_shift_operator =
        LessThanLessThanToken | GreaterThanGreaterThanToken
        | GreaterThanGreaterThanGreaterThanToken;
    is_relational_operator =
        LessThanToken | LessThanEqualsToken | GreaterThanToken | GreaterThanEqualsToken
        | InstanceOfKeyword | InKeyword;
    is_equality_operator =
        EqualsEqualsToken | EqualsEqualsEqualsToken | ExclamationEqualsEqualsToken
        | ExclamationEqualsToken;
    is_bitwise_operator = AmpersandToken | BarToken | CaretToken;
    is_logical_operator = AmpersandAmpersandToken | BarBarToken;
    is_compound_assignment_operator =
        PlusEqualsToken | MinusEqualsToken | AsteriskAsteriskEqualsToken | AsteriskEqualsToken
        | SlashEqualsToken | PercentEqualsToken | AmpersandEqualsToken | BarEqualsToken
        | CaretEqualsToken | LessThanLessThanEqualsToken
        | GreaterThanGreaterThanGreaterThanEqualsToken | GreaterThanGreaterThanEqualsToken
        | BarBarEqualsToken | AmpersandAmpersandEqualsToken | QuestionQuestionEqualsToken;
    is_logical_or_coalescing_assignment_operator =
        AmpersandAmpersandEqualsToken | BarBarEqualsToken | QuestionQuestionEqualsToken;
}

kind_ranges! {
    is_literal_kind = FIRST_LITERAL_TOKEN ..= LAST_LITERAL_TOKEN;
    is_punctuation_kind = FIRST_PUNCTUATION ..= LAST_PUNCTUATION;
    is_keyword_kind = FIRST_KEYWORD ..= LAST_KEYWORD;
    is_token_kind = FIRST_TOKEN ..= LAST_TOKEN;
    is_js_doc_node_kind = FIRST_JS_DOC_NODE ..= LAST_JS_DOC_NODE;
}

kind_unions! {
    is_multiplicative_operator_or_higher = is_exponentiation_operator | is_multiplicative_operator;
    is_additive_operator_or_higher = is_multiplicative_operator_or_higher | is_additive_operator;
    is_shift_operator_or_higher = is_additive_operator_or_higher | is_shift_operator;
    is_relational_operator_or_higher = is_shift_operator_or_higher | is_relational_operator;
    is_equality_operator_or_higher = is_relational_operator_or_higher | is_equality_operator;
    is_bitwise_operator_or_higher = is_equality_operator_or_higher | is_bitwise_operator;
    is_logical_operator_or_higher = is_bitwise_operator_or_higher | is_logical_operator;
}
