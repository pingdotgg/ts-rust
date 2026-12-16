# TypeScript Go AST schema provenance

`ast.json` and `ast.schema.json` come from
[`microsoft/typescript-go`](https://github.com/microsoft/typescript-go):

- Commit: `dc37b5249ab60e2bbce936f71b883e6c8136167e`
- Upstream paths: `_scripts/ast.json`, `_scripts/ast.schema.json`
- Retrieved: 2026-06-22
- Upstream `ast.json` SHA-256: `9259791a628105b1ed375a1a69f2002ad478f10e60ae68e01e5527e0fe619546`
- Upstream `ast.schema.json` SHA-256: `c614df46892e8623fcb4ba9d2cbdc4da2537af140674776f3dbb78e96cdf16d2`

`ast.schema.json` is unchanged. It is equal to `tools/scripts/tsc/ast.schema.json` at
microsoft/TypeScript `37bcb0e907ba` (the current Go pin).

`ast.json` has hand edits for the Rust codegen: 5f68a9705, 2c834772b (nullable object
property type slots), 0d68d93aa (the optional `ModuleDeclaration.Attributes` member of
ts#63931) and the 4 hunks of ts#63915 (`SourceKeyword` after `DeferKeyword`, the new
`LastKeyword`, `LastToken` and `LastContextualKeyword`, and `ImportPhaseModifierSyntaxKind`),
equal to the Go `ast.json` change from `673a5f17d713` to `fed0bf24149f`. The changes of Go from
`3e9236361fa9` to `37bcb0e907ba` are in it too, member by member: optional and required
children, `CaseClause` and `DefaultClause`, the types of the JSDoc nodes, no `immediate`
keyword. Its SHA-256 is now
`32e3f981abc8af4ce5a2ec7584673179ea7b40ba4f34d733f32a71971496388c`.

The Go file at the current pin is `tools/scripts/tsc/ast.json` at microsoft/TypeScript
`37bcb0e907ba` (SHA-256 `073c96acf708431c03680aa977769794502015edce68ecd5078ee2f694cc4628`). It
is not a drop-in replacement: `ts_ast_codegen` stops on its `JsxTagNameExpression` alias member
`JsxTagNamePropertyAccess`, and it differs from this file in `brand` fields, `extends` lists and
aliases (`DeclarationName`, `HeritageClauseElement`). The kinds are the same. `ast_generated.rs`
and `syntax_kind.rs` are checked against this file (`check-ast`, `check`), and the test
`layouts_follow_go` compares the layouts with Go's `ast_generated.go` (`TS_GO_REPO`).

The upstream repositories are licensed under the Apache License 2.0.
