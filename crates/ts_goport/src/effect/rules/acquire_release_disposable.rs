// Go: internal/rules/acquire_release_disposable.go

use super::all_of_map_to_for_each::contains_spread_element;
use super::prelude::*;

/// AcquireReleaseDisposable suggests using Effect.acquireDisposable when the
/// release of Effect.acquireRelease only disposes the resource.
pub static ACQUIRE_RELEASE_DISPOSABLE: Rule = Rule {
    name: "acquireReleaseDisposable",
    default_severity: Severity::Suggestion,
    codes: &[377119],
    only: Some(EffectMajorVersion::V4),
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if is_acquire_release_disposable(ctx.tp, node) {
            ctx.report_node(node.expression(), diag::Effect_acquireDisposable_expresses_this_disposable_resource_acquisition_more_directly_than_Effect_acquireRelease_with_a_manual_disposal_finalizer_effect_acquireReleaseDisposable, &[]);
        }
    }),
};

pub fn is_acquire_release_disposable(tp: &mut TypeParser<'_>, node: Node) -> bool {
    let args = node.arguments();
    if args.len() != 2
        || node.question_dot_token().is_some()
        || contains_spread_element(&args)
        || !tp.is_effect_api(node.expression(), member!("acquireRelease"))
    {
        return false;
    }
    let disposable = global_disposable_union(tp.checker);
    if disposable.is_nil() {
        return false;
    }
    let t = tp.get_type_at_location(node);
    tp.strict_effect_type(t)
        .is_some_and(|result| is_definitely_disposable(tp, result.a, disposable))
        && is_disposal_release(tp, args[1])
}

fn global_disposable_union(c: &mut Checker) -> TypeId {
    let mut types = Vec::new();
    for name in ["Disposable", "AsyncDisposable"] {
        let symbol = c.get_global_symbol_exported(name, SymbolFlags::TYPE, None);
        if symbol.is_some() {
            let t = c.get_declared_type_of_symbol_exported(symbol);
            if t.is_some() {
                types.push(t);
            }
        }
    }
    match *types {
        [] => TypeId::NIL,
        [t] => t,
        _ => c.get_union_type_ex_exported(&types, UnionReduction::NONE),
    }
}

fn is_definitely_disposable(tp: &mut TypeParser<'_>, success: TypeId, disposable: TypeId) -> bool {
    let no_value = TypeFlags::ANY_OR_UNKNOWN | TypeFlags::NEVER;
    success.is_some()
        && !tp
            .unroll_union_members(success)
            .iter()
            .any(|member| member.is_nil() || member.flags().intersects(no_value))
        && tp
            .checker
            .is_type_assignable_to_exported(success, disposable)
}

/// `node` is `(resource) => Effect.sync(() => resource[Symbol.dispose]())` or
/// `(resource) => Effect.promise(() => resource[Symbol.asyncDispose]())`.
fn is_disposal_release(tp: &mut TypeParser<'_>, node: Node) -> bool {
    let Some(release) = parse_lazy_expression(node, LazyExpressionFlags::NONE) else {
        return false;
    };
    if !matches!(release.params.len(), 1 | 2)
        || !release
            .params
            .iter()
            .all(|parameter| is_plain_parameter(parameter) && parameter.question_token().is_nil())
    {
        return false;
    }
    let resource = tp.get_symbol_at_location(release.params[0].name());
    let call = skip_parentheses(release.expression);
    let args = call.arguments();
    if resource.is_nil()
        || call.kind() != SyntaxKind::CallExpression
        || args.len() != 1
        || call.question_dot_token().is_some()
        || contains_spread_element(&args)
    {
        return false;
    }
    let (flags, protocol) = if tp.is_effect_api(call.expression(), member!("sync")) {
        (LazyExpressionFlags::THUNK, "dispose")
    } else if tp.is_effect_api(call.expression(), member!("promise")) {
        let flags = LazyExpressionFlags::THUNK | LazyExpressionFlags::ALLOW_ASYNC;
        (flags, "asyncDispose")
    } else {
        return false;
    };
    let dispose = skip_parentheses(lazy_expression(args[0], flags));
    let element = dispose.expression();
    if dispose.kind() != SyntaxKind::CallExpression
        || dispose.question_dot_token().is_some()
        || !dispose.type_arguments().is_empty()
        || !dispose.arguments().is_empty()
        || element.kind() != SyntaxKind::ElementAccessExpression
        || element.question_dot_token().is_some()
    {
        return false;
    }
    let disposed = tp.get_symbol_at_location(skip_parentheses(element.expression()));
    let key = skip_parentheses(element.argument_expression());
    if disposed.is_nil()
        || tp
            .checker
            .get_symbol_if_same_reference(disposed, resource)
            .is_nil()
        || key.kind() != SyntaxKind::PropertyAccessExpression
        || key.question_dot_token().is_some()
        || key.name().text() != protocol
    {
        return false;
    }
    let object = tp.get_symbol_at_location(key.expression());
    let object = tp.resolve_to_global_symbol(object);
    let checker = &mut tp.checker;
    object.is_some()
        && object == checker.get_global_symbol_exported("Symbol", SymbolFlags::VALUE, None)
}
