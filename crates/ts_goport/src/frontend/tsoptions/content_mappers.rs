//! Go: tsoptions/contentmappers.go (tsgo#4712).

use super::parsed_command_line::get_content_mapper_output_extension;
use super::parsing_helpers::parse_content_mapper;
use super::tsconfig_p2::{
    get_content_mapper_extension_syntax, get_content_mapper_syntax, get_content_mappers_key_syntax,
    get_substituted_path_with_config_dir_template, spec_to_diagnostic,
};
use crate::contentmapper::{
    Definition, Manifest, Mapper, has_reserved_source_extension, is_valid_extension,
};
use crate::frontend::prelude::*;
use crate::frontend::stringutil_ls::equate_string_case_insensitive;
use goport_cell::sorted_map::SortedMap;

// Go: tsoptions/contentmappers.go:35 resolveContentMapperManifest (ts#64581, ts#64837, ts#65105)
// resolveContentMapperManifest locates packageName as a directory path relative to containingFile or in
// node_modules (walking up via node module resolution) and reads its package.json to produce the mapper's manifest
// and package directory. It never executes the package. On failure it returns a diagnostic describing why
// the mapper could not be resolved; on success the diagnostic is nil.
// PORT: Go nil `*ast.Diagnostic` is `None`.
pub fn resolve_content_mapper_manifest(
    host: &dyn ParseConfigHost,
    containing_file: &str,
    package_name: &str,
) -> (Manifest, String, Option<Diagnostic>) {
    let resolver_host: Rc<dyn ResolutionHost> = Rc::new(ResolverHost {
        fs: host.fs(),
        current_directory: get_directory_path(containing_file),
    });
    let resolver = new_resolver(ResolverOptions {
        host: Some(resolver_host),
        compiler_options: Some(Arc::new(CompilerOptions {
            module_resolution: ModuleResolutionKind::BUNDLER,
            ..Default::default()
        })),
        ..Default::default()
    });
    let mut package_directory = String::new();
    let manifest = match resolver.resolve_package_directory(
        package_name,
        containing_file,
        RESOLUTION_MODE_NONE,
        None,
    ) {
        Some(resolved) if !resolved.resolved_file_name.is_empty() => {
            let logical_package_directory = if resolved.original_path.is_empty() {
                &resolved.resolved_file_name
            } else {
                &resolved.original_path
            };
            if host.is_content_mapper_package_allowed(logical_package_directory) {
                package_directory = resolved.resolved_file_name;
                read_content_mapper_manifest(host, &package_directory, package_name)
            } else {
                Err((
                    diag::The_content_mapper_package_0_is_outside_the_open_workspace_and_will_not_be_loaded,
                    args![package_name],
                ))
            }
        }
        _ => Err((
            diag::The_content_mapper_package_0_could_not_be_resolved,
            args![package_name],
        )),
    };
    match manifest {
        Ok(manifest) => (manifest, package_directory, None),
        Err((message, args)) => (
            Manifest::default(),
            package_directory,
            Some(new_compiler_diagnostic(message, args)),
        ),
    }
}

/// The part of `resolve_content_mapper_manifest` that reads the package.json
/// in `package_directory`. The error is the message and the arguments of its
/// diagnostic.
fn read_content_mapper_manifest(
    host: &dyn ParseConfigHost,
    package_directory: &str,
    package_name: &str,
) -> Result<Manifest, (&'static Message, Vec<String>)> {
    let error = |message| Err((message, args![package_name]));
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
    let (extensions, extensions_valid) = cm.extensions.get_value();
    if cm.extensions.is_present() && !extensions_valid {
        return Err((
            diag::Compiler_option_0_requires_a_value_of_type_1,
            args!["typescript.contentMapper.extensions", "string[]"],
        ));
    }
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
        default_extensions: extensions_valid.then_some(extensions),
    })
}

// Go: tsoptions/tsconfigparsing.go:1176 parseJsonConfigFileContentWorker (tsgo#4712, ts#64581, ts#65047)
/// The content mappers of a config: the part of the Go function for the list
/// `contentMappers` (`values`). `containing_file` is the config that declares
/// them, and `base_path` is the directory of the config that is parsed.
/// `source_file` is nil for a config from JSON, and its errors then have no
/// location.
pub(super) fn parse_content_mappers(
    values: &[CompilerOptionsValue],
    host: &dyn ParseConfigHost,
    containing_file: &str,
    base_path: &str,
    options: Option<&CompilerOptions>,
    source_file: Node,
    errors: &mut Vec<Diagnostic>,
) -> Vec<Mapper> {
    // Go: tsoptions/tsconfigparsing.go:1863 setContentMapperDiagnosticLocation, on a new compiler diagnostic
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
    let raw_has = |index: i32, name: &str| matches!(&values[index as usize], CompilerOptionsValue::Map(raw) if raw.contains_key(name));
    let run_external_code = options.is_some_and(|options| options.run_external_code.is_true());

    // Each mapper with its index in the list.
    let mut mappers: Vec<(i32, Mapper)> = Vec::new();
    for (index, value) in (0..).zip(values) {
        let mut mapper = match parse_content_mapper(value) {
            Ok(Some(mapper)) => mapper,
            Ok(None) => continue,
            Err(wrong_types) => {
                for (option, type_name) in wrong_types {
                    report(
                        get_content_mapper_syntax(source_file, index, ""),
                        diag::Compiler_option_0_requires_a_value_of_type_1,
                        args![option, type_name],
                    );
                }
                continue;
            }
        };
        // Read the package.json now so the name, version, and run command of the mapper are available to
        // everything downstream (diagnostics, build-info staleness) without executing anything.
        if run_external_code {
            let (manifest, package_directory, diagnostic) =
                resolve_content_mapper_manifest(host, containing_file, &mapper.definition.package);
            mapper.package_directory = package_directory;
            if let Some(diagnostic) = diagnostic {
                report(
                    get_content_mapper_syntax(source_file, index, "package"),
                    diagnostic.message,
                    diagnostic.message_args,
                );
            } else {
                mapper.manifest = manifest;
                if !raw_has(index, "extensions") {
                    let Some(extensions) = mapper.manifest.default_extensions.clone() else {
                        report(
                            get_content_mapper_syntax(source_file, index, "package"),
                            diag::Content_mapper_0_must_specify_extensions_in_tsconfig_or_its_package_manifest,
                            args![&mapper.definition.package],
                        );
                        continue;
                    };
                    mapper.definition.extensions = extensions;
                }
                // ts#64581: a null `outputExtensions` counts as present.
                if !raw_has(index, "outputExtensions") {
                    mapper.definition.output_extensions =
                        mapper.manifest.default_output_extensions.clone();
                }
            }
        }
        for spec in mapper.definition.include.iter_mut().flatten() {
            if let Some(message) = spec_to_diagnostic(spec, true, base_path) {
                report(
                    get_content_mapper_syntax(source_file, index, "include"),
                    message,
                    args![&*spec],
                );
            }
            if starts_with_config_dir_template(spec) {
                *spec = get_substituted_path_with_config_dir_template(spec, base_path);
            }
        }
        mappers.push((index, mapper));
    }

    let ignore_case = !host.fs().use_case_sensitive_file_names();
    let canonical = |extension: &str| get_canonical_file_name(extension, !ignore_case);
    // The extensions of the mappers that take every file.
    let mut seen_extensions: FxHashSet<String> = FxHashSet::default();
    for (index, Mapper { definition, .. }) in &mut mappers {
        let takes_every_file = definition.include.is_none();
        let mut seen_mapper_extensions: FxHashSet<String> = FxHashSet::default();
        definition.extensions.retain(|ext| {
            let message = if !ext.starts_with('.') {
                diag::Content_mapper_file_extension_0_must_begin_with_a
            } else if ext.contains(['/', '\\']) {
                diag::Content_mapper_extension_0_must_not_contain_path_separators
            } else if has_reserved_source_extension(ext) {
                diag::Content_mapper_file_extension_0_cannot_be_registered_because_it_ends_in_a_built_in_extension
            } else if !seen_mapper_extensions.insert(canonical(ext))
                || takes_every_file && !seen_extensions.insert(canonical(ext))
            {
                diag::Content_mapper_file_extension_0_is_registered_by_more_than_one_content_mapper
            } else {
                return true;
            };
            let ext_node = if raw_has(*index, "extensions") {
                get_content_mapper_extension_syntax(source_file, *index, ext)
            } else {
                get_content_mapper_syntax(source_file, *index, "package")
            };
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
            if raw_has(*index, "outputExtensions")
                && !definition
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
    if !run_external_code {
        report(
            get_content_mappers_key_syntax(source_file),
            diag::Content_mappers_require_the_runExternalCode_command_line_flag_to_be_enabled,
            args![],
        );
        // Without the flag the mappers are not trusted to run, so drop them entirely: their extensions are
        // not registered and their files are not intercepted (they are treated as unknown foreign files).
        return Vec::new();
    }
    // A mapper with no name: manifest resolution failed.
    mappers.retain(|(_, mapper)| !mapper.manifest.name.is_empty());

    // Go `extensionOutputs`: each extension with its output and whether `outputExtensions` has it.
    let rewrites =
        options.is_some_and(|options| options.rewrite_relative_import_extensions.is_true());
    let mut extension_outputs: Vec<ExtensionOutput> = Vec::new();
    for (index, mapper) in &mappers {
        for source_extension in &mapper.definition.extensions {
            let output_extension = get_content_mapper_output_extension(
                mapper.definition.output_extensions.as_ref(),
                source_extension,
                ignore_case,
            );
            let output = output_extension.unwrap_or(source_extension);
            let identity = source_extension == output
                || ignore_case && equate_string_case_insensitive(source_extension, output);
            if !identity && !rewrites {
                report(
                    get_content_mapper_syntax(source_file, *index, ""),
                    diag::Content_mapper_output_extension_mapping_from_0_to_1_requires_rewriteRelativeImportExtensions_to_be_enabled,
                    args![source_extension, output],
                );
            }
            extension_outputs.push(ExtensionOutput {
                extension: canonical(source_extension),
                output: canonical(output),
                mapped: output_extension.is_some(),
                index: *index,
                definition: &mapper.definition,
            });
        }
    }
    for (place, extension) in extension_outputs.iter().enumerate() {
        for other in &extension_outputs[place + 1..] {
            if extension.index != other.index && outputs_conflict(extension, other) {
                errors.push(output_conflict_diagnostic(
                    extension,
                    other.index,
                    raw_has(extension.index, "outputExtensions"),
                    source_file,
                ));
            }
        }
    }
    mappers.into_iter().map(|(_, mapper)| mapper).collect()
}

/// An extension of a mapper with the extension of its output, both in canonical case.
struct ExtensionOutput<'a> {
    extension: String,
    output: String,
    /// `outputExtensions` has the extension.
    mapped: bool,
    /// The place of the mapper in the config.
    index: i32,
    definition: &'a Definition,
}

/// Whether two mappers can take the same file name and then write different output file names.
fn outputs_conflict(first: &ExtensionOutput<'_>, second: &ExtensionOutput<'_>) -> bool {
    let (longer, shorter) = if first.extension.len() < second.extension.len() {
        (second, first)
    } else {
        (first, second)
    };
    let Some(rest) = longer.extension.strip_suffix(shorter.extension.as_str()) else {
        return false;
    };
    if longer.definition.include.is_none() && shorter.definition.include.is_none() {
        return false;
    }
    // A runtime rewrite cannot select an include filter. Compare resulting names:
    // .part.vue -> .js and .vue -> .js remove different amounts of the source name.
    longer.output.strip_prefix(rest) != Some(shorter.output.as_str())
}

/// The error at the mapper `other` for an extension that `extension` has with another output.
fn output_conflict_diagnostic(
    extension: &ExtensionOutput<'_>,
    other: i32,
    raw_has_output_extensions: bool,
    source_file: Node,
) -> Diagnostic {
    let (message, related_message) = if !extension.mapped {
        (
            diag::Content_mapper_0_is_also_registered_for_the_extension_1_but_has_no_outputExtensions_mapping_Each_registration_for_this_extension_must_produce_the_same_output_file_name,
            diag::The_conflicting_mapper_registration_is_declared_here,
        )
    } else {
        (
            diag::Content_mapper_0_is_also_registered_for_the_extension_1_but_has_a_conflicting_outputExtensions_mapping_Each_registration_for_this_extension_must_produce_the_same_output_file_name,
            if raw_has_output_extensions {
                diag::The_conflicting_mapper_registration_is_declared_here
            } else {
                diag::The_conflicting_mapper_registration_is_declared_here_Its_outputExtensions_setting_is_inherited_from_the_mapper_s_package_json
            },
        )
    };
    let at_mapper = |index, message, args| {
        create_diagnostic_for_node_in_source_file_or_compiler_diagnostic(
            source_file,
            get_content_mapper_syntax(source_file, index, ""),
            message,
            args,
        )
    };
    let mut diagnostic = at_mapper(
        other,
        message,
        args![&extension.definition.package, &extension.extension],
    );
    diagnostic
        .related_information
        .push(at_mapper(extension.index, related_message, args![]));
    diagnostic
}
