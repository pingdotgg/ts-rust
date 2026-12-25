// Go: internal/rules/effect_sleep_zero_to_yield_now.go

use super::prelude::*;

/// EffectSleepZeroToYieldNow suggests `Effect.yieldNow` for a sleep of no time.
pub static EFFECT_SLEEP_ZERO_TO_YIELD_NOW: Rule = Rule {
    name: "effectSleepZeroToYieldNow",
    default_severity: Severity::Suggestion,
    codes: &[377142],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let version = ctx.tp.detect_effect_version();
        let callee = unwrap_typed_expression(call.expression());
        let duration = only_argument(call);
        if version != EffectMajorVersion::Unknown
            && duration.is_some()
            && !callee.flags().intersects(NodeFlags::OPTIONAL_CHAIN)
            && ctx.tp.is_effect_api(callee, member!("sleep"))
            && is_zero_duration(ctx.tp, duration, version)
        {
            ctx.report_node(call.expression(), diag::Consider_Effect_yieldNow_for_cooperative_yielding_instead_of_sleeping_for_zero_duration_effect_effectSleepZeroToYieldNow, &[]);
        }
    }),
};

/// The argument of a call that has only this one and no type arguments. Nil for
/// another call.
// Go: isOrdinarySingleArgumentCall
fn only_argument(call: Node) -> Node {
    let argument = call.arguments().at(0);
    if call.flags().intersects(NodeFlags::OPTIONAL_CHAIN)
        || call.type_argument_list().is_some()
        || call.arguments().len() != 1
        || argument.kind() == SyntaxKind::SpreadElement
    {
        return Node::NIL;
    }
    argument
}

// Go: isRemovableZeroDuration
fn is_zero_duration(tp: &mut TypeParser<'_>, node: Node, version: EffectMajorVersion) -> bool {
    static UNITS: [ExportMember; 8] = [
        ExportMember::new("nanos"),
        ExportMember::new("micros"),
        ExportMember::new("millis"),
        ExportMember::new("seconds"),
        ExportMember::new("minutes"),
        ExportMember::new("hours"),
        ExportMember::new("days"),
        ExportMember::new("weeks"),
    ];
    let node = unwrap_typed_expression(node);
    if is_zero(node, false) || is_zero(node, true) {
        return true;
    }
    match node.kind() {
        SyntaxKind::StringLiteral | SyntaxKind::NoSubstitutionTemplateLiteral => {
            is_zero_text(node.text(), version)
        }
        // `[0, 0]`: seconds and nanoseconds
        SyntaxKind::ArrayLiteralExpression => {
            let parts = node.elements();
            parts.len() == 2 && parts.iter().all(|part| is_zero(part, false))
        }
        SyntaxKind::PropertyAccessExpression => {
            is_member_of_duration(tp, node) && tp.is_duration_api(node, member!("zero"))
        }
        // `Duration.millis(0)`
        SyntaxKind::CallExpression => {
            let amount = only_argument(node);
            let callee = unwrap_typed_expression(node.expression());
            if amount.is_nil() || !is_member_of_duration(tp, callee) {
                return false;
            }
            let name = callee.name().text();
            let unit = UNITS.iter().find(|unit| unit.name == name);
            unit.is_some_and(|unit| {
                is_zero(amount, matches!(name, "nanos" | "micros"))
                    && tp.is_duration_api(callee, unit)
            })
        }
        _ => false,
    }
}

/// `node` is `Duration.x`, where `Duration` is a name that the file imports or
/// `Effect.Duration` of `import * as Effect`.
// Go: IsImportedModuleReceiver
fn is_member_of_duration(tp: &mut TypeParser<'_>, node: Node) -> bool {
    let is_plain_access = |node: Node| {
        node.kind() == SyntaxKind::PropertyAccessExpression
            && !node.flags().intersects(NodeFlags::OPTIONAL_CHAIN)
    };
    if !is_plain_access(node) {
        return false;
    }
    let module = unwrap_typed_expression(node.expression());
    let is_member = is_plain_access(module);
    let import = if is_member {
        unwrap_typed_expression(module.expression())
    } else {
        module
    };
    if import.kind() != SyntaxKind::Identifier {
        return false;
    }
    let symbol = tp.get_symbol_at_location(import);
    let is_import = match *symbol.declarations() {
        [one] => {
            one.kind() == SyntaxKind::NamespaceImport
                || !is_member && one.kind() == SyntaxKind::ImportSpecifier
        }
        _ => false,
    };
    is_import && tp.is_in_module(module, &DURATION)
}

/// The number 0, also with a sign. A bigint has no `+`.
// Go: isZeroDurationNumber
fn is_zero(node: Node, is_bigint: bool) -> bool {
    let mut node = unwrap_typed_expression(node);
    if node.kind() == SyntaxKind::PrefixUnaryExpression {
        match node.operator() {
            SyntaxKind::MinusToken => {}
            SyntaxKind::PlusToken if !is_bigint => {}
            _ => return false,
        }
        node = unwrap_typed_expression(node.operand());
    }
    match node.kind() {
        SyntaxKind::BigIntLiteral if is_bigint => {
            crate::jsnum::parse_pseudo_big_int(node.text()) == "0"
        }
        SyntaxKind::NumericLiteral if !is_bigint => node.text().parse() == Ok(0.0),
        _ => false,
    }
}

/// `0 seconds`, `-0.0 millis`. Version 3 has no fraction of the two smallest
/// units.
// Go: zeroDurationString
fn is_zero_text(text: &str, version: EffectMajorVersion) -> bool {
    let Some((number, unit)) = text.split_once([' ', '\t']) else {
        return false;
    };
    let unit = unit.trim_start_matches([' ', '\t']);
    let is_small = match unit.strip_suffix('s').unwrap_or(unit) {
        "nano" | "micro" => true,
        "milli" | "second" | "minute" | "hour" | "day" | "week" => false,
        _ => return false,
    };
    let number = number.strip_prefix('-').unwrap_or(number);
    let (whole, fraction) = match number.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (number, None),
    };
    let is_zeros = |digits: &str| !digits.is_empty() && digits.bytes().all(|digit| digit == b'0');
    is_zeros(whole)
        && fraction.is_none_or(is_zeros)
        && !(is_small && fraction.is_some() && version == EffectMajorVersion::V3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_no_time() {
        use EffectMajorVersion::{V3, V4};
        for (text, in_v3, in_v4) in [
            ("0 seconds", true, true),
            ("0 second", true, true),
            ("-000.00 \t weeks", true, true),
            ("0 nanos", true, true),
            ("0.0 nanos", false, true),
            ("0.0 micro", false, true),
            ("0.0 millis", true, true),
            ("0.5 seconds", false, false),
            ("0. seconds", false, false),
            (".0 seconds", false, false),
            ("+0 seconds", false, false),
            ("--0 seconds", false, false),
            ("0 secondss", false, false),
            ("0 seconds ", false, false),
            (" 0 seconds", false, false),
            ("0 years", false, false),
            ("0seconds", false, false),
            ("0", false, false),
            ("", false, false),
        ] {
            assert_eq!(is_zero_text(text, V3), in_v3, "{text:?} in version 3");
            assert_eq!(is_zero_text(text, V4), in_v4, "{text:?} in version 4");
        }
    }
}
