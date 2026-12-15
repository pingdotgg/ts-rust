//! Port of Effect-TS/tsgo `internal/refactors/write_tag_class_accessors.go`.

use crate::effect::ls::prelude::*;

/// Writes static accessors for the methods of a service that `Effect.Service`
/// cannot make: the ones with type parameters or with more than one signature.
pub static WRITE_TAG_CLASS_ACCESSORS: Refactor = Refactor {
    kind: "writeTagClassAccessors",
    run: |ctx| {
        if ctx.tp.supported_effect_version() == EffectMajorVersion::V4 {
            return;
        }
        let mut nodes = ctx.enclosing();
        let Some(class) = nodes.find(|node| node.kind() == SyntaxKind::ClassDeclaration) else {
            return;
        };
        let accessors = accessors_of(ctx, class);
        if accessors.is_empty() {
            return;
        }
        let members = class.members();
        let at = members.first().map_or(class.end() - 1, |first| first.pos());
        let at = ctx.byte_pos_to_lsp_position(at);
        ctx.action("Implement Service accessors", &mut |tracker| {
            tracker.insert_text(ctx.source_file, at, &format!("{accessors}\n"));
        });
    },
};

/// The text of the accessors.
fn accessors_of(ctx: &mut ActionContext<'_, '_>, class: Node) -> String {
    let mut text = String::new();
    if class.name().is_nil() {
        return text;
    }
    if let Some(service) = ctx.tp.class_parent(class, &EFFECT_SERVICE) {
        if !makes_accessors(service.options) {
            return text;
        }
    } else if ctx.tp.class_parent(class, &EFFECT_TAG).is_none() {
        return text;
    }
    let class_type = ctx.tp.type_of_name(class.name(), class);
    let Some(tag) = ctx.tp.context_tag(class_type) else {
        return text;
    };
    let names = Names {
        class,
        service: get_text_of_node(class.name()),
        effect: find_effect_module_identifier(ctx.source_file).to_string(),
    };
    let Names {
        service, effect, ..
    } = &names;
    let primitive = TypeFlags::NUMBER | TypeFlags::STRING | TypeFlags::BOOLEAN | TypeFlags::LITERAL;
    let mut seen: Vec<&'static str> = Vec::new();
    for shape in ctx.tp.unroll_union_members(tag.shape) {
        if shape.flags().intersects(primitive) {
            continue;
        }
        for property in ctx.tp.checker.get_properties_of_type_exported(shape) {
            let name = property.name().as_str();
            if seen.contains(&name) {
                continue;
            }
            let checker = &mut *ctx.tp.checker;
            let t = checker.get_type_of_symbol_at_location(property, class);
            let signatures = checker.get_signatures_of_type(t, SignatureKind::CALL);
            let is_overloaded = signatures.len() > 1;
            let mut signatures = signatures.into_iter();
            if !is_overloaded
                && !signatures
                    .clone()
                    .any(|signature| !signature.type_parameters().is_empty())
            {
                continue;
            }
            seen.push(name);
            let (arguments, this, cast) = if is_overloaded {
                ("...args: any[]", "_: any", " as any")
            } else {
                ("...args", "_", "")
            };
            let types = signatures.by_ref();
            let types = types.map(|signature| accessor_type(ctx.tp, signature, &names));
            let mut types = types.collect::<Vec<_>>().join(") & (");
            if is_overloaded {
                types = format!("({types})");
            }
            text += &format!(
                "\n  static override {name}: {types} = ({arguments}) => {effect}.andThen({service}, ({this}) => _.{name}(...args)){cast}"
            );
        }
    }
    text
}

/// The texts that each accessor has.
struct Names {
    class: Node,
    service: String,
    effect: String,
}

/// The options of the service have `accessors: true`.
fn makes_accessors(options: Node) -> bool {
    options.kind() == SyntaxKind::ObjectLiteralExpression
        && options.properties().iter().any(|property| {
            property.kind() == SyntaxKind::PropertyAssignment
                && property.initializer().kind() == SyntaxKind::TrueKeyword
                && get_text_of_node(property.name()) == "accessors"
        })
}

/// The type of an accessor for a method with this signature.
fn accessor_type(tp: &mut TypeParser<'_>, signature: SignatureId, names: &Names) -> String {
    let Names {
        class,
        service,
        effect,
    } = names;
    let text_of = |tp: &mut TypeParser<'_>, t| {
        let flags = TypeFormatFlags::NO_TRUNCATION;
        tp.checker.type_to_string_ex(t, *class, flags, None)
    };
    let mut type_parameters = Vec::new();
    for &parameter in &signature.type_parameters() {
        let mut text = parameter.symbol().name().as_str().to_string();
        let checker = &mut *tp.checker;
        let constraint = checker.get_constraint_of_type_parameter_exported(parameter);
        if constraint.is_some() {
            text += &format!(" extends {}", text_of(tp, constraint));
        }
        type_parameters.push(text);
    }
    let mut type_parameters = type_parameters.join(", ");
    if !type_parameters.is_empty() {
        type_parameters = format!("<{type_parameters}>");
    }
    let mut parameters = Vec::new();
    let count = signature.parameters().len();
    for (i, &parameter) in signature.parameters().iter().enumerate() {
        let is_rest = signature.has_rest_parameter() && i == count - 1;
        let dots = if is_rest { "..." } else { "" };
        let checker = &mut *tp.checker;
        let t = checker.get_type_of_symbol_at_location(parameter, *class);
        let name = parameter.name().as_str();
        parameters.push(format!("{dots}{name}: {}", text_of(tp, t)));
    }
    let parameters = parameters.join(", ");
    let returned = tp.checker.get_return_type_of_signature_exported(signature);
    let arguments = if let Some(Effect { a, e, r }) = tp.effect_type(returned) {
        let (a, e) = (text_of(tp, a), text_of(tp, e));
        if r.is_some() && r.flags().intersects(TypeFlags::NEVER) {
            format!("{a}, {e}, {service}")
        } else {
            format!("{a}, {e}, {service} | {}", text_of(tp, r))
        }
    } else {
        let returned = text_of(tp, returned);
        if let Some(value) = is_promise_type_string(&returned) {
            format!("{value}, Cause.UnknownException, {service}")
        } else {
            format!("{returned}, never, {service}")
        }
    };
    format!("{type_parameters}({parameters}) => {effect}.Effect<{arguments}>")
}

// Go: refactors/write_tag_class_accessors.go:364 isPromiseTypeString
// isPromiseTypeString checks if the type string represents a Promise<T> and extracts the inner type string.
// PORT: Go returns `(string, bool)`; `None` is Go's `("", false)`.
fn is_promise_type_string(type_str: &str) -> Option<&str> {
    if !type_str.starts_with("Promise<") {
        return None;
    }
    let bytes = type_str.as_bytes();
    let mut depth = 0;
    for (i, &b) in bytes.iter().enumerate().skip(8) {
        match b {
            b'<' => depth += 1,
            b'>' => {
                if depth == 0 {
                    return Some(&type_str[8..i]);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_promise_type_string_cases() {
        assert_eq!(is_promise_type_string("Promise<number>"), Some("number"));
        assert_eq!(
            is_promise_type_string("Promise<Map<string, Promise<void>>>"),
            Some("Map<string, Promise<void>>")
        );
        assert_eq!(is_promise_type_string("Promise<number"), None);
        assert_eq!(is_promise_type_string("Effect<number>"), None);
        assert_eq!(is_promise_type_string("Promise<>"), Some(""));
    }
}
