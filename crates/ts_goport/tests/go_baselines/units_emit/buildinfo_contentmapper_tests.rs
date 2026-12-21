//! Port of internal/execute/incremental/buildinfo_contentmapper_test.go
//! (tsgo#4712, package `incremental_test`).

use crate::support::vfstest::{self, MapFile};
use goport_cell::sorted_map::SortedMap;
use std::rc::Rc;
use ts_goport::contentmapper::{self, Definition, Manifest, Mapper};
use ts_goport::core::version;
use ts_goport::execute::incremental::BuildInfo;
use ts_goport::execute::incremental::build_info::content_mapper_identities;
use ts_goport::execute::incremental::incremental::BuildInfoReader;
use ts_goport::execute::incremental::program::read_build_info_program;
use ts_goport::frontend::compiler::{CompilerHost, new_compiler_host};
use ts_goport::frontend::json_ext::JsonValue;
use ts_goport::frontend::tsoptions::{ParsedCommandLine, ParsedOptions};
use ts_goport::gostd::{GoError, errors};
use ts_goport::prelude::*;

// Go: incremental/buildinfo_contentmapper_test.go:17 configWithMappers
fn config_with_mappers(mappers: Vec<Rc<Mapper>>) -> ParsedCommandLine {
    ParsedCommandLine {
        parsed_config: ParsedOptions {
            compiler_options: Arc::new(CompilerOptions::default()),
            content_mappers: mappers,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Go `&contentmapper.Mapper{Manifest: contentmapper.Manifest{Name: name, Version: version}}`.
fn manifest_mapper(name: &str, version: &str) -> Mapper {
    Mapper {
        manifest: Manifest {
            name: name.to_string(),
            version: version.to_string(),
            ..Default::default()
        },
        ..Default::default()
    }
}

// Go: incremental/buildinfo_contentmapper_test.go:23 TestStaticContentMapperTransformIdentity
#[test]
fn test_static_content_mapper_transform_identity() {
    assert_eq!(manifest_mapper("vue", "2.0.0").identity(), "vue@2.0.0");
    assert_eq!(
        Mapper {
            definition: Definition {
                package: "anon".to_string(),
                ..Default::default()
            },
            ..Default::default()
        }
        .identity(),
        ""
    );

    let jsx_mapper = Mapper {
        definition: Definition {
            package: "jsx".to_string(),
            ..Default::default()
        },
        manifest: Manifest {
            name: "jsx".to_string(),
            version: "1.0.0".to_string(),
            compiler_options: vec!["jsx".to_string()],
            ..Default::default()
        },
        ..Default::default()
    };
    let jsx_preserve_identity = jsx_mapper.transform_identity(Some(&CompilerOptions {
        jsx: JsxEmit::PRESERVE,
        ..Default::default()
    }));
    let jsx_react_identity = jsx_mapper.transform_identity(Some(&CompilerOptions {
        jsx: JsxEmit::REACT,
        ..Default::default()
    }));
    assert_ne!(jsx_preserve_identity, jsx_react_identity);

    let options_mapper = |options: &str| Mapper {
        definition: Definition {
            package: "vue".to_string(),
            options: JsonValue(options.as_bytes().to_vec()),
            ..Default::default()
        },
        manifest: Manifest {
            name: "vue".to_string(),
            version: "1.0.0".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let options_a = options_mapper(r#"{"mode":"a"}"#);
    let options_b = options_mapper(r#"{"mode":"b"}"#);
    assert_ne!(
        options_a.transform_identity(Some(&CompilerOptions::default())),
        options_b.transform_identity(Some(&CompilerOptions::default()))
    );
}

// Go: incremental/buildinfo_contentmapper_test.go:48 TestContentMapperOutputExtensionsAffectIdentity (ts#64581)
#[test]
fn test_content_mapper_output_extensions_affect_identity() {
    let map = |entries: &[(&str, &str)]| {
        Some(
            entries
                .iter()
                .map(|&(source, target)| (source.to_string(), target.to_string()))
                .collect::<SortedMap<String, String>>(),
        )
    };
    let identity_of =
        |mapper: &Mapper| mapper.transform_identity(Some(&CompilerOptions::default()));
    let mut mapper = Mapper {
        definition: Definition {
            extensions: vec![".astro".to_string()],
            ..Default::default()
        },
        manifest: Manifest {
            name: "mapper".to_string(),
            version: "1.0.0".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let identity_mapping = identity_of(&mapper);
    mapper.manifest.default_output_extensions = map(&[(".astro", ".js")]);
    assert_eq!(identity_of(&mapper), identity_mapping);
    mapper.definition.output_extensions = map(&[(".astro", ".js")]);
    let js_identity = identity_of(&mapper);
    mapper
        .definition
        .output_extensions
        .as_mut()
        .unwrap()
        .insert(".astro".to_string(), ".jsx".to_string());
    let jsx_identity = identity_of(&mapper);
    assert_ne!(js_identity, jsx_identity);
    mapper.definition.output_extensions = map(&[(".astro", ".js")]);
    assert_eq!(identity_of(&mapper), js_identity);
    mapper
        .definition
        .output_extensions
        .as_mut()
        .unwrap()
        .insert(".astro".to_string(), ".jsx".to_string());
    assert_eq!(identity_of(&mapper), jsx_identity);
    mapper.definition.output_extensions = None;
    assert_eq!(identity_of(&mapper), identity_mapping);
    mapper.definition.output_extensions =
        map(&[(".astro", ".js"), (".vue", ".mjs"), (".svelte", ".cjs")]);
    let identity = identity_of(&mapper);
    for _ in 0..100 {
        assert_eq!(identity_of(&mapper), identity);
    }
}

// Go: incremental/buildinfo_contentmapper_test.go:72 TestContentMapperIncludeAffectsIdentity (ts#65047)
#[test]
fn test_content_mapper_include_affects_identity() {
    let include = |specs: &[&str]| Some(specs.iter().map(|spec| spec.to_string()).collect());
    let identity_of =
        |mapper: &Mapper| mapper.transform_identity(Some(&CompilerOptions::default()));
    let mut mapper = Mapper {
        definition: Definition {
            extensions: vec![".toml".to_string()],
            output_extensions: Some(SortedMap::from_iter([(
                ".toml".to_string(),
                ".js".to_string(),
            )])),
            ..Default::default()
        },
        manifest: Manifest {
            name: "mapper".to_string(),
            version: "1.0.0".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let unfiltered = identity_of(&mapper);
    mapper.definition.include = include(&[]);
    let empty = identity_of(&mapper);
    assert_ne!(empty, unfiltered);
    mapper.definition.include = include(&["**/*.toml"]);
    let all = identity_of(&mapper);
    assert_ne!(all, unfiltered);
    assert_ne!(all, empty);
    mapper.definition.include = include(&["src/**/*.toml"]);
    assert_ne!(identity_of(&mapper), all);
    mapper.definition.include = include(&["**/*.toml"]);
    assert_eq!(identity_of(&mapper), all);
    mapper.definition.include = None;
    assert_eq!(identity_of(&mapper), unfiltered);
}

// Go: incremental/buildinfo_contentmapper_test.go:95 fakeBuildInfoReader
struct FakeBuildInfoReader {
    build_info: Option<BuildInfo>,
}

impl BuildInfoReader for FakeBuildInfoReader {
    fn read_build_info(&self, _config: &ParsedCommandLine) -> Option<BuildInfo> {
        self.build_info.clone()
    }
}

// Go: incremental/buildinfo_contentmapper_test.go:103 fakeContentMapperProject
// PORT: Go returns `p.identities, p.err`; with an error, the port returns
// only the error.
#[derive(Clone, Default)]
struct FakeContentMapperProject {
    identities: Vec<String>,
    err: Option<GoError>,
}

impl contentmapper::Project for FakeContentMapperProject {
    fn refresh(&self) -> std::result::Result<(), GoError> {
        Ok(())
    }
    fn identities(&self) -> std::result::Result<Vec<String>, GoError> {
        match &self.err {
            Some(err) => Err(err.clone()),
            None => Ok(self.identities.clone()),
        }
    }
    fn identity(&self, _mapper: &Rc<Mapper>) -> std::result::Result<String, GoError> {
        Ok(String::new())
    }
    fn watched_files(&self) -> std::result::Result<Vec<String>, GoError> {
        Ok(Vec::new())
    }
    fn diagnostics(&self) -> Vec<contentmapper::OptionDiagnostic> {
        Vec::new()
    }
    fn transform(
        &self,
        _mapper: &Rc<Mapper>,
        _request: contentmapper::Request,
    ) -> std::result::Result<contentmapper::Result, GoError> {
        Ok(contentmapper::Result::default())
    }
    fn close(&self) -> std::result::Result<(), GoError> {
        Ok(())
    }
}

/// Go `compiler.NewCompilerHost("/", vfstest.FromMap[any](nil, true), "", nil, nil, project)`.
fn host_with_project(project: &FakeContentMapperProject) -> Rc<dyn CompilerHost> {
    new_compiler_host(
        "/",
        vfstest::from_map(Vec::<(String, MapFile)>::new(), true),
        "",
        None,
        None,
        Some(Rc::new(project.clone()) as Rc<dyn contentmapper::Project>),
    )
}

// Go: incremental/buildinfo_contentmapper_test.go:123 TestDynamicContentMapperIdentities
#[test]
fn test_dynamic_content_mapper_identities() {
    let config = config_with_mappers(vec![Rc::new(Mapper {
        definition: Definition {
            package: "dynamic".to_string(),
            ..Default::default()
        },
        manifest: Manifest {
            name: "dynamic".to_string(),
            version: "1.0.0".to_string(),
            dynamic_config: true,
            ..Default::default()
        },
        ..Default::default()
    })]);
    let project = FakeContentMapperProject {
        identities: vec!["dynamic@1.0.0:opaque".to_string()],
        err: None,
    };
    let identities = content_mapper_identities(Some(&project)).expect("ContentMapperIdentities");
    assert_eq!(identities, Some(project.identities.clone()));

    let build_info = BuildInfo {
        version: version().to_string(),
        file_names: Some(vec!["/src/a.ts".to_string()]),
        content_mapper_identities: Some(vec!["dynamic@1.0.0:old".to_string()]),
        ..BuildInfo::default()
    };
    let host = host_with_project(&project);
    let program = read_build_info_program(
        &config,
        &FakeBuildInfoReader {
            build_info: Some(build_info),
        },
        &*host,
    );
    assert!(
        program.is_none(),
        "expected opaque mapper identity changes to discard the old program"
    );
}

// Go: incremental/buildinfo_contentmapper_test.go:144 TestContentMapperIdentityError
#[test]
fn test_content_mapper_identity_error() {
    let want = errors::new("identity failed");
    match content_mapper_identities(Some(&FakeContentMapperProject {
        identities: Vec::new(),
        err: Some(want.clone()),
    })) {
        Ok(identities) => panic!("expected the identity error, got identities {identities:?}"),
        Err(err) => assert!(errors::is(&err, &want), "got error {:?}", err.error()),
    }
}

// Go: incremental/buildinfo_contentmapper_test.go:152 TestReadBuildInfoProgramContentMapperIdentityMismatch
#[test]
fn test_read_build_info_program_content_mapper_identity_mismatch() {
    // An otherwise-valid, incremental build info whose recorded mapper identity differs from the current
    // project cannot be reused: the old program is discarded (nil) so the project is rebuilt.
    let build_info = BuildInfo {
        version: version().to_string(),
        file_names: Some(vec!["/src/a.ts".to_string()]),
        content_mapper_identities: Some(vec!["vue@1.0.0".to_string()]),
        ..BuildInfo::default()
    };
    let config = config_with_mappers(vec![Rc::new(Mapper {
        definition: Definition {
            package: "vue".to_string(),
            extensions: vec![".vue".to_string()],
            ..Default::default()
        },
        manifest: Manifest {
            name: "vue".to_string(),
            version: "2.0.0".to_string(),
            ..Default::default()
        },
        ..Default::default()
    })]);
    let project = FakeContentMapperProject {
        identities: vec!["vue@2.0.0:current".to_string()],
        err: None,
    };
    let host = host_with_project(&project);

    let program = read_build_info_program(
        &config,
        &FakeBuildInfoReader {
            build_info: Some(build_info),
        },
        &*host,
    );
    assert!(
        program.is_none(),
        "expected the old program to be discarded when the mapper identity changed"
    );
}
