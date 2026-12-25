// Go: internal/rules/prefer_typed_schema_decoder.go

use super::prelude::*;

static DECODERS: [ExportMember; 6] = [
    ExportMember::new("decodeUnknownEffect"),
    ExportMember::new("decodeUnknownSync"),
    ExportMember::new("decodeUnknownExit"),
    ExportMember::new("decodeUnknownOption"),
    ExportMember::new("decodeUnknownResult"),
    ExportMember::new("decodeUnknownPromise"),
];

/// PreferTypedSchemaDecoder suggests the typed decoder when the input already
/// has the encoded type of the schema.
pub static PREFER_TYPED_SCHEMA_DECODER: Rule = Rule {
    name: "preferTypedSchemaDecoder",
    default_severity: Severity::Suggestion,
    codes: &[377112],
    only: Some(EffectMajorVersion::V4),
    check: Check::File(|ctx| {
        for (node, unknown) in typed_inputs(ctx.tp, ctx.source_file) {
            ctx.report_node(node, diag::This_input_is_already_assignable_to_the_schema_s_Encoded_type_Use_0_to_preserve_compile_time_type_checking_instead_of_discarding_the_input_type_through_1_effect_preferTypedSchemaDecoder, &[&typed_name(unknown), unknown]);
        }
    }),
};

/// `decodeUnknownSync` and `decodeSync` do the same.
#[must_use]
pub fn typed_name(unknown: &str) -> String {
    unknown.replace("Unknown", "")
}

/// The names of the decoders for unknown inputs that get a typed input.
pub fn typed_inputs(tp: &mut TypeParser<'_>, sf: Node) -> Vec<(Node, &'static str)> {
    let mut found: Vec<(Node, &'static str)> = Vec::new();
    for flow in tp.piping_flows(sf, false) {
        for step in flow.transformations() {
            let (callee, schema) = decoder_of(step);
            if schema.is_some() {
                let input = flow.transformation_input_node(step.index() as usize);
                found.extend(typed_input(tp, callee, schema, input, step.input_type()));
            }
        }
    }
    crate::gostd::slices::stable_sort_by(&mut found, |a, b| {
        let start = |node| get_error_range_for_node(sf, node).pos();
        start(a.0).cmp(&start(b.0))
    });
    found
}

/// The function and the schema that make the decoder: a step with arguments
/// has both, and the callee of `decodeUnknownSync(schema)(input, options)` is
/// the call that has them. Nil for another step.
// Go: schemaDecoderTransformation
fn decoder_of(step: Step) -> (Node, Node) {
    let (callee, kind) = (step.callee(), step.kind());
    let is_with_optionals = kind == TransformationKind::CallWithOptionals;
    if !step.args().is_empty() && !is_with_optionals {
        return (callee, step.args().at(0));
    }
    let is_call = is_with_optionals || kind == TransformationKind::Call;
    if is_call && callee.kind() == SyntaxKind::CallExpression {
        return (callee.expression(), callee.arguments().at(0));
    }
    Default::default()
}

fn typed_input(
    tp: &mut TypeParser<'_>,
    callee: Node,
    schema: Node,
    input: Node,
    mut input_type: TypeId,
) -> Option<(Node, &'static str)> {
    let decoder = DECODERS.iter().find(|&decoder| {
        tp.is_schema_api(callee, decoder) || tp.is_schema_parser_api(callee, decoder)
    })?;
    let schema = tp.get_type_at_location(schema);
    let encoded = tp.effect_schema_types(schema)?.e;
    if encoded.is_nil() {
        return None;
    }
    if input_type.is_nil() && input.is_some() {
        input_type = tp.get_type_at_location(input);
    }
    if input_type.is_nil()
        || input_type
            .flags()
            .intersects(TypeFlags::ANY | TypeFlags::UNKNOWN)
        || has_type_variable(tp.checker, input_type, &mut FxHashMap::default())
    {
        return None;
    }
    let literal = skip_parentheses(input);
    if matches!(
        literal.kind(),
        SyntaxKind::ObjectLiteralExpression | SyntaxKind::ArrayLiteralExpression
    ) {
        input_type = tp.checker.check_expression_with_contextual_type(
            literal,
            encoded,
            InferenceContextId::NIL,
            CheckMode::TYPE_ONLY,
        );
    }
    if input_type.is_nil() || !tp.checker.is_type_assignable_to(input_type, encoded) {
        return None;
    }
    let name = if callee.kind() == SyntaxKind::Identifier {
        callee
    } else {
        method_of(callee)
    };
    name.is_some().then_some((name, decoder.name))
}

fn has_type_variable(c: &mut Checker, t: TypeId, seen: &mut FxHashMap<TypeId, bool>) -> bool {
    if t.is_nil() || seen.insert(t, true).is_some() {
        return false;
    }
    let flags = t.flags();
    if flags.intersects(TypeFlags::TYPE_VARIABLE) {
        return true;
    }
    let mut parts = Vec::new();
    if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
        parts.extend(t.types());
    }
    if t.object_flags().intersects(ObjectFlags::REFERENCE) {
        parts.extend(c.get_type_arguments(t));
    }
    if parts
        .into_iter()
        .any(|part| has_type_variable(c, part, seen))
    {
        return true;
    }
    for property in c.get_properties_of_type(t) {
        let property = c.get_type_of_symbol_exported(property);
        if has_type_variable(c, property, seen) {
            return true;
        }
    }
    let index_infos = c.get_index_infos_of_type(t);
    index_infos
        .into_iter()
        .any(|info| has_type_variable(c, info.value_type(), seen))
}
