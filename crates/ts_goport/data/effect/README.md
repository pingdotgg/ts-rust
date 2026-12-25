# Effect diagnostics reference data

`effectDiagnosticMessages.json` is copied unchanged from
[Effect-TS/tsgo](https://github.com/Effect-TS/tsgo) at the `@effect/tsgo@0.76.2`
release commit `5902600c2d7c690d3f5ff095236a9639d0bc93ce`
(`internal/diagnostics/effectDiagnosticMessages.json`).

`scripts/effect/gen-effect-messages.mjs` turns it into
`crates/ts_goport/src/diagnostics/effect_catalog.rs` (the messages) and
`crates/ts_goport/src/effect/diag.rs` (their Go names). Run it again after a
change to the JSON.
