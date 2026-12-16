// Go: internal/rules/extends_native_error.go

use super::prelude::*;

pub static EXTENDS_NATIVE_ERROR: Rule = Rule {
    name: "extendsNativeError",
    default_severity: Severity::Off,
    codes: &[377055],
    only: None,
    check: Check::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let checker = &mut *ctx.tp.checker;
        let error = checker.resolve_name_exported("Error", Node::NIL, SymbolFlags::TYPE, false);
        if error.is_nil() {
            return;
        }
        for parent in get_extends_heritage_clause_elements(class) {
            let parent = parent.expression();
            let symbol = ctx.tp.get_symbol_at_location(parent);
            let symbol = aliased_symbol(ctx.tp.checker, symbol);
            if symbol == error || symbol.is_some() && instance_symbol(ctx.tp, parent) == error {
                let name = class.name();
                let place = if name.is_some() { name } else { parent };
                ctx.report_node(place, diag::This_class_extends_the_native_Error_type_directly_Untagged_native_errors_lose_distinction_in_the_Effect_failure_channel_effect_extendsNativeError, &[]);
                return;
            }
        }
    }),
};

/// The symbol of what `new class()` makes.
fn instance_symbol(tp: &mut TypeParser<'_>, class: Node) -> SymbolId {
    let t = tp.get_type_at_location(class);
    if t.is_nil() {
        return SymbolId::NIL;
    }
    let signatures = tp
        .checker
        .get_signatures_of_type(t, SignatureKind::CONSTRUCT);
    let Some(&signature) = signatures.first() else {
        return SymbolId::NIL;
    };
    tp.checker.get_return_type_of_signature(signature).symbol()
}
