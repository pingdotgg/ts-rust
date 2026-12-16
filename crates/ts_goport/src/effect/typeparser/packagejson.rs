//! Port of Effect-TS/tsgo `internal/typeparser/packagejson.go`: the package of
//! a file, its name and the Effect version of the program.

use crate::effect::typeparser::*;
use crate::frontend::packagejson::PackageJson;
use crate::modulespecifiers::host::ProgramHost;
use crate::modulespecifiers::types::ModuleSpecifierGenerationHost;
use crate::prelude::*;
use goport_cell::atom::Atom;
use goport_cell::list::Word;
use std::sync::Arc;

/// Go `DiscoveredPackage`: a package with a file in the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscoveredPackage {
    pub name: &'static str,
    pub version: Option<&'static str>,
    /// It has `effect` in its peer dependencies.
    pub depends_on_effect: bool,
    pub directory: &'static str,
}

/// Go `EffectMajorVersion`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectMajorVersion {
    Unknown,
    V3,
    V4,
}

/// The `package.json` in the closest directory above the file.
// Go: typeparser/packagejson.go PackageJsonForSourceFile
#[must_use]
pub fn package_json_for_source_file(file: Node) -> Option<Arc<PackageJson>> {
    if file.is_nil() {
        return None;
    }
    let directory =
        get_source_file_meta_data(&source_file_info(file).path()).package_json_directory;
    if directory.is_empty() {
        return None;
    }
    let path = crate::frontend::tspath::combine_paths(&directory, &["package.json"]);
    ProgramHost.get_package_json_info(&path)?.contents.clone()
}

impl TypeParser<'_> {
    /// The name of the package of the file, or "".
    pub fn package_name_of(&mut self, file: Node) -> &'static str {
        let name = self.kept(LinkKey::new(Topic::PackageName, file, 0), &mut |_| {
            let package = package_json_for_source_file(file);
            let name = package.as_ref().map(|package| &package.header_fields.name);
            let name = name.filter(|name| name.valid);
            name.map_or(0, |name| Atom::new(&name.value).to_bits())
        });
        Atom::from_bits(name).as_str()
    }

    /// The packages of the program, each version one time, in the order of the
    /// files.
    // Go: typeparser/discover.go DiscoverPackages
    pub fn discover_packages(&mut self) -> Rc<[DiscoveredPackage]> {
        if let Some(packages) = &self.links().packages {
            return packages.clone();
        }
        let mut packages: Vec<DiscoveredPackage> = Vec::new();
        for file in self.program.source_files() {
            let Some(json) = package_json_for_source_file(file.root) else {
                continue;
            };
            let (name, version) = (&json.header_fields.name, &json.header_fields.version);
            let version = version.valid.then_some(version.value.as_str());
            let is_known =
                |known: &DiscoveredPackage| known.name == name.value && known.version == version;
            if !name.valid || packages.iter().any(is_known) {
                continue;
            }
            let peers = &json.dependency_fields.peer_dependencies;
            let meta = get_source_file_meta_data(&source_file_info(file.root).path());
            packages.push(DiscoveredPackage {
                name: self.text(&name.value),
                version: version.map(|version| self.text(version)),
                depends_on_effect: peers.valid && peers.value.contains_key("effect"),
                directory: self.text(&meta.package_json_directory),
            });
        }
        let packages: Rc<[DiscoveredPackage]> = packages.into();
        self.links().packages = Some(packages.clone());
        packages
    }

    // Go: typeparser/discover.go DetectEffectVersion
    /// Unknown when the program has no `effect` or two major versions of it.
    pub fn detect_effect_version(&mut self) -> EffectMajorVersion {
        let version = self.kept(LinkKey::new(Topic::Version, 0, 0), &mut |tp| {
            let packages = tp.discover_packages();
            let effect = packages.iter().filter(|package| package.name == "effect");
            let mut majors = effect.map(|package| {
                let version = package.version.unwrap_or_default();
                match version.as_bytes().first() {
                    Some(b'3') => 3,
                    Some(b'4') => 4,
                    _ => 0,
                }
            });
            let first = majors.next().unwrap_or(0);
            if majors.all(|major| major == first) {
                first
            } else {
                0
            }
        });
        match version {
            3 => EffectMajorVersion::V3,
            4 => EffectMajorVersion::V4,
            _ => EffectMajorVersion::Unknown,
        }
    }

    // Go: typeparser/discover.go SupportedEffectVersion
    pub fn supported_effect_version(&mut self) -> EffectMajorVersion {
        if self.detect_effect_version() == EffectMajorVersion::V4 {
            return EffectMajorVersion::V4;
        }
        EffectMajorVersion::V3
    }

    /// The rule or fix with this `only` is for the Effect version of the
    /// program.
    pub fn is_for_version(&mut self, only: Option<EffectMajorVersion>) -> bool {
        only.is_none_or(|version| self.supported_effect_version() == version)
    }
}
