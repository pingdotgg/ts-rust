// Go: internal/rules/prefer_unsafe_constructor.go

use super::prelude::*;

pub static PREFER_UNSAFE_CONSTRUCTOR: Rule = Rule {
    name: "preferUnsafeConstructor",
    default_severity: Severity::Suggestion,
    codes: &[377109],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let Some(found) = unsafe_constructor(ctx.tp, call) else {
            return;
        };
        let callee = get_text_of_node(found.inner.expression());
        let old = [
            &*get_text_of_node(call.expression()),
            "(",
            &callee,
            "(...))",
        ]
        .concat();
        let new = [found.callee, "(...)"].concat();
        ctx.report_node(call, diag::X_0_starts_a_fiber_to_run_a_pure_constructor_Use_the_synchronous_variant_1_instead_effect_preferUnsafeConstructor, &[&old, &new]);
    }),
};

/// `Effect.runSync(Ref.make(1))`, that is the same as `Ref.makeUnsafe(1)`.
pub struct UnsafeConstructor {
    /// `Ref.make(1)`
    pub inner: Node,
    /// `make`
    pub name: Node,
    /// `makeUnsafe`
    pub new_name: &'static str,
    /// `Ref.makeUnsafe`
    pub callee: &'static str,
}

pub fn unsafe_constructor(tp: &mut TypeParser<'_>, call: Node) -> Option<UnsafeConstructor> {
    if call.arguments().len() != 1 || !tp.is_effect_api(call.expression(), member!("runSync")) {
        return None;
    }
    let inner = skip_parentheses(call.arguments().at(0));
    let callee = inner.expression();
    let name = match callee.kind() {
        SyntaxKind::PropertyAccessExpression => callee.name(),
        _ => callee,
    };
    let mut arguments = inner.arguments().into_iter();
    if inner.kind() != SyntaxKind::CallExpression
        || name.kind() != SyntaxKind::Identifier
        || arguments.any(|argument| argument.kind() == SyntaxKind::SpreadElement)
    {
        return None;
    }
    let effect = tp.get_type_at_location(inner);
    let effect = tp.effect_type(effect)?;
    let never = TypeFlags::NEVER;
    if !effect.e.flags().intersects(never) || !effect.r.flags().intersects(never) {
        return None;
    }
    let symbol = tp.reference_symbol_at_node(callee);
    if symbol.is_nil() || symbol.name().ends_with("Unsafe") {
        return None;
    }
    let new_name = tp.concat(&[&symbol.name(), "Unsafe"]);
    let is_known = symbol.declarations().into_iter().any(|declaration| {
        let new = unsafe_function(tp, declaration, symbol, new_name);
        new.is_some() && gives_the_same(tp, inner, new, effect.a)
    });
    if !is_known {
        return None;
    }
    let text = tp.text_of(callee);
    let object = match callee.kind() {
        SyntaxKind::Identifier => "",
        _ => text.strip_suffix(name.text()).unwrap_or(text),
    };
    let callee = tp.concat(&[object, new_name]);
    Some(UnsafeConstructor {
        inner,
        name,
        new_name,
        callee,
    })
}

/// The function `new_name` in the file of the Effect package that exports
/// `symbol`.
fn unsafe_function(
    tp: &mut TypeParser<'_>,
    declaration: Node,
    symbol: SymbolId,
    new_name: &str,
) -> SymbolId {
    let file = get_source_file_of_node(declaration);
    if file.is_nil()
        || !source_file_info(file).is_declaration_file
        || !tp.is_source_file_in_package(file, "effect")
    {
        return SymbolId::NIL;
    }
    let module = tp.checker.get_symbol_of_declaration(file);
    if module.is_nil() {
        return SymbolId::NIL;
    }
    let mut export = |name: &str| {
        let member = tp
            .checker
            .try_get_member_in_module_exports_and_properties(name, module);
        tp.resolve_aliased_symbol(member)
    };
    let old = export(&symbol.name());
    let new = export(new_name);
    let is_same = tp
        .checker
        .get_symbol_if_same_reference(old, symbol)
        .is_some();
    if is_same { new } else { SymbolId::NIL }
}

/// The function `new` takes the arguments of the call and gives `success`.
fn gives_the_same(tp: &mut TypeParser<'_>, call: Node, new: SymbolId, success: TypeId) -> bool {
    let t = tp.checker.get_type_of_symbol(new);
    let old = tp.checker.get_resolved_signature_exported(call);
    if t.is_nil() || old.is_nil() {
        return false;
    }
    let signatures = tp.checker.get_signatures_of_type(t, SignatureKind::CALL);
    signatures.iter().any(|&signature| {
        if !takes_arguments(tp, signature, &call.arguments()) {
            return false;
        }
        let checker = &mut *tp.checker;
        let returned = checker.get_return_type_of_signature(signature);
        let found = checker.new_function_type(
            &signature.type_parameters(),
            signature.this_parameter(),
            &signature.parameters(),
            returned,
        );
        let wanted = checker.new_function_type(&[], SymbolId::NIL, &old.parameters(), success);
        checker.is_type_assignable_to(found, wanted)
            && (!signature.type_parameters().is_empty()
                || checker.is_type_assignable_to(returned, success)
                    && checker.is_type_assignable_to(success, returned))
    })
}

fn takes_arguments(tp: &mut TypeParser<'_>, signature: SignatureId, arguments: &[Node]) -> bool {
    let parameters = signature.parameters();
    let mut count = parameters.len();
    if signature.has_rest_parameter() {
        count -= 1;
    } else if arguments.len() > count {
        return false;
    }
    arguments.len() as i32 >= signature.min_argument_count()
        && arguments
            .iter()
            .zip(&parameters[..count])
            .all(|(&argument, &parameter)| {
                let mut parameter = tp.checker.get_type_of_symbol(parameter);
                let argument = tp.get_type_at_location(argument);
                while parameter.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                    parameter = tp
                        .checker
                        .get_constraint_of_type_parameter_exported(parameter);
                    if parameter.is_nil() {
                        return true;
                    }
                }
                tp.checker.is_type_assignable_to(argument, parameter)
            })
}
