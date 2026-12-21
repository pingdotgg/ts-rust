//! What a token does in an expression, in one table.
// PERF: Go compares the token with each kind in turn after each operand. Most
// operands are at the end of their expression, where no test is true. Here one
// load answers all tests.

use crate::frontend::prelude::*;

/// The token is a whole operand: a name, a literal or `this`.
pub(super) const OPERAND: u8 = 1;
/// It can go on a member expression.
pub(super) const MEMBER: u8 = 1 << 1;
/// It can go on a call expression that no `MEMBER` token goes on.
pub(super) const CALL: u8 = 1 << 2;
/// It goes on an update expression: `++`, `--` or `**`.
pub(super) const UPDATE: u8 = 1 << 3;
/// It is a binary operator, or `>`, which can be the start of one.
pub(super) const BINARY: u8 = 1 << 4;
/// It can come after the binary expression of an assignment expression.
pub(super) const ASSIGNMENT: u8 = 1 << 5;

static USES: [u8; 256] = {
    use SyntaxKind as K;
    const LISTS: [(u8, &[SyntaxKind]); 6] = [
        (
            OPERAND,
            &[
                K::Identifier,
                K::StringLiteral,
                K::NumericLiteral,
                K::ThisKeyword,
                K::NullKeyword,
                K::TrueKeyword,
                K::FalseKeyword,
            ],
        ),
        (
            MEMBER,
            &[
                K::DotToken,
                K::QuestionDotToken,
                K::OpenBracketToken,
                K::ExclamationToken,
                K::NoSubstitutionTemplateLiteral,
                K::TemplateHead,
                // Type arguments.
                K::LessThanToken,
                K::LessThanLessThanToken,
            ],
        ),
        (CALL, &[K::OpenParenToken]),
        (
            UPDATE,
            &[
                K::PlusPlusToken,
                K::MinusMinusToken,
                K::AsteriskAsteriskToken,
            ],
        ),
        (
            BINARY,
            &[
                K::QuestionQuestionToken,
                K::BarBarToken,
                K::AmpersandAmpersandToken,
                K::BarToken,
                K::CaretToken,
                K::AmpersandToken,
                K::EqualsEqualsToken,
                K::ExclamationEqualsToken,
                K::EqualsEqualsEqualsToken,
                K::ExclamationEqualsEqualsToken,
                K::LessThanToken,
                K::GreaterThanToken,
                K::LessThanEqualsToken,
                K::GreaterThanEqualsToken,
                K::InstanceOfKeyword,
                K::InKeyword,
                K::AsKeyword,
                K::SatisfiesKeyword,
                K::LessThanLessThanToken,
                K::GreaterThanGreaterThanToken,
                K::GreaterThanGreaterThanGreaterThanToken,
                K::PlusToken,
                K::MinusToken,
                K::AsteriskToken,
                K::SlashToken,
                K::PercentToken,
                K::AsteriskAsteriskToken,
            ],
        ),
        (
            ASSIGNMENT,
            &[
                K::EqualsGreaterThanToken,
                K::QuestionToken,
                // `>` can be the start of an assignment operator.
                K::GreaterThanToken,
                K::EqualsToken,
                K::PlusEqualsToken,
                K::MinusEqualsToken,
                K::AsteriskAsteriskEqualsToken,
                K::AsteriskEqualsToken,
                K::SlashEqualsToken,
                K::PercentEqualsToken,
                K::AmpersandEqualsToken,
                K::BarEqualsToken,
                K::CaretEqualsToken,
                K::LessThanLessThanEqualsToken,
                K::GreaterThanGreaterThanGreaterThanEqualsToken,
                K::GreaterThanGreaterThanEqualsToken,
                K::BarBarEqualsToken,
                K::AmpersandAmpersandEqualsToken,
                K::QuestionQuestionEqualsToken,
            ],
        ),
    ];
    let mut uses = [0; 256];
    let mut list = 0;
    while list < LISTS.len() {
        let (bit, kinds) = LISTS[list];
        let mut i = 0;
        while i < kinds.len() {
            uses[kinds[i].0 as usize] |= bit;
            i += 1;
        }
        list += 1;
    }
    uses
};

/// True when `token` has one of these uses.
#[inline(always)]
pub(super) fn has_use(token: SyntaxKind, uses: u8) -> bool {
    debug_assert!(is_token_kind(token), "{token:?} is not a token");
    USES[usize::from(token.0 as u8)] & uses != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_has_every_operator() {
        for kind in (0..256).map(SyntaxKind).filter(|&kind| is_token_kind(kind)) {
            let binary = get_binary_operator_precedence(kind) != OperatorPrecedence::INVALID;
            assert_eq!(has_use(kind, BINARY), binary, "{kind:?}");
            let assignment = is_assignment_operator(kind)
                || matches!(
                    kind,
                    SyntaxKind::EqualsGreaterThanToken
                        | SyntaxKind::QuestionToken
                        | SyntaxKind::GreaterThanToken
                );
            assert_eq!(has_use(kind, ASSIGNMENT), assignment, "{kind:?}");
        }
        assert!(!is_token_kind(SyntaxKind(256)));
    }
}
