//! Port of Go `internal/project/configfileregistry_test.go`. No program is
//! built, so the tests run in the test process.

use ts_goport::frontend::tsoptions;
use ts_goport::options::{CompilerOptions, Tristate};
use ts_goport::project::{
    ContentMapperSelector, collect_configured_content_mappers, content_mapper_selector_pattern,
};

use super::extendedconfigcache_test::TestParseConfigHost;
use crate::support::vfstest;

// Go: configfileregistry_test.go:13 TestContentMapperSelectorPatternIntersection
#[test]
fn content_mapper_selector_pattern_intersection() {
    for (include, want) in [
        ("**/foo*", "**/foo*.vue"),
        ("**/*.v*", "**/*.v*"),
        ("**/fo?", "**/fo?"),
        ("**/*oml", "**/*oml"),
        ("*v*", "*v*"),
        ("**/[page].vue", "**/?page?.vue"),
        ("**/{page}.vue", "**/?page?.vue"),
        ("[page]", "?page?/**/*.vue"),
    ] {
        assert_eq!(
            content_mapper_selector_pattern(include, ".vue").as_deref(),
            Some(want),
            "{include}"
        );
    }
}

struct SelectorTest {
    directory: &'static str,
    /// As it stands in the JSON text of the config.
    include: &'static str,
    base: &'static str,
    extended: bool,
    without_source_file: bool,
}

const SELECTOR_TEST: SelectorTest = SelectorTest {
    directory: "/project",
    include: "",
    base: "",
    extended: false,
    without_source_file: false,
};

/// Go: configfileregistry_test.go:34 TestContentMapperSelectorIncludes (the body of the table)
fn has_selector(test: &SelectorTest) {
    const PACKAGE_JSON: &str = r#"{
					"name": "mapper", "typescript": {"contentMapper": {"exec": ["run"], "extensions": [".toml"]}}
				}"#;
    let directory = test.directory;
    let config_name = format!("{directory}/tsconfig.json");
    let config_text = format!(
        r#"{{"contentMappers": [{{"package": "mapper", "include": ["{}"]}}]}}"#,
        test.include
    );
    let mut files = vec![
        (format!("{directory}/index.ts"), String::new()),
        (
            format!("{directory}/node_modules/mapper/package.json"),
            PACKAGE_JSON.to_string(),
        ),
    ];
    if test.extended {
        // Inherited includes stay relative to the base config, not the extending project.
        files.push(("/shared/base.json".to_string(), config_text));
        files.push((
            "/shared/node_modules/mapper/package.json".to_string(),
            PACKAGE_JSON.to_string(),
        ));
        files.push((
            config_name.clone(),
            r#"{"extends": "../shared/base.json"}"#.to_string(),
        ));
    } else {
        files.push((config_name.clone(), config_text));
    }
    let host = TestParseConfigHost {
        fs: vfstest::from_map(files, true),
        cwd: "/".to_string(),
    };
    let options = CompilerOptions {
        run_external_code: Tristate::True,
        ..Default::default()
    };
    let (config, errors) = tsoptions::get_parsed_command_line_of_config_file(
        &config_name,
        Some(&options),
        None,
        &host,
        None,
    );
    assert_eq!(errors.len(), 0);
    let mut config = config.expect("parsed command line");
    assert_eq!(config.errors.len(), 0);
    if test.without_source_file {
        config.config_file = None;
    }
    let got = collect_configured_content_mappers([&config]);
    assert_eq!(
        got.selectors,
        [ContentMapperSelector {
            base: test.base.to_string(),
            pattern: "**/*.toml".to_string(),
            extension: ".toml".to_string(),
        }]
    );
}

// Go: configfileregistry_test.go:41 TestContentMapperSelectorIncludes/configDir
#[test]
fn selector_include_config_dir() {
    has_selector(&SelectorTest {
        include: "${configDir}/local",
        base: "/project/local",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:42 TestContentMapperSelectorIncludes/inherited
#[test]
fn selector_include_inherited() {
    has_selector(&SelectorTest {
        include: "src",
        extended: true,
        base: "/shared/src",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:43 TestContentMapperSelectorIncludes/rooted
#[test]
fn selector_include_rooted() {
    has_selector(&SelectorTest {
        include: "/shared/src",
        base: "/shared/src",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:44 TestContentMapperSelectorIncludes/without source file
#[test]
fn selector_include_without_source_file() {
    has_selector(&SelectorTest {
        include: "src",
        without_source_file: true,
        base: "/project/src",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:45 TestContentMapperSelectorIncludes/Windows
#[test]
fn selector_include_windows() {
    has_selector(&SelectorTest {
        directory: "c:/project",
        include: "../shared/src",
        base: "c:/shared/src",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:46 TestContentMapperSelectorIncludes/Windows separators
#[test]
fn selector_include_windows_separators() {
    has_selector(&SelectorTest {
        directory: "c:/project",
        include: r"c:\\shared\\src",
        base: "c:/shared/src",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:47 TestContentMapperSelectorIncludes/current directory
#[test]
fn selector_include_current_directory() {
    has_selector(&SelectorTest {
        include: ".",
        base: "/project",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:48 TestContentMapperSelectorIncludes/trailing current directory
#[test]
fn selector_include_trailing_current_directory() {
    has_selector(&SelectorTest {
        include: "src/.",
        base: "/project/src",
        ..SELECTOR_TEST
    });
}

// Go: configfileregistry_test.go:49 TestContentMapperSelectorIncludes/filesystem root
#[test]
fn selector_include_filesystem_root() {
    has_selector(&SelectorTest {
        include: "/",
        base: "/",
        ..SELECTOR_TEST
    });
}
