//! Port of Go `api/encoder/encoder_generated.go` (generated in Go by
//! `_scripts/generate-encoder.ts`).
//!
//! PORT: `getChildrenPropertyMask` is a part of the walk
//! (`TreeEncoder::visit_each_child`): the fields of a node are the same and in
//! the same order. `recordNodeStrings` and `recordExtendedData` are in
//! `TreeEncoder::node_data`.

use crate::api::encoder::prelude::*;

// Go: api/encoder/encoder_generated.go:11 getNodeDataType
#[inline]
pub fn get_node_data_type(kind: SyntaxKind) -> u32 {
    match kind {
        SyntaxKind::Identifier
        | SyntaxKind::PrivateIdentifier
        | SyntaxKind::JsxText
        | SyntaxKind::JsDocText
        | SyntaxKind::JsDocLink
        | SyntaxKind::JsDocLinkPlain
        | SyntaxKind::JsDocLinkCode => NODE_DATA_TYPE_STRING,
        SyntaxKind::StringLiteral
        | SyntaxKind::NumericLiteral
        | SyntaxKind::BigIntLiteral
        | SyntaxKind::RegularExpressionLiteral
        | SyntaxKind::NoSubstitutionTemplateLiteral
        | SyntaxKind::TemplateHead
        | SyntaxKind::TemplateMiddle
        | SyntaxKind::TemplateTail
        | SyntaxKind::SourceFile => NODE_DATA_TYPE_EXTENDED_DATA,
        _ => NODE_DATA_TYPE_CHILDREN,
    }
}

// Go: api/encoder/encoder_generated.go:541 getNodeCommonData
/// `kind` is the kind of `node`.
#[inline]
pub fn get_node_common_data(node: Node, kind: SyntaxKind) -> u32 {
    let data = match kind {
        SyntaxKind::Block
        | SyntaxKind::ArrayLiteralExpression
        | SyntaxKind::ObjectLiteralExpression => u32::from(node.multi_line()),
        SyntaxKind::HeritageClause => u32::from(node.token() == SyntaxKind::ImplementsKeyword),
        SyntaxKind::ExportAssignment => u32::from(node.is_export_equals()),
        SyntaxKind::ExportSpecifier
        | SyntaxKind::ImportEqualsDeclaration
        | SyntaxKind::ExportDeclaration
        | SyntaxKind::ImportSpecifier => u32::from(node.is_type_only()),
        SyntaxKind::PrefixUnaryExpression => match node.operator() {
            SyntaxKind::MinusToken => 1,
            SyntaxKind::TildeToken => 2,
            SyntaxKind::ExclamationToken => 3,
            SyntaxKind::PlusPlusToken => 4,
            SyntaxKind::MinusMinusToken => 5,
            _ => 0,
        },
        SyntaxKind::PostfixUnaryExpression => {
            u32::from(node.operator() == SyntaxKind::MinusMinusToken)
        }
        SyntaxKind::MetaProperty => u32::from(node.keyword_token() == SyntaxKind::NewKeyword),
        SyntaxKind::TypeOperator => match node.operator() {
            SyntaxKind::ReadonlyKeyword => 1,
            SyntaxKind::UniqueKeyword => 2,
            _ => 0,
        },
        SyntaxKind::ImportAttributes => {
            u32::from(node.multi_line()) | u32::from(node.token() == SyntaxKind::AssertKeyword) << 1
        }
        // Go: api/encoder/encoder.go:919 getNodeCommonData_SyntheticExpression
        // SyntheticExpression is an internal compiler node that is never part of a parsed AST.
        SyntaxKind::SyntheticExpression => panic!("SyntheticExpression should never be encoded"),
        SyntaxKind::JsxText => u32::from(node.contains_only_trivia_white_spaces()),
        SyntaxKind::ModuleDeclaration => u32::from(node.keyword() == SyntaxKind::NamespaceKeyword),
        SyntaxKind::ImportType => u32::from(node.is_type_of()),
        SyntaxKind::ImportClause => match node.phase_modifier() {
            SyntaxKind::TypeKeyword => 1,
            SyntaxKind::DeferKeyword => 2,
            // ts#63915
            SyntaxKind::SourceKeyword => 3,
            _ => 0,
        },
        SyntaxKind::JsDocTypeLiteral => u32::from(node.is_array_type()),
        SyntaxKind::JsDocParameterTag | SyntaxKind::JsDocPropertyTag => {
            u32::from(node.is_bracketed()) | u32::from(node.is_name_first()) << 1
        }
        _ => 0,
    };
    data << 24
}
