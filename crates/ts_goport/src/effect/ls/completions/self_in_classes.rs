//! The class makers that `class Name extends Module.|` can use. Port of
//! Effect-TS/tsgo `internal/completions/*_self_in_classes.go`,
//! `effect_data_classes.go` and `effect_rpc_make_classes.go`.

use crate::effect::keybuilder;
use crate::effect::layergraph::replace_chars;
use crate::effect::ls::completion::{CompletionContext, parse_data_for_extends_class_completion};
use crate::effect::pluginoptions::resolve_effect_plugin_options_for_source_file;
use crate::effect::rules::deterministic_keys::get_package_json_directory;
use crate::effect::typeparser::*;
use crate::ls::prelude::*;

/// A function that makes a class, for the extends clause of another class.
pub struct ClassMaker {
    only: Option<EffectMajorVersion>,
    package: &'static str,
    module: &'static str,
    member: ExportMember,
    /// The module of a class maker that is imported by its name.
    from: Option<&'static Module>,
    /// `#` is the name of the class, and `%` the key of the service.
    label: &'static str,
    snippet: &'static str,
}

impl ClassMaker {
    const fn new(
        module: &'static str,
        from: &'static Module,
        member: &'static str,
        label: &'static str,
        snippet: &'static str,
    ) -> Self {
        ClassMaker {
            only: None,
            package: "effect",
            module,
            member: ExportMember::new(member),
            from: Some(from),
            label,
            snippet,
        }
    }

    const fn only(mut self, version: EffectMajorVersion) -> Self {
        self.only = Some(version);
        self
    }

    const fn of_package(mut self, package: &'static str) -> Self {
        self.package = package;
        self
    }
}

const V3: EffectMajorVersion = EffectMajorVersion::V3;
const V4: EffectMajorVersion = EffectMajorVersion::V4;

const SCHEMA_CLASS: &str = r##"Class<#>("#")({${0}}){}"##;

#[rustfmt::skip]
pub static SCHEMA_DATA_AND_CONTEXT: [ClassMaker; 11] = [
    ClassMaker::new("Schema", &SCHEMA, "Class", "Class<#>", SCHEMA_CLASS),
    ClassMaker::new("Schema", &SCHEMA, "TaggedError", "TaggedError<#>", r##"TaggedError<#>()("#", {${0}}){}"##),
    ClassMaker::new("Schema", &SCHEMA, "TaggedClass", "TaggedClass<#>", r##"TaggedClass<#>()("#", {${0}}){}"##),
    ClassMaker::new("Schema", &SCHEMA, "TaggedRequest", "TaggedRequest<#>", r##"TaggedRequest<#>()("#", {${0}}){}"##).only(V3),
    ClassMaker::new("Schema", &SCHEMA, "Error", "Error<#>", r##"Error<#>("#")({${0}}){}"##).only(V4),
    ClassMaker::new("Model", &MODEL, "Class", "Class<#>", SCHEMA_CLASS).only(V4).of_package("effect/schema"),
    ClassMaker::new("Data", &DATA, "TaggedError", r##"TaggedError("#")"##, r##"TaggedError("#")<{${0}}>{}"##),
    ClassMaker::new("Data", &DATA, "TaggedClass", r##"TaggedClass("#")"##, r##"TaggedClass("#")<{${0}}>{}"##),
    ClassMaker::new("Context", &CONTEXT, "Tag", r##"Tag("#")"##, r##"Tag("%")<#, ${0}>(){}"##).only(V3),
    ClassMaker::new("Context", &CONTEXT, "Service", "Service<#, {}>", r##"Service<#, {${0}}>()("%"){}"##).only(V4),
    ClassMaker::new("Context", &CONTEXT, "Service", "Service<#>({ make })", r##"Service<#>()("%", { make: ${0} }){}"##).only(V4),
];

#[rustfmt::skip]
pub static EFFECT_SQL_AND_RPC: [ClassMaker; 4] = [
    ClassMaker::new("Effect", &EFFECT, "Service", "Service<#>", r##"Service<#>()("%", {${0}}){}"##).only(V3),
    ClassMaker::new("Effect", &EFFECT, "Tag", r##"Tag("#")"##, r##"Tag("%")<#, {${0}}>(){}"##).only(V3),
    ClassMaker::new("Model", &SQL_MODEL, "Class", "Class<#>", SCHEMA_CLASS).only(V3).of_package("@effect/sql"),
    ClassMaker {
        only: Some(V3),
        package: "@effect/rpc",
        module: "Rpc",
        member: ExportMember::new("make"),
        from: None,
        label: r##"make("#")"##,
        snippet: r##"make("#", {${0}}) {}"##,
    },
];

/// Adds the class makers that fit what is before the cursor.
pub fn complete_class(ctx: &mut CompletionContext<'_, '_>, makers: &[ClassMaker]) {
    let Some(data) = parse_data_for_extends_class_completion(ctx.source_file, ctx.position) else {
        return;
    };
    let (object, class) = (data.accessed_object_text(), data.class_name_text());
    let range = ctx.range(data.replacement_start, data.replacement_length);
    for maker in makers {
        if !ctx.tp.is_for_version(maker.only) {
            continue;
        }
        let sf = ctx.source_file;
        let module = find_module_identifier_for_package(sf, maker.package, maker.module);
        let snippet = if module == object {
            [module, ".", maker.snippet].concat()
        } else if maker.from.is_some_and(|from| {
            let object = data.accessed_object;
            ctx.tp.is_api(object, from, &maker.member)
        }) {
            maker.snippet.to_string()
        } else {
            continue;
        };
        let key = if snippet.contains('%') {
            service_key(ctx, &class)
        } else {
            String::new()
        };
        let texts = [('#', &*class), ('%', &*key)];
        let label = replace_chars(maker.label, &texts);
        // An editor compares this with the text that is replaced.
        let filter = [&object, ".", &label].concat();
        let kind = lsproto::CompletionItemKind::VARIABLE;
        ctx.add(
            range,
            kind,
            label,
            replace_chars(&snippet, &texts),
            Some(filter),
        );
    }
}

// Go: completions/context_self_in_classes.go computeServiceTagKey
/// The key that the key patterns give for the service `class`, else its name.
fn service_key(ctx: &mut CompletionContext<'_, '_>, class: &str) -> String {
    let (sf, options) = (ctx.source_file, ctx.program.options());
    let package = ctx.tp.package_name_of(sf);
    let directory = get_package_json_directory(sf);
    let mut key = String::new();
    if !package.is_empty()
        && !directory.is_empty()
        && let Some(effect) = options.effect.as_deref()
    {
        let file = source_file_file_name(sf);
        let resolved = resolve_effect_plugin_options_for_source_file(
            effect,
            file,
            &options.config_file_path,
            use_case_sensitive_file_names(),
        );
        let patterns = resolved.key_patterns();
        key = keybuilder::create_string(file, package, &directory, class, "service", &patterns);
    }
    if key.is_empty() {
        key.push_str(class);
    }
    key
}
