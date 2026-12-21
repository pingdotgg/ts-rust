//! Subtree facts (Go `ast/subtreefacts.go`, and the `computeSubtreeFacts` and
//! `propagateSubtreeFacts` methods of `ast/ast.go` and
//! `ast/ast_generated.go`).
//!
//! Go has one method for each node type. Most of them are the facts of all
//! children (`children_facts`), so only the other kinds have an arm here.

use super::ast_generated::{
    CLASSES, FULL_SIGNATURE, KNOWN_FACTS, POSTFIX_TOKEN, TYPE, TYPE_ARGUMENT_LIST,
    TYPE_PARAMETER_LIST,
};
use super::node::{HEADER, hook};
use crate::prelude::*;
use SubtreeFacts as F;
use SyntaxKind as K;
use goport_cell::list::Scalar;

// Go: subtreefacts.go SubtreeExclusions*
const EXCL_NODE: F = F::COMPUTED;
const EXCL_ARROW_FUNCTION: F = EXCL_NODE
    .union(F::SUBTREE_CONTAINS_AWAIT)
    .union(F::SUBTREE_CONTAINS_OBJECT_REST_OR_SPREAD);
/// Go `SubtreeExclusionsFunction`, `Constructor`, `Method` and `Accessor`.
const EXCL_FUNCTION: F = EXCL_ARROW_FUNCTION
    .union(F::SUBTREE_CONTAINS_LEXICAL_THIS)
    .union(F::SUBTREE_CONTAINS_LEXICAL_SUPER);
/// Go `SubtreeExclusionsProperty` and `Module`.
const EXCL_PROPERTY: F = EXCL_NODE
    .union(F::SUBTREE_CONTAINS_LEXICAL_THIS)
    .union(F::SUBTREE_CONTAINS_LEXICAL_SUPER);
/// Go `SubtreeExclusionsObjectLiteral`, `VariableDeclarationList` and
/// `CatchClause`.
const EXCL_OBJECT_LITERAL: F = EXCL_NODE.union(F::SUBTREE_CONTAINS_OBJECT_REST_OR_SPREAD);
const EXCL_BINDING_PATTERN: F = EXCL_NODE.union(F::SUBTREE_CONTAINS_REST_OR_SPREAD);

const TS: F = F::SUBTREE_CONTAINS_TYPE_SCRIPT;
const JSX: F = F::SUBTREE_CONTAINS_JSX;

/// Bit `i` of a class: Go has `propagateEraseableSyntaxSubtreeFacts` for slot
/// `i`, so the field only says that there is TypeScript.
// PORT: Go does not have it for the types that a JSDoc comment gives to a
// binary expression, an export assignment and a property: they have an arm.
static ERASED: [u16; CLASSES] = {
    const fn bit(offset: u8) -> u16 {
        if offset == 0 {
            0
        } else {
            1 << ((offset as usize - HEADER) / 4)
        }
    }
    let mut erased = [0; CLASSES];
    let mut class = 0;
    while class < CLASSES {
        erased[class] = bit(TYPE[class])
            | bit(TYPE_PARAMETER_LIST[class])
            | bit(TYPE_ARGUMENT_LIST[class])
            | bit(FULL_SIGNATURE[class])
            | bit(POSTFIX_TOKEN[class]);
        class += 1;
    }
    erased
};

/// Go `core.IfElse(cond, facts, SubtreeFactsNone)`.
fn facts_if(cond: bool, facts: F) -> F {
    if cond { facts } else { F::NONE }
}

// Go: subtreefacts.go:93 propagateEraseableSyntaxSubtreeFacts
fn erased(child: Node) -> F {
    facts_if(child.is_some(), TS)
}

// Go: subtreefacts.go:97 propagateObjectBindingElementSubtreeFacts
fn propagate_object_binding_element(child: Node) -> F {
    let facts = propagate(child);
    if facts.intersects(F::SUBTREE_CONTAINS_REST_OR_SPREAD) {
        return facts.without(F::SUBTREE_CONTAINS_REST_OR_SPREAD)
            | F::SUBTREE_CONTAINS_OBJECT_REST_OR_SPREAD
            | F::SUBTREE_CONTAINS_ES_OBJECT_REST_OR_SPREAD;
    }
    facts
}

// Go: subtreefacts.go:117 propagateNodeListSubtreeFacts
fn list_facts(children: NodeSlice, propagate: fn(Node) -> F) -> F {
    let mut facts = F::NONE;
    for child in children {
        facts |= propagate(child);
    }
    facts
}

/// The facts of all children, in the order of `for_each_child`.
fn children_facts(node: Node) -> F {
    let erased = ERASED[node.class()];
    let mut facts = F::NONE;
    for (i, (hook, word)) in node.child_slots().enumerate() {
        if word == 0 {
        } else if erased >> i & 1 != 0 {
            facts |= TS;
        } else if hook < hook::LIST {
            facts |= propagate(Node::of(word));
        } else {
            facts |= list_facts(NodeList::of(word).nodes(), propagate);
        }
    }
    facts
}

/// The kinds of the Go types that embed `TypeSyntaxBase`.
fn is_type_syntax(kind: K) -> bool {
    (K::FIRST_TYPE_NODE.0..=K::LAST_TYPE_NODE.0).contains(&kind.0)
        || matches!(
            kind,
            K::InterfaceDeclaration
                | K::TypeAliasDeclaration
                | K::JsTypeAliasDeclaration
                | K::NamespaceExportDeclaration
                | K::CallSignature
                | K::ConstructSignature
                | K::IndexSignature
                | K::MethodSignature
                | K::PropertySignature
                | K::TypeParameter
                | K::JsDocTypeExpression
                | K::JsDocNonNullableType
                | K::JsDocNullableType
                | K::JsDocAllType
                | K::JsDocVariadicType
                | K::JsDocOptionalType
                | K::JsDocSignature
                | K::JsDocNameReference
                | K::JsDocTypeLiteral
        )
}

// Go: subtreefacts.go:110 propagateSubtreeFacts, and the methods
// `propagateSubtreeFacts` of ast.go
/// The facts that a child adds to its parent. None for a nil child.
fn propagate(child: Node) -> F {
    if child.is_nil() {
        return F::NONE;
    }
    let facts = child.subtree_facts();
    match child.kind() {
        // Go: ast.go:1555 (*TypeSyntaxBase).propagateSubtreeFacts
        kind if is_type_syntax(kind) => TS,
        K::CatchClause | K::VariableDeclarationList | K::ObjectLiteralExpression => {
            facts.without(EXCL_OBJECT_LITERAL)
        }
        K::ObjectBindingPattern | K::ArrayBindingPattern => facts.without(EXCL_BINDING_PATTERN),
        K::FunctionDeclaration | K::FunctionExpression | K::Constructor => {
            facts.without(EXCL_FUNCTION)
        }
        K::GetAccessor | K::SetAccessor | K::MethodDeclaration => {
            facts.without(EXCL_FUNCTION) | propagate(child.name())
        }
        K::PropertyDeclaration => facts.without(EXCL_PROPERTY) | propagate(child.name()),
        K::ModuleDeclaration => facts.without(EXCL_PROPERTY),
        K::ArrowFunction => facts.without(EXCL_ARROW_FUNCTION),
        // The exclusions of the other kinds are all that of a node.
        _ => facts.without(EXCL_NODE),
    }
}

impl Node {
    // Go: ast.go:1536 (*CompositeBase).subtreeFactsWorker
    /// Go `node.SubtreeFacts()`. A node of a Go type that embeds
    /// `CompositeBase` keeps them.
    ///
    /// # Panics
    ///
    /// For nil, as Go.
    #[must_use]
    pub fn subtree_facts(self) -> SubtreeFacts {
        let offset = usize::from(KNOWN_FACTS[self.class()]);
        if offset == 0 {
            return compute(self);
        }
        // Any thread can compute the facts of a node of a file. All write the
        // same word.
        let known = F::load_shared(self.bits(), offset);
        if known.intersects(F::COMPUTED) {
            return known.without(F::COMPUTED);
        }
        let facts = compute(self).without(F::COMPUTED);
        F::store_shared(self.bits(), offset, facts | F::COMPUTED);
        facts
    }
}

// Go: ast.go:1544 to ast.go:2748 and ast_generated.go computeSubtreeFacts
fn compute(node: Node) -> F {
    let kind = node.kind();
    let children = || children_facts(node);
    let modifiers = || node.modifier_flags();
    let is_ambient = || modifiers().intersects(ModifierFlags::AMBIENT);
    let asynchronous = || {
        let is_async = modifiers().intersects(ModifierFlags::ASYNC);
        let is_generator = node.asterisk_token().is_some();
        match (is_async, is_generator) {
            (true, true) => F::SUBTREE_CONTAINS_FOR_AWAIT_OR_ASYNC_GENERATOR,
            (true, false) => F::SUBTREE_CONTAINS_ANY_AWAIT,
            _ => F::NONE,
        }
    };
    match kind {
        _ if is_type_syntax(kind) => TS,
        K::Unknown if node.is_nil() => crate::core::go_nil_dereference_at(0x0),

        // Go: ast.go:1548 (*Token), ast.go:1939 (*KeywordExpression)
        K::UsingKeyword => F::SUBTREE_CONTAINS_USING,
        K::PublicKeyword
        | K::PrivateKeyword
        | K::ProtectedKeyword
        | K::ReadonlyKeyword
        | K::AbstractKeyword
        | K::DeclareKeyword
        | K::ConstKeyword
        | K::AnyKeyword
        | K::NumberKeyword
        | K::BigIntKeyword
        | K::NeverKeyword
        | K::ObjectKeyword
        | K::InKeyword
        | K::OutKeyword
        | K::OverrideKeyword
        | K::StringKeyword
        | K::BooleanKeyword
        | K::SymbolKeyword
        | K::VoidKeyword
        | K::UnknownKeyword
        | K::UndefinedKeyword
        | K::ExportKeyword
        // A keyword type.
        | K::IntrinsicKeyword => TS,
        K::AccessorKeyword | K::PrivateIdentifier => F::SUBTREE_CONTAINS_CLASS_FIELDS,
        K::AsyncKeyword => F::SUBTREE_CONTAINS_ANY_AWAIT,
        K::SuperKeyword => F::SUBTREE_CONTAINS_LEXICAL_SUPER,
        K::ThisKeyword => F::SUBTREE_CONTAINS_LEXICAL_THIS,
        K::AsteriskAsteriskToken | K::AsteriskAsteriskEqualsToken => {
            F::SUBTREE_CONTAINS_EXPONENTIATION_OPERATOR
        }
        K::QuestionQuestionToken => F::SUBTREE_CONTAINS_NULLISH_COALESCING,
        K::QuestionDotToken => F::SUBTREE_CONTAINS_OPTIONAL_CHAINING,
        K::QuestionQuestionEqualsToken
        | K::BarBarEqualsToken
        | K::AmpersandAmpersandEqualsToken => F::SUBTREE_CONTAINS_LOGICAL_ASSIGNMENTS,
        K::Identifier => F::SUBTREE_CONTAINS_IDENTIFIER,
        K::NoSubstitutionTemplateLiteral
        | K::TemplateHead
        | K::TemplateMiddle
        | K::TemplateTail => facts_if(
            node.template_flags()
                .intersects(TokenFlags::CONTAINS_INVALID_ESCAPE),
            F::SUBTREE_CONTAINS_INVALID_TEMPLATE_ESCAPE,
        ),

        K::Decorator => children() | TS | F::SUBTREE_CONTAINS_DECORATORS,
        K::ForInStatement | K::ForOfStatement => {
            children()
                | facts_if(
                    node.await_modifier().is_some(),
                    F::SUBTREE_CONTAINS_FOR_AWAIT_OR_ASYNC_GENERATOR,
                )
        }
        K::ReturnStatement | K::YieldExpression => {
            children() | F::SUBTREE_CONTAINS_FOR_AWAIT_OR_ASYNC_GENERATOR
        }
        K::CatchClause => {
            children()
                | facts_if(
                    node.variable_declaration().is_nil(),
                    F::SUBTREE_CONTAINS_MISSING_CATCH_CLAUSE_VARIABLE,
                )
        }
        K::VariableStatement | K::ClassDeclaration | K::ClassExpression if is_ambient() => TS,
        K::VariableDeclaration => children() | erased(node.exclamation_token()),
        K::VariableDeclarationList => {
            children()
                | facts_if(
                    node.flags().intersects(NodeFlags::USING),
                    F::SUBTREE_CONTAINS_USING,
                )
        }
        K::ObjectBindingPattern => {
            list_facts(node.elements(), propagate_object_binding_element)
        }
        K::ArrayBindingPattern => {
            list_facts(node.elements(), propagate).without(F::SUBTREE_CONTAINS_REST_OR_SPREAD)
        }
        K::Parameter => {
            if is_this_identifier(node.name()) {
                TS
            } else {
                children() | erased(node.question_token())
            }
        }
        K::BindingElement => {
            children()
                | facts_if(
                    node.dot_dot_dot_token().is_some(),
                    F::SUBTREE_CONTAINS_REST_OR_SPREAD,
                )
        }
        K::FunctionDeclaration if node.body().is_nil() || is_ambient() => TS,
        K::Constructor | K::GetAccessor | K::SetAccessor | K::MethodDeclaration
            if node.body().is_nil() =>
        {
            TS
        }
        K::FunctionDeclaration
        | K::MethodDeclaration
        | K::FunctionExpression
        | K::ArrowFunction => children() | asynchronous(),
        K::HeritageClause => match node.token() {
            K::ExtendsKeyword => children(),
            K::ImplementsKeyword => TS,
            _ => F::NONE,
        },
        K::EnumDeclaration if is_ambient() => TS,
        K::EnumDeclaration
        | K::EnumMember
        | K::AsExpression
        | K::SatisfiesExpression
        | K::TypeAssertionExpression
        | K::NonNullExpression => children() | TS,
        // Not the import attributes.
        K::ModuleDeclaration => {
            if is_ambient() {
                return TS;
            }
            list_facts(node.modifier_nodes(), propagate)
                | propagate(node.name())
                | propagate(node.body())
                | TS
        }
        K::ImportEqualsDeclaration
            if node.is_type_only() || !is_external_module_reference(node.module_reference()) =>
        {
            TS
        }
        K::ImportSpecifier | K::ExportSpecifier | K::ImportClause if node.is_type_only() => TS,
        K::ExportDeclaration => children() | facts_if(node.is_type_only(), TS),
        K::ExportAssignment => {
            list_facts(node.modifier_nodes(), propagate)
                | propagate(node.type_())
                | propagate(node.expression())
                | facts_if(node.is_export_equals(), TS)
        }
        K::PropertyDeclaration | K::ClassStaticBlockDeclaration => {
            children() | F::SUBTREE_CONTAINS_CLASS_FIELDS
        }
        K::BinaryExpression => binary_facts(node),
        K::PropertyAccessExpression => {
            children()
                | facts_if(
                    !is_identifier(node.name()),
                    F::SUBTREE_CONTAINS_PRIVATE_IDENTIFIER_IN_EXPRESSION,
                )
        }
        K::CallExpression => {
            children() | facts_if(is_import_call(node), F::SUBTREE_CONTAINS_DYNAMIC_IMPORT)
        }
        K::MetaProperty => children().without(F::SUBTREE_CONTAINS_IDENTIFIER),
        K::SpreadElement => children() | F::SUBTREE_CONTAINS_REST_OR_SPREAD,
        K::SpreadAssignment => {
            children()
                | F::SUBTREE_CONTAINS_ES_OBJECT_REST_OR_SPREAD
                | F::SUBTREE_CONTAINS_OBJECT_REST_OR_SPREAD
        }
        // Not the modifiers and the tokens, which are errors.
        K::PropertyAssignment => {
            propagate(node.name()) | propagate(node.type_()) | propagate(node.initializer())
        }
        K::ShorthandPropertyAssignment => {
            propagate(node.name())
                | propagate(node.type_())
                | propagate(node.object_assignment_initializer())
                | TS
        }
        K::AwaitExpression => {
            children()
                | F::SUBTREE_CONTAINS_AWAIT
                | F::SUBTREE_CONTAINS_ANY_AWAIT
                | F::SUBTREE_CONTAINS_FOR_AWAIT_OR_ASYNC_GENERATOR
        }
        K::JsxElement
        | K::JsxAttributes
        | K::JsxNamespacedName
        | K::JsxOpeningElement
        | K::JsxSelfClosingElement
        | K::JsxFragment
        | K::JsxOpeningFragment
        | K::JsxClosingFragment
        | K::JsxAttribute
        | K::JsxSpreadAttribute
        | K::JsxClosingElement
        | K::JsxExpression
        | K::JsxText
        | K::JsxTextAllWhiteSpaces => children() | JSX,

        // Go: ast.go:1174 (*NodeDefault).computeSubtreeFacts
        K::BreakStatement
        | K::ContinueStatement
        | K::MissingDeclaration
        | K::SyntheticExpression
        | K::SyntaxList => F::NONE,
        _ if (K::FIRST_JS_DOC_NODE.0..=K::LAST_JS_DOC_NODE.0).contains(&kind.0) => F::NONE,
        _ => children(),
    }
}

// Go: ast.go:1977 (*BinaryExpression).computeSubtreeFacts
fn binary_facts(node: Node) -> F {
    let left = node.left();
    let operator = node.operator_token().kind();
    let mut facts = list_facts(node.modifier_nodes(), propagate)
        | propagate(left)
        | propagate(node.type_())
        | propagate(node.operator_token())
        | propagate(node.right());
    if operator == K::InKeyword && is_private_identifier(left) {
        facts |=
            F::SUBTREE_CONTAINS_CLASS_FIELDS | F::SUBTREE_CONTAINS_PRIVATE_IDENTIFIER_IN_EXPRESSION;
    }
    if operator == K::EqualsToken
        && (is_object_literal_expression(left) || is_array_literal_expression(left))
        && contains_object_rest_or_spread(left)
    {
        facts |= F::SUBTREE_CONTAINS_OBJECT_REST_OR_SPREAD;
    }
    facts
}
