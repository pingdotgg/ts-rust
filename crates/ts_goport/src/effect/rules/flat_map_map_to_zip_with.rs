// Go: internal/rules/flat_map_map_to_zip_with.go

use super::prelude::*;

pub static FLAT_MAP_MAP_TO_ZIP_WITH: Rule = Rule {
    name: "flatMapMapToZipWith",
    default_severity: Severity::Suggestion,
    codes: &[377218],
    only: None,
    check: Check::NotPorted,
};
