//! Port of typescript-go `internal/ast/utilities.go` lines 1-905.

use crate::prelude::*;
use std::sync::atomic::{AtomicU32, Ordering};

// Atomic ids

// PORT: `Node::id` gives the node ids of Go `GetNodeId` (`get_node_id`). All
// callers use the id as a key; no id is printed. The one Go id that is in a
// symbol name comes from `give_node_ids`.
/// The last id of `give_node_ids`.
static LAST_NODE_ID: AtomicU32 = AtomicU32::new(0);

/// Counts `count` first calls of Go `GetNodeId` in a bind, and returns the
/// last id. The name of the symbol of an ambient module with a pattern and
/// import attributes has the id of the attributes (binder.go:314), and a
/// trace shows that name. The only other ids of a bind are those of the
/// statements of the modules (`SearchedBlocks::count_node_ids`).
pub fn give_node_ids(count: u32) -> u32 {
    LAST_NODE_ID.fetch_add(count, Ordering::Relaxed) + count
}

// PORT: a Go symbol has one 64-bit id. Go uses it as a key, and it shows the
// order and the text of a few ids. Here these are two things:
// - the key is the place of the symbol in memory (`get_symbol_id`);
// - the number that Go shows is `SymbolId::go_id`, with 32 bits. Its ranges
//   are below, in the order of Go's ids. A language server gives 559,616 for
//   one edit of a large file, so it leaves the numbers of Go after 950 edits.
//   Two symbols can have the same number then. So `symbol_number` only decides
//   an order, and a name or a client gets `symbol_handle_number`.

/// From 1: the symbols that get an id from `get_symbol_id`.
static NEXT_SYMBOL_ID: AtomicU32 = AtomicU32::new(1);
/// All those that come after the end of this range.
const LAST_SYMBOL_ID: u32 = OF_CHECKERS - 1;
/// The ids from checkers. Each checker takes blocks from one counter.
const OF_CHECKERS: u32 = 1 << 29;
static NEXT_BLOCK: AtomicU32 = AtomicU32::new(OF_CHECKERS);
/// From here on that counter is only for the symbols of files (5,637 for one
/// edit), as all checkers see them.
const OF_FILES: u32 = 1 << 30;
/// The symbols that a checker makes after that. No other checker sees them, so
/// each checker counts from here.
const OWN: u32 = 1 << 31;

// Go: ast/utilities.go:49 BlockIdOffset
/// The first id of a checker in Go. Such an id is always 15 digits long, and
/// the text of a late-bound name holds it (`__@k@<id>`): the node builder
/// counts its length, and `compare_symbols` compares names as text before ids.
pub const BLOCK_ID_OFFSET: u64 = 0x1_0000_0000_0000;
// Go: ast/utilities.go:50 BlockIdSize (core.LinkPageSize)
const BLOCK_ID_SIZE: u32 = 256;

// Go: ast/utilities.go:36 GetSymbolId
/// The key of `symbol`. As in Go, a symbol without an id gets one here.
// PORT: Go `ast.SymbolId` is a `uint64`; returned here as `u64`.
#[inline]
pub fn get_symbol_id(symbol: SymbolId) -> u64 {
    give_symbol_id(symbol, || {
        let id = NEXT_SYMBOL_ID.fetch_add(1, Ordering::Relaxed);
        if id >= LAST_SYMBOL_ID {
            NEXT_SYMBOL_ID.store(LAST_SYMBOL_ID, Ordering::Relaxed);
        }
        id.min(LAST_SYMBOL_ID)
    });
    u64::from(symbol.bits())
}

/// The value of Go `GetSymbolId`, for the order of symbols. It gives an id as
/// `get_symbol_id` does.
#[inline(always)]
pub fn symbol_number(symbol: SymbolId) -> u64 {
    get_symbol_id(symbol);
    let id = u64::from(symbol.go_id());
    match id.checked_sub(u64::from(OF_CHECKERS)) {
        Some(n) => BLOCK_ID_OFFSET + n,
        None => id,
    }
}

/// A number that no other symbol has, for the name of a late-bound member and
/// for a client of the API, which can find its handle in that name. It is
/// `symbol_number` for the ids of Go.
pub fn symbol_handle_number(symbol: SymbolId) -> u64 {
    let number = symbol_number(symbol);
    match symbol.go_id() {
        LAST_SYMBOL_ID | OF_FILES.. => 1 << 32 | get_symbol_id(symbol),
        _ => number,
    }
}

/// `symbol` gets the id of `next` when it has none.
#[inline(always)]
fn give_symbol_id(symbol: SymbolId, next: impl FnOnce() -> u32) {
    if symbol.go_id() == 0 {
        if symbol.is_nil() {
            // Go loads `symbol.id`.
            crate::core::go_nil_dereference_at(0x8);
        }
        symbol.publish_go_id(next());
    }
}

// Go: ast/utilities.go:74 SymbolIdGenerator
/// The ids that one checker gives (`Checker::value_symbol_links`). It takes a
/// block of `BLOCK_ID_SIZE` ids when it has given the last one, and gives them
/// in order. The rest of a block is lost with the store, as in Go.
// PORT: `Cell`s, as the store's `TryGet` reads take `&self`.
#[derive(Debug, Default)]
pub struct SymbolIdGenerator {
    next: std::cell::Cell<u32>,
    /// The end of the block of `next`.
    end: std::cell::Cell<u32>,
    /// The number of ids that it gave from `OWN`.
    own: std::cell::Cell<u32>,
    /// The next id of the block from `OF_FILES`, or a multiple of
    /// `BLOCK_ID_SIZE` at its end.
    of_file: std::cell::Cell<u32>,
    /// Other checkers see the symbols that this one makes (a store).
    is_shared: bool,
}

impl SymbolIdGenerator {
    #[must_use]
    pub fn new(is_shared: bool) -> Self {
        Self {
            is_shared,
            ..Self::default()
        }
    }

    // Go: ast/utilities.go:79 (*SymbolIdGenerator).GetSymbolId
    /// Gives `symbol` the next id of this checker when it has no id.
    pub fn give_id(&self, symbol: SymbolId) {
        give_symbol_id(symbol, || {
            let own = symbol.flags().intersects(SymbolFlags::TRANSIENT);
            self.next(&NEXT_BLOCK, own)
        });
    }

    /// The next id for a symbol that this checker makes, as `SymbolId::go_id`
    /// holds it.
    #[inline]
    pub(crate) fn next_id(&self) -> u32 {
        self.next(&NEXT_BLOCK, true)
    }

    /// `next_id` for `n` symbols: `add` gets the first one and the number of
    /// each run of ids that follow each other.
    pub(crate) fn next_ids(&self, mut n: u32, mut add: impl FnMut(u32, u32)) {
        while n != 0 {
            let first = self.next_id();
            let more = (n - 1).min(self.end.get() - self.next.get());
            self.next.set(self.next.get() + more);
            add(first, more + 1);
            n -= more + 1;
        }
    }

    /// The next id. `own`: it is for a symbol that this checker makes.
    #[inline]
    fn next(&self, blocks: &AtomicU32, own: bool) -> u32 {
        let next = self.next.get();
        if next == self.end.get() {
            return self.next_of_block(blocks, own);
        }
        self.next.set(next + 1);
        next
    }

    #[cold]
    #[inline(never)]
    fn next_of_block(&self, blocks: &AtomicU32, own: bool) -> u32 {
        if blocks.load(Ordering::Relaxed) < OF_FILES {
            let next = take_block(blocks);
            self.next.set(next + 1);
            self.end.set(next + BLOCK_ID_SIZE);
            return next;
        }
        if own && !self.is_shared {
            return OWN + self.own.replace(self.own.get() + 1);
        }
        let mut next = self.of_file.get();
        if next.is_multiple_of(BLOCK_ID_SIZE) {
            next = take_block(blocks);
        }
        self.of_file.set(next + 1);
        next
    }
}

/// The first id of a new block. After the last one before `OWN` comes
/// `OF_FILES` again.
fn take_block(blocks: &AtomicU32) -> u32 {
    blocks.update(Ordering::Relaxed, Ordering::Relaxed, |block| {
        match block + BLOCK_ID_SIZE {
            OWN => OF_FILES,
            next => next,
        }
    })
}

// Go: ast/utilities.go:95 GetSymbolTable
pub fn get_symbol_table(heap: &Bump, data: &mut SymbolTable) -> SymbolTable {
    if data.is_nil() {
        *data = SymbolTable::new(heap);
    }
    *data
}

// Go: ast/utilities.go:102 GetMembers
pub fn get_members(heap: &Bump, symbol: SymbolId) -> SymbolTable {
    let mut members = symbol.members();
    let table = get_symbol_table(heap, &mut members);
    symbol.set_members(heap, members);
    table
}

// Go: ast/utilities.go:106 GetExports
pub fn get_exports(heap: &Bump, symbol: SymbolId) -> SymbolTable {
    let mut exports = symbol.exports();
    let table = get_symbol_table(heap, &mut exports);
    symbol.set_exports(heap, exports);
    table
}

// Determines if a node is missing (either `nil` or empty)
// Go: ast/utilities.go:115 NodeIsMissing
pub fn node_is_missing(node: Node) -> bool {
    if node.is_nil() {
        return true;
    }
    let loc = node.loc();
    loc.pos() == loc.end() && loc.pos() >= 0 && node.kind() != SyntaxKind::EndOfFile
}

// Determines if a node is present
// Go: ast/utilities.go:120 NodeIsPresent
pub fn node_is_present(node: Node) -> bool {
    !node_is_missing(node)
}

// Determines if a node contains synthetic positions
// Go: ast/utilities.go:125 NodeIsSynthesized
pub fn node_is_synthesized(node: Node) -> bool {
    position_is_synthesized(node.loc().pos()) || position_is_synthesized(node.loc().end())
}

// Go: ast/utilities.go:129 RangeIsSynthesized
pub fn range_is_synthesized(loc: TextRange) -> bool {
    position_is_synthesized(loc.pos()) || position_is_synthesized(loc.end())
}

// Determines whether a position is synthetic
// Go: ast/utilities.go:134 PositionIsSynthesized
pub fn position_is_synthesized(pos: i32) -> bool {
    pos < 0
}

// Go: ast/utilities.go:149 NodeKindIs
pub fn node_kind_is(node: Node, kinds: &[SyntaxKind]) -> bool {
    kinds.contains(&node.kind())
}

// Go: ast/utilities.go:153 IsModifier
pub fn is_modifier(node: Node) -> bool {
    is_modifier_kind(node.kind())
}

// Go: ast/utilities.go:157 IsModifierLike
pub fn is_modifier_like(node: Node) -> bool {
    is_modifier(node) || is_decorator(node)
}

// Go: ast/utilities.go:161 IsCompoundAssignment
pub fn is_compound_assignment(token: SyntaxKind) -> bool {
    token >= SyntaxKind::FIRST_COMPOUND_ASSIGNMENT && token <= SyntaxKind::LAST_COMPOUND_ASSIGNMENT
}

// Go: ast/utilities.go:165 IsAssignmentExpression
pub fn is_assignment_expression(node: Node, exclude_compound_assignment: bool) -> bool {
    if node.kind() == SyntaxKind::BinaryExpression {
        let operator = node.operator_token().kind();
        return (operator == SyntaxKind::EqualsToken
            || !exclude_compound_assignment && is_assignment_operator(operator))
            && is_left_hand_side_expression(node.left());
    }
    false
}

// Go: ast/utilities.go:174 GetRightMostAssignedExpression
pub fn get_right_most_assigned_expression(mut node: Node) -> Node {
    while is_assignment_expression(node, false /*excludeCompoundAssignment*/) {
        node = node.right();
    }
    node
}

// Go: ast/utilities.go:181 IsDestructuringAssignment
pub fn is_destructuring_assignment(node: Node) -> bool {
    if is_assignment_expression(node, true /*excludeCompoundAssignment*/) {
        let kind = node.left().kind();
        return kind == SyntaxKind::ObjectLiteralExpression
            || kind == SyntaxKind::ArrayLiteralExpression;
    }
    false
}

// Go: ast/utilities.go:200 IsArrayBindingOrAssignmentElement
pub fn is_array_binding_or_assignment_element(node: Node) -> bool {
    match node.kind() {
        SyntaxKind::BindingElement
        | SyntaxKind::OmittedExpression
        | SyntaxKind::SpreadElement
        | SyntaxKind::ArrayLiteralExpression
        | SyntaxKind::ObjectLiteralExpression
        | SyntaxKind::Identifier
        | SyntaxKind::PropertyAccessExpression
        | SyntaxKind::ElementAccessExpression => return true,
        _ => {}
    }
    is_assignment_expression(node, true /*excludeCompoundAssignment*/)
}

// Go: ast/utilities.go:215 IsBindingPattern
#[inline]
pub fn is_binding_pattern(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::ObjectBindingPattern | SyntaxKind::ArrayBindingPattern
    )
}

// Go: ast/utilities.go:219 IsForInOrOfStatement
pub fn is_for_in_or_of_statement(node: Node) -> bool {
    node.is_some()
        && (node.kind() == SyntaxKind::ForInStatement || node.kind() == SyntaxKind::ForOfStatement)
}

// A node is an assignment target if it is on the left hand side of an '=' token, if it is parented by a property
// assignment in an object literal that is an assignment target, or if it is parented by an array literal that is
// an assignment target. Examples include 'a = xxx', '{ p: a } = xxx', '[{ a }] = xxx'.
// (Note that `p` is not a target in the above examples, only `a`.)
// Go: ast/utilities.go:227 IsAssignmentTarget
pub fn is_assignment_target(node: Node) -> bool {
    get_assignment_target(node).is_some()
}

// Returns the BinaryExpression, PrefixUnaryExpression, PostfixUnaryExpression, or ForInOrOfStatement that references
// the given node as an assignment target
// Go: ast/utilities.go:233 GetAssignmentTarget
#[inline(always)]
pub fn get_assignment_target(node: Node) -> Node {
    let parent = node.parent();
    let parent_kind = parent.kind();
    match parent_kind {
        SyntaxKind::BinaryExpression
        | SyntaxKind::PrefixUnaryExpression
        | SyntaxKind::PostfixUnaryExpression
        | SyntaxKind::ForInStatement
        | SyntaxKind::ForOfStatement
        | SyntaxKind::ParenthesizedExpression
        | SyntaxKind::ArrayLiteralExpression
        | SyntaxKind::SpreadElement
        | SyntaxKind::NonNullExpression
        | SyntaxKind::SpreadAssignment
        | SyntaxKind::ShorthandPropertyAssignment
        | SyntaxKind::PropertyAssignment => get_assignment_target_from(node, parent, parent_kind),
        _ => Node::NIL,
    }
}

/// The walk of `get_assignment_target` from `node`, whose parent `parent`
/// of kind `parent_kind` the caller has read.
#[inline(never)]
fn get_assignment_target_from(mut node: Node, parent: Node, parent_kind: SyntaxKind) -> Node {
    let (mut parent, mut parent_kind) = (parent, parent_kind);
    loop {
        match parent_kind {
            SyntaxKind::BinaryExpression => {
                if is_assignment_operator(parent.operator_token().kind()) && parent.left() == node {
                    return parent;
                }
                return Node::NIL;
            }
            SyntaxKind::PrefixUnaryExpression => {
                if parent.operator() == SyntaxKind::PlusPlusToken
                    || parent.operator() == SyntaxKind::MinusMinusToken
                {
                    return parent;
                }
                return Node::NIL;
            }
            SyntaxKind::PostfixUnaryExpression => {
                if parent.operator() == SyntaxKind::PlusPlusToken
                    || parent.operator() == SyntaxKind::MinusMinusToken
                {
                    return parent;
                }
                return Node::NIL;
            }
            SyntaxKind::ForInStatement | SyntaxKind::ForOfStatement => {
                if parent.initializer() == node {
                    return parent;
                }
                return Node::NIL;
            }
            SyntaxKind::ParenthesizedExpression
            | SyntaxKind::ArrayLiteralExpression
            | SyntaxKind::SpreadElement
            | SyntaxKind::NonNullExpression => {
                node = parent;
            }
            SyntaxKind::SpreadAssignment => {
                node = parent.parent();
            }
            SyntaxKind::ShorthandPropertyAssignment => {
                if parent.name() != node {
                    return Node::NIL;
                }
                node = parent.parent();
            }
            SyntaxKind::PropertyAssignment => {
                if parent.name() == node {
                    return Node::NIL;
                }
                node = parent.parent();
            }
            _ => return Node::NIL,
        }
        parent = node.parent();
        parent_kind = parent.kind();
    }
}

// Go: ast/utilities.go:277 IsLogicalBinaryOperator
pub fn is_logical_binary_operator(token: SyntaxKind) -> bool {
    token == SyntaxKind::BarBarToken || token == SyntaxKind::AmpersandAmpersandToken
}

// Go: ast/utilities.go:281 IsLogicalOrCoalescingBinaryOperator
pub fn is_logical_or_coalescing_binary_operator(token: SyntaxKind) -> bool {
    is_logical_binary_operator(token) || token == SyntaxKind::QuestionQuestionToken
}

// Go: ast/utilities.go:285 IsLogicalOrCoalescingBinaryExpression
pub fn is_logical_or_coalescing_binary_expression(expr: Node) -> bool {
    is_binary_expression(expr)
        && is_logical_or_coalescing_binary_operator(expr.operator_token().kind())
}

// Go: ast/utilities.go:289 IsLogicalOrCoalescingAssignmentExpression
pub fn is_logical_or_coalescing_assignment_expression(expr: Node) -> bool {
    is_binary_expression(expr)
        && is_logical_or_coalescing_assignment_operator(expr.operator_token().kind())
}

// Go: ast/utilities.go:293 IsLogicalExpression
pub fn is_logical_expression(mut node: Node) -> bool {
    loop {
        if node.kind() == SyntaxKind::ParenthesizedExpression {
            node = node.expression();
        } else if node.kind() == SyntaxKind::PrefixUnaryExpression
            && node.operator() == SyntaxKind::ExclamationToken
        {
            node = node.operand();
        } else {
            return is_logical_or_coalescing_binary_expression(node);
        }
    }
}

// Go: ast/utilities.go:305 IsAccessor
pub fn is_accessor(node: Node) -> bool {
    node.kind() == SyntaxKind::GetAccessor || node.kind() == SyntaxKind::SetAccessor
}

// Go: ast/utilities.go:309 IsPropertyNameLiteral
pub fn is_property_name_literal(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::Identifier
            | SyntaxKind::StringLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral
            | SyntaxKind::NumericLiteral
    )
}

// Go: ast/utilities.go:320 IsMemberName
pub fn is_member_name(node: Node) -> bool {
    node.kind() == SyntaxKind::Identifier || node.kind() == SyntaxKind::PrivateIdentifier
}

// Go: ast/utilities.go:324 IsEntityName
#[inline]
pub fn is_entity_name(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::Identifier | SyntaxKind::QualifiedName
    )
}

// Go: ast/utilities.go:328 IsPropertyName
pub fn is_property_name(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::Identifier
            | SyntaxKind::PrivateIdentifier
            | SyntaxKind::StringLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::ComputedPropertyName
    )
}

// Return true if the given identifier is classified as an IdentifierName by inspecting the parent of the node
// Go: ast/utilities.go:341 IsIdentifierName
pub fn is_identifier_name(node: Node) -> bool {
    let parent = node.parent();
    if parent.is_nil() {
        // Go stops: a node that a transformer made has no parent.
        crate::core::go_nil_dereference_at(0x0);
    }
    match parent.kind() {
        SyntaxKind::PropertyDeclaration
        | SyntaxKind::PropertySignature
        | SyntaxKind::MethodDeclaration
        | SyntaxKind::MethodSignature
        | SyntaxKind::GetAccessor
        | SyntaxKind::SetAccessor
        | SyntaxKind::EnumMember
        | SyntaxKind::PropertyAssignment
        | SyntaxKind::PropertyAccessExpression => parent.name() == node,
        SyntaxKind::QualifiedName => parent.right() == node,
        SyntaxKind::BindingElement => parent.property_name() == node,
        SyntaxKind::ImportSpecifier => parent.property_name() == node,
        SyntaxKind::ExportSpecifier
        | SyntaxKind::JsxAttribute
        | SyntaxKind::JsxSelfClosingElement
        | SyntaxKind::JsxOpeningElement
        | SyntaxKind::JsxClosingElement => true,
        _ => false,
    }
}

// Go: ast/utilities.go:359 IsPushOrUnshiftIdentifier
pub fn is_push_or_unshift_identifier(node: Node) -> bool {
    let text = node.text();
    text == "push" || text == "unshift"
}

// Go: ast/utilities.go:364 IsBooleanLiteral
pub fn is_boolean_literal(node: Node) -> bool {
    node.kind() == SyntaxKind::TrueKeyword || node.kind() == SyntaxKind::FalseKeyword
}

// Go: ast/utilities.go:368 IsLiteralExpression
pub fn is_literal_expression(node: Node) -> bool {
    is_literal_kind(node.kind())
}

// Go: ast/utilities.go:372 IsStringLiteralLike
pub fn is_string_literal_like(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::StringLiteral | SyntaxKind::NoSubstitutionTemplateLiteral
    )
}

// Go: ast/utilities.go:380 IsStringOrNumericLiteralLike
pub fn is_string_or_numeric_literal_like(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::StringLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral
            | SyntaxKind::NumericLiteral
    )
}

// Go: ast/utilities.go:384 IsSignedNumericLiteral
pub fn is_signed_numeric_literal(node: Node) -> bool {
    if node.kind() == SyntaxKind::PrefixUnaryExpression {
        return (node.operator() == SyntaxKind::PlusToken
            || node.operator() == SyntaxKind::MinusToken)
            && is_numeric_literal(node.operand());
    }
    false
}

// Determines if a node is part of an OptionalChain
// Go: ast/utilities.go:393 IsOptionalChain
pub fn is_optional_chain(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::PropertyAccessExpression
            | SyntaxKind::ElementAccessExpression
            | SyntaxKind::CallExpression
            | SyntaxKind::NonNullExpression
    ) && node.flags().intersects(NodeFlags::OPTIONAL_CHAIN)
}

// Go: ast/utilities.go:406 getQuestionDotToken
fn get_question_dot_token(node: Node) -> Node {
    node.question_dot_token()
}

// Determines if node is the root expression of an OptionalChain
// Go: ast/utilities.go:411 IsOptionalChainRoot
pub fn is_optional_chain_root(node: Node) -> bool {
    is_optional_chain(node)
        && !is_non_null_expression(node)
        && get_question_dot_token(node).is_some()
}

// Determines whether a node is the outermost `OptionalChain` in an ECMAScript `OptionalExpression`:
//
//  1. For `a?.b.c`, the outermost chain is `a?.b.c` (`c` is the end of the chain starting at `a?.`)
//  2. For `a?.b!`, the outermost chain is `a?.b` (`b` is the end of the chain starting at `a?.`)
//  3. For `(a?.b.c).d`, the outermost chain is `a?.b.c` (`c` is the end of the chain starting at `a?.` since parens end the chain)
//  4. For `a?.b.c?.d`, both `a?.b.c` and `a?.b.c?.d` are outermost (`c` is the end of the chain starting at `a?.`, and `d` is
//     the end of the chain starting at `c?.`)
//  5. For `a?.(b?.c).d`, both `b?.c` and `a?.(b?.c)d` are outermost (`c` is the end of the chain starting at `b`, and `d` is
//     the end of the chain starting at `a?.`)
// Go: ast/utilities.go:424 IsOutermostOptionalChain
pub fn is_outermost_optional_chain(node: Node) -> bool {
    let parent = node.parent();
    !is_optional_chain(parent) || // cases 1, 2, and 3
        is_optional_chain_root(parent) || // case 4
        node != parent.expression() // case 5
}

// Determines whether a node is the expression preceding an optional chain (i.e. `a` in `a?.b`).
// Go: ast/utilities.go:432 IsExpressionOfOptionalChainRoot
pub fn is_expression_of_optional_chain_root(node: Node) -> bool {
    is_optional_chain_root(node.parent()) && node.parent().expression() == node
}

// Go: ast/utilities.go:436 IsNullishCoalesce
pub fn is_nullish_coalesce(node: Node) -> bool {
    node.kind() == SyntaxKind::BinaryExpression
        && node.operator_token().kind() == SyntaxKind::QuestionQuestionToken
}

// Go: ast/utilities.go:440 IsAssertionExpression
pub fn is_assertion_expression(node: Node) -> bool {
    let kind = node.kind();
    kind == SyntaxKind::TypeAssertionExpression || kind == SyntaxKind::AsExpression
}

// Go: ast/utilities.go:445 isLeftHandSideExpressionKind
fn is_left_hand_side_expression_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::PropertyAccessExpression
            | SyntaxKind::ElementAccessExpression
            | SyntaxKind::NewExpression
            | SyntaxKind::CallExpression
            | SyntaxKind::JsxElement
            | SyntaxKind::JsxSelfClosingElement
            | SyntaxKind::JsxFragment
            | SyntaxKind::TaggedTemplateExpression
            | SyntaxKind::ArrayLiteralExpression
            | SyntaxKind::ParenthesizedExpression
            | SyntaxKind::ObjectLiteralExpression
            | SyntaxKind::ClassExpression
            | SyntaxKind::FunctionExpression
            | SyntaxKind::Identifier
            | SyntaxKind::PrivateIdentifier
            | SyntaxKind::RegularExpressionLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::BigIntLiteral
            | SyntaxKind::StringLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral
            | SyntaxKind::TemplateExpression
            | SyntaxKind::FalseKeyword
            | SyntaxKind::NullKeyword
            | SyntaxKind::ThisKeyword
            | SyntaxKind::TrueKeyword
            | SyntaxKind::SuperKeyword
            | SyntaxKind::NonNullExpression
            | SyntaxKind::ExpressionWithTypeArguments
            | SyntaxKind::MetaProperty
            | SyntaxKind::ImportKeyword
            | SyntaxKind::MissingDeclaration
    )
}

// Determines whether a node is a LeftHandSideExpression based only on its kind.
// Go: ast/utilities.go:460 IsLeftHandSideExpression
pub fn is_left_hand_side_expression(node: Node) -> bool {
    let kind = node.kind();
    if kind != SyntaxKind::PartiallyEmittedExpression {
        return is_left_hand_side_expression_kind(kind);
    }
    is_left_hand_side_expression_kind(skip_partially_emitted_expressions(node).kind())
}

// Go: ast/utilities.go:464 isUnaryExpressionKind
fn is_unary_expression_kind(kind: SyntaxKind) -> bool {
    match kind {
        SyntaxKind::PrefixUnaryExpression
        | SyntaxKind::PostfixUnaryExpression
        | SyntaxKind::DeleteExpression
        | SyntaxKind::TypeOfExpression
        | SyntaxKind::VoidExpression
        | SyntaxKind::AwaitExpression
        | SyntaxKind::TypeAssertionExpression => true,
        _ => is_left_hand_side_expression_kind(kind),
    }
}

// Go: ast/utilities.go:483 isExpressionKind
fn is_expression_kind(kind: SyntaxKind) -> bool {
    match kind {
        SyntaxKind::ConditionalExpression
        | SyntaxKind::YieldExpression
        | SyntaxKind::ArrowFunction
        | SyntaxKind::BinaryExpression
        | SyntaxKind::SpreadElement
        | SyntaxKind::AsExpression
        | SyntaxKind::OmittedExpression
        | SyntaxKind::PartiallyEmittedExpression
        | SyntaxKind::SatisfiesExpression => true,
        _ => is_unary_expression_kind(kind),
    }
}

// Determines whether a node is an expression based only on its kind.
// Go: ast/utilities.go:500 IsExpression
pub fn is_expression(node: Node) -> bool {
    is_expression_kind(skip_partially_emitted_expressions(node).kind())
}

// Go: ast/utilities.go:504 IsCommaExpression
pub fn is_comma_expression(node: Node) -> bool {
    node.kind() == SyntaxKind::BinaryExpression
        && node.operator_token().kind() == SyntaxKind::CommaToken
}

// Go: ast/utilities.go:508 IsCommaSequence
pub fn is_comma_sequence(node: Node) -> bool {
    is_comma_expression(node)
}

// Go: ast/utilities.go:512 IsIterationStatement
pub fn is_iteration_statement(node: Node, look_in_labeled_statements: bool) -> bool {
    match node.kind() {
        SyntaxKind::ForStatement
        | SyntaxKind::ForInStatement
        | SyntaxKind::ForOfStatement
        | SyntaxKind::DoStatement
        | SyntaxKind::WhileStatement => true,
        SyntaxKind::LabeledStatement => {
            look_in_labeled_statements
                && is_iteration_statement(node.statement(), look_in_labeled_statements)
        }
        _ => false,
    }
}

// Determines if a node is a property or element access expression
// Go: ast/utilities.go:528 IsAccessExpression
pub fn is_access_expression(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::PropertyAccessExpression | SyntaxKind::ElementAccessExpression
    )
}

// Go: ast/utilities.go:532 isFunctionLikeDeclarationKind
#[inline]
pub fn is_function_like_declaration_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::FunctionDeclaration
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::Constructor
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::FunctionExpression
            | SyntaxKind::ArrowFunction
    )
}

// Determines if a node is function-like (but is not a signature declaration)
// Go: ast/utilities.go:547 IsFunctionLikeDeclaration
pub fn is_function_like_declaration(node: Node) -> bool {
    // TODO(rbuckton): Move `node != nil` test to call sites
    node.is_some() && is_function_like_declaration_kind(node.kind())
}

// Go: ast/utilities.go:552 IsFunctionLikeKind
#[inline]
pub fn is_function_like_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::MethodSignature
            | SyntaxKind::CallSignature
            | SyntaxKind::JsDocSignature
            | SyntaxKind::ConstructSignature
            | SyntaxKind::IndexSignature
            | SyntaxKind::FunctionType
            | SyntaxKind::ConstructorType
    ) || is_function_like_declaration_kind(kind)
}

// Determines if a node is function- or signature-like.
// Go: ast/utilities.go:567 IsFunctionLike
#[inline]
pub fn is_function_like(node: Node) -> bool {
    // TODO(rbuckton): Move `node != nil` test to call sites
    node.is_some() && is_function_like_kind(node.kind())
}

// Go: ast/utilities.go:572 IsFunctionLikeOrClassStaticBlockDeclaration
pub fn is_function_like_or_class_static_block_declaration(node: Node) -> bool {
    node.is_some() && (is_function_like(node) || is_class_static_block_declaration(node))
}

// Go: ast/utilities.go:576 IsFunctionOrSourceFile
pub fn is_function_or_source_file(node: Node) -> bool {
    is_function_like(node) || is_source_file(node)
}

// Go: ast/utilities.go:580 IsClassLike
pub fn is_class_like(node: Node) -> bool {
    node.kind() == SyntaxKind::ClassDeclaration || node.kind() == SyntaxKind::ClassExpression
}

// Go: ast/utilities.go:584 IsClassOrInterfaceLike
pub fn is_class_or_interface_like(node: Node) -> bool {
    node.kind() == SyntaxKind::ClassDeclaration
        || node.kind() == SyntaxKind::ClassExpression
        || node.kind() == SyntaxKind::InterfaceDeclaration
}

// Go: ast/utilities.go:588 IsClassElement
pub fn is_class_element(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::Constructor
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::IndexSignature
            | SyntaxKind::ClassStaticBlockDeclaration
            | SyntaxKind::SemicolonClassElement
    )
}

// Go: ast/utilities.go:603 IsMethodOrAccessor
pub fn is_method_or_accessor(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::MethodDeclaration | SyntaxKind::GetAccessor | SyntaxKind::SetAccessor
    )
}

// Go: ast/utilities.go:611 IsPrivateIdentifierClassElementDeclaration
#[inline]
pub fn is_private_identifier_class_element_declaration(node: Node) -> bool {
    (is_property_declaration(node) || is_method_or_accessor(node))
        && is_private_identifier(node.name())
}

// Go: ast/utilities.go:615 IsObjectLiteralOrClassExpressionMethodOrAccessor
pub fn is_object_literal_or_class_expression_method_or_accessor(node: Node) -> bool {
    let kind = node.kind();
    (kind == SyntaxKind::MethodDeclaration
        || kind == SyntaxKind::GetAccessor
        || kind == SyntaxKind::SetAccessor)
        && (node.parent().kind() == SyntaxKind::ObjectLiteralExpression
            || node.parent().kind() == SyntaxKind::ClassExpression)
}

// Go: ast/utilities.go:621 IsTypeElement
pub fn is_type_element(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::ConstructSignature
            | SyntaxKind::CallSignature
            | SyntaxKind::PropertySignature
            | SyntaxKind::MethodSignature
            | SyntaxKind::IndexSignature
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::NotEmittedTypeElement
    )
}

// Go: ast/utilities.go:636 IsObjectLiteralElement
pub fn is_object_literal_element(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::PropertyAssignment
            | SyntaxKind::ShorthandPropertyAssignment
            | SyntaxKind::SpreadAssignment
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
    )
}

// Go: ast/utilities.go:649 IsObjectLiteralMethod
pub fn is_object_literal_method(node: Node) -> bool {
    node.is_some()
        && node.kind() == SyntaxKind::MethodDeclaration
        && node.parent().kind() == SyntaxKind::ObjectLiteralExpression
}

// Go: ast/utilities.go:653 IsAutoAccessorPropertyDeclaration
pub fn is_auto_accessor_property_declaration(node: Node) -> bool {
    is_property_declaration(node) && has_accessor_modifier(node)
}

// Go: ast/utilities.go:657 IsParameterPropertyDeclaration
pub fn is_parameter_property_declaration(node: Node, parent: Node) -> bool {
    is_parameter_declaration(node)
        && has_syntactic_modifier(node, ModifierFlags::PARAMETER_PROPERTY_MODIFIER)
        && parent.kind() == SyntaxKind::Constructor
}

// Go: ast/utilities.go:661 IsJsxChild
pub fn is_jsx_child(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::JsxElement
            | SyntaxKind::JsxExpression
            | SyntaxKind::JsxSelfClosingElement
            | SyntaxKind::JsxText
            | SyntaxKind::JsxFragment
    )
}

// Go: ast/utilities.go:673 IsJsxAttributeLike
pub fn is_jsx_attribute_like(node: Node) -> bool {
    is_jsx_attribute(node) || is_jsx_spread_attribute(node)
}

// Go: ast/utilities.go:677 isDeclarationStatementKind
#[inline]
fn is_declaration_statement_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::FunctionDeclaration
            | SyntaxKind::MissingDeclaration
            | SyntaxKind::ClassDeclaration
            | SyntaxKind::InterfaceDeclaration
            | SyntaxKind::TypeAliasDeclaration
            | SyntaxKind::JsTypeAliasDeclaration
            | SyntaxKind::EnumDeclaration
            | SyntaxKind::ModuleDeclaration
            | SyntaxKind::ImportDeclaration
            | SyntaxKind::JsImportDeclaration
            | SyntaxKind::ImportEqualsDeclaration
            | SyntaxKind::ExportDeclaration
            | SyntaxKind::ExportAssignment
            | SyntaxKind::NamespaceExportDeclaration
    )
}

// Determines whether a node is a DeclarationStatement. Ideally this does not use Parent pointers, but it may use them
// to rule out a Block node that is part of `try` or `catch` or is the Block-like body of a function.
//
// NOTE: ECMA262 would just call this a Declaration
// Go: ast/utilities.go:702 IsDeclarationStatement
pub fn is_declaration_statement(node: Node) -> bool {
    is_declaration_statement_kind(node.kind())
}

// Go: ast/utilities.go:706 isStatementKindButNotDeclarationKind
#[inline]
fn is_statement_kind_but_not_declaration_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::BreakStatement
            | SyntaxKind::ContinueStatement
            | SyntaxKind::DebuggerStatement
            | SyntaxKind::DoStatement
            | SyntaxKind::ExpressionStatement
            | SyntaxKind::EmptyStatement
            | SyntaxKind::ForInStatement
            | SyntaxKind::ForOfStatement
            | SyntaxKind::ForStatement
            | SyntaxKind::IfStatement
            | SyntaxKind::LabeledStatement
            | SyntaxKind::ReturnStatement
            | SyntaxKind::SwitchStatement
            | SyntaxKind::ThrowStatement
            | SyntaxKind::TryStatement
            | SyntaxKind::VariableStatement
            | SyntaxKind::WhileStatement
            | SyntaxKind::WithStatement
            | SyntaxKind::NotEmittedStatement
    )
}

// Determines whether a node is a Statement that is not also a Declaration. Ideally this does not use Parent pointers,
// but it may use them to rule out a Block node that is part of `try` or `catch` or is the Block-like body of a function.
//
// NOTE: ECMA262 would just call this a Statement
// Go: ast/utilities.go:736 IsStatementButNotDeclaration
pub fn is_statement_but_not_declaration(node: Node) -> bool {
    is_statement_kind_but_not_declaration_kind(node.kind())
}

// Determines whether a node is a Statement. Ideally this does not use Parent pointers, but it may use
// them to rule out a Block node that is part of `try` or `catch` or is the Block-like body of a function.
//
// NOTE: ECMA262 would call this either a StatementListItem or ModuleListItem
// Go: ast/utilities.go:744 IsStatement
#[inline]
pub fn is_statement(node: Node) -> bool {
    let kind = node.kind();
    is_statement_kind_but_not_declaration_kind(kind)
        || is_declaration_statement_kind(kind)
        || is_block_statement(node)
}

// Determines whether a node is a BlockStatement. If parents are available, this ensures the Block is
// not part of a `try` statement, `catch` clause, or the Block-like body of a function
// Go: ast/utilities.go:751 isBlockStatement
fn is_block_statement(node: Node) -> bool {
    if node.kind() != SyntaxKind::Block {
        return false;
    }
    let parent = node.parent();
    if parent.is_some()
        && matches!(
            parent.kind(),
            SyntaxKind::TryStatement | SyntaxKind::CatchClause
        )
    {
        return false;
    }
    // `!is_function_block(node)`: `node` is a Block.
    !(parent.is_some() && is_function_like_kind(parent.kind()))
}

// Determines whether a node is the Block-like body of a function by walking the parent of the node
// Go: ast/utilities.go:762 IsFunctionBlock
pub fn is_function_block(node: Node) -> bool {
    if node.is_nil() {
        return false;
    }
    node.kind() == SyntaxKind::Block && {
        let parent = node.parent();
        parent.is_some() && is_function_like_kind(parent.kind())
    }
}

// Go: ast/utilities.go:766 IsBlockOrCatchScoped
pub fn is_block_or_catch_scoped(declaration: Node) -> bool {
    get_combined_node_flags(declaration).intersects(NodeFlags::BLOCK_SCOPED)
        || is_catch_clause_variable_declaration_or_binding_element(declaration)
}

// Go: ast/utilities.go:770 IsCatchClauseVariableDeclarationOrBindingElement
pub fn is_catch_clause_variable_declaration_or_binding_element(declaration: Node) -> bool {
    let node = get_root_declaration(declaration);
    node.kind() == SyntaxKind::VariableDeclaration
        && node.parent().kind() == SyntaxKind::CatchClause
}

// Go: ast/utilities.go:775 IsTypeNodeKind
pub fn is_type_node_kind(kind: SyntaxKind) -> bool {
    match kind {
        SyntaxKind::AnyKeyword
        | SyntaxKind::UnknownKeyword
        | SyntaxKind::NumberKeyword
        | SyntaxKind::BigIntKeyword
        | SyntaxKind::ObjectKeyword
        | SyntaxKind::BooleanKeyword
        | SyntaxKind::StringKeyword
        | SyntaxKind::SymbolKeyword
        | SyntaxKind::VoidKeyword
        | SyntaxKind::UndefinedKeyword
        | SyntaxKind::NeverKeyword
        | SyntaxKind::IntrinsicKeyword
        | SyntaxKind::ExpressionWithTypeArguments
        | SyntaxKind::JsDocAllType
        | SyntaxKind::JsDocNullableType
        | SyntaxKind::JsDocNonNullableType
        | SyntaxKind::JsDocOptionalType
        | SyntaxKind::JsDocVariadicType => return true,
        _ => {}
    }
    kind >= SyntaxKind::FIRST_TYPE_NODE && kind <= SyntaxKind::LAST_TYPE_NODE
}

// Go: ast/utilities.go:800 IsTypeNode
pub fn is_type_node(node: Node) -> bool {
    is_type_node_kind(node.kind())
}

// Go: ast/utilities.go:804 IsJSDocKind
pub fn is_js_doc_kind(kind: SyntaxKind) -> bool {
    SyntaxKind::FIRST_JS_DOC_NODE <= kind && kind <= SyntaxKind::LAST_JS_DOC_NODE
}

// Go: ast/utilities.go:808 IsJSDocTypeAssertion
pub fn is_js_doc_type_assertion(node: Node) -> bool {
    if node.is_nil() || !is_parenthesized_expression(node) || !is_in_js_file(node) {
        return false;
    }
    let expr = node.expression();
    is_as_expression(expr)
        && expr.type_().is_some()
        && expr.type_().flags().intersects(NodeFlags::REPARSED)
}

// Go: ast/utilities.go:816 IsPrologueDirective
pub fn is_prologue_directive(node: Node) -> bool {
    node.kind() == SyntaxKind::ExpressionStatement
        && node.expression().kind() == SyntaxKind::StringLiteral
}

// PORT: `crate::flags` defines the single-bit `OEK*` consts. The composite
// consts from the same Go const block are defined here.
impl OuterExpressionKinds {
    pub const OEK_ASSERTIONS: Self =
        Self(Self::OEK_TYPE_ASSERTIONS.0 | Self::OEK_NON_NULL_ASSERTIONS.0 | Self::OEK_SATISFIES.0);
    pub const OEK_ALL: Self = Self(
        Self::OEK_PARENTHESES.0
            | Self::OEK_ASSERTIONS.0
            | Self::OEK_PARTIALLY_EMITTED_EXPRESSIONS.0
            | Self::OEK_EXPRESSIONS_WITH_TYPE_ARGUMENTS.0,
    );
    pub const OEK_ALL_EXCEPT_ASSERTIONS_OR_EXPRESSIONS_WITH_TYPE_ARGUMENTS: Self = Self(
        Self::OEK_ALL.0 & !Self::OEK_ASSERTIONS.0 & !Self::OEK_EXPRESSIONS_WITH_TYPE_ARGUMENTS.0,
    );
    pub const OEK_EXPRESSION_TYPE_PASSTHROUGH: Self =
        Self(Self::OEK_PARENTHESES.0 | Self::OEK_ASSIGNMENTS.0 | Self::OEK_COMMA.0);
}

// Determines whether node is an "outer expression" of the provided kinds
// Go: ast/utilities.go:840 IsOuterExpression
pub fn is_outer_expression(node: Node, kinds: OuterExpressionKinds) -> bool {
    match node.kind() {
        SyntaxKind::ParenthesizedExpression => {
            return kinds.intersects(OuterExpressionKinds::OEK_PARENTHESES)
                && !(kinds.intersects(OuterExpressionKinds::OEK_EXCLUDE_JS_DOC_TYPE_ASSERTION)
                    && is_js_doc_type_assertion(node));
        }
        SyntaxKind::TypeAssertionExpression | SyntaxKind::AsExpression => {
            return kinds.intersects(OuterExpressionKinds::OEK_TYPE_ASSERTIONS);
        }
        SyntaxKind::SatisfiesExpression => {
            return kinds.intersects(
                OuterExpressionKinds::OEK_EXPRESSIONS_WITH_TYPE_ARGUMENTS
                    | OuterExpressionKinds::OEK_SATISFIES,
            );
        }
        SyntaxKind::ExpressionWithTypeArguments => {
            return kinds.intersects(OuterExpressionKinds::OEK_EXPRESSIONS_WITH_TYPE_ARGUMENTS);
        }
        SyntaxKind::NonNullExpression => {
            return kinds.intersects(OuterExpressionKinds::OEK_NON_NULL_ASSERTIONS);
        }
        SyntaxKind::PartiallyEmittedExpression => {
            return kinds.intersects(OuterExpressionKinds::OEK_PARTIALLY_EMITTED_EXPRESSIONS);
        }
        SyntaxKind::BinaryExpression
            if kinds.intersects(
                OuterExpressionKinds::OEK_ASSIGNMENTS | OuterExpressionKinds::OEK_COMMA,
            ) =>
        {
            match node.operator_token().kind() {
                SyntaxKind::EqualsToken => {
                    return kinds.intersects(OuterExpressionKinds::OEK_ASSIGNMENTS);
                }
                SyntaxKind::CommaToken => {
                    return kinds.intersects(OuterExpressionKinds::OEK_COMMA);
                }
                _ => {}
            }
        }
        _ => {}
    }
    false
}

// Descends into an expression, skipping past "outer expressions" of the provided kinds
// Go: ast/utilities.go:866 SkipOuterExpressions
pub fn skip_outer_expressions(mut node: Node, kinds: OuterExpressionKinds) -> Node {
    while is_outer_expression(node, kinds) {
        if is_binary_expression(node) {
            node = node.right();
        } else {
            node = node.expression();
        }
    }
    node
}

// Skips past the parentheses of an expression
// Go: ast/utilities.go:878 SkipParentheses
pub fn skip_parentheses(node: Node) -> Node {
    skip_outer_expressions(node, OuterExpressionKinds::OEK_PARENTHESES)
}

// Go: ast/utilities.go:882 SkipTypeParentheses
pub fn skip_type_parentheses(mut node: Node) -> Node {
    while is_parenthesized_type_node(node) {
        node = node.type_();
    }
    node
}

// Go: ast/utilities.go:889 SkipPartiallyEmittedExpressions
pub fn skip_partially_emitted_expressions(node: Node) -> Node {
    skip_outer_expressions(
        node,
        OuterExpressionKinds::OEK_PARTIALLY_EMITTED_EXPRESSIONS,
    )
}

// Walks up the parents of a parenthesized expression to find the containing node
// Go: ast/utilities.go:894 WalkUpParenthesizedExpressions
pub fn walk_up_parenthesized_expressions(mut node: Node) -> Node {
    while node.is_some() && node.kind() == SyntaxKind::ParenthesizedExpression {
        node = node.parent();
    }
    node
}

// Walks up the parents of a parenthesized type to find the containing node
// Go: ast/utilities.go:902 WalkUpParenthesizedTypes
pub fn walk_up_parenthesized_types(mut node: Node) -> Node {
    while node.is_some() && node.kind() == SyntaxKind::ParenthesizedType {
        node = node.parent();
    }
    node
}

// Walks up the parents of a node to find the containing SourceFile
// Go: ast/utilities.go:910 GetSourceFileOfNode
// PERF: no walk for a node of a static file: it is in the memory of the file.
pub fn get_source_file_of_node(node: Node) -> Node {
    if let Some(file) = static_go_file(node.file_index()) {
        debug_assert_eq!(walk_to_source_file(node), file.root);
        return file.root;
    }
    walk_to_source_file(node)
}

/// The Go `GetSourceFileOfNode` parent walk.
fn walk_to_source_file(mut node: Node) -> Node {
    while node.is_some() {
        if node.kind() == SyntaxKind::SourceFile {
            return node;
        }
        node = node.parent();
    }
    Node::NIL
}

// Go: ast/utilities.go:948 SetParentInChildren
pub fn set_parent_in_children(node: Node) {
    node.each_child(|child| {
        child.set_parent(node);
        set_parent_in_children(child);
    });
}

#[cfg(test)]
mod symbol_id_tests {
    use super::*;

    /// `symbol_number`, from `ids` when the symbol has no id.
    fn number_from(ids: &SymbolIdGenerator, symbol: SymbolId) -> u64 {
        ids.give_id(symbol);
        symbol_number(symbol)
    }

    /// A block id is 15 digits long, and a symbol keeps the id that it got
    /// first, from a link store or from `get_symbol_id`.
    #[test]
    fn a_symbol_keeps_its_first_id() {
        let heap = Bump::new();
        let symbol = || SymbolId::new(&heap, SymbolFlags::NONE, "x");
        let (read, named) = (symbol(), symbol());
        let ids = SymbolIdGenerator::default();
        let block = number_from(&ids, read);
        assert_eq!(block.to_string().len(), 15);
        assert_eq!(symbol_number(read), block);
        let id = symbol_number(named);
        assert!(id < u64::from(OF_CHECKERS));
        assert_eq!(number_from(&ids, named), id);
        assert_eq!(number_from(&ids, symbol()), block + 1);
    }

    /// The symbols that checkers make have ids of their own. A binder symbol
    /// has one id in all checkers.
    #[test]
    fn checker_symbols_have_ids_of_their_own() {
        let binder = Bump::new();
        let shared = SymbolId::new(&binder, SymbolFlags::NONE, "shared");
        let checker = || {
            let heap = Bump::new();
            let own = SymbolId::new(&heap, SymbolFlags::NONE, "own");
            (symbol_number(own), symbol_number(shared))
        };
        let [(first, id), (second, same_id)] = std::thread::scope(|s| {
            [s.spawn(checker), s.spawn(checker)].map(|t| t.join().expect("a checker"))
        });
        assert!(first != second && first != id && second != id && id == same_id);
    }

    /// Each generator starts a block of its own, also on another thread, and
    /// a thread reads the ids that another one gave.
    #[test]
    fn block_ids_come_with_the_block_counter() {
        let heap = Bump::new();
        let [a, b] = ["a", "b"].map(|name| SymbolId::new(&heap, SymbolFlags::NONE, name));
        let id = number_from(&SymbolIdGenerator::default(), a);
        let worker = || {
            assert_eq!(symbol_number(a), id);
            number_from(&SymbolIdGenerator::default(), b)
        };
        let other = std::thread::scope(|s| s.spawn(worker).join().expect("a worker"));
        assert_eq!(symbol_number(b), other);
        assert_ne!(id, other);
        for id in [id, other] {
            assert_eq!((id - BLOCK_ID_OFFSET) % u64::from(BLOCK_ID_SIZE), 0);
        }
    }

    /// Threads that give the same symbols an id at the same time read the
    /// same ids, and each id has one symbol.
    #[test]
    fn carried_ids_take_the_first_id_and_stay_unique() {
        let heap = Bump::new();
        let symbols: Vec<_> = (0..2000)
            .map(|_| SymbolId::new(&heap, SymbolFlags::NONE, "x"))
            .collect();
        let global = || symbols.iter().map(|&s| symbol_number(s)).collect();
        let block = || {
            let ids = SymbolIdGenerator::default();
            symbols.iter().map(|&s| number_from(&ids, s)).collect()
        };
        let threads: [Vec<u64>; 4] = std::thread::scope(|s| {
            [
                s.spawn(global),
                s.spawn(block),
                s.spawn(global),
                s.spawn(block),
            ]
            .map(|t| t.join().expect("a worker"))
        });
        assert!(threads.iter().all(|ids| *ids == threads[0]));
        let unique: FxHashSet<u64> = threads[0].iter().copied().collect();
        assert_eq!(unique.len(), symbols.len());
    }

    /// A generator gives the ids of its block in order, then those of a new
    /// block. A symbol that has an id takes none.
    #[test]
    fn counted_block_ids_are_the_same_ids() {
        let heap = Bump::new();
        let symbol = || SymbolId::new(&heap, SymbolFlags::NONE, "x");
        let ids = SymbolIdGenerator::default();
        let given: Vec<u64> = (0..300)
            .map(|_| {
                let global = symbol();
                assert_eq!(symbol_number(global), number_from(&ids, global));
                number_from(&ids, symbol())
            })
            .collect();
        for block in given.chunks(BLOCK_ID_SIZE as usize) {
            assert_eq!((block[0] - BLOCK_ID_OFFSET) % u64::from(BLOCK_ID_SIZE), 0);
            assert!(block.windows(2).all(|pair| pair[1] == pair[0] + 1));
        }
    }

    /// After `OF_FILES` the symbols that a checker makes take no more blocks.
    /// The symbols of files take the last one, and then the first again.
    #[test]
    fn own_symbols_take_no_block_after_the_common_ones() {
        let blocks = AtomicU32::new(OF_FILES - BLOCK_ID_SIZE);
        let [a, b] = [(); 2].map(|()| SymbolIdGenerator::default());
        for i in 0..BLOCK_ID_SIZE {
            assert_eq!(a.next(&blocks, i % 2 == 0), OF_FILES - BLOCK_ID_SIZE + i);
        }
        for ids in [&a, &b] {
            assert_eq!([(); 2].map(|()| ids.next(&blocks, true)), [OWN, OWN + 1]);
        }
        assert_eq!(a.next(&blocks, false), OF_FILES);
        assert_eq!(a.next(&blocks, true), OWN + 2);
        assert_eq!(a.next(&blocks, false), OF_FILES + 1);
        blocks.store(OWN - BLOCK_ID_SIZE, Ordering::Relaxed);
        assert_eq!(b.next(&blocks, false), OWN - BLOCK_ID_SIZE);
        let c = SymbolIdGenerator::default();
        assert_eq!(c.next(&blocks, false), OF_FILES);
    }
}
