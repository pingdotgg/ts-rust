//! Port of the parts of Effect-TS/tsgo `internal/importstyle` that the rules on
//! imports ask for, and of `internal/autoimportstyle` that they share with it.

use crate::frontend::tspath;

const EXTENSIONS: [&str; 9] = [
    ".d.ts", ".d.mts", ".d.cts", ".ts", ".mts", ".cts", ".js", ".mjs", ".cjs",
];

fn without_extension(name: &str) -> &str {
    EXTENSIONS
        .iter()
        .find_map(|extension| name.strip_suffix(extension))
        .unwrap_or(name)
}

// Go: internal/autoimportstyle/stylepolicy.go:291 packageNameFromSpecifier
// Go: importstyle/importstyle.go PackageName
// packageNameFromSpecifier extracts the npm package name from a bare module specifier.
// For scoped packages like "@scope/pkg/sub", returns "@scope/pkg".
// For non-scoped packages like "pkg/sub", returns "pkg".
// For relative paths, returns "".
#[must_use]
pub fn package_name_from_specifier(specifier: &str) -> &str {
    if specifier.is_empty() || specifier.starts_with('.') || specifier.starts_with('/') {
        return "";
    }
    if specifier.starts_with('@') {
        // Scoped package: @scope/name or @scope/name/sub
        let Some(slash_idx) = specifier.find('/') else {
            return specifier;
        };
        let Some(second_slash) = specifier[slash_idx + 1..].find('/') else {
            return specifier;
        };
        return &specifier[..slash_idx + 1 + second_slash];
    }
    // Non-scoped: name or name/sub
    match specifier.split_once('/') {
        Some((name, _)) => name,
        None => specifier,
    }
}

// Go: internal/autoimportstyle/stylepolicy.go:317 inferNamespaceName
// Go: importstyle/importstyle.go NamespaceName
// inferNamespaceName derives a namespace name from the last segment of a module specifier path.
// For example, "effect/Effect" → "Effect", "effect" → "effect", "@scope/pkg/Foo" → "Foo".
#[must_use]
pub fn infer_namespace_name(module_specifier: &str) -> &str {
    match module_specifier.rfind('/') {
        Some(last_slash) => &module_specifier[last_slash + 1..],
        None => module_specifier,
    }
}

/// The module `specifier` is in one of the packages, in any case.
// Go: importstyle/importstyle.go Policy.Style
#[must_use]
pub fn is_of_package(specifier: &str, packages: &[&str]) -> bool {
    let package = package_name_from_specifier(specifier).as_bytes();
    !package.is_empty()
        && packages
            .iter()
            .any(|name| crate::gostd::strings::equal_fold(name.as_bytes(), package))
}

/// The public name of the file `relative` that the index file of the module
/// `barrel` exports: `effect/Effect` for `./Effect.ts` in `effect`. Empty when the
/// file is not next to the index file, as only such files have a public name.
// Go: importstyle/importstyle.go ReexportSpecifier
#[must_use]
pub fn reexport_specifier(barrel: &str, relative: &str) -> String {
    let name = relative.strip_prefix("./").map_or("", without_extension);
    if barrel.is_empty() || name.is_empty() || name == "index" || name.contains(['/', '.']) {
        return String::new();
    }
    format!("{barrel}/{name}")
}

/// The file is the index file of a directory.
// Go: importstyle/barrel.go IsBarrelFile
#[must_use]
pub fn is_barrel_file(file_name: &str) -> bool {
    without_extension(&tspath::get_base_file_name(file_name)) == "index"
}

// Go: internal/importstyle/importstyle_test.go, barrel_test.go
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_match_without_case() {
        let packages = ["effect", "@Scope/pkg"];
        for (specifier, expected) in [
            ("effect", true),
            ("Effect/Option", true),
            ("@scope/PKG/deep/er", true),
            ("effects", false),
            ("./effect", false),
            ("/effect", false),
            ("", false),
        ] {
            assert_eq!(is_of_package(specifier, &packages), expected, "{specifier}");
        }
    }

    #[test]
    fn reexports_next_to_the_index_file_are_public() {
        for (barrel, relative, expected) in [
            ("effect", "./Effect.ts", "effect/Effect"),
            ("effect", "./Effect.d.ts", "effect/Effect"),
            ("effect/http", "./HttpApi.js", "effect/http/HttpApi"),
            ("effect", "./Effect", "effect/Effect"),
            ("effect", "../Effect.ts", ""),
            ("effect", "./internal/core.ts", ""),
            ("effect", "./index.ts", ""),
            ("effect", "./a.b.ts", ""),
            ("effect", "effect/Effect", ""),
            ("", "./Effect.ts", ""),
        ] {
            assert_eq!(reexport_specifier(barrel, relative), expected, "{relative}");
        }
    }

    #[test]
    fn index_files_are_barrels() {
        assert!(is_barrel_file("/node_modules/effect/dist/index.d.ts"));
        assert!(is_barrel_file("/src/index.mjs"));
        assert!(!is_barrel_file("/src/Effect.d.ts"));
        assert!(!is_barrel_file("/src/index.test.ts"));
    }
}
