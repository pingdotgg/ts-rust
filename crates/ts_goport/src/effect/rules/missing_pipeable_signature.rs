// Go: internal/rules/missing_pipeable_signature.go

use super::prelude::*;

pub static MISSING_PIPEABLE_SIGNATURE: Rule = Rule {
    name: "missingPipeableSignature",
    default_severity: Severity::Off,
    codes: &[377101],
    only: None,
    check: Check::File(|ctx| {
        let module = ctx.tp.checker.get_symbol_of_declaration(ctx.source_file);
        if module.is_nil() {
            return;
        }
        for export in ctx.tp.checker.get_exports_of_module_exported(module) {
            check_export(ctx, export);
        }
    }),
};

fn check_export(ctx: &mut RuleContext<'_, '_>, export: SymbolId) {
    let target = ctx.tp.resolve_aliased_symbol(export);
    if target.is_nil() {
        return;
    }
    let mut places = target.declarations().into_iter();
    let Some(place) = places.find(|&place| get_source_file_of_node(place) == ctx.source_file)
    else {
        return;
    };
    let names = [target.value_declaration(), place].map(get_name_of_declaration);
    let place = names.into_iter().find(|name| name.is_some()).unwrap_or(place);
    let t = ctx.tp.checker.get_type_of_symbol_at_location(target, place);
    if t.is_nil() {
        return;
    }
    let signatures = ctx.tp.checker.get_signatures_of_type_exported(t, SignatureKind::CALL);
    let takes_two = |signature: &SignatureId| {
        !signature.has_rest_parameter() && signature.parameters().len() >= 2
    };
    // The signatures that have a form for `pipe`, and these forms.
    let mut paired: Vec<SignatureId> = Vec::new();
    for &first in signatures.iter().filter(|signature| takes_two(signature)) {
        let last = first.parameters().len() as i32 - 1;
        for subject in [0, last] {
            for &other in &signatures {
                let checker = &mut *ctx.tp.checker;
                if other != first && matches_pipeable_signature(checker, first, other, subject, None)
                {
                    paired.extend([first, other]);
                }
            }
        }
    }
    for &signature in &signatures {
        if takes_two(&signature) && !paired.contains(&signature) {
            let flags = TypeFormatFlags::WRITE_ARROW_STYLE_SIGNATURE;
            let text = ctx.tp.checker.signature_to_string_ex(signature, place, flags, None);
            ctx.report_node(place, diag::Exported_function_0_has_no_pipeable_overload_corresponding_to_its_signature_1_effect_missingPipeableSignature, &[&export.name(), &text]);
        }
    }
}
