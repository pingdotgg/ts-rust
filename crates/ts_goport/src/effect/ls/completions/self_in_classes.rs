//! The class makers that `class Name extends Module.|` can use. Port of
//! Effect-TS/tsgo `internal/completions/*_self_in_classes.go`,
//! `effect_data_classes.go` and `effect_rpc_make_classes.go`.

use crate::effect::layergraph::replace_chars;
use crate::effect::ls::completion::{CompletionContext, parse_data_for_extends_class_completion};
use crate::effect::pluginoptions::resolve_effect_plugin_options_for_source_file;
use crate::effect::rules::deterministic_keys::key_for;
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
    /// The patterns that the key of the class can have.
    key: &'static str,
    /// `#` is the name of the class, `%` its key and `&` the brand of a schema in v4.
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
            key: "",
            label,
            snippet,
        }
    }

    const fn only(mut self, version: EffectMajorVersion) -> Self {
        self.only = Some(version);
        self
    }

    const fn keyed(mut self, key: &'static str) -> Self {
        self.key = key;
        self
    }

    const fn of_package(mut self, package: &'static str) -> Self {
        self.package = package;
        self
    }
}

const V3: EffectMajorVersion = EffectMajorVersion::V3;
const V4: EffectMajorVersion = EffectMajorVersion::V4;

const MODEL_CLASS: &str = r##"Class<#>("#")({${0}}){}"##;

#[rustfmt::skip]
pub static SCHEMA_DATA_AND_CONTEXT: [ClassMaker; 12] = [
    ClassMaker::new("Schema", &SCHEMA, "Class", "Class<#>", r##"Class<#&>("#")({${0}}){}"##),
    ClassMaker::new("Schema", &SCHEMA, "TaggedError", "TaggedError<#>", r##"TaggedError<#&>()("%", {${0}}){}"##).keyed("error"),
    ClassMaker::new("Schema", &SCHEMA, "TaggedClass", "TaggedClass<#>", r##"TaggedClass<#&>()("%", {${0}}){}"##).keyed("taggedClass"),
    ClassMaker::new("Schema", &SCHEMA, "TaggedRequest", "TaggedRequest<#>", r##"TaggedRequest<#>()("%", {${0}}){}"##).only(V3).keyed("taggedClass"),
    ClassMaker::new("Schema", &SCHEMA, "Error", "Error<#>", r##"Error<#&>("#")({${0}}){}"##).only(V4),
    ClassMaker::new("Schema", &SCHEMA, "Opaque", "Opaque<#>", "Opaque<#&>()(${0}){}").only(V4),
    ClassMaker::new("Model", &MODEL, "Class", "Class<#>", MODEL_CLASS).only(V4).of_package("effect/schema"),
    ClassMaker::new("Data", &DATA, "TaggedError", r##"TaggedError("#")"##, r##"TaggedError("%")<{${0}}>{}"##).keyed("error"),
    ClassMaker::new("Data", &DATA, "TaggedClass", r##"TaggedClass("#")"##, r##"TaggedClass("%")<{${0}}>{}"##).keyed("taggedClass"),
    ClassMaker::new("Context", &CONTEXT, "Tag", r##"Tag("#")"##, r##"Tag("%")<#, ${0}>(){}"##).only(V3).keyed("service"),
    ClassMaker::new("Context", &CONTEXT, "Service", "Service<#, {}>", r##"Service<#, {${0}}>()("%"){}"##).only(V4).keyed("service"),
    ClassMaker::new("Context", &CONTEXT, "Service", "Service<#>({ make })", r##"Service<#>()("%", { make: ${0} }){}"##).only(V4).keyed("service"),
];

#[rustfmt::skip]
pub static EFFECT_SQL_AND_RPC: [ClassMaker; 4] = [
    ClassMaker::new("Effect", &EFFECT, "Service", "Service<#>", r##"Service<#>()("%", {${0}}){}"##).only(V3).keyed("service"),
    ClassMaker::new("Effect", &EFFECT, "Tag", r##"Tag("#")"##, r##"Tag("%")<#, {${0}}>(){}"##).only(V3).keyed("service"),
    ClassMaker::new("Model", &SQL_MODEL, "Class", "Class<#>", MODEL_CLASS).only(V3).of_package("@effect/sql"),
    ClassMaker {
        only: Some(V3),
        package: "@effect/rpc",
        module: "Rpc",
        member: ExportMember::new("make"),
        from: None,
        key: "",
        label: r##"make("#")"##,
        snippet: r##"make("#", {${0}}) {}"##,
    },
];

/// The type argument that makes a schema class of v4 unlike all other classes. The
/// option `brandedSchemaClasses` of 0.76.2, which can leave it out, is not here.
const BRAND: &str = ", { readonly brand: unique symbol }";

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
        let module = find_module_reference_for_package(sf, maker.package, maker.module);
        let snippet = if is_reference(data.accessed_object, module) {
            [module, ".", maker.snippet].concat()
        } else if maker.from.is_some_and(|from| {
            let object = data.accessed_object;
            ctx.tp.is_api(object, from, &maker.member)
        }) {
            maker.snippet.to_string()
        } else {
            continue;
        };
        let key = key_of(ctx, &class, maker.key);
        let is_v4 = ctx.tp.supported_effect_version() == V4;
        let brand = if is_v4 { BRAND } else { "" };
        let texts = [('#', &*class), ('%', &*key), ('&', brand)];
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

// Go: completions/context_self_in_classes.go computeDeterministicKey
/// The key that the patterns for `target` give for `class`, else its name.
fn key_of(ctx: &mut CompletionContext<'_, '_>, class: &str, target: &str) -> String {
    let (sf, options) = (ctx.source_file, ctx.program.options());
    let mut key = String::new();
    if !target.is_empty()
        && let Some(effect) = options.effect.as_deref()
    {
        let resolved = resolve_effect_plugin_options_for_source_file(
            effect,
            source_file_file_name(sf),
            &options.config_file_path,
            use_case_sensitive_file_names(),
        );
        key = key_for(ctx.tp, &resolved, sf, class, target);
    }
    if key.is_empty() {
        key.push_str(class);
    }
    key
}
