//! Go: tsoptions/contentmappers.go (tsgo#4712).

use super::parsed_command_line::get_content_mapper_output_extension;
use super::parsing_helpers::parse_content_mapper;
use super::tsconfig_p2::{
    get_content_mapper_extension_syntax, get_content_mapper_syntax, get_content_mappers_key_syntax,
};
use crate::contentmapper::{Manifest, Mapper, has_reserved_source_extension, is_valid_extension};
use crate::frontend::prelude::*;
use crate::frontend::stringutil_ls::equate_string_case_insensitive;
use goport_cell::sorted_map::SortedMap;

// Go: tsoptions/contentmappers.go:35 resolveContentMapperManifest (ts#64581)
// resolveContentMapperManifest locates packageName in node_modules (walking up from the directory of
// containingFile via node module resolution) and reads its package.json to produce the mapper's manifest
// and package directory. It never executes the package. On failure it returns a diagnostic describing why
// the mapper could not be resolved; on success the diagnostic is nil.
// PORT: Go nil `*ast.Diagnostic` is `None`. Go passes the `ParseConfigHost`
// as the resolution host; `ResolverHost` keeps its `FS()` and
// `GetCurrentDirectory()` values, as for `extends`.
pub fn resolve_content_mapper_manifest(
    host: &dyn ParseConfigHost,
    containing_file: &str,
    package_name: &str,
) -> (Manifest, String, Option<Diagnostic>) {
    let resolver_host: Rc<dyn ResolutionHost> = Rc::new(ResolverHost {
        fs: host.fs(),
        current_directory: host.get_current_directory(),
    });
    let resolver = new_resolver(ResolverOptions {
        host: Some(resolver_host),
        compiler_options: Some(Arc::new(CompilerOptions {
            module_resolution: ModuleResolutionKind::BUNDLER,
            ..Default::default()
        })),
        ..Default::default()
    });
    let package_directory = resolver
        .resolve_package_directory(package_name, containing_file, RESOLUTION_MODE_NONE, None)
        .map_or_else(String::new, |resolved| resolved.resolved_file_name);
    match read_content_mapper_manifest(host, &package_directory, package_name) {
        Ok(manifest) => (manifest, package_directory, None),
        Err((message, args)) => (
            Manifest::default(),
            package_directory,
            Some(new_compiler_diagnostic(message, args)),
        ),
    }
}

/// The part of `resolve_content_mapper_manifest` that reads the package.json
/// in `package_directory`, which is empty when the package was not found. The
/// error is the message and the arguments of its diagnostic.
fn read_content_mapper_manifest(
    host: &dyn ParseConfigHost,
    package_directory: &str,
    package_name: &str,
) -> Result<Manifest, (&'static Message, Vec<String>)> {
    let error = |message| Err((message, args![package_name]));
    if package_directory.is_empty() {
        return error(diag::The_content_mapper_package_0_could_not_be_resolved);
    }
    let package_json_path = combine_paths(package_directory, &["package.json"]);
    let (contents, ok) = host.fs().read_file(&package_json_path);
    if !ok {
        return error(diag::The_content_mapper_package_0_could_not_be_resolved);
    }
    // PORT: `contents` is the port form of the Go text; Go parses its bytes.
    let Ok(fields) = crate::frontend::packagejson::parse(&go_string_bytes(&contents)) else {
        return error(diag::The_package_json_of_the_content_mapper_package_0_could_not_be_parsed);
    };
    let (name, _) = fields.header_fields.name.get_value();
    if name.is_empty() {
        return error(
            diag::The_package_json_of_the_content_mapper_package_0_does_not_specify_a_name,
        );
    }
    let (version, _) = fields.header_fields.version.get_value();

    // A content mapper package must declare how to run it: a "typescript.contentMapper" object with a non-empty
    // "exec" array of strings.
    let (cm, ok) = fields.content_mapper.get_value();
    if !ok {
        return error(
            diag::The_package_json_of_the_content_mapper_package_0_does_not_declare_a_typescript_contentMapper_object,
        );
    }
    let (exec, ok) = cm.exec.get_value();
    if !ok || exec.is_empty() {
        return error(
            diag::The_typescript_contentMapper_exec_of_the_content_mapper_package_0_must_be_a_non_empty_array_of_strings,
        );
    }
    let (compiler_options, _) = cm.compiler_options.get_value();
    let (dynamic_config, _) = cm.dynamic_config.get_value();
    let (output_extensions, valid) = cm.output_extensions.get_value();
    if cm.output_extensions.is_present() && !valid {
        return error(
            diag::The_typescript_contentMapper_outputExtensions_of_the_content_mapper_package_0_must_be_an_object_with_string_values,
        );
    }
    // PORT: Go reads the keys in sorted order (`slices.Sorted(maps.Keys(...))`),
    // which is the `SortedMap` order. A valid value is a non-nil Go map.
    let output_extensions: Option<SortedMap<String, String>> =
        valid.then(|| output_extensions.into_iter().collect());
    for (source, output) in output_extensions.iter().flatten() {
        for extension in [source, output] {
            if extension.contains(['/', '\\']) {
                return Err((
                    diag::Content_mapper_extension_0_must_not_contain_path_separators,
                    args![extension],
                ));
            }
        }
        if !is_valid_extension(source) || !is_valid_extension(output) {
            return Err((
                diag::The_typescript_contentMapper_outputExtensions_of_the_content_mapper_package_0_contains_an_invalid_mapping_from_1_to_2_Extensions_must_be_non_empty_and_begin_with_a,
                args![package_name, source, output],
            ));
        }
    }
    Ok(Manifest {
        name,
        version,
        exec,
        compiler_options,
        dynamic_config,
        default_output_extensions: output_extensions,
        default_extensions: None,
    })
}

// Go: tsoptions/tsconfigparsing.go:1135 parseJsonConfigFileContentWorker (tsgo#4712, ts#64581)
/// The content mappers of a config: the part of the Go function for the list
/// `contentMappers` (`values`). `source_file` is nil for a config from JSON,
/// and its errors then have no location.
pub(super) fn parse_content_mappers(
    values: &[CompilerOptionsValue],
    host: &dyn ParseConfigHost,
    containing_file: &str,
    options: Option<&CompilerOptions>,
    source_file: Node,
    errors: &mut Vec<Diagnostic>,
) -> Vec<Mapper> {
    // Go: tsoptions/tsconfigparsing.go:1735 setContentMapperDiagnosticLocation, on a new compiler diagnostic
    let mut report = |node: Node, message: &'static Message, args: Vec<String>| {
        errors.push(
            create_diagnostic_for_node_in_source_file_or_compiler_diagnostic(
                source_file,
                node,
                message,
                args,
            ),
        );
    };

    // Each mapper with its index in the list.
    let mut mappers: Vec<(i32, Mapper)> = Vec::new();
    for (index, value) in (0..).zip(values) {
        match parse_content_mapper(value) {
            Ok(Some(mapper)) => mappers.push((index, mapper)),
            Ok(None) => {}
            Err(wrong_types) => {
                for (option, type_name) in wrong_types {
                    report(
                        get_content_mapper_syntax(source_file, index, ""),
                        diag::Compiler_option_0_requires_a_value_of_type_1,
                        args![option, type_name],
                    );
                }
            }
        }
    }

    let ignore_case = !host.fs().use_case_sensitive_file_names();
    let canonical = |extension: &str| get_canonical_file_name(extension, !ignore_case);
    let mut seen_extensions: FxHashSet<String> = FxHashSet::default();
    for (index, Mapper { definition, .. }) in &mut mappers {
        definition.extensions.retain(|ext| {
            let message = if !ext.starts_with('.') {
                diag::Content_mapper_file_extension_0_must_begin_with_a
            } else if ext.contains(['/', '\\']) {
                diag::Content_mapper_extension_0_must_not_contain_path_separators
            } else if has_reserved_source_extension(ext) {
                diag::Content_mapper_file_extension_0_cannot_be_registered_because_it_ends_in_a_built_in_extension
            } else if !seen_extensions.insert(canonical(ext)) {
                diag::Content_mapper_file_extension_0_is_registered_by_more_than_one_content_mapper
            } else {
                return true;
            };
            let ext_node = get_content_mapper_extension_syntax(source_file, *index, ext);
            report(ext_node, message, args![ext]);
            false
        });
        // PORT: the `SortedMap` iterates in Go's `slices.Sorted(maps.Keys(...))` order.
        for (source_extension, output_extension) in definition.output_extensions.iter().flatten() {
            let node = get_content_mapper_syntax(source_file, *index, "outputExtensions");
            for extension in [source_extension, output_extension] {
                if extension.contains(['/', '\\']) {
                    report(
                        node,
                        diag::Content_mapper_extension_0_must_not_contain_path_separators,
                        args![extension],
                    );
                } else if !is_valid_extension(extension) {
                    report(
                        node,
                        diag::Content_mapper_output_extension_0_must_be_non_empty_and_begin_with_a,
                        args![extension],
                    );
                }
            }
            let source_extension_key = canonical(source_extension);
            if !definition
                .extensions
                .iter()
                .any(|extension| canonical(extension) == source_extension_key)
            {
                report(
                    node,
                    diag::Content_mapper_output_extension_mapping_source_0_is_not_registered_by_this_content_mapper,
                    args![source_extension],
                );
            }
        }
    }
    if mappers.is_empty() {
        return Vec::new();
    }
    if !options.is_some_and(|options| options.run_external_code.is_true()) {
        report(
            get_content_mappers_key_syntax(source_file),
            diag::Content_mappers_require_the_runExternalCode_command_line_flag_to_be_enabled,
            args![],
        );
        // Without the flag the mappers are not trusted to run, so drop them entirely: their extensions are
        // not registered and their files are not intercepted (they are treated as unknown foreign files).
        return Vec::new();
    }

    // Resolve each mapper's package.json now so its name, version, and run command are available to
    // everything downstream (diagnostics, build-info staleness) without executing anything.
    let rewrites =
        options.is_some_and(|options| options.rewrite_relative_import_extensions.is_true());
    let mut resolved: Vec<Mapper> = Vec::with_capacity(mappers.len());
    for (index, mut mapper) in mappers {
        let (manifest, package_directory, diagnostic) =
            resolve_content_mapper_manifest(host, containing_file, &mapper.definition.package);
        if let Some(diagnostic) = diagnostic {
            report(
                get_content_mapper_syntax(source_file, index, "package"),
                diagnostic.message,
                diagnostic.message_args,
            );
            continue;
        }
        mapper.package_directory = package_directory;
        mapper.manifest = manifest;
        // ts#64581: a mapper without its own `outputExtensions` member
        // (a null one counts as present) takes the manifest default.
        let raw_has_output_extensions = matches!(
            &values[index as usize],
            CompilerOptionsValue::Map(raw) if raw.contains_key("outputExtensions")
        );
        if !raw_has_output_extensions {
            mapper.definition.output_extensions = mapper.manifest.default_output_extensions.clone();
        }
        for source_extension in &mapper.definition.extensions {
            let Some(output_extension) = get_content_mapper_output_extension(
                mapper.definition.output_extensions.as_ref(),
                source_extension,
                ignore_case,
            ) else {
                continue;
            };
            let identity = source_extension == output_extension
                || ignore_case
                    && equate_string_case_insensitive(source_extension, output_extension);
            if !identity && !rewrites {
                report(
                    get_content_mapper_syntax(source_file, index, ""),
                    diag::Content_mapper_output_extension_mapping_from_0_to_1_requires_rewriteRelativeImportExtensions_to_be_enabled,
                    args![source_extension, output_extension],
                );
            }
        }
        resolved.push(mapper);
    }
    resolved
}
