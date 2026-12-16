//! Port of Go `contentmapper/filematcher.go` (ts#65047): the functions that
//! the emit needs. Lane program has the whole file: at the join, take that one.

use crate::frontend::tspath::{self, ExtensionRewrite};

// Go: contentmapper/filematcher.go:82 RewritesForImport
/// RewritesForImport uses the source-relative spelling of the import, not its resolved target.
/// The checker validates any disagreement with resolution.
pub fn rewrites_for_import<'a>(
    rewrites: &'a [ExtensionRewrite],
    importing_file: &str,
    specifier: &str,
    extension_for_file_name: Option<&dyn Fn(&str) -> String>,
    use_case_sensitive_file_names: bool,
) -> &'a [ExtensionRewrite] {
    if let Some(extension_for_file_name) = extension_for_file_name
        && !importing_file.is_empty()
        && !rewrites.is_empty()
        && tspath::path_is_relative(specifier)
    {
        let directory = tspath::get_directory_path(importing_file);
        let path = tspath::resolve_path(&directory, &[specifier]);
        let extension = extension_for_file_name(&path);
        return filter_extension_rewrites(rewrites, &extension, use_case_sensitive_file_names);
    }
    rewrites
}

// Go: contentmapper/filematcher.go:92 FilterExtensionRewrites
/// FilterExtensionRewrites selects the rewrite for the winning mapper's extension, rather than a
/// longer extension registered by a mapper that does not claim this file.
pub fn filter_extension_rewrites<'a>(
    rewrites: &'a [ExtensionRewrite],
    extension: &str,
    use_case_sensitive_file_names: bool,
) -> &'a [ExtensionRewrite] {
    let canonical =
        |text: &str| tspath::get_canonical_file_name(text, use_case_sensitive_file_names);
    let place = rewrites.iter().position(|rewrite| {
        !extension.is_empty() && canonical(&rewrite.source) == canonical(extension)
    });
    place.map_or(&[], |place| &rewrites[place..=place])
}
