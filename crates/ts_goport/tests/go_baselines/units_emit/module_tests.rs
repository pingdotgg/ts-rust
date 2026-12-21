//! Ports of internal/module/resolver_test.go,
//! internal/module/staticresolver_test.go (ts#64299) and
//! internal/modulespecifiers/specifiers_test.go.
//!
//! Not ported (blocked, see bugs/S3.md): TestContainsIgnoredPath and
//! TestTryGetModuleNameFromExportsOrImports (`contains_ignored_path` and
//! `try_get_module_name_from_exports_or_imports` are private in
//! `modulespecifiers/specifiers.rs`).

use super::Subtests;
use crate::support::vfstest;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use ts_goport::contentmapper::{FileMatcher, Mapper};
use ts_goport::frontend::module::{
    DefaultResolver, ResolutionHost, Resolver, ResolverOptions, StaticResolutionEntry,
    new_resolver, new_static_resolutions, new_static_resolver,
    node_module_package_root_for_directory, node_module_package_root_for_file,
    normalize_path_for_cjs_resolution,
};
use ts_goport::frontend::packagejson::InfoCacheEntry;
use ts_goport::frontend::tspath::{self, ExtensionRewrite, Path};
use ts_goport::frontend::vfs::{Fs, Replacements, wrapvfs_wrap};
use ts_goport::modulespecifiers::deps::OutputPathsHost;
use ts_goport::modulespecifiers::symlinks::{KnownDirectoryLink, KnownSymlinks};
use ts_goport::modulespecifiers::{
    ModuleSpecifierGenerationHost, contains_node_modules, get_each_file_name_of_module,
    try_get_real_file_name_for_non_js_declaration_file_name,
};
use ts_goport::prelude::*;

// ---------------------------------------------------------------------------
// module/resolver_test.go
// ---------------------------------------------------------------------------

// Go: module/resolver_test.go:15 resolutionHostStub
struct ResolutionHostStub {
    fs: Rc<dyn Fs>,
    cwd: String,
}

impl ResolutionHost for ResolutionHostStub {
    fn fs(&self) -> &dyn Fs {
        &*self.fs
    }
    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
}

/// Go `&core.CompilerOptions{ModuleResolution: Bundler, Module: ESNext,
/// Target: ESNext}`.
fn bundler_options() -> Arc<CompilerOptions> {
    Arc::new(CompilerOptions {
        module_resolution: ModuleResolutionKind::BUNDLER,
        module: ModuleKind::ES_NEXT,
        target: ScriptTarget::ES_NEXT,
        ..Default::default()
    })
}

/// Go `module.NewResolver(module.ResolverOptions{Host: host, CompilerOptions:
/// opts})` over `fs` with cwd `/repo` (ts#64299).
fn new_repo_resolver(fs: Rc<dyn Fs>) -> DefaultResolver {
    let host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs,
        cwd: "/repo".to_string(),
    });
    new_resolver(ResolverOptions {
        host: Some(host),
        compiler_options: Some(bundler_options()),
        ..Default::default()
    })
}

/// Go `r, _, _ := resolver.ResolveModuleName(name, containingFile,
/// core.ModuleKindESNext, nil); r.IsResolved()`.
fn resolves(resolver: &DefaultResolver, name: &str, containing_file: &str) -> bool {
    let (r, _, _) = resolver.resolve_module_name(name, containing_file, ModuleKind::ES_NEXT, None);
    r.is_resolved()
}

// followups76 (R228 reviewer item 9): Go loadNodeModuleFromDirectoryWorker
// applies typesVersions only when the package directory holds the package
// file, by a rooted test without case (`tspath.CaseInsensitive.ContainsPath`,
// resolver.go:1879). Go folds case with ToLower, which keeps 'ς' (EqualFold
// would match it to 'σ'): the package "ς" with "types": "../σ/index.d.ts"
// does not hold its types file, so Go loads that file and not the
// typesVersions match "ts1/index.d.ts"; the package "x" with
// "../X/index.d.ts" holds it. Go answers from a probe at 3e9236361fa9
// (`TestF76ModuleProbe`, the same map and options).
#[test]
fn test_types_versions_need_the_package_file_in_the_package_like_go() {
    for (name, other, want) in [
        ("\u{3c2}", "\u{3c3}", "/p/node_modules/\u{3c3}/index.d.ts"),
        ("x", "X", "/p/node_modules/x/ts1/index.d.ts"),
    ] {
        let package_json = format!(
            r#"{{"types": "../{other}/index.d.ts", "typesVersions": {{"*": {{"*": ["ts1/*"]}}}}}}"#
        );
        let fs = vfstest::from_map(
            [
                ("/p/main.ts".to_string(), String::new()),
                (format!("/p/node_modules/{name}/package.json"), package_json),
                (
                    format!("/p/node_modules/{name}/ts1/index.d.ts"),
                    "export {};".to_string(),
                ),
                (
                    format!("/p/node_modules/{other}/index.d.ts"),
                    "export {};".to_string(),
                ),
            ],
            true,
        );
        let host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
            fs,
            cwd: "/p".to_string(),
        });
        let resolver = new_resolver(ResolverOptions {
            host: Some(host),
            compiler_options: Some(Arc::new(CompilerOptions {
                module_resolution: ModuleResolutionKind::NODE10,
                ..Default::default()
            })),
            ..Default::default()
        });
        let (r, _, _) =
            resolver.resolve_module_name(name, "/p/main.ts", ModuleKind::COMMON_JS, None);
        assert_eq!(r.resolved_file_name, want, "{name}");
    }
}

// Go: module/resolver_test.go:275 TestResolveModuleNameTrailingSlash
/// Regression test for https://github.com/microsoft/typescript-go/issues/3526.
///
/// Resolving a node_modules import with a trailing slash (e.g. `pkg/`) must
/// produce the same result as without one, and the resolved path is the
/// case-sensitive key of the resolved file name (resolver_test.go:77).
#[test]
fn test_resolve_module_name_trailing_slash() {
    let fs = vfstest::from_map(
        [
            (
                "/repo/node_modules/pkg/package.json",
                r#"{"name":"pkg","main":"main.js","types":"main.d.ts"}"#,
            ),
            (
                "/repo/node_modules/pkg/main.d.ts",
                "export const x: number;",
            ),
            ("/repo/node_modules/pkg/main.js", "exports.x = 1;"),
            ("/repo/src/file.ts", ""),
        ],
        true,
    );
    let resolver = new_repo_resolver(fs);

    let mut errors = Vec::new();
    for name in ["pkg", "pkg/"] {
        let (r, _, _) =
            resolver.resolve_module_name(name, "/repo/src/file.ts", ModuleKind::ES_NEXT, None);
        if !r.is_resolved() {
            errors.push(format!("{name:?} failed to resolve"));
        }
        if r.resolved_path != tspath::to_path(&r.resolved_file_name, "", true) {
            errors.push(format!(
                "{name:?} resolved path = {:?}, expected key for {:?}",
                r.resolved_path, r.resolved_file_name
            ));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

// Go: module/resolver_test.go:304 TestResolutionDataCaches (ts#64519)
/// A resolver that `ResolutionData::new_resolver` makes starts with empty
/// resolution caches. A cloned `ResolutionData` shares the package.json
/// entries that the original had, and the later entries of each stay apart.
#[test]
fn test_resolution_data_caches() {
    let package = [
        (
            "/src/node_modules/pkg/package.json",
            r#"{"name":"pkg","types":"index.d.ts"}"#,
        ),
        (
            "/src/node_modules/pkg/index.d.ts",
            "export const value: number;",
        ),
    ];
    let old_host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs: vfstest::from_map(package, true),
        cwd: "/".to_string(),
    });
    let new_host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs: vfstest::from_map(
            package.into_iter().chain([
                ("/new/package.json", r#"{"name":"new"}"#),
                ("/missing-first/package.json", r#"{"name":"missing-first"}"#),
            ]),
            true,
        ),
        cwd: "/".to_string(),
    });
    let resolver = new_resolver(ResolverOptions {
        host: Some(old_host.clone()),
        compiler_options: Some(Arc::new(CompilerOptions {
            module: ModuleKind::NODE_NEXT,
            ..Default::default()
        })),
        ..Default::default()
    });
    let (resolved, _, err) =
        resolver.resolve_module_name("pkg", "/src/index.ts", ModuleKind::COMMON_JS, None);
    assert!(err.is_none());
    assert!(resolved.is_resolved());
    let (cached, _, err) =
        resolver.resolve_module_name("pkg", "/src/index.ts", ModuleKind::COMMON_JS, None);
    assert!(err.is_none());
    assert!(Arc::ptr_eq(&cached, &resolved));

    let _ = resolver.resolve_type_reference_directive(
        "missing",
        "/src/index.ts",
        ModuleKind::COMMON_JS,
        None,
    );
    let mut paths = IndexMap::new();
    paths.insert("alias/*".to_string(), Some(vec!["./*".to_string()]));
    resolver.get_parsed_patterns_for_paths(&Arc::new(CompilerOptions {
        paths: Some(paths),
        ..Default::default()
    }));
    let sizes = |resolver: &DefaultResolver| {
        (
            resolver.caches.module_resolution_cache.cache.borrow().len(),
            resolver
                .caches
                .type_ref_directive_resolution_cache
                .cache
                .borrow()
                .len(),
            resolver
                .caches
                .parsed_patterns_for_paths
                .cache
                .borrow()
                .len(),
        )
    };
    assert_eq!(sizes(&resolver), (1, 1, 1));

    let data = resolver.get_resolution_data();
    let rebound = data.new_resolver(old_host);
    assert_eq!(sizes(&rebound), (0, 0, 0));

    let clone = Rc::new(data.as_ref().clone()).new_resolver(new_host);
    assert_eq!(sizes(&clone), (0, 0, 0));
    let scope = |resolver: &DefaultResolver, directory: &str| {
        resolver.get_package_scope_for_path(directory)
    };
    let exists = |resolver: &DefaultResolver, directory: &str| {
        scope(resolver, directory).is_some_and(|entry| entry.exists())
    };
    let package_scope = scope(&clone, "/src/node_modules/pkg").expect("package scope");
    assert!(Arc::ptr_eq(
        &package_scope,
        &scope(&resolver, "/src/node_modules/pkg").expect("package scope"),
    ));
    assert!(exists(&clone, "/new"));
    assert!(!exists(&resolver, "/new"));
    assert!(!exists(&resolver, "/missing-first"));
    assert!(exists(&clone, "/missing-first"));
}

// Go: module/resolver_test.go:263 TestResolverSharedData (ts#64519)
// Not ported: it checks by reflection that the Go `ResolutionData` holds no
// function, interface or channel. The Rust `ResolutionData` fields are plain
// data and an `Rc<InfoCache>`; it has no host field.

/// The cwd of the dynamic resolver tests (ts#64544).
const DYNAMIC_ROOT: &str = "^/~ts-uri~/custom/ts-nul-authority/";

/// Go `NewResolver(ResolverOptions{Host: &resolutionHostStub{fs: fs, cwd:
/// "^/~ts-uri~/custom/ts-nul-authority/"}, CompilerOptions: opts})`.
fn new_dynamic_resolver(files: &[(&str, &str)], options: CompilerOptions) -> DefaultResolver {
    let fs = vfstest::from_map(files.iter().copied(), true);
    let host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs,
        cwd: DYNAMIC_ROOT.to_string(),
    });
    new_resolver(ResolverOptions {
        host: Some(host),
        compiler_options: Some(Arc::new(options)),
        ..Default::default()
    })
}

/// `bundler_options` with `rootDirs`.
fn bundler_options_with_root_dirs(root_dirs: &[&str]) -> CompilerOptions {
    CompilerOptions {
        root_dirs: Some(root_dirs.iter().map(|d| d.to_string()).collect()),
        ..(*bundler_options()).clone()
    }
}

/// Go `resolved, _, _ := resolver.ResolveModuleName(name, sourceFile, mode,
/// nil)`; the resolved file name, or `None` when it is not resolved.
fn resolved_file(
    resolver: &DefaultResolver,
    name: &str,
    source_file: &str,
    mode: ModuleKind,
) -> Option<String> {
    let (resolved, _, _) = resolver.resolve_module_name(name, source_file, mode, None);
    resolved
        .is_resolved()
        .then(|| resolved.resolved_file_name.clone())
}

// Go: module/resolver_test.go:349 TestResolveDynamicModuleNameUsingRootDirs (ts#64544)
#[test]
fn test_resolve_dynamic_module_name_using_root_dirs() {
    let mut t = Subtests::new("TestResolveDynamicModuleNameUsingRootDirs");
    for (name, target_root, target_file) in [
        (
            "dynamic roots",
            "^/~ts-uri~/custom/ts-nul-authority/generated",
            "^/~ts-uri~/custom/ts-nul-authority/generated/~ts-uri-escape~7e74732d7572692d6573636170657e66696c65~.ts",
        ),
        (
            "dynamic to disk",
            "c:/generated",
            "c:/generated/~ts-uri-escape~file.ts",
        ),
    ] {
        t.run(name, || {
            const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
            let resolver = new_dynamic_resolver(
                &[(SOURCE_FILE, ""), (target_file, "export const value = 1;")],
                bundler_options_with_root_dirs(&[
                    "^/~ts-uri~/custom/ts-nul-authority/src",
                    target_root,
                ]),
            );
            let resolved = resolved_file(
                &resolver,
                "./~ts-uri-escape~file",
                SOURCE_FILE,
                ModuleKind::ES_NEXT,
            );
            if resolved.as_deref() != Some(target_file) {
                return Err(format!(
                    "resolved file = {resolved:?}, expected {target_file:?}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:404 TestRootDirsPreservesExceptionalDynamicSegments (ts#64544)
#[test]
fn test_root_dirs_preserves_exceptional_dynamic_segments() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/~ts-uri-escape~2e2e~/main.ts";
    const TARGET_FILE: &str =
        "^/~ts-uri~/custom/ts-nul-authority/generated/~ts-uri-escape~2e2e~/dep.ts";
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (TARGET_FILE, "export const value = 1;"),
            (
                "^/~ts-uri~/custom/ts-nul-authority/dep.ts",
                "export const wrong = 1;",
            ),
        ],
        bundler_options_with_root_dirs(&[
            "^/~ts-uri~/custom/ts-nul-authority/src",
            "^/~ts-uri~/custom/ts-nul-authority/generated",
        ]),
    );
    let resolved = resolved_file(&resolver, "./dep", SOURCE_FILE, ModuleKind::ES_NEXT);
    assert_eq!(resolved.as_deref(), Some(TARGET_FILE));
}

// Go: module/resolver_test.go:439 TestRootDirsRejectsUnrepresentableDiskSegments (ts#64544)
#[test]
fn test_root_dirs_rejects_unrepresentable_disk_segments() {
    let mut t = Subtests::new("TestRootDirsRejectsUnrepresentableDiskSegments");
    for source_file in [
        "^/~ts-uri~/custom/ts-nul-authority/src/~ts-uri-escape~2e2e~/main.ts",
        "^/~ts-uri~/custom/ts-nul-authority/src/c:/main.ts",
        "^/~ts-uri~/custom/ts-nul-authority/src/^/main.ts",
    ] {
        t.run(source_file, || {
            let resolver = new_dynamic_resolver(
                &[(source_file, ""), ("c:/dep.ts", "export const wrong = 1;")],
                bundler_options_with_root_dirs(&[
                    "^/~ts-uri~/custom/ts-nul-authority/src",
                    "c:/generated",
                ]),
            );
            if let Some(resolved) =
                resolved_file(&resolver, "./dep", source_file, ModuleKind::ES_NEXT)
            {
                return Err(format!(
                    "unexpectedly resolved unrepresentable disk path to {resolved:?}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:686 TestResolveDynamicPackageSubpathFile (ts#64544)
#[test]
fn test_resolve_dynamic_package_subpath_file() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const TARGET_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/pkg/~ts-uri-escape~7e74732d7572692d6573636170657e3636366636667e~.ts";
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/pkg/package.json",
                r#"{"name":"pkg"}"#,
            ),
            (TARGET_FILE, "export const value = 1;"),
        ],
        (*bundler_options()).clone(),
    );
    let resolved = resolved_file(
        &resolver,
        "pkg/~ts-uri-escape~666f6f~.ts",
        SOURCE_FILE,
        ModuleKind::ES_NEXT,
    );
    assert_eq!(resolved.as_deref(), Some(TARGET_FILE));
}

// Go: module/resolver_test.go:750 TestResolveDynamicDottedDirectory (ts#64544)
#[test]
fn test_resolve_dynamic_dotted_directory() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const TARGET_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/~ts-uri-escape~7e74732d7572692d6573636170657e6469722e6a73~/index.ts";
    let resolver = new_dynamic_resolver(
        &[(SOURCE_FILE, ""), (TARGET_FILE, "export const value = 1;")],
        CompilerOptions {
            module: ModuleKind::COMMON_JS,
            ..(*bundler_options()).clone()
        },
    );
    let resolved = resolved_file(
        &resolver,
        "./~ts-uri-escape~dir.js",
        SOURCE_FILE,
        ModuleKind::COMMON_JS,
    );
    assert_eq!(resolved.as_deref(), Some(TARGET_FILE));
}

// Go: module/resolver_test.go:783 TestResolvedModuleCarriesCaseInsensitivePath (ts#64159)
/// The resolver makes the resolved path with its own case sensitivity.
#[test]
fn test_resolved_module_carries_case_insensitive_path() {
    let resolver = new_test_resolver(
        &[
            (
                "/Repo/node_modules/Pkg/package.json",
                r#"{"name":"pkg","types":"Index.d.ts"}"#,
            ),
            (
                "/Repo/node_modules/Pkg/Index.d.ts",
                "export const x: number;",
            ),
            ("/Repo/src/file.ts", ""),
        ],
        false,
        "/Repo",
        (*bundler_options()).clone(),
    );
    let (resolved, _, _) =
        resolver.resolve_module_name("Pkg", "/Repo/src/file.ts", ModuleKind::ES_NEXT, None);
    assert!(resolved.is_resolved(), "expected module to resolve");
    let expected = tspath::to_path(&resolved.resolved_file_name, "", false);
    assert_eq!(resolved.resolved_path, expected);
}

// Go: module/resolver_test.go:809 TestResolvedTypeReferenceDirectiveCarriesPath (ts#64159)
#[test]
fn test_resolved_type_reference_directive_carries_path() {
    let resolver = new_test_resolver(
        &[
            (
                "/repo/node_modules/@types/pkg/package.json",
                r#"{"name":"@types/pkg","types":"index.d.ts"}"#,
            ),
            (
                "/repo/node_modules/@types/pkg/index.d.ts",
                "export const x: number;",
            ),
            ("/repo/src/file.ts", ""),
        ],
        false,
        "/repo",
        (*bundler_options()).clone(),
    );
    let (resolved, _) = resolver.resolve_type_reference_directive(
        "pkg",
        "/repo/src/file.ts",
        ResolutionMode::NONE,
        None,
    );
    assert!(
        resolved.is_resolved(),
        "expected type reference directive to resolve"
    );
    let expected = tspath::to_path(&resolved.resolved_file_name, "", false);
    assert_eq!(resolved.resolved_path, expected);
}

// Go: module/resolver_test.go:840 TestResolvedEntrypointCarriesPath (ts#64159)
#[test]
fn test_resolved_entrypoint_carries_path() {
    let resolver = new_test_resolver(
        &[
            (
                "/Repo/node_modules/Pkg/package.json",
                r#"{"name":"pkg","types":"Index.d.ts"}"#,
            ),
            (
                "/Repo/node_modules/Pkg/Index.d.ts",
                "export const x: number;",
            ),
            ("/Repo/src/file.ts", ""),
        ],
        false,
        "/Repo",
        (*bundler_options()).clone(),
    );
    let (resolved, _, _) =
        resolver.resolve_module_name("Pkg", "/Repo/src/file.ts", ModuleKind::ES_NEXT, None);
    assert!(resolved.is_resolved(), "expected module to resolve");
    let package_json = package_json_entry(&resolver, "/Repo/node_modules/Pkg");
    assert!(package_json.is_some(), "expected package JSON cache entry");
    let entrypoints = resolver.get_entrypoints_from_package_json_info(&package_json, "Pkg", false);
    assert_eq!(entrypoints.len(), 1, "entrypoint count");
    let entrypoint = &entrypoints[0];
    let expected = tspath::to_path(&entrypoint.resolved_file_name, "", false);
    assert_eq!(entrypoint.resolved_path, expected);
}

// Go: module/resolver_test.go:648 TestResolveDynamicPackageJSONPath (ts#64544)
#[test]
fn test_resolve_dynamic_package_json_path() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const FALLBACK_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/pkg/~ts-uri-escape~7e74732d7572692d6573636170657e7479706573~.d.ts";
    const TARGET_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/pkg/ts3.1/~ts-uri-escape~7e74732d7572692d6573636170657e7479706573~.d.ts";
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/pkg/package.json",
                r#"{"name":"pkg","types":"~ts-uri-escape~types.d.ts","typesVersions":{"*":{"*":["ts3.1/*"]}}}"#,
            ),
            (FALLBACK_FILE, "export const fallback: number;"),
            (TARGET_FILE, "export const value: number;"),
        ],
        (*bundler_options()).clone(),
    );
    let resolved = resolved_file(&resolver, "pkg", SOURCE_FILE, ModuleKind::ES_NEXT);
    assert_eq!(resolved.as_deref(), Some(TARGET_FILE));
}

// Go: module/resolver_test.go:717 TestResolveDynamicESMPackageIndexFromReservedDirectory (ts#64544)
#[test]
fn test_resolve_dynamic_esm_package_index_from_reserved_directory() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const PACKAGE_NAME: &str = "~ts-uri-escape~pkg.js";
    const PACKAGE_DIRECTORY: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/~ts-uri-escape~7e74732d7572692d6573636170657e706b672e6a73~";
    let package_json_file = format!("{PACKAGE_DIRECTORY}/package.json");
    let package_json = format!(r#"{{"name":"{PACKAGE_NAME}"}}"#);
    let target_file = format!("{PACKAGE_DIRECTORY}/index.js");
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (&package_json_file, &package_json),
            (&target_file, "exports.value = 1;"),
        ],
        (*bundler_options()).clone(),
    );
    let resolved = resolved_file(&resolver, PACKAGE_NAME, SOURCE_FILE, ModuleKind::ES_NEXT);
    assert_eq!(resolved.as_deref(), Some(target_file.as_str()));
}

// Go: module/resolver_test.go:963 TestGeneratedDynamicEntrypointSpecifierResolvesEncodedFile (ts#64544)
#[test]
fn test_generated_dynamic_entrypoint_specifier_resolves_encoded_file() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const PACKAGE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/~ts-uri-escape~7e74732d7572692d6573636170657e76616c7565~.d.ts";
    const MODULE_SPECIFIER: &str =
        "Pkg/~ts-uri-spec~7e74732d7572692d6573636170657e76616c7565~.d.ts";
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/package.json",
                r#"{"name":"Pkg"}"#,
            ),
            (PACKAGE_FILE, "export const value: number;"),
        ],
        (*bundler_options()).clone(),
    );

    let _ = resolver.resolve_module_name("Pkg", SOURCE_FILE, ModuleKind::ES_NEXT, None);
    // PORT: Go takes the one package.json entry that exists from
    // `PackageJsonCacheEntries`. The Rust cache range gives no
    // `InfoCacheEntry`; the package scope of the package directory is that
    // entry.
    let package_json = resolver
        .get_package_scope_for_path("^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/")
        .filter(|entry| entry.exists());
    assert!(package_json.is_some(), "expected package JSON cache entry");
    let entrypoints = resolver.get_entrypoints_from_package_json_info(&package_json, "Pkg", true);
    assert!(
        entrypoints.len() == 1 && entrypoints[0].module_specifier == MODULE_SPECIFIER,
        "entrypoints = {:?}, expected {MODULE_SPECIFIER:?}",
        entrypoints
            .iter()
            .map(|e| e.module_specifier.clone())
            .collect::<Vec<_>>()
    );

    let resolved = resolved_file(
        &resolver,
        MODULE_SPECIFIER,
        SOURCE_FILE,
        ModuleKind::ES_NEXT,
    );
    assert_eq!(resolved.as_deref(), Some(PACKAGE_FILE));
}

// Go: module/resolver_internal_test.go:11 TestNormalizePathForCJSResolutionPreservesDirectoryIntent (ts#64159)
// PORT: Go returns a resolution candidate; the Rust result is its text
// (`AsString()`: a directory candidate ends with "/").
#[test]
fn test_normalize_path_for_cjs_resolution_preserves_directory_intent() {
    let mut t = Subtests::new("TestNormalizePathForCJSResolutionPreservesDirectoryIntent");
    #[rustfmt::skip]
    let tests: &[(&str, &str, &str, &str)] = &[
        ("file", "/project", "file", "/project/file"),
        ("trailing separator", "/project", "directory/", "/project/directory/"),
        ("current directory", "/project", ".", "/project/"),
        ("current directory with backslash", "/project", ".\\", "/project/"),
        ("nested parent directory", "/project/src", "../lib/", "/project/lib/"),
        ("nested parent directory with backslashes", "/project/src", "..\\lib\\", "/project/lib/"),
        ("posix root", "/project", "..", "/"),
        ("drive root", "c:/project", "..", "c:/"),
        ("drive root without separator", "/project", "c:", "c:/"),
        ("UNC root without separator", "/project", "//server", "//server/"),
        ("URL root", "file:///project", "..", "file:///"),
        ("URL authority root without separator", "/project", "file://server", "file://server/"),
        ("dynamic reserved prefix", "^/~ts-uri~/custom/ts-nul-authority/folder", "./~ts-uri-escape~file", "^/~ts-uri~/custom/ts-nul-authority/folder/~ts-uri-escape~7e74732d7572692d6573636170657e66696c65~"),
        ("dynamic reserved prefix with extension", "^/~ts-uri~/custom/ts-nul-authority/folder", "./~ts-uri-escape~file.ts", "^/~ts-uri~/custom/ts-nul-authority/folder/~ts-uri-escape~7e74732d7572692d6573636170657e66696c65~.ts"),
        ("dynamic reserved directory prefix", "^/~ts-uri~/custom/ts-nul-authority/folder", "./~ts-uri-escape~dir/file", "^/~ts-uri~/custom/ts-nul-authority/folder/~ts-uri-escape~7e74732d7572692d6573636170657e646972~/file"),
        ("dynamic dotted directory intent", "^/~ts-uri~/custom/ts-nul-authority/folder", "./~ts-uri-escape~dir.js/", "^/~ts-uri~/custom/ts-nul-authority/folder/~ts-uri-escape~7e74732d7572692d6573636170657e6469722e6a73~/"),
    ];
    for &(name, containing_directory, module_name, text) in tests {
        t.run(name, || {
            let got = normalize_path_for_cjs_resolution(containing_directory, module_name);
            if got != text {
                return Err(format!("AsString() = {got:?}, expected {text:?}"));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:1445 TestResolveModuleNameExportTargetWithTrailingSlashDoesNotResolveAsFile (ts#64159)
#[test]
fn test_resolve_module_name_export_target_with_trailing_slash_does_not_resolve_as_file() {
    let fs = vfstest::from_map(
        [
            (
                "/repo/node_modules/pkg/package.json",
                r#"{"name":"pkg","exports":{".":"./index.d.ts/"}}"#,
            ),
            (
                "/repo/node_modules/pkg/index.d.ts",
                "export const x: number;",
            ),
            ("/repo/src/file.ts", ""),
        ],
        true,
    );
    let resolver = new_repo_resolver(fs);
    let (resolved, _, _) =
        resolver.resolve_module_name("pkg", "/repo/src/file.ts", ModuleKind::ES_NEXT, None);
    assert!(
        !resolved.is_resolved(),
        "expected directory-only export target to remain unresolved, got {:?}",
        resolved.resolved_file_name
    );
}

// ---------------------------------------------------------------------------
// The extra extensions (the extensions of content mappers)
// ---------------------------------------------------------------------------

/// A resolver over `files` in `/project` with these extra extensions. With `include`, one mapper has the extensions
/// and this `include`: Go `ContentMapperFileMatcher: contentmapper.NewFileMatcher(...)`.
/// Go also asks a resolver that `resolver.GetResolutionData().Clone().NewResolver(host)` makes, so it is here too.
fn extra_extension_resolvers(
    files: &[&str],
    use_case_sensitive_file_names: bool,
    extra_extensions: &[&str],
    options: CompilerOptions,
    include: Option<Option<&[&str]>>,
) -> [DefaultResolver; 2] {
    let strings = |values: &[&str]| -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    };
    let host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs: vfstest::from_map(
            files.iter().map(|name| (*name, "")),
            use_case_sensitive_file_names,
        ),
        cwd: "/project".to_string(),
    });
    let content_mapper_file_matcher = include.map(|include| {
        let mut mapper = Mapper::default();
        mapper.definition.extensions = strings(extra_extensions);
        mapper.definition.include = include.map(strings);
        Arc::new(FileMatcher::new(
            std::iter::once(&mapper),
            "/project",
            use_case_sensitive_file_names,
        ))
    });
    let resolver = new_resolver(ResolverOptions {
        host: Some(host.clone()),
        compiler_options: Some(Arc::new(options)),
        extra_extensions: strings(extra_extensions),
        content_mapper_file_matcher,
        ..Default::default()
    });
    let rebound = Rc::new((*resolver.resolution_data).clone()).new_resolver(host);
    [resolver, rebound]
}

/// The file of an import in `/project/main.ts`, and if an extra extension gave it.
fn resolve_extra(resolver: &DefaultResolver, name: &str) -> (String, bool) {
    let (resolved, _, _) =
        resolver.resolve_module_name(name, "/project/main.ts", ModuleKind::ES_NEXT, None);
    (
        resolved.resolved_file_name.clone(),
        resolved.resolved_using_extra_extensions,
    )
}

fn options_with_suffixes(suffixes: Option<&[&str]>) -> CompilerOptions {
    CompilerOptions {
        module_resolution: ModuleResolutionKind::BUNDLER,
        module_suffixes: suffixes.map(|suffixes| {
            suffixes
                .iter()
                .map(|suffix| (*suffix).to_string())
                .collect()
        }),
        ..Default::default()
    }
}

// Go: module/resolver_test.go:39 TestExtraExtensionResolution (ts#65047)
#[test]
fn test_extra_extension_resolution() {
    for case_sensitive in [true, false] {
        for resolver in extra_extension_resolvers(
            &[
                "/project/blob.toml",
                "/project/other.toml",
                "/project/other.d.toml.ts",
                "/project/not-mapped.toml",
                "/project/other.part.d.toml.ts",
                "/project/other.d.part.toml.ts",
            ],
            case_sensitive,
            &[".toml", ".part.toml"],
            options_with_suffixes(None),
            None,
        ) {
            for (name, file, extra) in [
                ("./blob.toml", "/project/blob.toml", true),
                ("./other.toml", "/project/other.toml", true),
                ("./other.part.toml", "/project/other.d.part.toml.ts", false),
                ("./not-mapped.toml", "/project/not-mapped.toml", true),
            ] {
                assert_eq!(
                    resolve_extra(&resolver, name),
                    (file.to_string(), extra),
                    "{name}, case sensitive: {case_sensitive}"
                );
            }
        }
    }
}

// Go: module/resolver_test.go:80 TestExtraExtensionTypeReferenceDirectives (ts#65591)
#[test]
fn test_extra_extension_type_reference_directives() {
    let fs = vfstest::from_map(
        [
            ("/project/file.box", ""),
            ("/project/shimmed.box", ""),
            ("/project/shimmed.d.box.ts", ""),
            (
                "/project/types/pkg/package.json",
                r#"{"types":"./index.box"}"#,
            ),
            ("/project/types/pkg/index.box", ""),
            (
                "/project/types/shimmed-pkg/package.json",
                r#"{"types":"./index.box"}"#,
            ),
            ("/project/types/shimmed-pkg/index.box", ""),
            ("/project/types/shimmed-pkg/index.d.box.ts", ""),
        ],
        true,
    );
    let host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs,
        cwd: "/project".to_string(),
    });
    for (type_roots, name, expected) in [
        (&[][..], "./file.box", ""),
        (&[], "./shimmed.box", "/project/shimmed.d.box.ts"),
        (&["/project/types"], "pkg", ""),
        (
            &["/project/types"],
            "shimmed-pkg",
            "/project/types/shimmed-pkg/index.d.box.ts",
        ),
    ] {
        let resolver = new_resolver(ResolverOptions {
            host: Some(host.clone()),
            compiler_options: Some(Arc::new(CompilerOptions {
                type_roots: Some(type_roots.iter().map(|root| (*root).to_string()).collect()),
                ..Default::default()
            })),
            extra_extensions: vec![".box".to_string()],
            ..Default::default()
        });
        let (resolved, _) = resolver.resolve_type_reference_directive(
            name,
            "/project/main.ts",
            ResolutionMode::NONE,
            None,
        );
        assert_eq!(resolved.resolved_file_name, expected, "{name}");
    }
}

// Go: module/resolver_test.go:113 TestExtraExtensionIncludeModuleSuffixes (ts#65737)
#[test]
fn test_extra_extension_include_module_suffixes() {
    for (name, include, file, mapped) in [
        ("unfiltered", None, "/project/blob.native.toml", true),
        (
            "excluded native suffix",
            Some(&["blob.toml"][..]),
            "/project/blob.toml",
            true,
        ),
        (
            "excluded all sources",
            Some(&[]),
            "/project/blob.d.toml.native.ts",
            false,
        ),
    ] {
        for resolver in extra_extension_resolvers(
            &[
                "/project/blob.native.toml",
                "/project/blob.toml",
                "/project/blob.d.toml.native.ts",
            ],
            true,
            &[".toml"],
            options_with_suffixes(Some(&[".native", ""])),
            Some(include),
        ) {
            assert_eq!(
                resolve_extra(&resolver, "./blob.toml"),
                (file.to_string(), mapped),
                "{name}"
            );
        }
    }
}

// Go: module/resolver_test.go:154 TestExtraExtensionModuleFromTypeRoots (ts#65591)
#[test]
fn test_extra_extension_module_from_type_roots() {
    let [resolver, _] = extra_extension_resolvers(
        &["/project/types/data.box"],
        true,
        &[".box"],
        CompilerOptions {
            type_roots: Some(vec!["/project/types".to_string()]),
            ..options_with_suffixes(None)
        },
        None,
    );
    assert_eq!(
        resolve_extra(&resolver, "data.box"),
        ("/project/types/data.box".to_string(), true)
    );
}

// Go: module/resolver_test.go:173 TestExtraExtensionModuleSuffixes (ts#65417)
#[test]
fn test_extra_extension_module_suffixes() {
    const DECLARATION: &str = "/project/blob.d.toml.native.ts";
    for (files, file, has_source) in [
        (
            &[
                DECLARATION,
                "/project/blob.native.toml",
                "/project/blob.toml",
            ][..],
            "/project/blob.native.toml",
            true,
        ),
        (&[DECLARATION], DECLARATION, false),
    ] {
        let [resolver, _] = extra_extension_resolvers(
            files,
            true,
            &[".toml"],
            options_with_suffixes(Some(&[".native", ""])),
            None,
        );
        assert_eq!(
            resolve_extra(&resolver, "./blob.toml"),
            (file.to_string(), has_source)
        );
    }
}

// Go: module/resolver_test.go:208 TestCompoundExtraExtensionModuleSuffixes (ts#65417)
#[test]
fn test_compound_extra_extension_module_suffixes() {
    const SHORTER: [&str; 2] = [
        "/project/blob.part.d.toml.ts",
        "/project/blob.part.d.toml.native.ts",
    ];
    const LONGER: [&str; 2] = [
        "/project/blob.d.part.toml.ts",
        "/project/blob.d.part.toml.native.ts",
    ];
    const SOURCES: [&str; 2] = ["/project/blob.native.part.toml", "/project/blob.part.toml"];
    let both = [SHORTER, LONGER].concat();
    let all = [SHORTER, LONGER, SOURCES].concat();
    for (name, files, suffixes, file) in [
        ("no suffix fallback", &both[..], None, LONGER[0]),
        ("empty suffix fallback", &both, Some(&[""][..]), LONGER[0]),
        (
            "native suffix fallback",
            &both,
            Some(&[".native", ""]),
            LONGER[1],
        ),
        (
            "native-only suffix fallback",
            &both,
            Some(&[".native"]),
            LONGER[1],
        ),
        ("suffixed source", &all, Some(&[".native", ""]), SOURCES[0]),
        ("shorter extension fallback", &SHORTER, None, SHORTER[0]),
        (
            "shorter empty suffix fallback",
            &SHORTER,
            Some(&[""]),
            SHORTER[0],
        ),
        (
            "shorter native suffix fallback",
            &SHORTER,
            Some(&[".native", ""]),
            SHORTER[1],
        ),
        (
            "shorter native-only suffix fallback",
            &SHORTER,
            Some(&[".native"]),
            SHORTER[1],
        ),
    ] {
        let [resolver, _] = extra_extension_resolvers(
            files,
            true,
            &[".toml", ".part.toml"],
            options_with_suffixes(suffixes),
            None,
        );
        assert_eq!(
            resolve_extra(&resolver, "./blob.part.toml"),
            (file.to_string(), file == SOURCES[0]),
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------
// ts#64159 resolver tests (config part 3)
// ---------------------------------------------------------------------------

/// Go `NewResolver(ResolverOptions{Host: &resolutionTestInputs{fs: fs, cwd:
/// cwd}, CompilerOptions: opts})` over `vfstest.FromMap(files,
/// caseSensitivity)`.
fn new_test_resolver(
    files: &[(&str, &str)],
    use_case_sensitive_file_names: bool,
    cwd: &str,
    options: CompilerOptions,
) -> DefaultResolver {
    let fs = vfstest::from_map(files.iter().copied(), use_case_sensitive_file_names);
    new_resolver_over(fs, cwd, options)
}

/// `new_test_resolver` over a given FS.
fn new_resolver_over(fs: Rc<dyn Fs>, cwd: &str, options: CompilerOptions) -> DefaultResolver {
    let host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs,
        cwd: cwd.to_string(),
    });
    new_resolver(ResolverOptions {
        host: Some(host),
        compiler_options: Some(Arc::new(options)),
        ..Default::default()
    })
}

/// Go: the one package.json entry that exists in `PackageJsonCacheEntries`.
/// PORT: the package scope of `package_directory`, as in
/// `test_generated_dynamic_entrypoint_specifier_resolves_encoded_file`.
fn package_json_entry(
    resolver: &DefaultResolver,
    package_directory: &str,
) -> Option<Arc<InfoCacheEntry>> {
    resolver
        .get_package_scope_for_path(&format!("{package_directory}/"))
        .filter(|entry| entry.exists())
}

/// The module specifiers of `GetEntrypointsFromPackageJsonInfo`.
fn entrypoint_specifiers(
    resolver: &DefaultResolver,
    package_directory: &str,
    package_name: &str,
    enable_directory_search: bool,
) -> Result<Vec<String>, String> {
    let package_json = package_json_entry(resolver, package_directory);
    if package_json.is_none() {
        return Err("expected package JSON cache entry".to_string());
    }
    Ok(resolver
        .get_entrypoints_from_package_json_info(
            &package_json,
            package_name,
            enable_directory_search,
        )
        .iter()
        .map(|e| e.module_specifier.clone())
        .collect())
}

// Go: module/resolver_test.go:479 TestRootDirsEscapesRootLikeDynamicSegments (ts#64159)
#[test]
fn test_root_dirs_escapes_root_like_dynamic_segments() {
    let mut t = Subtests::new("TestRootDirsEscapesRootLikeDynamicSegments");
    for (source_file, target_file) in [
        (
            "^/~ts-uri~/custom/ts-nul-authority/src/c:/main.ts",
            "^/~ts-uri~/custom/ts-nul-authority/generated/~ts-uri-escape~633a~/dep.ts",
        ),
        (
            "^/~ts-uri~/custom/ts-nul-authority/src/^/main.ts",
            "^/~ts-uri~/custom/ts-nul-authority/generated/~ts-uri-escape~5e~/dep.ts",
        ),
    ] {
        t.run(source_file, || {
            let resolver = new_test_resolver(
                &[
                    (source_file, ""),
                    (target_file, "export const value = 1;"),
                    ("c:/dep.ts", "export const wrong = 1;"),
                    ("^/dep.ts", "export const wrong = 1;"),
                ],
                true,
                DYNAMIC_ROOT,
                bundler_options_with_root_dirs(&[
                    "^/~ts-uri~/custom/ts-nul-authority/src",
                    "^/~ts-uri~/custom/ts-nul-authority/generated",
                ]),
            );
            let resolved = resolved_file(&resolver, "./dep", source_file, ModuleKind::ES_NEXT);
            if resolved.as_deref() != Some(target_file) {
                return Err(format!(
                    "resolved file = {resolved:?}, expected {target_file:?}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:524 TestRootDirsPreservesRelativeDiskSuffixes (ts#64159)
#[test]
fn test_root_dirs_preserves_relative_disk_suffixes() {
    let mut t = Subtests::new("TestRootDirsPreservesRelativeDiskSuffixes");
    for (source_file, target_root, target_file) in [
        (
            "c:/src/^/main.ts",
            "^/~ts-uri~/custom/ts-nul-authority/generated",
            "^/~ts-uri~/custom/ts-nul-authority/generated/~ts-uri-escape~5e~/dep.ts",
        ),
        (
            "c:/src/c:/main.ts",
            "d:/generated",
            "d:/generated/c:/dep.ts",
        ),
    ] {
        t.run(source_file, || {
            let resolver = new_test_resolver(
                &[
                    (source_file, ""),
                    (target_file, "export const value = 1;"),
                    ("^/dep.ts", "export const wrong = 1;"),
                    ("c:/dep.ts", "export const wrong = 1;"),
                ],
                true,
                "c:/",
                bundler_options_with_root_dirs(&["c:/src", target_root]),
            );
            let resolved = resolved_file(&resolver, "./dep", source_file, ModuleKind::ES_NEXT);
            if resolved.as_deref() != Some(target_file) {
                return Err(format!(
                    "resolved file = {resolved:?}, expected {target_file:?}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:572 TestRootDirsPreservesRelativeDirectoryIntent (ts#64159)
#[test]
fn test_root_dirs_preserves_relative_directory_intent() {
    let mut t = Subtests::new("TestRootDirsPreservesRelativeDirectoryIntent");
    #[rustfmt::skip]
    let tests: &[(&str, &str, &str, &str, &str)] = &[
        ("disk to disk", "c:/src", "c:/src/^/main.ts", "d:/generated", "d:/generated/^/pkg/index.ts"),
        ("disk to dynamic", "c:/src", "c:/src/^/main.ts", "^/~ts-uri~/custom/ts-nul-authority/generated", "^/~ts-uri~/custom/ts-nul-authority/generated/~ts-uri-escape~5e~/pkg/index.ts"),
        ("empty suffix to dynamic", "c:/src", "c:/src/main.ts", "^/~ts-uri~/custom/ts-nul-authority/generated", "^/~ts-uri~/custom/ts-nul-authority/generated/index.ts"),
        ("empty suffix to disk", "^/~ts-uri~/custom/ts-nul-authority/src", "^/~ts-uri~/custom/ts-nul-authority/src/main.ts", "d:/generated", "d:/generated/index.ts"),
        ("literal empty segment to dynamic", "^/~ts-uri~/custom/ts-nul-authority/src", "^/~ts-uri~/custom/ts-nul-authority/src/~ts-uri-escape~~/main.ts", "^/~ts-uri~/custom/ts-nul-authority/generated", "^/~ts-uri~/custom/ts-nul-authority/generated/~ts-uri-escape~~/index.ts"),
    ];
    for &(name, source_root, source_file, target_root, target_file) in tests {
        t.run(name, || {
            let resolver = new_test_resolver(
                &[
                    (source_file, ""),
                    (target_file, "export const value = 1;"),
                    ("^/pkg/index.ts", "export const wrong = 1;"),
                    ("d:/generated.ts", "export const wrong = 1;"),
                ],
                true,
                "c:/",
                CompilerOptions {
                    module: ModuleKind::COMMON_JS,
                    ..bundler_options_with_root_dirs(&[source_root, target_root])
                },
            );
            let module_name =
                if name.contains("empty suffix") || name == "literal empty segment to dynamic" {
                    "./"
                } else {
                    "./pkg/"
                };
            let resolved =
                resolved_file(&resolver, module_name, source_file, ModuleKind::COMMON_JS);
            if resolved.as_deref() != Some(target_file) {
                return Err(format!(
                    "resolved file = {resolved:?}, expected {target_file:?}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:882 TestDynamicExportPatternEntrypointUsesLogicalName (ts#64159)
#[test]
fn test_dynamic_export_pattern_entrypoint_uses_logical_name() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const PACKAGE_DIRECTORY: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg";
    let mut t = Subtests::new("TestDynamicExportPatternEntrypointUsesLogicalName");
    #[rustfmt::skip]
    let tests: &[(&str, &str, &str, &str)] = &[
        ("logical wildcard match", r#"{"name":"Pkg","exports":{"./*":"./*.d.ts"}}"#, "Pkg/~ts-uri-escape~value", "Pkg/~ts-uri-spec~7e74732d7572692d6573636170657e76616c7565~"),
        ("reserved target pattern", r#"{"name":"Pkg","exports":{"./*":"./~ts-uri-escape~*.d.ts"}}"#, "Pkg/value", "Pkg/value"),
        ("reserved wildcard with trailer", r#"{"name":"Pkg","exports":{"./*":"./*-impl.d.ts"}}"#, "Pkg/~ts-uri-escape~value", "Pkg/~ts-uri-spec~7e74732d7572692d6573636170657e76616c7565~"),
    ];
    for &(name, package_json, import_name, module_specifier) in tests {
        t.run(name, || {
            let target_file = if name == "reserved wildcard with trailer" {
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/~ts-uri-escape~7e74732d7572692d6573636170657e76616c75652d696d706c~.d.ts"
            } else {
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/~ts-uri-escape~7e74732d7572692d6573636170657e76616c7565~.d.ts"
            };
            let package_json_file = format!("{PACKAGE_DIRECTORY}/package.json");
            let resolver = new_dynamic_resolver(
                &[
                    (SOURCE_FILE, ""),
                    (&package_json_file, package_json),
                    (target_file, "export const value: number;"),
                ],
                (*bundler_options()).clone(),
            );
            if resolved_file(&resolver, import_name, SOURCE_FILE, ModuleKind::ES_NEXT).is_none() {
                return Err("expected dynamic package export to resolve".to_string());
            }
            let entrypoints = entrypoint_specifiers(&resolver, PACKAGE_DIRECTORY, "Pkg", false)?;
            if entrypoints.len() != 1 {
                return Err(format!(
                    "entrypoint count = {}, expected 1",
                    entrypoints.len()
                ));
            }
            if entrypoints[0] != module_specifier {
                return Err(format!(
                    "module specifier = {:?}, expected {module_specifier:?}",
                    entrypoints[0]
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:1017 TestDynamicEntrypointsEncodePhysicalPackageNameAndRootLikePath (ts#64159)
#[test]
fn test_dynamic_entrypoints_encode_physical_package_name_and_root_like_path() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const PHYSICAL_PACKAGE_NAME: &str =
        "~ts-uri-escape~7e74732d7572692d6573636170657e706b672e6a73~";
    const SOURCE_PACKAGE_NAME: &str = "~ts-uri-spec~7e74732d7572692d6573636170657e706b672e6a73~";
    let package_directory =
        format!("^/~ts-uri~/custom/ts-nul-authority/node_modules/{PHYSICAL_PACKAGE_NAME}");
    let target_file = format!("{package_directory}/~ts-uri-escape~633a~/value.d.ts");
    let module_specifier = format!("{SOURCE_PACKAGE_NAME}/~ts-uri-spec~633a~/value.d.ts");
    let package_json_file = format!("{package_directory}/package.json");
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (&package_json_file, r#"{"name":"~ts-uri-escape~pkg.js"}"#),
            (&target_file, "export const value: number;"),
        ],
        (*bundler_options()).clone(),
    );
    let _ =
        resolver.resolve_module_name(SOURCE_PACKAGE_NAME, SOURCE_FILE, ModuleKind::ES_NEXT, None);
    let entrypoints =
        entrypoint_specifiers(&resolver, &package_directory, PHYSICAL_PACKAGE_NAME, true).unwrap();
    assert!(
        entrypoints.len() == 1 && entrypoints[0] == module_specifier,
        "entrypoints = {entrypoints:?}, expected {module_specifier:?}"
    );
    let resolved = resolved_file(
        &resolver,
        &module_specifier,
        SOURCE_FILE,
        ModuleKind::ES_NEXT,
    );
    assert_eq!(
        resolved.as_deref(),
        Some(target_file.as_str()),
        "generated module specifier resolved to {resolved:?}"
    );
}

/// The shared body of the tests that resolve `module_specifier` in a
/// dynamic package `Pkg` with `package_json`, then expect one entrypoint
/// whose specifier is `module_specifier` (Go resolver_test.go:852, :900,
/// :1032).
fn assert_single_dynamic_entrypoint(
    source_file: &str,
    package_directory: &str,
    package_json: &str,
    target_file: &str,
    module_specifier: &str,
) {
    let package_json_file = format!("{package_directory}/package.json");
    let resolver = new_dynamic_resolver(
        &[
            (source_file, ""),
            (&package_json_file, package_json),
            (target_file, "export const value: number;"),
        ],
        (*bundler_options()).clone(),
    );
    assert!(
        resolved_file(
            &resolver,
            module_specifier,
            source_file,
            ModuleKind::ES_NEXT
        )
        .is_some(),
        "expected {module_specifier:?} to resolve"
    );
    let entrypoints = entrypoint_specifiers(&resolver, package_directory, "Pkg", false).unwrap();
    assert!(
        entrypoints.len() == 1 && entrypoints[0] == module_specifier,
        "entrypoints = {entrypoints:?}, expected {module_specifier:?}"
    );
}

// Go: module/resolver_test.go:1073 TestDynamicExportPatternPreservesStaticSourcePrefix (ts#64159)
#[test]
fn test_dynamic_export_pattern_preserves_static_source_prefix() {
    const PACKAGE_DIRECTORY: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg";
    assert_single_dynamic_entrypoint(
        "^/~ts-uri~/custom/ts-nul-authority/src/main.ts",
        PACKAGE_DIRECTORY,
        r#"{"name":"Pkg","exports":{"./~ts-uri-escape~prefix/*":"./*.d.ts"}}"#,
        &format!("{PACKAGE_DIRECTORY}/foo.d.ts"),
        "Pkg/~ts-uri-escape~prefix/foo",
    );
}

// Go: module/resolver_test.go:1121 TestDynamicExportPatternKeepsPackageForRootLikeMatch (ts#64159)
#[test]
fn test_dynamic_export_pattern_keeps_package_for_root_like_match() {
    const PACKAGE_DIRECTORY: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg";
    assert_single_dynamic_entrypoint(
        "^/~ts-uri~/custom/ts-nul-authority/src/main.ts",
        PACKAGE_DIRECTORY,
        r#"{"name":"Pkg","exports":{"./*":"./*.d.ts"}}"#,
        &format!("{PACKAGE_DIRECTORY}/~ts-uri-escape~633a~/value.d.ts"),
        "Pkg/~ts-uri-spec~633a~/value",
    );
}

// Go: module/resolver_test.go:1253 TestDynamicExportPatternUnderExceptionalParent (ts#64159)
#[test]
fn test_dynamic_export_pattern_under_exceptional_parent() {
    const PACKAGE_DIRECTORY: &str =
        "^/~ts-uri~/custom/ts-nul-authority/work/~ts-uri-escape~2e2e~/node_modules/Pkg";
    assert_single_dynamic_entrypoint(
        "^/~ts-uri~/custom/ts-nul-authority/work/~ts-uri-escape~2e2e~/src/main.ts",
        PACKAGE_DIRECTORY,
        r#"{"name":"Pkg","exports":{"./*":"./*.d.ts"}}"#,
        &format!("{PACKAGE_DIRECTORY}/foo.d.ts"),
        "Pkg/foo",
    );
}

// Go: module/resolver_test.go:1169 TestDynamicEntrypointsPreserveCaseDistinctFiles (ts#64159)
#[test]
fn test_dynamic_entrypoints_preserve_case_distinct_files() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const PACKAGE_DIRECTORY: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg";
    // Go caseInsensitiveViewFS (resolver_test.go:35): a case-sensitive map
    // that reports a case-insensitive file system.
    let fs = wrapvfs_wrap(
        vfstest::from_map(
            [
                (SOURCE_FILE, ""),
                (
                    "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/package.json",
                    r#"{"name":"Pkg","types":"Foo.d.ts"}"#,
                ),
                (
                    "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/Foo.d.ts",
                    "export const upper: number;",
                ),
                (
                    "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/foo.d.ts",
                    "export const lower: number;",
                ),
            ],
            true,
        ),
        Replacements {
            use_case_sensitive_file_names: Some(Box::new(|| false)),
            ..Default::default()
        },
    );
    let resolver = new_resolver_over(fs, DYNAMIC_ROOT, (*bundler_options()).clone());
    let _ = resolver.resolve_module_name("Pkg", SOURCE_FILE, ModuleKind::ES_NEXT, None);
    let entrypoints = entrypoint_specifiers(&resolver, PACKAGE_DIRECTORY, "Pkg", true).unwrap();
    assert_eq!(entrypoints.len(), 2, "entrypoints = {entrypoints:?}");
}

// Go: module/resolver_test.go:1213 TestDiskExportPatternKeepsReservedPrefixLiteral (ts#64159)
#[test]
fn test_disk_export_pattern_keeps_reserved_prefix_literal() {
    let resolver = new_test_resolver(
        &[
            ("/repo/src/main.ts", ""),
            (
                "/repo/node_modules/pkg/package.json",
                r#"{"name":"pkg","exports":{"./*":"./*.d.ts"}}"#,
            ),
            (
                "/repo/node_modules/pkg/~ts-uri-escape~666f6f~.d.ts",
                "export const value: number;",
            ),
        ],
        true,
        "/repo",
        (*bundler_options()).clone(),
    );
    assert!(
        resolved_file(
            &resolver,
            "pkg/~ts-uri-escape~666f6f~",
            "/repo/src/main.ts",
            ModuleKind::ES_NEXT
        )
        .is_some(),
        "expected disk package export to resolve"
    );
    let entrypoints =
        entrypoint_specifiers(&resolver, "/repo/node_modules/pkg", "pkg", false).unwrap();
    assert!(
        entrypoints.len() == 1 && entrypoints[0] == "pkg/~ts-uri-escape~666f6f~",
        "entrypoints = {entrypoints:?}, expected literal reserved-prefix entrypoint"
    );
}

// Go: module/resolver_test.go:1302 TestDynamicExportPatternWithEmptyMatch (ts#64159)
#[test]
fn test_dynamic_export_pattern_with_empty_match() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const PACKAGE_DIRECTORY: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg";
    const TARGET_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/index.d.ts";
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/package.json",
                r#"{"name":"Pkg","exports":{"./foo/*":"./index*.d.ts"}}"#,
            ),
            (TARGET_FILE, "export const value: number;"),
        ],
        (*bundler_options()).clone(),
    );
    assert!(
        resolved_file(&resolver, "Pkg/foo/", SOURCE_FILE, ModuleKind::ES_NEXT).is_some(),
        "expected empty wildcard package export to resolve"
    );
    let entrypoints = entrypoint_specifiers(&resolver, PACKAGE_DIRECTORY, "Pkg", false).unwrap();
    assert_eq!(entrypoints.len(), 1, "entrypoints = {entrypoints:?}");
    let generated = &entrypoints[0];
    let resolved = resolved_file(&resolver, generated, SOURCE_FILE, ModuleKind::ES_NEXT);
    assert_eq!(
        resolved.as_deref(),
        Some(TARGET_FILE),
        "generated module specifier {generated:?} resolved to {resolved:?}"
    );
}

// Go: module/resolver_test.go:1359 TestUnaddressableEmptyExportPatternIsNotAnEntrypoint (ts#64159)
#[test]
fn test_unaddressable_empty_export_pattern_is_not_an_entrypoint() {
    const SOURCE_FILE: &str = "^/~ts-uri~/custom/ts-nul-authority/src/main.ts";
    const PACKAGE_DIRECTORY: &str = "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg";
    let resolver = new_dynamic_resolver(
        &[
            (SOURCE_FILE, ""),
            (
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/package.json",
                r#"{"name":"Pkg","exports":{"./*":"./index*.d.ts"}}"#,
            ),
            (
                "^/~ts-uri~/custom/ts-nul-authority/node_modules/Pkg/index.d.ts",
                "export const value: number;",
            ),
        ],
        (*bundler_options()).clone(),
    );
    let _ = resolver.resolve_module_name("Pkg", SOURCE_FILE, ModuleKind::ES_NEXT, None);
    let entrypoints = entrypoint_specifiers(&resolver, PACKAGE_DIRECTORY, "Pkg", false).unwrap();
    assert!(
        entrypoints.is_empty(),
        "entrypoints = {entrypoints:?}, expected unaddressable empty wildcard match to be omitted"
    );
}

// Go: module/resolver_test.go:1421 TestResolveModuleNameBlockedByNullExport (ts#64159)
#[test]
fn test_resolve_module_name_blocked_by_null_export() {
    let resolver = new_test_resolver(
        &[
            (
                "/repo/node_modules/pkg/package.json",
                r#"{"name":"pkg","exports":{".":null}}"#,
            ),
            ("/repo/src/file.ts", ""),
        ],
        true,
        "/repo",
        (*bundler_options()).clone(),
    );
    let (resolved, _, _) =
        resolver.resolve_module_name("pkg", "/repo/src/file.ts", ModuleKind::ES_NEXT, None);
    assert!(
        !resolved.is_resolved(),
        "expected null export to remain unresolved, got {:?}",
        resolved.resolved_file_name
    );
    assert_eq!(
        resolved.resolved_path.as_str(),
        "",
        "unresolved module has a resolved path"
    );
}

/// A second resolution that a wrapped FS runs inside a `FileExists` call.
type Nested = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

// Go: module/resolver_test.go:1556 TestResolveModuleNameTrailingSlashRace
/// Regression test for https://github.com/microsoft/typescript-go/issues/3526.
///
/// Two goroutines resolve the same package via specifiers that differ only by
/// a trailing slash (`pkg` and `pkg/`). A blocking FS holds both at the
/// `FileExists` check for `package.json` — *after* each has confirmed a
/// `package.json` info-cache miss but *before* either has called `Set`. When
/// released, both proceed to `LoadOrStore` and one of them loses. See the Go
/// file for the full description.
// PORT: the Rust resolver is single-threaded (`Rc`), so there are no
// goroutines. The Go interleaving is made on one thread instead: the first
// `FileExists` of `package.json` (from `pkg`) runs the whole `pkg/`
// resolution inside it. That one also misses the info cache, reaches
// `FileExists`, and sets its entry first; then the `pkg` resolution sets its
// own entry and gets the other one back, as the Go loser does.
#[test]
fn test_resolve_module_name_trailing_slash_race() {
    const PKG_JSON_PATH: &str = "/repo/node_modules/pkg/package.json";
    let files = [
        // `types` points at a file that is not discoverable through any
        // fallback path: there is no `index.*` and no `main`. The only way
        // to resolve `pkg` (or `pkg/`) is via the package.json `types` field
        // inside `loadNodeModuleFromDirectoryWorker`, which is exactly the
        // step that the bug skips when `candidate` and
        // `packageInfo.PackageDirectory` mismatch.
        (
            PKG_JSON_PATH,
            r#"{"name":"pkg","types":"./typings/index.d.ts"}"#,
        ),
        (
            "/repo/node_modules/pkg/typings/index.d.ts",
            "export const x: number;",
        ),
        // Distinct containing files so each `ResolveModuleName` call has a
        // unique module-resolution-cache key.
        ("/repo/src/a/file.ts", ""),
        ("/repo/src/b/file.ts", ""),
    ];
    let inner = vfstest::from_map(files, true);
    let nested: Nested = Rc::new(RefCell::new(None));
    let arrived = Rc::new(Cell::new(0));
    let fs = {
        let inner = Rc::clone(&inner);
        let nested = Rc::clone(&nested);
        let arrived = Rc::clone(&arrived);
        wrapvfs_wrap(
            Rc::clone(&inner),
            Replacements {
                file_exists: Some(Box::new(move |path: &str| {
                    if path == PKG_JSON_PATH {
                        arrived.set(arrived.get() + 1);
                        let next = nested.borrow_mut().take();
                        if let Some(next) = next {
                            next();
                        }
                    }
                    inner.file_exists(path)
                })),
                ..Default::default()
            },
        )
    };
    let resolver = Rc::new(new_repo_resolver(fs));

    let second: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
    {
        let resolver: Weak<DefaultResolver> = Rc::downgrade(&resolver);
        let second = Rc::clone(&second);
        *nested.borrow_mut() = Some(Box::new(move || {
            let resolver = resolver.upgrade().expect("resolver");
            second.set(Some(resolves(&resolver, "pkg/", "/repo/src/b/file.ts")));
        }));
    }
    let first = resolves(&resolver, "pkg", "/repo/src/a/file.ts");

    // Both resolutions reached the FileExists gate.
    assert_eq!(arrived.get(), 2, "FileExists gate arrivals");
    let mut errors = Vec::new();
    if !first {
        errors.push("\"pkg\" failed to resolve".to_string());
    }
    if second.get() != Some(true) {
        errors.push("\"pkg/\" failed to resolve".to_string());
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

// Go: module/resolver_test.go:1631 TestResolveSubpathNilContentsRace
/// Regression test for https://github.com/microsoft/typescript-go/issues/1290.
///
/// Two goroutines resolve `pkg/sub` concurrently. Both miss the package.json
/// info-cache for the root package directory. A `flipFileExistsFS` forces the
/// first goroutine's `FileExists` to return false (simulating the file not yet
/// being visible), so it stores a nil-Contents cache entry. The second
/// goroutine's `FileExists` returns true, but its `Set` call (`LoadOrStore`)
/// returns the first goroutine's nil-Contents entry. Without the `Exists()`
/// guard on the `typesVersions` lookup, `packageInfo.Contents.GetVersionPaths`
/// dereferences nil and panics. With the guard the nil-Contents entry is safely
/// skipped.
// PORT: single-threaded, as in the test above. The outer resolution (from
// `b`) is the Go second goroutine: its `FileExists` runs the whole inner
// resolution (from `a`, the Go first goroutine) before it returns. The inner
// one's `FileExists` returns false and it sets the nil-Contents entry first;
// then the outer one sees true, reads the file and gets that entry back from
// its `Set`, as in Go.
#[test]
fn test_resolve_subpath_nil_contents_race() {
    const ROOT_PKG_JSON: &str = "/repo/node_modules/pkg/package.json";
    let files = [
        (ROOT_PKG_JSON, r#"{"name":"pkg","version":"1.0.0"}"#),
        (
            "/repo/node_modules/pkg/sub/index.d.ts",
            "export declare const sub: number;",
        ),
        ("/repo/node_modules/pkg/sub/index.js", "exports.sub = 1;"),
        ("/repo/src/a/file.ts", ""),
        ("/repo/src/b/file.ts", ""),
    ];
    let inner = vfstest::from_map(files, true);
    let nested: Nested = Rc::new(RefCell::new(None));
    let call_count = Rc::new(Cell::new(0));
    let fs = {
        let inner = Rc::clone(&inner);
        let nested = Rc::clone(&nested);
        let call_count = Rc::clone(&call_count);
        wrapvfs_wrap(
            Rc::clone(&inner),
            Replacements {
                file_exists: Some(Box::new(move |path: &str| {
                    if path == ROOT_PKG_JSON {
                        call_count.set(call_count.get() + 1);
                        let n = call_count.get();
                        if n == 1 {
                            // The outer (Go second) caller: the inner (Go
                            // first) caller runs and finishes first.
                            let next = nested.borrow_mut().take();
                            if let Some(next) = next {
                                next();
                            }
                            return inner.file_exists(path); // second caller: file is visible
                        }
                        if n == 2 {
                            return false; // first caller: simulate "file not yet visible"
                        }
                    }
                    inner.file_exists(path)
                })),
                ..Default::default()
            },
        )
    };
    let resolver = Rc::new(new_repo_resolver(fs));

    let first: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
    {
        let resolver: Weak<DefaultResolver> = Rc::downgrade(&resolver);
        let first = Rc::clone(&first);
        *nested.borrow_mut() = Some(Box::new(move || {
            let resolver = resolver.upgrade().expect("resolver");
            first.set(Some(resolves(&resolver, "pkg/sub", "/repo/src/a/file.ts")));
        }));
    }
    let panicked;
    let second = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resolves(&resolver, "pkg/sub", "/repo/src/b/file.ts")
    })) {
        Ok(resolved) => {
            panicked = false;
            resolved
        }
        Err(_) => {
            panicked = true;
            false
        }
    };

    assert!(
        !panicked,
        "resolver panicked due to nil Contents dereference in loadModuleFromSpecificNodeModulesDirectory"
    );
    assert!(call_count.get() >= 2, "both callers reached FileExists");
    assert_eq!(
        first.get(),
        Some(true),
        "\"/repo/src/a/file.ts\" failed to resolve pkg/sub"
    );
    assert!(second, "\"/repo/src/b/file.ts\" failed to resolve pkg/sub");
}

// Go: module/resolver_test.go:1716 TestNodeModulePackageRoot (ts#64544 renames
// TestParseNodeModuleFromPath)
#[test]
fn test_node_module_package_root() {
    let tests: &[(&str, &str, bool, &str)] = &[
        (
            "file in package",
            "/a/node_modules/b/lib/index.d.ts",
            false,
            "/a/node_modules/b",
        ),
        (
            "file in scoped package",
            "/a/node_modules/@scope/b/lib/index.d.ts",
            false,
            "/a/node_modules/@scope/b",
        ),
        (
            "folder subpath",
            "/a/node_modules/b/lib/File",
            true,
            "/a/node_modules/b",
        ),
        (
            "folder subpath scoped",
            "/a/node_modules/@scope/b/lib/File",
            true,
            "/a/node_modules/@scope/b",
        ),
        (
            "package root folder",
            "/a/node_modules/b",
            true,
            "/a/node_modules/b",
        ),
        (
            "scoped package root folder",
            "/a/node_modules/@scope/b",
            true,
            "/a/node_modules/@scope/b",
        ),
        // bump D apicb2: Go N' fed0bf24149f module/resolver_test.go:1510
        // expects "/a/node_modules" (parseNodeModulePackageRoot normalizes
        // the root with tspath.RootedDirectoryPathFromAbsolute, util.go:47).
        (
            "package root interpreted as file",
            "/a/node_modules/b",
            false,
            "/a/node_modules",
        ),
        (
            "scoped package root interpreted as file",
            "/a/node_modules/@scope/b",
            false,
            "/a/node_modules/@scope",
        ),
        // A bare scope directory has no package name; must not panic (https://github.com/microsoft/typescript-go/issues/4373).
        (
            "scope-only folder",
            "/a/node_modules/@scope",
            true,
            "/a/node_modules/@scope",
        ),
        (
            "types scope-only folder",
            "/a/node_modules/@types",
            true,
            "/a/node_modules/@types",
        ),
        ("not in node_modules", "/a/src/index.ts", false, ""),
    ];

    let mut t = Subtests::new("TestNodeModulePackageRoot");
    for &(name, path, is_folder, want) in tests {
        t.run(name, || {
            let got = if is_folder {
                node_module_package_root_for_directory(path)
            } else {
                node_module_package_root_for_file(path)
            };
            if got != want {
                return Err(format!(
                    "nodeModulesPackageRoot({path:?}, {is_folder}) = {got:?}, want {want:?}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: module/resolver_test.go:1762 TestResolvePeerDependencyNilContentsRace
/// Regression test for https://github.com/microsoft/typescript-go/issues/4478.
///
/// While resolving a package with peerDependencies, two goroutines look up the
/// peer package's package.json concurrently. A `flipFileExistsFS` forces the
/// first lookup to cache a nil-Contents entry and the second lookup to receive
/// that stale entry from `Set`. The resolver must not dereference the peer
/// package.json contents unless the entry actually exists.
// PORT: single-threaded, as in the tests above. The outer resolution (from
// `b`) is the Go second goroutine: its `FileExists` of the peer package.json
// runs the whole inner resolution (from `a`, the Go first goroutine) before
// it returns. The inner one's `FileExists` returns false and it sets the
// nil-Contents entry first; then the outer one sees true, reads the file and
// gets that entry back from its `Set`, as in Go.
#[test]
fn test_resolve_peer_dependency_nil_contents_race() {
    const PEER_PKG_JSON: &str = "/repo/node_modules/peer/package.json";
    let files = [
        (
            "/repo/node_modules/pkg/package.json",
            r#"{"name":"pkg","version":"1.0.0","types":"index.d.ts","peerDependencies":{"peer":"*"}}"#,
        ),
        (
            "/repo/node_modules/pkg/index.d.ts",
            "export declare const x: number;",
        ),
        (PEER_PKG_JSON, r#"{"name":"peer","version":"2.0.0"}"#),
        ("/repo/src/a/file.ts", ""),
        ("/repo/src/b/file.ts", ""),
    ];
    let inner = vfstest::from_map(files, true);
    let nested: Nested = Rc::new(RefCell::new(None));
    let call_count = Rc::new(Cell::new(0));
    let fs = {
        let inner = Rc::clone(&inner);
        let nested = Rc::clone(&nested);
        let call_count = Rc::clone(&call_count);
        wrapvfs_wrap(
            Rc::clone(&inner),
            Replacements {
                file_exists: Some(Box::new(move |path: &str| {
                    if path == PEER_PKG_JSON {
                        call_count.set(call_count.get() + 1);
                        let n = call_count.get();
                        if n == 1 {
                            // The outer (Go second) caller: the inner (Go
                            // first) caller runs and finishes first.
                            let next = nested.borrow_mut().take();
                            if let Some(next) = next {
                                next();
                            }
                            return inner.file_exists(path); // second caller: file is visible
                        }
                        if n == 2 {
                            return false; // first caller: simulate "file not yet visible"
                        }
                    }
                    inner.file_exists(path)
                })),
                ..Default::default()
            },
        )
    };
    let resolver = Rc::new(new_repo_resolver(fs));

    let first: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
    {
        let resolver: Weak<DefaultResolver> = Rc::downgrade(&resolver);
        let first = Rc::clone(&first);
        *nested.borrow_mut() = Some(Box::new(move || {
            let resolver = resolver.upgrade().expect("resolver");
            first.set(Some(resolves(&resolver, "pkg", "/repo/src/a/file.ts")));
        }));
    }
    let panicked;
    let second = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resolves(&resolver, "pkg", "/repo/src/b/file.ts")
    })) {
        Ok(resolved) => {
            panicked = false;
            resolved
        }
        Err(_) => {
            panicked = true;
            false
        }
    };

    assert!(
        !panicked,
        "resolver panicked due to nil Contents dereference in readPackageJsonPeerDependencies"
    );
    assert!(call_count.get() >= 2, "both callers reached FileExists");
    assert_eq!(
        first.get(),
        Some(true),
        "\"/repo/src/a/file.ts\" failed to resolve pkg"
    );
    assert!(second, "\"/repo/src/b/file.ts\" failed to resolve pkg");
}

/// `directoryExists` gets each peer package directory with no trailing
/// separator (`df62e89d6`, ts#64159): Go N' fed0bf24149f looks it up with
/// `nodeModules.ResolveDirectory(...)` (module/resolver.go:2074), a
/// `RootedDirectoryPath`, which has none. The API's callback file system
/// passes the path on to the client as it is.
// PORT: no Go counterpart.
#[test]
fn test_peer_dependency_directory_has_no_trailing_separator() {
    let inner = vfstest::from_map(
        [
            (
                "/repo/node_modules/pkg/package.json",
                r#"{"name":"pkg","version":"1.0.0","types":"index.d.ts","peerDependencies":{"peer":"*"}}"#,
            ),
            (
                "/repo/node_modules/pkg/index.d.ts",
                "export declare const x: number;",
            ),
            (
                "/repo/node_modules/peer/package.json",
                r#"{"name":"peer","version":"2.0.0"}"#,
            ),
            ("/repo/src/file.ts", ""),
        ],
        true,
    );
    let calls: Rc<RefCell<Vec<String>>> = Rc::default();
    let fs = {
        let inner = Rc::clone(&inner);
        let calls = Rc::clone(&calls);
        wrapvfs_wrap(
            Rc::clone(&inner),
            Replacements {
                directory_exists: Some(Box::new(move |path: &str| {
                    calls.borrow_mut().push(path.to_string());
                    inner.directory_exists(path)
                })),
                ..Default::default()
            },
        )
    };
    let resolver = new_repo_resolver(fs);
    assert!(resolves(&resolver, "pkg", "/repo/src/file.ts"));
    let calls = calls.borrow();
    assert!(
        calls.iter().any(|path| path == "/repo/node_modules/peer"),
        "{calls:?}"
    );
    assert!(
        !calls.iter().any(|path| path == "/repo/node_modules/peer/"),
        "{calls:?}"
    );
}

// ---------------------------------------------------------------------------
// module/staticresolver_test.go
// ---------------------------------------------------------------------------

// Go: module/staticresolver_test.go:12 TestStaticResolver
#[test]
fn test_static_resolver() {
    let fs = vfstest::from_map(
        [
            (
                "/repo/node_modules/fallback/package.json",
                r#"{"name":"fallback","types":"index.d.ts"}"#,
            ),
            ("/repo/node_modules/fallback/index.d.ts", "export {};"),
        ],
        true,
    );
    let host: Rc<dyn ResolutionHost> = Rc::new(ResolutionHostStub {
        fs,
        cwd: "/repo".to_string(),
    });
    let fallback: Rc<dyn Resolver> = Rc::new(new_resolver(ResolverOptions {
        host: Some(host),
        compiler_options: Some(Arc::new(CompilerOptions {
            module: ModuleKind::ES_NEXT,
            module_resolution: ModuleResolutionKind::BUNDLER,
            ..Default::default()
        })),
        ..Default::default()
    }));
    let esm = ResolutionMode::ESM;
    let resolved = |resolved_file_name: &str| {
        Some(Arc::new(ts_goport::program::ResolvedModule {
            resolved_file_name: resolved_file_name.to_string(),
            ..Default::default()
        }))
    };
    let resolutions = new_static_resolutions(
        &[
            StaticResolutionEntry {
                module_name: "provided".to_string(),
                result: resolved("/global.d.ts"),
                ..Default::default()
            },
            StaticResolutionEntry {
                module_name: "provided".to_string(),
                containing_directory: "/repo/src".to_string(),
                result: resolved("/directory.d.ts"),
                ..Default::default()
            },
            StaticResolutionEntry {
                module_name: "provided".to_string(),
                resolution_mode: Some(esm),
                result: resolved("/esm.d.ts"),
                ..Default::default()
            },
            StaticResolutionEntry {
                module_name: "provided".to_string(),
                containing_directory: "/repo/src".to_string(),
                resolution_mode: Some(esm),
                result: resolved("/directory-esm.d.ts"),
            },
            StaticResolutionEntry {
                module_name: "unresolved".to_string(),
                ..Default::default()
            },
        ],
        true,
        "/repo",
        true,
    )
    .unwrap_or_else(|err| panic!("unexpected error: {}", err.error()));
    let resolver = new_static_resolver(fallback, Rc::new(resolutions));

    struct Test {
        name: &'static str,
        containing_file: &'static str,
        mode: ResolutionMode,
        resolved_file_name: &'static str,
    }
    let tests = [
        Test {
            name: "provided",
            containing_file: "/repo/src/index.ts",
            mode: ResolutionMode::ESM,
            resolved_file_name: "/directory-esm.d.ts",
        },
        Test {
            name: "provided",
            containing_file: "/repo/src/index.ts",
            mode: ResolutionMode::COMMON_JS,
            resolved_file_name: "/directory.d.ts",
        },
        Test {
            name: "provided",
            containing_file: "/repo/other/index.ts",
            mode: ResolutionMode::ESM,
            resolved_file_name: "/esm.d.ts",
        },
        Test {
            name: "provided",
            containing_file: "/repo/other/index.ts",
            mode: ResolutionMode::COMMON_JS,
            resolved_file_name: "/global.d.ts",
        },
        Test {
            name: "fallback",
            containing_file: "/repo/src/index.ts",
            mode: ResolutionMode::ESM,
            resolved_file_name: "/repo/node_modules/fallback/index.d.ts",
        },
        Test {
            name: "unresolved",
            containing_file: "/repo/src/index.ts",
            mode: ResolutionMode::ESM,
            resolved_file_name: "",
        },
    ];
    for test in &tests {
        let (result, _, err) =
            resolver.resolve_module_name(test.name, test.containing_file, test.mode, None);
        if let Some(err) = err {
            panic!("unexpected error: {}", err.error());
        }
        if test.resolved_file_name.is_empty() {
            assert!(
                result.is_none(),
                "{} from {}: expected no result",
                test.name,
                test.containing_file
            );
        } else {
            assert_eq!(
                result.map(|result| result.resolved_file_name.clone()),
                Some(test.resolved_file_name.to_string()),
                "{} from {}",
                test.name,
                test.containing_file
            );
        }
    }
}

// ---------------------------------------------------------------------------
// modulespecifiers/specifiers_test.go
// ---------------------------------------------------------------------------

// Go: modulespecifiers/specifiers_test.go:98 mockModuleSpecifierGenerationHost
struct MockModuleSpecifierGenerationHost {
    current_dir: String,
    // tsgo#4712
    content_mapper_extensions: Vec<String>,
    use_case_sensitive_file_names: bool,
    symlink_cache: Option<Arc<KnownSymlinks>>,
    // ts#64159 (specifiers_test.go:16): `existing_files` None means every
    // file exists.
    existing_files: Option<Vec<String>>,
    file_exists_calls: RefCell<Vec<String>>,
    // Not in Go's mock (empty there): the global typings cache location and
    // the redirect targets of the followups76 probe host (`f76Host`, which
    // embeds Go's mock and answers these two).
    global_typings_cache_location: String,
    redirect_targets: Vec<String>,
}

impl MockModuleSpecifierGenerationHost {
    // Go: specifiers_test.go:131 ContentMapperExtensionForFileName (tsgo#4712, ts#65047)
    fn longest_content_mapper_extension(&self, file_name: &str) -> String {
        tspath::get_longest_extension_from_path(
            file_name,
            &self.content_mapper_extensions,
            !self.use_case_sensitive_file_names,
        )
    }
}

impl OutputPathsHost for MockModuleSpecifierGenerationHost {
    fn common_source_directory(&self) -> String {
        self.current_dir.clone()
    }
    fn get_current_directory(&self) -> String {
        self.current_dir.clone()
    }
    fn use_case_sensitive_file_names(&self) -> bool {
        self.use_case_sensitive_file_names
    }
    // tsgo#4712, ts#65047
    fn content_mapper_extension_for_file_name(&self, file_name: &str) -> String {
        self.longest_content_mapper_extension(file_name)
    }
    // Go: specifiers_test.go:135 ContentMapperExtensionRewrites (ts#64581)
    fn content_mapper_extension_rewrites(&self) -> Vec<ExtensionRewrite> {
        Vec::new()
    }
}

impl ModuleSpecifierGenerationHost for MockModuleSpecifierGenerationHost {
    fn get_symlink_cache(&self) -> Option<Arc<KnownSymlinks>> {
        self.symlink_cache.clone()
    }
    fn common_source_directory(&self) -> String {
        self.current_dir.clone()
    }
    fn content_mapper_extension_for_file_name(&self, file_name: &str) -> String {
        self.longest_content_mapper_extension(file_name)
    }
    // Go: specifiers_test.go:135 ContentMapperExtensionRewrites (ts#64581)
    fn content_mapper_extension_rewrites(&self) -> Vec<ExtensionRewrite> {
        Vec::new()
    }
    fn get_global_typings_cache_location(&self) -> String {
        self.global_typings_cache_location.clone()
    }
    fn use_case_sensitive_file_names(&self) -> bool {
        self.use_case_sensitive_file_names
    }
    fn get_current_directory(&self) -> String {
        self.current_dir.clone()
    }
    fn get_project_reference_from_source(
        &self,
        _path: &Path,
    ) -> Option<Arc<SourceOutputAndProjectReference>> {
        None
    }
    fn get_redirect_targets(&self, _path: &Path) -> Vec<String> {
        self.redirect_targets.clone()
    }
    fn get_source_of_project_reference_if_output_included(&self, file: Node) -> String {
        ts_goport::ast::source_file_file_name(file).to_string()
    }
    // Go: modulespecifiers/specifiers_test.go:151 FileExists
    fn file_exists(&self, path: &str) -> bool {
        self.file_exists_calls.borrow_mut().push(path.to_string());
        if let Some(existing_files) = &self.existing_files {
            return existing_files.iter().any(|f| f == path);
        }
        true // Mock implementation
    }
    fn get_nearest_ancestor_directory_with_package_json(&self, _dirname: &str) -> String {
        String::new()
    }
    fn get_package_json_info(&self, _pkg_json_path: &str) -> Option<Arc<InfoCacheEntry>> {
        None
    }
    fn get_default_resolution_mode_for_file(&self, _file: Node) -> ResolutionMode {
        ResolutionMode::NONE
    }
    fn get_resolved_module_from_module_specifier(
        &self,
        _file: Node,
        _module_specifier: Node,
    ) -> Option<ResolvedModule> {
        None
    }
    fn get_mode_for_usage_location(&self, _file: Node, _module_specifier: Node) -> ResolutionMode {
        ResolutionMode::NONE
    }
    fn as_output_paths_host(&self) -> &dyn OutputPathsHost {
        self
    }
}

fn mock_host(symlink_cache: KnownSymlinks) -> MockModuleSpecifierGenerationHost {
    MockModuleSpecifierGenerationHost {
        current_dir: "/project".to_string(),
        content_mapper_extensions: Vec::new(),
        use_case_sensitive_file_names: true,
        symlink_cache: Some(Arc::new(symlink_cache)),
        existing_files: None,
        file_exists_calls: RefCell::new(Vec::new()),
        global_typings_cache_location: String::new(),
        redirect_targets: Vec::new(),
    }
}

// Go: modulespecifiers/specifiers_test.go:179 TestGetEachFileNameOfModule
#[test]
fn test_get_each_file_name_of_module() {
    // (name, importingFile, importedFile, preferSymlinks, expectedCount, expectedPaths)
    #[rustfmt::skip]
    let tests: &[(&str, &str, &str, bool, usize, Option<&[&str]>)] = &[
        ("basic file path", "/project/src/main.ts", "/project/lib/utils.ts", false, 1, Some(&["/project/lib/utils.ts"])),
        ("symlink preference false", "/project/src/main.ts", "/project/lib/utils.ts", false, 1, None),
        ("symlink preference true", "/project/src/main.ts", "/project/lib/utils.ts", true, 1, None),
        // Should return 1 because there's no better option (all paths are ignored)
        ("ignored path with no alternatives", "/project/src/main.ts", "/project/node_modules/.pnpm/file.ts", false, 1, None),
    ];
    let mut t = Subtests::new("TestGetEachFileNameOfModule");
    for &(name, importing_file, imported_file, prefer_symlinks, expected_count, expected_paths) in
        tests
    {
        t.run(name, || {
            let host = mock_host(KnownSymlinks::new("/project", true));

            let result =
                get_each_file_name_of_module(importing_file, imported_file, &host, prefer_symlinks);

            let mut errors = Vec::new();
            if result.len() != expected_count {
                errors.push(format!(
                    "Expected {expected_count} paths, got {}",
                    result.len()
                ));
            }

            if let Some(expected_paths) = expected_paths {
                for (i, expected_path) in expected_paths.iter().enumerate() {
                    if i >= result.len() {
                        errors.push(format!(
                            "Expected path {i}: {expected_path}, but result has only {} paths",
                            result.len()
                        ));
                        continue;
                    }
                    if result[i].file_name != *expected_path {
                        errors.push(format!(
                            "Expected path {i} to be {expected_path}, got {}",
                            result[i].file_name
                        ));
                    }
                }
            }

            for (i, path) in result.iter().enumerate() {
                if path.file_name.is_empty() {
                    errors.push(format!("Path {i} has empty FileName"));
                }
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(errors.join("\n"))
            }
        });
    }
    t.finish();
}

// Go: modulespecifiers/specifiers_test.go:261 TestGetEachFileNameOfModuleWithSymlinks
#[test]
fn test_get_each_file_name_of_module_with_symlinks() {
    let mut symlink_cache = KnownSymlinks::new("/project", true);

    let symlink_path =
        tspath::to_path("/project/symlink", "/project", true).ensure_trailing_directory_separator();
    let real_directory = KnownDirectoryLink {
        real: "/real/path/".to_string(),
        real_path: tspath::to_path("/real/path", "/project", true)
            .ensure_trailing_directory_separator(),
        ..Default::default()
    };
    symlink_cache.set_directory("/project/symlink", symlink_path, Some(real_directory));
    // PORT: Go sets the directory on the host's cache after making the
    // host; the Rust host holds the cache in an `Rc`, so it is set first.
    let host = mock_host(symlink_cache);

    let result =
        get_each_file_name_of_module("/project/src/main.ts", "/real/path/file.ts", &host, true);

    // Should find the symlink path
    let found = result
        .iter()
        .any(|path| path.file_name == "/project/symlink/file.ts");

    assert!(
        found,
        "Expected to find symlink path /project/symlink/file.ts"
    );
}

// followups74 (R226 reviewer item 2): Go getEachFileNameOfModule
// (specifiers.go:311) stops at the importing file's own package by
// `CaseSensitivity.ContainsFilePath`, which compares an encoded dynamic name
// with case. On a case-insensitive host the importing file ".../real/main.ts"
// is not in the real directory ".../Real", so the symlink path is found;
// ".../Real/main.ts" is in it. Go answers from a probe with Go's mock host at
// 3e9236361fa9 (target/continuation-r97-goport/after226/followups74/goprobe).
#[test]
fn test_get_each_file_name_of_module_own_package_dynamic_name() {
    let real = "^/~ts-uri~/custom/authority/Real";
    let imported = format!("{real}/file.ts");
    let symlink_and_target = ["/project/symlink/file.ts", imported.as_str()];
    for (importing, want) in [
        (
            "^/~ts-uri~/custom/authority/real/main.ts",
            &symlink_and_target[..],
        ),
        (
            "^/~ts-uri~/custom/authority/Real/main.ts",
            &symlink_and_target[1..],
        ),
    ] {
        let mut symlink_cache = KnownSymlinks::new("/project", false);
        symlink_cache.set_directory(
            "/project/symlink",
            tspath::to_path("/project/symlink", "/project", false)
                .ensure_trailing_directory_separator(),
            Some(KnownDirectoryLink {
                real: format!("{real}/"),
                real_path: tspath::to_path(real, "/project", false)
                    .ensure_trailing_directory_separator(),
                ..Default::default()
            }),
        );
        let host = MockModuleSpecifierGenerationHost {
            use_case_sensitive_file_names: false,
            ..mock_host(symlink_cache)
        };
        let result = get_each_file_name_of_module(importing, &imported, &host, true);
        let names: Vec<&str> = result.iter().map(|path| path.file_name.as_str()).collect();
        assert_eq!(names, want, "{importing}");
    }
}

// followups76 (R228 reviewer item 9): Go getEachFileNameOfModule maps a
// target through a symlink only when it is below the real directory
// (`CaseSensitivity.RelativeFilePathFromDirectory`, specifiers.go:316),
// which compares an encoded dynamic name with case. On a case-insensitive
// host the redirect target ".../real/file.ts" is not below ".../Real", so
// it gets no symlink path; ".../Real/other.ts" does. Go answers from a probe
// with Go's mock host at 3e9236361fa9 (`TestF76SpecifiersProbe`, a host that
// adds redirect targets).
#[test]
fn test_get_each_file_name_of_module_symlink_targets_dynamic_name() {
    let real = "^/~ts-uri~/custom/authority/Real";
    let imported = format!("{real}/file.ts");
    for (redirect, want) in [
        (
            "^/~ts-uri~/custom/authority/real/file.ts",
            &[
                "/project/symlink/file.ts",
                "^/~ts-uri~/custom/authority/Real/file.ts",
                "^/~ts-uri~/custom/authority/real/file.ts",
            ][..],
        ),
        (
            "^/~ts-uri~/custom/authority/Real/other.ts",
            &[
                "/project/symlink/file.ts",
                "/project/symlink/other.ts",
                "^/~ts-uri~/custom/authority/Real/file.ts",
                "^/~ts-uri~/custom/authority/Real/other.ts",
            ][..],
        ),
    ] {
        let mut symlink_cache = KnownSymlinks::new("/project", false);
        symlink_cache.set_directory(
            "/project/symlink",
            tspath::to_path("/project/symlink", "/project", false)
                .ensure_trailing_directory_separator(),
            Some(KnownDirectoryLink {
                real: format!("{real}/"),
                real_path: tspath::to_path(real, "/project", false)
                    .ensure_trailing_directory_separator(),
                ..Default::default()
            }),
        );
        let host = MockModuleSpecifierGenerationHost {
            use_case_sensitive_file_names: false,
            redirect_targets: vec![redirect.to_string()],
            ..mock_host(symlink_cache)
        };
        let result = get_each_file_name_of_module("/project/main.ts", &imported, &host, true);
        let names: Vec<&str> = result.iter().map(|path| path.file_name.as_str()).collect();
        assert_eq!(names, want, "{redirect}");
    }
}

// Go: modulespecifiers/specifiers_test.go:292 TestModuleSpecifierContainsNodeModules (ts#64159
// renames TestContainsNodeModules; ContainsNodeModules is moduleSpecifierContainsNodeModules)
#[test]
fn test_module_specifier_contains_node_modules() {
    #[rustfmt::skip]
    let tests: &[(&str, &str, bool)] = &[
        ("contains node_modules", "/project/node_modules/lodash/index.js", true),
        ("does not contain node_modules", "/project/src/utils.ts", false),
        ("node_modules in middle", "/project/packages/node_modules/pkg/file.js", true),
        ("empty path", "", false),
    ];
    let mut t = Subtests::new("TestModuleSpecifierContainsNodeModules");
    for &(name, path, expected) in tests {
        t.run(name, || {
            let result = contains_node_modules(path);
            if result != expected {
                return Err(format!(
                    "moduleSpecifierContainsNodeModules({path:?}) = {result}, expected {expected}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Not a Go test: a guard for getLocalModuleSpecifier at specifiers.go:633.
// ts#64159 keeps `strings.HasPrefix(maybeNonRelative, "..")` there, so a
// `paths` result like "..lib/thing" loses to the relative path. Go N'
// (tsgo-oracle-fed0bf24149f) gives "../../lib/thing" for the auto-import fix
// and completion of this layout (config skeptic, LSP battery skp-dotdot).
#[test]
fn test_get_module_specifier_prefers_relative_over_dot_dot_paths_result() {
    use goport_cell::index_map::IndexMap;
    use ts_goport::modulespecifiers::{ModuleSpecifierOptions, get_module_specifier};

    let host = mock_host(KnownSymlinks::new("/project", true));
    let file = super::parsetestutil::parse_type_script("thingValue;\n", false /*jsx*/);
    // (paths key, expected specifier)
    let tests: &[(&str, &str)] = &[("..lib/*", "../../lib/thing"), ("@lib/*", "@lib/thing")];
    let mut t = Subtests::new("GetModuleSpecifierPathsKeyStartingWithDotDot");
    for &(key, expected) in tests {
        t.run(key, || {
            let mut paths = IndexMap::new();
            paths.insert(key.to_string(), Some(vec!["./src/lib/*".to_string()]));
            let options = CompilerOptions {
                module: ModuleKind::COMMON_JS,
                target: ScriptTarget::ES2020,
                paths: Some(paths),
                paths_base_path: "/project".to_string(),
                ..Default::default()
            };
            let got = get_module_specifier(
                &options,
                &host,
                file,
                "/project/src/a/b/index.ts",
                "",
                "/project/src/lib/thing.ts",
                ModuleSpecifierOptions::default(),
            );
            if got != expected {
                return Err(format!("got {got:?}, expected {expected:?}"));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: modulespecifiers/specifiers_test.go:411 TestProcessEndingChecksRootedFilePath (ts#64159)
// PORT: `processEnding` is private, so the test asks `get_module_specifier`
// for the same specifier ("./lib/index.ts" from /project/src, minimal
// ending).
#[test]
fn test_process_ending_checks_rooted_file_path() {
    use ts_goport::modulespecifiers::{ModuleSpecifierOptions, get_module_specifier};

    let mut host = mock_host(KnownSymlinks::new("/wrong", true));
    host.current_dir = "/wrong".to_string();
    host.existing_files = Some(vec!["/project/src/lib.ts".to_string()]);
    let file = super::parsetestutil::parse_type_script("", false /*jsx*/);
    let result = get_module_specifier(
        &CompilerOptions::default(),
        &host,
        file,
        "/project/src/main.ts",
        "",
        "/project/src/lib/index.ts",
        ModuleSpecifierOptions::default(),
    );
    assert_eq!(result, "./lib/index", "processEnding()");
    let calls = host.file_exists_calls.borrow();
    assert!(
        calls.iter().any(|c| c == "/project/src/lib.ts"),
        "FileExists calls = {calls:?}, expected a lookup for /project/src/lib.ts"
    );
}

// Not a Go test: a guard for tryGetModuleNameAsNodeModule at specifiers.go:825.
// ts#64159 asks whether the directory of the top-level node_modules contains
// the importing directory; N tested a string prefix, so /ab/src could import
// /a/node_modules/pkg by its package name.
#[test]
fn test_node_modules_search_root_contains_the_importing_directory() {
    use ts_goport::modulespecifiers::{ModuleSpecifierOptions, get_module_specifier};

    let file = super::parsetestutil::parse_type_script("", false /*jsx*/);
    // (importing file, expected specifier)
    let tests: &[(&str, &str)] = &[
        ("/a/src/main.ts", "pkg"),
        ("/ab/src/main.ts", "../../a/node_modules/pkg"),
    ];
    let mut t = Subtests::new("NodeModulesSearchRoot");
    for &(importing, expected) in tests {
        t.run(importing, || {
            let mut host = mock_host(KnownSymlinks::new("/", true));
            host.current_dir = "/".to_string();
            host.existing_files = Some(Vec::new());
            let got = get_module_specifier(
                &CompilerOptions::default(),
                &host,
                file,
                importing,
                "",
                "/a/node_modules/pkg/index.d.ts",
                ModuleSpecifierOptions::default(),
            );
            if got != expected {
                return Err(format!("got {got:?}, expected {expected:?}"));
            }
            Ok(())
        });
    }
    t.finish();
}

// followups76 (R228 reviewer item 9): Go tryGetModuleNameAsNodeModule tests
// rooted paths (`CaseSensitivity.ContainsPath`, specifiers.go:766-767). On a
// case-insensitive host Go folds case with ToLower, which keeps 'ſ' (EqualFold
// would match it to 's'): the search root "/ſ" does not contain "/s/src", so
// the specifier is a local one, and "/s" does not contain the typings
// location "/ſ/cache", so the package name stays. Go answers from a probe
// with Go's mock host at 3e9236361fa9 (`TestF76SpecifiersProbe`, a host that
// adds a typings location).
#[test]
fn test_node_modules_search_root_tests_rooted_paths_like_go() {
    use ts_goport::modulespecifiers::{ModuleSpecifierOptions, get_module_specifier};

    let file = super::parsetestutil::parse_type_script("", false /*jsx*/);
    // (importing file, module file, global typings cache location, Go's specifier)
    let tests: &[(&str, &str, &str, &str)] = &[
        (
            "/s/src/main.ts",
            "/\u{17f}/node_modules/pkg/index.d.ts",
            "",
            "../node_modules/pkg",
        ),
        (
            "/S/src/main.ts",
            "/s/node_modules/pkg/index.d.ts",
            "",
            "pkg",
        ),
        (
            "/s/src/main.ts",
            "/s/node_modules/pkg/index.d.ts",
            "/\u{17f}/cache",
            "pkg",
        ),
        (
            "/s/src/main.ts",
            "/s/node_modules/pkg/index.d.ts",
            "/S/cache",
            "../node_modules/pkg",
        ),
    ];
    let mut t = Subtests::new("NodeModulesSearchRootRooted");
    for &(importing, to, typings, expected) in tests {
        t.run(&format!("{importing} {to} {typings}"), || {
            let mut host = mock_host(KnownSymlinks::new("/", false));
            host.current_dir = "/".to_string();
            host.use_case_sensitive_file_names = false;
            host.existing_files = Some(Vec::new());
            host.global_typings_cache_location = typings.to_string();
            let got = get_module_specifier(
                &CompilerOptions::default(),
                &host,
                file,
                importing,
                "",
                to,
                ModuleSpecifierOptions::default(),
            );
            if got != expected {
                return Err(format!("got {got:?}, expected {expected:?}"));
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: modulespecifiers/specifiers_test.go:377 TestTryGetRealFileNameForNonJSDeclarationFileName
#[test]
fn test_try_get_real_file_name_for_non_js_declaration_file_name() {
    #[rustfmt::skip]
    let tests: &[(&str, &str, &str)] = &[
        ("json declaration file", "/project/foo.d.json.ts", "/project/foo.json"),
        ("multi-dot source extension declaration file", "/project/foo.module.d.css.ts", "/project/foo.module.css"),
        ("plain dts file ignored", "/project/foo.d.ts", ""),
    ];
    let mut t = Subtests::new("TestTryGetRealFileNameForNonJSDeclarationFileName");
    for &(name, file_name, expected) in tests {
        t.run(name, || {
            let got = try_get_real_file_name_for_non_js_declaration_file_name(file_name);
            if got != expected {
                return Err(format!(
                    "TryGetRealFileNameForNonJSDeclarationFileName({file_name:?}) = {got:?}, expected {expected:?}"
                ));
            }
            Ok(())
        });
    }
    t.finish();
}

// Pattern exports entrypoints (Go resolver.go:2505
// loadEntrypointsFromTargetExports). The answers are those of a followups79
// probe of Go `GetEntrypointsFromPackageJsonInfo` at 3e9236361fa9: a file
// outside the package directory is skipped (RelativeFilePathFromDirectory
// fails), and the module specifier is not resolved.
#[test]
fn test_pattern_export_entrypoints() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (r#"{"name":"pkg","exports":{"./*":"./../other/*.js"}}"#, &[]),
        (
            r#"{"name":"pkg","exports":{"./*":"./lib/*.js"}}"#,
            &[("pkg/b", "/repo/node_modules/pkg/lib/b.d.ts")],
        ),
        // Go joins the package name and the subpath with "/" (resolver.go:2550).
        (
            r#"{"name":"pkg","exports":{"./*":"./lib*"}}"#,
            &[("pkg//b.d.ts", "/repo/node_modules/pkg/lib/b.d.ts")],
        ),
    ];
    for &(package_json_text, expected) in cases {
        let resolver = new_test_resolver(
            &[
                ("/repo/node_modules/pkg/package.json", package_json_text),
                ("/repo/node_modules/pkg/lib/b.js", ""),
                (
                    "/repo/node_modules/pkg/lib/b.d.ts",
                    "export const b: number;",
                ),
                ("/repo/node_modules/other/a.js", ""),
                ("/repo/node_modules/other/a.d.ts", "export const a: number;"),
                ("/repo/src/main.ts", ""),
            ],
            true,
            "/repo",
            (*bundler_options()).clone(),
        );
        resolver.resolve_module_name("pkg/b", "/repo/src/main.ts", ModuleKind::ES_NEXT, None);
        let package_json = package_json_entry(&resolver, "/repo/node_modules/pkg");
        assert!(package_json.is_some(), "expected package JSON cache entry");
        let entrypoints =
            resolver.get_entrypoints_from_package_json_info(&package_json, "pkg", false);
        let actual: Vec<(&str, &str)> = entrypoints
            .iter()
            .map(|e| (e.module_specifier.as_str(), e.resolved_file_name.as_str()))
            .collect();
        assert_eq!(actual, expected, "{package_json_text}");
    }
}
