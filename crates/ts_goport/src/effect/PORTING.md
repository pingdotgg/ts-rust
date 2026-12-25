# Porting the Effect diagnostics

`crates/ts_goport/src/effect` is a port of Effect-TS/tsgo at the
`@effect/tsgo@0.51.1` release commit
`47cb1ed7704aff44cacaa0f4d2ef24de990cba0e` (tag `@effect/tsgo@0.51.1`). The
Go source is the clone `~/.explore/repos/Effect-TS__tsgo` (read-only, full
history; its HEAD is not the tag, so read files with
`git show 47cb1ed7:<path>` or from a checkout at the tag). Go package
`internal/X` becomes `crate::effect::X`.

The rules and the type parser move to `@effect/tsgo@0.76.2`
(`5902600c2d7c690d3f5ff095236a9639d0bc93ce`), whose TypeScript is our own pin.
See "The move to 0.76.2".

The port gives the same diagnostics as Go: the same text, order and place,
and the same quick fixes and refactors. It asks the checker for the same types
in the same order where that can change an output. It does not copy the Go code
line by line: what many Go files repeat is one table or one function here, as
the sections below say. A file names its Go files at the top, and a function
that has a Go function of another name has a `// Go:` comment.

The main port contract is `crates/ts_goport/PORTING.md`. Read its "Names"
and "Types" sections and follow them. This file adds the Effect rules.

## Ownership and builds

- Write only the files your task names. Do not edit `mod.rs` files, the
  checker, or another agent's files.
- Do not run Cargo. Root builds and sends compile errors back.
- Rule files start with `use super::prelude::*;` (`rules/prelude.rs`), code
  fixes and refactors with `use crate::effect::ls::prelude::*;`, and the type
  parser with `use crate::effect::typeparser::*;` and `use crate::prelude::*;`.
- Format with `cargo fmt --all`: a part of these files is compiled in the crate
  `goport_core`, and `cargo fmt -p ts_goport` does not see them.
- Port what a Go function does, not its lines. First look for a helper or a
  table that has it already. Keep the order of the type queries.
- If something cannot be ported, call `unported!("goName")` there. Never
  return a guessed value. List every `unported!` in your final answer.

## Where the port differs from the reference

- Patch 002 runs the rules inside the type-check block of
  `checkSourceFile`, before the unused-identifier check. The port runs them
  after that check, once per file (`SourceFileLinks.effect_checked`,
  `checker/checker_p03.rs`). A rule's type queries can mark a name
  referenced, for example the parameter of an `x is T` type predicate, and
  the reference then loses TS6133 for it. With the plugin the unused check
  always runs before the rules. Without `noUnusedLocals` and
  `noUnusedParameters` it adds only suggestions (Go `reportUnused`), so
  `tsc` output does not change, and a later suggestion request gets the
  TS6133 that plain tsgo gives.
- A standalone API process runs no rules unless `TSGO_EFFECT_API=1`
  (`rulerunner::enabled_options`).
- A lint request (`tsgo --lint headless`, `src/lint`) names the rules that it
  wants, so `rulerunner::run_for_lint` has a list in place of the severities of
  the config (`internal/etsoxlintrunner`, `RunRule`). It runs after the check
  of the file has given its errors, and its findings do not go to the checker.
  The hook of patch 002 runs too, as in `tsrs --lint`: with `diagnostics` on in
  the plugin, the errors of the check have the findings of the config.
- Patch 031 (`stability-tag-fast-path`) adds a scanner token flag and a
  parser node flag (`NodeFlagsPossiblyContainsStabilityTag`, 1<<29) set when
  a JSDoc comment in a node's leading trivia has `@stability`. The port does
  not change the parser: the API encoder writes raw node flags, so the flag
  would change plain API output for every file with the tag, and a parser
  change makes the lib blobs stale. `possibly_contains_stability_tag(node)`
  (`typeparser/api_stability_p1.rs`) gets the same answer from the comment
  text: `HasJSDoc` is set, and a `/**` comment of the trailing and leading
  comment ranges at `node.pos()` (what the scanner scanned before the first
  token) passes Go `scanJSDocCommentForTags` for `stability`. The result is
  used only together with the JSDoc tag parse of the same node.
- Patch 032 (`vfsmatch-root-include`) changes TypeScript core
  (`getIncludeBasePath` for a file include directly in a root dir). It is
  not ported: plain output must equal tsgo at pin N, which keeps
  `RemoveTrailingDirectorySeparator`. With the plugin, an `include` such as
  `/index.ts` can match other files than in effect-tsgo 0.51.1.
- The Effect submodule moved to TypeScript `a1ef42b9` (#775, #779, #783,
  #795). The port follows its own TypeScript pin N, so only Effect behavior
  is ported, not their TypeScript move.
- `tsc -v`, `--help` and the language server `serverInfo` print the plain
  version (one server serves projects with and without the plugin). Only
  build info records `<version>+effect-tsgo.0.51.1`
  (`etscore::EFFECT_VERSION`).
- Build info `effect` text: without `extends`, Go writes a root `effectFn`,
  `namespaceImportPackages`, `barrelImportPackages` or `overrides` that the
  config sets to `[]`, a root `importAliases: {}`, and an override `include`
  or `exclude` set to `[]`. The port leaves them out, as Go does for the same
  lists through `extends` (`cloneEffectOptions` makes them nil). Go reads them
  back as empty, so neither checks a file again: only the text differs. Where
  nil and `[]` change the compare after a round trip (the override lists and
  `skipLeadingPath`), the port keeps them apart as Go
  (`etscore::Origin`, `etscore::SlicePtr`).
- Names that are exported two times can be aliases in a circle: `export
  const a = 1` with `export { a }`, or two names that change places in
  `export { a as b, b as a }`. Go does not end there (`ResolveAliasedSymbol`).
  The port stops after 100 steps, at one of these names.
- `allOfMapToForEach` with `Effect.all` after a step that is no call, such as
  `pipe(effects, Effect.all, Effect.all)`: Go panics, the port does not.
- `leakingRequirements` names one service. When a requirement is `any`, Go
  names another one from run to run, because it goes over a map. The port
  names the first one.

## The move to 0.76.2

The rules that T3 Code has on follow 0.76.2, in lint mode and in tsc mode, and so
does what its editor shows: hover, document symbols, completions and refactors. The
API stability rules and the code fixes stay at 0.51.1, and `etscore::EFFECT_VERSION`
says so in build info.

- The messages are the ones of 0.76.2, for all of its rules
  (`data/effect/README.md`).
- 13 of its rules are not here: `rules/mod.rs` names them at `ALL`. A lint request
  for one of them gives an error frame, as for a name that no rule has.
- The rules on relation errors (`missingEffectError`, `missingEffectContext`,
  `missingLayerContext`): Go clears the relation errors of a file when its check
  starts. So it loses the ones that the check of another file has found there
  before. A lint checks the files by name, so there this is common, and the lint
  keeps them (`check_source_file_once`). Go and tsrs check an import before the file
  that has it, so they lose fewer of them: `a.ts` when it and `b.ts` import each
  other.
- A finding on a relation error of `x satisfies T` comes more than one time in a
  lint, as from tsrs. How often depends on how many rules ask for the type.
- An edit names a module as the file reaches it: `find_module_reference` gives
  `Effect`, or `X.Effect` for `import * as X from "effect"`. `path` and `type_path`
  (`ls/rewriter.rs`) make the nodes of it, and `is_reference` compares a node.
- Not here, as no config of T3 Code can show it. The code fixes of the new rules and the
  changes of the old fixes: `"diagnostics": false` gives no error to fix. The option
  `brandedSchemaClasses`: a schema class of Effect 4 always gets a brand. Barrels that an
  index file names (`internal/importstyle`): `barrelImportPackages` works as in 0.51.1.
  The completion of `// @effect-diagnostics` names the rules that are here.
- With `"diagnostics": false` a check does nothing for the plugin
  (`rulerunner::has_rules_after_check`).
- With `diagnostics` on in an editor, a text with syntax errors can have a few errors
  more than in Go. Go reads the types that the check has made
  (`typeparser/checked_expression_types.go`); here a rule asks the checker again.
- An override can set `namespaceImportPackages` and `topLevelNamedReexports`, for
  `preferNamespaceImport`. The auto imports read only the ones of the root, and
  no rule here reads the other two options on imports.
- `get_symbol_at_location` is nil for `x.a` in `delete x.a`, as in Go: see "TS2790
  with the stability rules".
- `effectSucceedWithVoid` and `effectSucceedWithUndefined` have a code fix for
  `Effect.succeed(undefined)`, and none for a step of a `pipe`. The other new
  rules have no code fix.

To compare with the reference: its npm package has the Go compiler for our
TypeScript pin (`@effect/tsgo-linux-x64`, `artifacts/typescript/<version>/tsc`).
`scripts/effect/reference-cases.mjs --rules a,b` compares the messages of single
rules in all cases of Effect-TS/tsgo. With `--error a,b` these rules are on in each
case, also the ones that are off by default. `scripts/lint/effect_cases.py` does the
same in lint form, against the tsrs that T3 Code runs. `scripts/effect/corpus.py` compares all
rules of T3 Code on the sources of Effect and alchemy. Our own cases are in
`tests/effect_own/<suite>/<name>.ts` (`own_cases` in `tests/effect_cases.rs`
writes the outputs with the reference), and `tests/effect_syntax.rs` asks the
type parser directly.

## Go shim -> Rust

Effect code calls typescript-go through `github.com/microsoft/TypeScript/tsc/shim/...`.
Each shim function forwards to the internal Go function of the same name.
The Go internals are at `~/.explore/repos/microsoft__TypeScript@673a5f17d713/tsc/internal`
(the same Go the Rust crate ports; Effect pins a close revision).

- `checker.Checker_fooBar(c, a, b)` (an unexported checker method) ->
  `c.foo_bar(a, b)`.
- `c.FooBar(a)` (an exported checker method, `checker/exports.go` or
  `services.go`) -> find the Rust port with
  `grep -rn "pub fn foo_bar" crates/ts_goport/src/checker`. Exported and
  unexported Go methods with the same snake name: the exported one may be
  `foo_bar_exported`, or only the unexported one may exist with an extra
  argument. Read the Go exported wrapper and call what it calls. If the
  Rust crate lacks an exported wrapper, port the Go wrapper body as a
  private free function in your own file: `fn foo_bar(c: &mut Checker, ..)`.
- `ast.X`, `scanner.X`, `tspath.X`, `core.X` -> the snake-case free
  function (`grep -rn "pub fn x\b" crates/ts_goport/src`).
- `*checker.Type` -> `TypeId` (Go nil is `TypeId::NIL`). Type fields and
  methods are methods of the handle: `t.Flags()` -> `t.flags()`,
  `t.Symbol()` -> `t.symbol()`, `t.Types()` -> `t.types()`.
- `*ast.Node`, `*ast.SourceFile` and every node alias -> `Node`.
  `node.ForEachChild(visit)` -> `node.for_each_child(|n| ..)` (returns
  `bool`, true stops). `sf.Text()` -> `source_file_text(sf)`,
  `sf.FileName()` -> `source_file_file_name(sf)`.
- `*ast.Symbol` -> `SymbolId`; `symbol.Name` -> `s.name()` (a `Name`),
  `symbol.Flags` -> `s.flags()`,
  `symbol.Declarations` -> `s.declarations()`.
- `*ast.Diagnostic` -> `Diagnostic`. `*diagnostics.Message` -> `&'static Message`.
  Effect messages are `diag::Name` from `crate::effect::diag` (the Go
  `tsdiag.Name`, generated from `effectDiagnosticMessages.json`).
- Go `core.TextRange` -> `TextRange`.

## Type parser shape

`typeparser/mod.rs` defines `TypeParser<'c> { program, checker }`. Go
`func (tp *TypeParser) FooBar(..)` is a method `foo_bar(&mut self, ..)`. A Go
function that takes `tp` and maybe `c` takes only `tp` here: the checker is
`tp.checker`.

- **All results are plain data.** A result of the type parser is `Copy`: nodes,
  types, symbols, `List`s and `&'static str`s in the heap of the checker. So no
  rule has to clone or free one. `tp.text(..)`, `tp.concat(..)`, `tp.text_of(node)`
  and `tp.type_text(t)` put a text there. Nil stands for Go nil.
- **Nil is safe.** The kind of `Node::NIL` is `Unknown`, its getters give nil
  or an empty list, and each question of the type parser says no for it. So test
  the last thing that you need, not each step before it. `list.at(i)` gives nil
  when the list is too short; `get(i)` and `[i]` panic.
- **Kept answers** (`links.rs`). Go has one map for each `Cached` result. Here
  one table maps a `LinkKey` (a `Topic`, what it is about, and one more thing) to
  one number: `tp.kept(LinkKey::new(Topic::X, id, within), &mut |tp| ..)`, or
  `tp.kept_some(..)` when there can be no answer. The answers for nearly each node
  of a file (its type, its symbol) are in node tables.
- **Types of nodes** (`get_type_at_location.rs`). In a lint the check of a file keeps
  the type of each expression, and the rules get that one (`checker/checked_types.rs`,
  Go `checked_expression_types.go`). In tsc mode the checker checks it again. So ask
  the type parser and not the checker for the type of a node.
- **Modules** (`modules.rs`). A `Module` is known by what it exports. `tp.is_effect_api(node,
  member!("map"))` asks if `node` is `Effect.map` by any name; `is_layer_api`,
  `is_schema_api` and so on do the same for the other modules. `member!` makes a
  static name that keeps its id. For a node that no module knows, each of them is one
  read. A new `Module` also goes into `MODULES`.
- **Context** (`effect_context.rs`). `tp.get_effect_context_flags(node)` says if `node`
  is in Effect code. The flags are the ones of the function around it, so the
  question goes up the tree. Ask it last.
- **Traits** (`type_traits.rs`). `tp.file_has(sf, trait)` says if a node of the file has
  a type with a `TypeTraits`, such as an Effect with an untyped error. In a lint one
  walk finds them all. In tsc mode the answer is always yes, because there the walk
  would make types.
- **Types of Effect** (`effect_types.rs`). `EffectKind` lists what a type can be,
  with one function `type_of_kind`. `tp.effect_type(t)` gives `Effect { a, e, r }`,
  `tp.layer_type(t)`, `tp.stream_type(t)` and the others do the same.
- **Classes** (`class_parent.rs`). `tp.class_parent(class, &CONTEXT_SERVICE)` finds
  the parts of `class A extends Context.Service<A>()("A")`. A new maker is one
  static `ClassMaker`. It also takes a class without a name: Go does not for the
  Schema makers, so a rule on them tests the name.
- **Flows** (`piping_flow.rs`). A `PipingFlow` is a start and `Step`s: one step is
  one function that a value goes through, in `pipe(..)`, `x.pipe(..)`, a call, or
  a call with the data first. `tp.step_calls(step, 1, member!("map"))` asks what a
  step calls.
  The flows are the ones of 0.76.2, and `tests/effect_pipings.rs` compares them
  with Go in all Effect 4 cases.
- **Node lists** (`node_order.rs`). A file is walked once. `nodes_of` gives its
  nodes of some kinds in the order of Go `ForEachChild`, `nodes_popped` in the
  order of a Go walk with a stack. A walk of a small part of a file uses
  `for_each_child`.
- `syntax.rs` has the short questions on syntax that many rules ask, and
  `helpers.rs` the texts and the safe forms of checker calls. In `syntax.rs`:
  `references_to_symbol` (Go `ReferencesToSymbol`), `uses_function_own_bindings`,
  `type_equivalent_node`, `can_ignore_parameters` (Go
  `isIgnorableMapParameterList`), `unwrap_typed_expression` (Go
  `UnwrapZeroDurationExpression`).
- `returning_dispatch.rs` has functions that only select what they return, and
  the tests on `_tag` (`parse_tag_match`), `native_array.rs` the methods of arrays,
  `import_style.rs` the names of packages and index files.

## Rules shape

A Go rule file has a walk of its own. Here a `Rule` (`rule.rs`) is data: its name,
its severity, its codes, the version of Effect that it is for (`only`) and a
`Check`. The check says what the rule looks at, and has one function for one
node, one step or one file:

- `Nodes(kinds, f)`: each node of these kinds, in the order of Go `ForEachChild`.
- `Popped(kinds, f)`: the same for a Go walk with a stack.
- `Outermost(kinds, f)`: as `Popped`, but not inside a node for which `f` gave true.
- `Calls(f)`: each call whose function comes from a package with a `Module`, such as
  `Effect.map(..)`. `PoppedCalls(f)` in the order of `Popped`. A rule that first asks
  `is_effect_api(call.expression(), ..)` or the same for another module needs no other
  call.
- `Steps(f)`: each step of the flows whose function comes from such a package.
- `AllSteps(f)`: each step, for a rule on other functions, such as `Promise.all`.
- `Innermost { wanted, .. }`: from the inside to the outside; a find hides the nodes
  around it. Only for a file where a type has the `wanted` trait.
- `FileWith(wanted, f)`: once for such a file.
- `File(f)`: once for a file, for what does not fit.

A debug build also runs a rule on the calls, the steps and the files that `Calls`,
`Steps`, `Innermost` and `FileWith` leave out, and stops when it finds something. So
after a change there, run a lint of T3 Code and of the Effect cases with
`CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true`.

The runner has the loops. `rules::ALL` has the order of Go `rules.All`, and each
rule runs alone on a file, one after the other: do not mix them, as the order of
the type queries can change what the checker says.

- `ctx.report_node(node, diag::X, &[..])` is Go `ctx.NewDiagnostic` at
  `ctx.GetErrorRange(node)`; `report` takes a range, and `report_related` takes
  related information too.
- What a rule finds and its code fix needs is a function of its own
  (`unsafe_constructor(tp, call)`), and both call it.
- Rules that differ only in names are rows of one table with one body:
  `globals.rs` (the globals and new promises), `module_imports.rs`,
  `schema_sync.rs`, `effect_catch.rs`, `effect_in_failure.rs`,
  `redundant_error_step.rs`. `result_dispatch.rs` has what rules on the handlers
  of errors share (`catch_handler_ignores_error`, `catch_handler_returns_none`).
  Rules that say "a step calls `X`, it could be `Y`" give
  a `Renamed` or a `Replaced`, and their code fix is one line (`Fix::Rename`,
  `Fix::Replace`).

## Code fixes and refactors

`ls/action.rs` has `Fixable` and `Refactor`, which are data as a `Rule` is: a
`Fix` says what the fix looks at, as `Check` does. The function asks
`ctx.touches(node)` last, after the questions on types: Go looks at all places of
the file, and a type query can change the texts of later ones. `ctx.action(title,
&mut |tracker| ..)` adds the edit. `ls/rewriter.rs` has the edits and the calls that
many of them make (`access`, `call`).

## Options

`etscore.rs` has the options of the plugin. The texts of a config are interned, so
the options hold `&'static str`.

- `Switch` and `SWITCHES` are the options that are on or off, and `NameList` and
  `NAME_LISTS` the ones that are a list of names. A new one is one line in each.
- `OverrideOptions` are the options that the root and an override can both set,
  with one reader and one writer. A file has a list of references to the ones that
  count for it (`ResolvedEffectPluginOptions`); the last one that sets an option
  wins. Nothing is copied for a file.
- `DirectiveSet` (`directives.rs`) is the list of the comments of a file and which
  ones had an effect.

## API stability rules (0.51.1)

`experimentalApiUsage` (TS377135), `unstableApiUsage` (TS377136) and
`apiStabilityLeak` (TS377137, related TS377138) come from #772, #781, #787,
#790, #793, #796 and #798. Go `internal/typeparser/api_stability.go` is 5,023
lines, so the port splits it in Go order: `api_stability_p1.rs` (Go 1-1153:
levels, declared lookups, session, result conversion, keys, analysis state),
`api_stability_p2.rs` (Go 1154-2682: settlement, shared surfaces, symbol and
type surfaces) and `api_stability_p3.rs` (Go 2683-5023: declaration
surfaces, signatures and substitution, provenance, child boundaries, filters).
`api_stability_safety.rs` and `api_stability_inheritance.rs` are the Go files
of the same names. `checker_integration.rs` is the Effect-owned Go shim
`shim/checker/integration.go` (cached-field peeks such as
`GetResolvedMembersOfTypeIfMaterialized`); call it as
`known::foo(c, ..)`.

- The state of an analysis is `ApiStabilitySession` (Go `apiStabilityAnalysis`).
  It lives across rule calls that also use the type parser, so its methods take
  `tp: &mut TypeParser<'_>`. The safety scan is a part of it (Go `s.a`).
- A `LinkTable` maps each question to one number, a tag is a number in
  `EffectLinks::tags`, a surface is a range of such numbers, and a list of
  substitutions is the number of its first `Frame` (0 is none; equal lists have
  the same number). So a session has no owned parts.
- One surface is open at a time (`ApiStabilitySession::open`): a Go collector
  gets the surface to write to, here each collector adds to the open one.
- Go map iteration order is random. The port visits tags and surfaces in the order
  in which they were found; Go sorts exports, member table keys and dependencies,
  and the port sorts them the same way with Go byte order
  (`scanner_util::compare_go_strings`).
- `materialized_value_symbol_links` (the only `value_symbol_links` read) reads
  with a method that gives the symbol its id, as Go
  `materializedValueSymbolLinks` does with `ast.GetSymbolId`
  (`_tools/gen_shims/providers/typescript/checker/integration.go:340`). The
  other link reads of the shim (`typeNodeLinks`, `declaredTypeLinks`,
  `typeAliasLinks`, `sourceFileLinks`, `aliasSymbolLinks`) are `core.LinkStore`
  maps in Go (TypeScript-Go `internal/checker/checker.go:678-702`), which give
  no ids. The port gives none there either, as Go.
- The lists `allowedUnstableApis` and `allowedExperimentalApis` can be absent or
  empty: Go writes a root `[]` to build info, and its `cloneEffectOptions`
  (through `extends`) drops it (`etscore::Origin::Extends`).
- Dead Go branches are left out with a note: the `IndexSignature` case of
  `typeNodeMentionsReplacedParameter` and of `collectDeclarationProvenance`
  (an index signature has function-like data, so an earlier branch takes it).
- The rule walker (`rules/api_stability_leak.rs`) holds only its own state;
  its methods take `ctx`.
- Group and preset `maintainers` (`rules/metadata.go`) feed only the
  `effect-tsgo setup` CLI, the Oxlint presets and `metadata.json`. The
  tsconfig plugin entry has no preset key, so the port keeps only
  `group: "maintainers"` on the rule.

Checks: `scripts/effect/reference-cases.mjs` (542 cases at the tag; its
default tsconfig turns the 3 rules off, as Go `effecttest.DefaultTsConfig`),
`scripts/effect/go-unit-cases.mjs` (the inline sources of the Go unit tests,
the 3 rules on, `--pretty false` and `--pretty true`), and the fixtures
`unstable-api-usage`, `allowed-unstable-apis`, `experimental-api-usage` and
`api-stability-leak`.

### TS2790 with the stability rules

effect-tsgo 0.51.1, and the port of it, printed TS2790 ("The operand of a
'delete' operator must be optional") for `delete env.X` of an index signature
under `exactOptionalPropertyTypes`, when a stability rule was on. T3 Code
`apps/server` had 14 of them. TypeScript-Go keeps the symbol of a name that
someone asks for (`getSymbolOfNameOrPropertyAccessExpression`), and a later check
of the `delete` expression, which `floatingEffect` asks for, reads it as a
property that is not optional.

Since 0.76.2 `GetSymbolAtLocation` of the type parser gives nil for the operand of
`delete`, so nothing keeps this symbol and nothing is reported. The port does the
same (`typeparser/helpers.rs`). Always ask the type parser and not the checker for
the symbol of a node.
