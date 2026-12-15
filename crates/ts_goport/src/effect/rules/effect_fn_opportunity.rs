// Go: internal/rules/effect_fn_opportunity.go

use super::prelude::*;
use goport_cell::atom::Atom;

/// EffectFnOpportunity detects functions that can be made with Effect.fn.
pub static EFFECT_FN_OPPORTUNITY: Rule = Rule {
    name: "effectFnOpportunity",
    default_severity: Severity::Suggestion,
    codes: &[377047],
    only: None,
    check: Check::Nodes(FUNCTIONS, |ctx, node| {
        let Some(function) = ctx.tp.effect_fn_opportunity(node) else {
            return;
        };
        if let Some(form) = forms(ctx.options, function).first() {
            let new = new_text(ctx.source_file, function, form);
            ctx.report_node(function.name(), diag::This_expression_can_be_rewritten_in_the_reusable_function_form_0_effect_effectFnOpportunity, &[&new]);
        }
    }),
};

pub static FUNCTIONS: &[SyntaxKind] = &[
    SyntaxKind::FunctionDeclaration,
    SyntaxKind::FunctionExpression,
    SyntaxKind::ArrowFunction,
];

/// A form of `Effect.fn` for a function.
pub struct EffectFnForm {
    /// The function of the Effect module.
    pub method: &'static str,
    /// The name of the span is the one that the function has now.
    pub keeps_span: bool,
    /// The name of a new span. Empty: no new span.
    pub new_span: &'static str,
}

impl EffectFnForm {
    /// The steps after the function. The last step now makes the span that is
    /// kept.
    pub fn steps(&self, function: EffectFnOpportunity) -> Span<Node> {
        let steps = function.pipe_arguments();
        steps.span(0, steps.len().saturating_sub(usize::from(self.keeps_span)))
    }
}

/// The forms that the options allow, the best one first.
pub fn forms(
    options: &ResolvedEffectPluginOptions<'_>,
    function: EffectFnOpportunity,
) -> Vec<EffectFnForm> {
    let has_span = function.explicit_trace().is_some();
    let [inferred, suggested] =
        [function.inferred_trace(), function.suggested_trace()].map(Atom::as_str);
    let known = options.effect_fn_includes(EFFECT_FN_INFERRED_SPAN) && suggested == inferred;
    let all = [
        (EFFECT_FN_SPAN, has_span, "fn", ""),
        (
            EFFECT_FN_UNTRACED,
            function.generator_function().is_some(),
            "fnUntraced",
            "",
        ),
        (EFFECT_FN_NO_SPAN, true, "fn", ""),
        (
            EFFECT_FN_INFERRED_SPAN,
            !has_span && !inferred.is_empty(),
            "fn",
            inferred,
        ),
        (
            EFFECT_FN_SUGGESTED_SPAN,
            !has_span && !suggested.is_empty() && !known,
            "fn",
            suggested,
        ),
    ];
    let allowed = all.into_iter().enumerate();
    let allowed = allowed.filter(|(_, form)| form.1 && options.effect_fn_includes(form.0));
    let forms = allowed.map(|(i, (_, _, method, new_span))| EffectFnForm {
        method,
        keeps_span: i == 0,
        new_span,
    });
    forms.collect()
}

/// The short text of the function in its new form.
fn new_text(sf: Node, function: EffectFnOpportunity, form: &EffectFnForm) -> String {
    let module = if function.effect_module().kind() == SyntaxKind::Identifier {
        get_text_of_node(function.effect_module())
    } else {
        "Effect".to_string()
    };
    let node = function.function();
    let names = |nodes: NodeSlice| {
        let names = nodes.iter().map(|node| {
            if node.name().kind() == SyntaxKind::Identifier {
                get_text_of_node(node.name())
            } else {
                "_".to_string()
            }
        });
        names.collect::<Vec<_>>().join(", ")
    };
    let mut type_parameters = names(get_function_like_type_parameters(node).nodes());
    if !type_parameters.is_empty() {
        type_parameters = format!("<{type_parameters}>");
    }
    let parameters = names(get_function_like_parameters(node).nodes());
    let (keyword, arrow) = if function.generator_function().is_some() {
        ("function*", "")
    } else if node.kind() == SyntaxKind::ArrowFunction {
        ("", " =>")
    } else {
        ("function", "")
    };
    let span = if form.keeps_span {
        let name = function.explicit_trace();
        let text = &source_file_text(sf)[name.pos() as usize..name.end() as usize];
        format!("({})", text.trim())
    } else if form.new_span.is_empty() {
        String::new()
    } else {
        format!("(\"{}\")", form.new_span)
    };
    let steps = if form.steps(function).is_empty() {
        ""
    } else {
        ", ...pipeTransformations"
    };
    let method = form.method;
    format!(
        "{module}.{method}{span}({keyword}{type_parameters}({parameters}){arrow} {{ ... }}{steps})"
    )
}
