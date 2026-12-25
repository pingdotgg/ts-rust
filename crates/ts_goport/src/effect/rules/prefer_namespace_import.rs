// Go: internal/rules/prefer_namespace_import.go

use super::prelude::*;

pub static PREFER_NAMESPACE_IMPORT: Rule = Rule {
    name: "preferNamespaceImport",
    default_severity: Severity::Off,
    codes: &[377146, 377147],
    only: None,
    check: Check::NotPorted,
};
