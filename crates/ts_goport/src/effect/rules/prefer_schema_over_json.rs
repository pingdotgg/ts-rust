// Go: internal/rules/prefer_schema_over_json.go

use super::prelude::*;

pub static PREFER_SCHEMA_OVER_JSON: Rule = Rule {
    name: "preferSchemaOverJson",
    default_severity: Severity::Off,
    codes: &[377026],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let is_v4 = ctx.tp.supported_effect_version() == EffectMajorVersion::V4;
        let mut json = Node::NIL;
        if ctx.tp.is_effect_api(call.expression(), member!("try")) {
            let mut lazy = call.arguments().at(0);
            if lazy.kind() == SyntaxKind::ObjectLiteralExpression {
                let mut options = lazy.properties().into_iter();
                let option = options.find(|option| {
                    option.kind() == SyntaxKind::PropertyAssignment
                        && option.name().kind() == SyntaxKind::Identifier
                        && get_text_of_node(option.name()) == "try"
                });
                lazy = option.map_or(Node::NIL, |option| option.initializer());
            } else if is_v4 {
                lazy = Node::NIL;
            }
            json = lazy_expression(lazy, LazyExpressionFlags::NONE);
        }
        if !uses_json(json) {
            let effect = EffectContextFlags::IN_EFFECT;
            if !uses_json(call) || !ctx.tp.get_effect_context_flags(call).intersects(effect) {
                return;
            }
            json = call;
        }
        let hint = if is_v4 {
            "Use `Schema.UnknownFromJsonString` for unknown shapes, `Schema.fromJsonString(schema)` for known ones, or `Schema.toCodecJson(schema)` when working with JSON values instead of strings."
        } else {
            "Use `Schema.parseJson(Schema.Unknown)` for unknown shapes or `Schema.parseJson(schema)` for known ones."
        };
        ctx.report_node(
            json,
            diag::This_code_uses_JSON_parse_or_JSON_stringify_0_effect_preferSchemaOverJson,
            &[hint],
        );
    }),
};

/// `JSON.parse(..)` or `JSON.stringify(..)`
fn uses_json(call: Node) -> bool {
    let callee = call.expression();
    let object = callee.expression();
    call.kind() == SyntaxKind::CallExpression
        && callee.kind() == SyntaxKind::PropertyAccessExpression
        && object.kind() == SyntaxKind::Identifier
        && get_text_of_node(object) == "JSON"
        && matches!(&*get_text_of_node(callee.name()), "parse" | "stringify")
}
