//! Port of Effect-TS/tsgo `internal/rules/outdated_api_db.go`: the Effect v3
//! to v4 migration table that the `outdatedApi` rule reads.

use crate::prelude::*;
use goport_cell::once::LazyLock;
use goport_util::packed;

/// Go `EffectModuleMigrationDb`: the Effect v3 APIs that v4 renamed or
/// removed, with what Go `migrationHintText` says of each one.
// PORT: the table is `outdated_api_db.txt`, which holds the hints, not the
// Go `Migration` values that they are made of. The APIs that are the same in
// v4 are not in the map: Go skips them (`MigrationTagUnchanged`), as it skips
// a name that is not in its table.
pub static MIGRATION_HINTS: LazyLock<FxHashMap<&'static str, &'static str>> = LazyLock::new(|| {
    let lines = packed::unpack(packed::OUTDATED_APIS).leak().lines();
    lines.filter_map(|line| line.split_once('\t')).collect()
});
