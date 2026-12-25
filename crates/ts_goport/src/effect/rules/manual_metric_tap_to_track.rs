// Go: internal/rules/manual_metric_tap_to_track.go

use super::prelude::*;

pub static MANUAL_METRIC_TAP_TO_TRACK: Rule = Rule {
    name: "manualMetricTapToTrack",
    default_severity: Severity::Suggestion,
    codes: &[377154],
    only: Some(EffectMajorVersion::V4),
    check: Check::NotPorted,
};
