//! Port of Go `contentmapper/filematcher.go` (ts#65047, ts#65737).

use crate::contentmapper::prelude::*;
use crate::frontend::tspath::{self, ExtensionRewrite};
use crate::frontend::vfs::vfsmatch::{SpecMatcher, Usage, new_spec_matcher};

// Go: contentmapper/filematcher.go:9 FileMatcher
/// FileMatcher is the static, host-independent file association data for a project.
// PORT: Go keeps the `*Mapper`s. An `Rc<Mapper>` stays on its thread, so this has a copy of the
// extensions of each mapper, and gives a mapper by its place in the list. A nil `*FileMatcher`
// answers as one with no mappers.
#[derive(Clone, Debug, Default)]
pub struct FileMatcher {
    mappers: Vec<MapperFiles>,
    use_case_sensitive_file_names: bool,
}

#[derive(Clone, Debug)]
struct MapperFiles {
    extensions: Vec<String>,
    has_include: bool,
    /// `None`: an empty include matches nothing.
    include: Option<SpecMatcher>,
}

impl FileMatcher {
    // Go: contentmapper/filematcher.go:15 NewFileMatcher
    pub fn new<'a>(
        mappers: impl Iterator<Item = &'a Mapper>,
        base_directory: &str,
        use_case_sensitive_file_names: bool,
    ) -> Self {
        let mappers = mappers.map(|Mapper { definition, .. }| MapperFiles {
            extensions: definition.extensions.clone(),
            has_include: definition.include.is_some(),
            include: new_spec_matcher(
                definition.include.as_deref().unwrap_or_default(),
                base_directory,
                Usage::ContentMapperInclude,
                use_case_sensitive_file_names,
            ),
        });
        Self {
            mappers: mappers.collect(),
            use_case_sensitive_file_names,
        }
    }

    /// The extensions of the mappers, each one once: Go
    /// `(*ParsedCommandLine).ContentMapperExtensions`, tsoptions/parsedcommandline.go:385.
    pub fn extensions(&self) -> Vec<String> {
        let mut extensions: Vec<String> = Vec::new();
        for extension in self.mappers.iter().flat_map(|mapper| &mapper.extensions) {
            if !extensions.contains(extension) {
                extensions.push(extension.clone());
            }
        }
        extensions
    }

    /// Whether a mapper has an `include` list: its extensions alone do not say which files it takes.
    pub fn has_includes(&self) -> bool {
        self.mappers.iter().any(|mapper| mapper.has_include)
    }

    // Go: contentmapper/filematcher.go:28 (*FileMatcher).ExtensionForFileName
    /// The extension that the mapper of the file has for it, as the file name spells it.
    pub fn extension_for_file_name(&self, file_name: &str) -> String {
        self.find(file_name)
            .map_or_else(String::new, |(_, extension)| extension)
    }

    fn longest_extension(&self, mapper: &MapperFiles, file_name: &str) -> String {
        tspath::get_longest_extension_from_path(
            file_name,
            &mapper.extensions,
            !self.use_case_sensitive_file_names,
        )
    }

    // Go: contentmapper/filematcher.go:33 (*FileMatcher).match
    /// The place of the mapper that takes the file, and the extension that it has for it.
    pub fn find(&self, file_name: &str) -> Option<(usize, String)> {
        let mut fallback: Option<(usize, String)> = None;
        for (index, mapper) in self.mappers.iter().enumerate() {
            let extension = self.longest_extension(mapper, file_name);
            if extension.is_empty() {
                continue;
            }
            if mapper.has_include {
                if let Some(matcher) = &mapper.include
                    && matcher.match_string(file_name)
                {
                    return Some((index, extension));
                }
                continue;
            }
            let longest = fallback.as_ref().map_or(0, |(_, longest)| longest.len());
            if extension.len() > longest {
                fallback = Some((index, extension));
            }
        }
        fallback
    }

    // Go: contentmapper/filematcher.go:64 (*FileMatcher).HasRegisteredExtension
    /// HasRegisteredExtension reports whether any mapper registers the file's extension.
    pub fn has_registered_extension(&self, file_name: &str) -> bool {
        self.mappers
            .iter()
            .any(|mapper| !self.longest_extension(mapper, file_name).is_empty())
    }

    // Go: contentmapper/filematcher.go:76 (*FileMatcher).IsUnclaimed
    /// IsUnclaimed reports whether a registered extension matches but no mapper claims the file.
    pub fn is_unclaimed(&self, file_name: &str) -> bool {
        // A mapper with no `include` claims each file of its extensions.
        self.has_includes()
            && self.has_registered_extension(file_name)
            && self.find(file_name).is_none()
    }
}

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
