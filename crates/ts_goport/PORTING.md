# ts_goport: rules for the port

This crate is a port of TypeScript-Go, function by function. [UPSTREAM.md](../../UPSTREAM.md) names the
revision (the pin). Read this page before you write or change code in the crate.

- [Rules](#rules), [Names](#names) and [Types](#types): how Go code becomes Rust code.
- [The heap](#the-heap): the objects of the compiler and their handles.
- [Checker data](#checker-data-checkertype_objectsrs), [AST](#ast-owned-by-ast), [Program](#program-owned-by-programrs)
  and [Threads](#threads): who owns what.
- [The store of `--fast`](#the-store-of---fast): what new checker code must do, because threads share types.

When a rule does not cover a case, choose the form that is nearest to Go. Add a `// PORT:` comment that tells
what you chose and why.

## Rules

- Start each file with `use crate::prelude::*;`. The prelude has everything in the crate.
- Port the whole Go function, in the order of the Go file, with its logic. Keep the comments of Go that explain
  behavior. Do not simplify, merge or "improve". The behavior must be Go's. This includes the order of the
  diagnostics. It also includes the order in which types are made: their ids decide the order of a union.
- If you cannot port something, call `unported!("goFunctionName")` at that point. Never return a guessed value.
- Three comments have a fixed start:
  - `// Go: file.go:LINE funcName` stands above each ported function.
  - `// PORT:` tells a difference from Go, and why no output changes.
  - `// PERF:` tells about a form that is only for speed or size.
- Port a Go `debug.*` call (`debug.Assert`, `debug.Fail`, `debug.AssertNever`,
  `debug.FailBadSyntaxKind`) with `gostd/debug.rs` (`go_assert!` and
  `debug::*`): the check stays on in release builds and fails with Go's
  "panic: Debug failure. ..." text and exit 2. A check that only the port
  has stays `debug_assert!`. About 50 older sites still have `debug_assert!` for a Go
  `debug.Assert`: change them when you touch the function.
- Do not edit a generated file by hand. Its first lines name the generator (`ast/ast_generated.rs`,
  `astdata/syntax_kind.rs`, `diagnostics/catalog.rs`, `diag.rs`, the protocol types and others).

## Names

- Go `camelCase`/`PascalCase` function or method -> Rust `snake_case` with the
  same words. `getTypeOfSymbol` -> `get_type_of_symbol`,
  `IsTypeAny` -> `is_type_any`, `GetJSDocTags` -> `get_js_doc_tags`,
  `isESSymbolLikeType` -> `is_es_symbol_like_type`.
  Rule: insert `_` before each capital that follows a lowercase letter or
  digit, and before the last capital of an acronym run followed by a
  lowercase letter; then lowercase. (`getTypeOfJSXElement` ->
  `get_type_of_jsx_element`, `ESSymbol` -> `es_symbol`.)
  Rust keywords get a trailing underscore: `type_`, `match_`, `ref_`.
- Go struct fields -> `snake_case` by the same rule.
- Exported and unexported Go names with the same snake name only collide when
  both exist in one Go type; then suffix the exported one with `_exported`.
- Go consts of flag types: `ast.SymbolFlagsValue` -> `SymbolFlags::VALUE`,
  `TypeFlagsAny` -> `TypeFlags::ANY`, `ast.NodeFlagsAmbient` ->
  `NodeFlags::AMBIENT` (all from `crate::flags`, generated from Go, same
  numeric values). Operators: `a|b` works, `a&b != 0` -> `a.intersects(b)`,
  `a&b == b` -> `a.contains(b)`, `a&^b` -> `a.without(b)`, `a&b` -> `a & b`.
  Raw bits: `.0`.
- `ast.KindFoo` -> `SyntaxKind::Foo` (`astdata::SyntaxKind`). Only difference:
  Go `JSDoc...`/`JS...` kinds are spelled `JsDoc...`/`Js...`
  (`ast.KindJSDocTypeTag` -> `SyntaxKind::JsDocTypeTag`,
  `ast.KindJSImportDeclaration` -> `SyntaxKind::JsImportDeclaration`).
  Range markers: `ast.KindFirstTypeNode` -> `SyntaxKind::FIRST_TYPE_NODE`
  (compare with `>=`/`<=`; SyntaxKind is `Ord`).
- Diagnostics: `diagnostics.Type_0_is_not_assignable_to_type_1` ->
  `diag::Type_0_is_not_assignable_to_type_1` (exact Go name,
  `&'static diagnostics::Message`).
- Go package-level functions in `checker` -> `impl Checker` methods when they
  touch type, symbol, signature, mapper or checker data, else free `pub fn`.
  Package-level functions in `ast`, `scanner` and `binder` are free `pub fn`s
  with the Go snake name.
- Go methods on `*Checker` -> `impl Checker` methods (`&mut self`; `&self`
  only when Go clearly only reads). Go methods on other structs -> methods on
  the Rust struct.

## Types

| Go | Rust |
|---|---|
| `*ast.Node` and every alias (`*ast.Expression`, `*ast.TypeNode`, `*ast.SourceFile`, `*ast.IdentifierNode`, `*ast.Declaration`, ...) | `Node` (Copy handle, `Node::NIL` = nil) |
| `*ast.NodeList` | `NodeList` (Copy handle, `NodeList::NIL` = nil) |
| `*ast.ModifierList` | `ModifierList` (Copy handle) |
| `*ast.Symbol` | `SymbolId` (`SymbolId::NIL`) |
| `ast.SymbolTable` | `SymbolTable` (Copy handle; nil map = `SymbolTable::NIL`) |
| `*ast.FlowNode` | `FlowNodeId` |
| `*Type` | `TypeId` |
| `*Signature` | `SignatureId` |
| `*IndexInfo` | `IndexInfoId` |
| `*TypePredicate` | `TypePredicateId` |
| `*TypeMapper` | `MapperId` |
| `*InferenceContext` | `InferenceContextId` |
| `*InferenceInfo` ; `[]*InferenceInfo` | `InferenceInfo` ; `Inferences` |
| `*diagnostics.Message` | `&'static Message` (`diagnostics::Message`) |
| `*ast.Diagnostic` | `Diagnostic` (owned, `core::Diagnostic`) |
| `[]*T` param | `&[T]` ; `[]*T` field | `List<T>`, of nodes `NodeSlice` (Copy handle, `NIL` = nil) ; a new list as a return | `Vec<T>` |
| `string` param | `&str` ; field or return | `String` |
| `int` | `i32` ; `int64` | `i64` ; `uint32` | `u32` ; `jsnum.Number` | `jsnum::Number` |
| `bool` | `bool` |
| `any` literal value (LiteralType.value) | `LiteralValue` enum defined in `checker/types.rs` |
| `core.Tristate` | `Tristate` (in `options.rs`) |
| `func(*Type) bool` param | `&mut dyn FnMut(&mut Checker, TypeId) -> bool` |
| `func(*Type) *Type` param | `&mut dyn FnMut(&mut Checker, TypeId) -> TypeId` |
| stored func fields | `Rc<dyn Fn(&mut Checker, ...) -> ...>` |
| other `*Struct` shared/mutated across calls | `Rc<RefCell<Struct>>` |
| `map[K]V` | `FxHashMap<K, V>`; use `goport_cell::index_map::IndexMap` when Go iterates and order matters for output, `goport_cell::sorted_map::SortedMap` for `std::collections::BTreeMap`. These have one copy of the code for all types. A hot cache of the checker is a `FlatMap` or a table of `goport_cell::map` |
| `collections.Set[T]` / `OrderedSet` | `FxHashSet<T>` / `IndexSet<T>` |
| `(T, bool)` / multiple returns | tuple |
| `...any` diagnostic args | `Vec<String>`, built with `args![a, b]` |

Handles are nil when zero. Go `x == nil` -> `x.is_nil()`, `x != nil` ->
`x.is_some()`. Do not use `Option<Handle>`. Pointer equality -> `==` on
handles.

Borrowing: types, symbols, signatures, nodes, their links and their lists are
objects of the compiler heap. Their handles are `Copy`, and a read or a write
of a field borrows nothing, so a loop over a list can call `&mut self`
methods. Do not copy a list to a `Vec` for it. Only the caches of `Checker`
are borrowed: do not hold a reference into one across a call.

## The heap

AST nodes, symbols, types, signatures, mappers, links, lists and names are objects in one heap of
the process (`parts/goport_cell/src/heap.rs`; its head tells why it is correct). The heap is a range of
32 GiB of addresses at a fixed start. A handle is a `u32`: the distance from this start in units of
8 bytes. So it is half the size of a pointer, and a read of a field is one instruction. On wasm a handle
counts bytes.

- **Nil** is handle 0. It reads as zeros: no flags, nil handles, empty lists. A write through it ends
  the process with Go's nil dereference.
- **Owners.** A `Bump` is one owner of memory in the heap: a parsed file, a checker, an emit. An object
  lives as long as its `Bump`. Its memory is then used again. A handle that lives longer does not panic: it
  reads zeros or another object. So nothing may keep a handle longer than the owner lives.
- **Defining an object.** `heap_struct!` (`list.rs`) makes the handle type and its fields:

  ```rust
  heap_struct! {
      /// Go `*ast.FlowNode`.
      pub struct FlowNode: (16) {
          flags, set_flags: FlowFlags = 0;
          node, set_node: Node = 4;
          antecedent, set_antecedent: FlowNode = 8;
      }
  }
  ```

  The number after the name is the size in bytes, and the number after a field is its offset. The compiler
  checks that a field is inside of the object and on its alignment. It does not check that two fields are apart.
- **Who can write a field, and when.** An object is complete before another thread can find it. After that only
  these fields change:
  - a *fact*: a field in brackets before the braces (`[ name, publish_name: Type = 16; ]`). It is nil until a
    thread publishes a value (`fact.rs`);
  - a word of bits: the word `bits` after the offset, or `heap_bits!`;
  - a field with the word `shared` after its offset (`depth, set_depth: u32 = 12, shared;`): each thread can write
    it, and each value is right. It gives no order, so it cannot say that another field is ready.

  All other fields are plain numbers for the compiler. Two threads that write one of them are a data race, also
  when both write the same value. A debug build stops at such a write when the checkers share a store. The
  default mode has no such check: use the thread sanitizer there (the head of `heap.rs` tells how).
- **Fields of some kinds.** All kinds of a type share `TypeId`, and the size of the object depends on the kind.
  `kind_fields!` and `kind_facts!` (`checker/type_objects.rs`) make such fields. The last part says which kinds
  have the field: `long_text, set_long_text: Str = 36, |k| k == K::Literal;`. Two kinds can use one offset.
  A debug build stops when the kind does not have the field. A release build then reads the value of another
  field, so test the kind first.
- **Small values in a field.** Numbers, flags and handles work as they are. For a `u8` enum use `scalar_enum!`:
  - `scalar_enum!(Kind: A B; C)` for a field that is written before the handle is known and never again. The
    variants are in the order of their numbers, and the last one is after the `;`.
  - `scalar_enum!(Kind, [A, B, C])` for a field that can change.

  `scalar_newtype!` is for a struct with one such field.
- **Lists and texts.** `List<T>` is a Go slice that nobody changes: one handle. `Str` is a text, and `Name` is an
  interned text: two equal names have the same handle. The value of a string literal type is a `Name`, but a long
  one is a `Str` until the first read. So read it with `literal_text()`.
- **Tables.** Rust makes a copy of the table code for each type of a map. So use a table that has one copy:
  - `FxHashMap` and `FxHashSet` are the normal maps. They run one copy of a changed `hashbrown`
    ([crates/vendor](../vendor/README.md)). Do not use the maps of `std`.
  - `FlatMap` and `ClearMap` (`checker/flat_map.rs`) are for the hot caches of a checker.
  - `goport_cell::table::NameMap` maps a name to a handle, in the heap. It is Go's `SymbolTable`.
  - `goport_cell::record::RecordTable` has a value for each number of a dense index.
  - `goport_cell::map::{HMap, HSet, PairMap}` have a handle or a number as the key, for one thread.
  - `goport_cell::shared::{HandleSet, PairMap}` are for many threads: a read takes no lock.
  - `goport_cell::index_map::{IndexMap, IndexSet}` keep the order of insertion: for output.
  - `goport_cell::sorted_map::SortedMap` is a small map in the order of its keys.
  - The heap of a checker frees nothing before its end. So a temporary `NameMap` or symbol table ends with
    `clear(heap)` (Go `clear(m)`): the next map that grows takes its memory.
- **Memory outside of the heap** (`Vec`, `String`, `Box`, `Rc`) comes from the allocator in `alloc.rs`.
- **The wasm module** has a changed standard library (`scripts/wasm/std.patch`), because its code is smaller. Memory
  goes back at each drop, as in the native build, so no value needs a call of its own for that. Two things are different:
  - A drop gives the allocator only the pointer. So the global allocator must be the one of `alloc.rs` (`Alloc`).
  - `RefMut::map_split` is not there, and a thread local has no destructor.
- `unsafe` is only in `goport_cell`. The other crates of the port (`ts_goport` and `parts`) forbid it in
  `Cargo.toml`. Outside of the port, `crates/ts_wasm` and `crates/vendor/hashbrown` have some, too.

## Checker data (`checker/type_objects.rs`)

`checker/type_objects.rs` has the Go structs `Type` with its kinds,
`Signature`, `CompositeSignature`, `TypePredicate`, `IndexInfo`, `TypeAlias`,
`TupleElementInfo` and `ConditionalRoot`. Each is an object of the compiler
heap (`goport_cell::heap`), and `TypeId`, `SignatureId`, ... are 4-byte
handles that work as the Go pointers. Every thread and every checker can read
every object.

- Fields: `t.flags()` is Go `t.flags`, and `t.set_flags(f)` is
  `t.flags = f`. A read of nil gives zero, nil or an empty list. Go panics
  there: when Go's panic is expected output, test for nil first
  (`core::go_nil_dereference_at`).
- Kinds: all kinds of `Type` share `TypeId`. A field has one place in every
  kind that has it, so `t.as_union_type().origin()` and `t.origin()` are the
  same read. A cast (`as_union_type`) checks the kind also in a release build,
  and ends with Go's "Invalid type cast" (exit 2). A read of a field does not:
  see "The heap".
- Lists: `List<T>` is a Go slice: a handle of an immutable shared list.
  `Span<T>` is a part of one. `self.list(&vec)` makes one. `a.same(b)`
  compares the identity (Go `core.Same`), `*a == *b` the elements.
- Symbols (`core/symbols.rs`): `SymbolId` is Go `*ast.Symbol`. `SymbolTable`
  is Go `*ast.SymbolMap` (ts#64979): a walk has the insertion order, a symbol
  that replaces another one keeps its place, and `delete` leaves no gap. It
  stores the names, so it needs no name proxy. Members of classes, interfaces
  and references have this order (ts#65093). `get_named_members` sorts those of
  other types. `Name` is an interned text, so a compare of two names compares
  handles. `Known::new("then")` is the constant name of a text that is in
  `known_names.in`.
- Memory: the heap of the checker (`self.heap`) owns what the checker makes,
  and frees it with the checker.
- Order: `t.id()` and `sig.id()` are the Go ids (creation order in the
  checker), and `get_symbol_id(s)` is Go `ast.GetSymbolId`. `x.bits()` is the
  handle. It is a good key of a map, but it depends on the memory: an order,
  a text or output never uses it.
- Mappers (`checker/mapper.rs`): Go `*TypeMapper` is a `MapperId`, and
  `m.Map(t)` is `self.mapper_map(m, t)`. A type can keep its mapper, and every
  thread can read the type, so a mapper has no closure and nothing that only
  one checker knows. Where Go passes a function, the mapper has the kind of
  the function and its data.
- Inference contexts (`checker/inference_context.rs`): a context, its two
  mappers and its inferences are one object of the heap. The candidates grow
  in lists of `self.inference_heap` (`add_candidate`), and nobody else holds
  such a list. The comparer is a `TypeComparer`, not a function. With frames
  a context is open until the computation that made it ends. Then it is
  closed: nothing in it changes any more, a fixing read fixes nothing, and an
  inferred type that is still missing is a fact.
- Links (`checker/links.rs`): `self.alias_symbol_links(s)` is Go
  `c.aliasSymbolLinks.Get(s)`. It gives the handle of the struct, and makes
  the struct when there is none. Hold the handle, as Go holds the pointer.
  `self.find_alias_symbol_links(s)` makes none and gives nil, which reads as
  zeros. The symbol, type and signature of a node have their own methods
  (`linked_symbol(n)`, `link_symbol(n, s)`). `value_symbol_links(s)` gives the
  symbol an id (see Threads).

## AST (owned by ast/)

Go reads the syntax tree with plain field reads. So do we. A `Node` is a
4-byte handle of an object in the compiler heap (`goport_cell::heap`), and
a field read is one load. It needs no context, no guard and no lock, and
all threads can read all nodes. `ast/mod.rs` lists the modules. The comment
at the top of each module has the details.

- The object is a header (kind, flags, parent, pos, end, id) and one 4-byte
  slot for each field of the kind. A parsed node and a node of a factory
  have this one form. `tools/ts_ast_codegen` makes the layouts, the
  accessors, and the `new_*` and `update_*` functions
  (`ast/ast_generated.rs`). Do not edit that file by hand.
- Names: `node.Kind` -> `n.kind()`, `node.Flags` -> `n.flags()`,
  `node.Parent` -> `n.parent()`, `node.Pos()`, `End()`, `Loc` -> `n.pos()`,
  `n.end()`, `n.loc()`. `node.AsBinaryExpression().OperatorToken` ->
  `n.operator_token()`: one accessor for each Go field name, for all kinds
  that have the field. `ast.IsX(node)` -> `is_x(n)`. When a Go `Node`
  method and a field have the same name (`Name()`, `Body()`, `Type()`), the
  accessor is the method.
- Nil: `Node::NIL` is 0. A read of a nil node, or of a field that the kind
  does not have, gives zero, nil or an empty list. Go panics there. When
  Go's panic is expected output, test the kind first and call
  `go_node_as_panic(n, "Block")`. A write of a field that the kind does not
  have panics.
- Lists: `NodeList`, `ModifierList` and `NodeSlice` are `Copy` handles too,
  and deref to `[Node]`. A loop over a list borrows nothing, so do not copy
  a list to a `Vec` for it. A nil list is not the same as an empty list
  (`is_nil()`), as in Go. Two handles are equal when they are the same list
  (Go pointer equality).
- Text: `n.text()` gives a `&'static str`. The text of an identifier is an
  interned `Name`. To compare it, use `n.text_is(&name)` or two
  `n.text_name()`: this compares handles and reads no text.
  `known!("prototype")` is the constant name of a text that is in
  `known_names.in`.
- Binder fields: `n.symbol()`, `n.local_symbol()`, `n.locals()`,
  `n.next_container()`, `n.flow_node()`, `n.end_flow_node()`,
  `n.return_flow_node()`. The binder writes them into the node
  (`n.set_symbol(..)`), as in Go. A setter is for the parser, the binder
  and the few places where Go writes a field of a finished node. Every
  other change makes a new node (`update_*`).
- Flow nodes (`ast/flow.rs`): `FlowNodeId` is a handle with `flags()`,
  `node()`, `antecedent()` and `antecedents()`. A flow node has only the
  words of its kind.
- File data: `get_source_file_of_node(n)` gives the SourceFile node.
  `source_file(file)` gives its data (Go `*ast.SourceFile`),
  `source_file_info(file)` what the parser set, and `file_bind_data(file)`
  what the binder set. They give a guard (`FileRef`) that keeps the file.
  For a small read, `with_source_file(file, |f| ..)` is faster. A parsed
  file has data only after `ParsedFile::register`. A diagnostic reads the
  name of its file when it is made. So before the registration, make it with
  a nil file, and give it the file later (`Diagnostic::set_file`).
- Keys of maps: when the memory of a node is freed, a new node can get its
  handle. So a map that can live longer than its nodes has `n.id()` as the
  key. The process gives an id only once. The links of nodes do this.
- Order: handles and ids depend on the timing of the threads, so `Node` has
  no `Ord`. A sort or a hash loop that reaches output uses positions, paths
  or an index, never a handle or an id.
- Memory: a parsed file owns its nodes, its binder data and its caches (see
  "Program"). Every other node belongs to the memory that was current when
  the factory made it: an emit, a to-string call of the checker, a scope, a
  program version of the language server, or the thread (`ast/heaps.rs`).
  **A table that lives longer than such a memory must not keep one of its
  nodes.** A freed handle does not panic: it reads zeros or another node. In
  a debug build (`CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true` for the release
  tests) `kind()` of a freed node panics until the memory is used again.
- To-string calls: Go `getNodeBuilder` returns `release`, and its callers
  defer it. Here the entries of `checker/printer_impl.rs` open a print scope
  (`enter_print_scope`), and the end of the outermost scope frees the nodes
  of the call. A call that puts one of its nodes in a cache, or returns one,
  keeps them all with `pin_print_scope()`.
- Walks: `n.for_each_child(|c| ..)` and `n.iter_children()` give the
  children in Go's order. `NodeVisitor` (`ast/visitor.rs`) is Go's visitor.

## Program (owned by program.rs)

`core::GoProgram` is fixed. **Pending Theo's approval (A1, multi-program
plan):** this model replaces one program per process. The batch that adds
it is not accepted until Theo approves.

- `GoProgram` is one program version (Go makes a new `Program` for each
  edit). It has an `id` (`core::next_program_id`), the options and its
  program state.
- `ast::SourceFile` is one parsed file (Go `*ast.SourceFile`). It is in an
  `Arc`, and every thread can read it and its nodes. The loader, the parse
  caches and the program versions share the `Arc`, as Go shares the
  pointer. The file registry (`ast/file_version.rs`) finds the file of a
  node: `ast::source_file(node)`, `ast::go_file(node.file_index())`.
- What all threads read of a program version is in
  `program::VersionTables`, behind an `Arc` in the leaked `ProgramState`:
  the program files, the checker of each file, the declaration diagnostic
  cache, and in `GoSharedState` the maps of the frontend program. These are
  the maps that the loader made (`ProcessedFiles`), shared by `Arc`. No
  table is made again for a version, and a version from Go's
  `UpdateProgram` shares every map that the edit did not change.
  Read the tables with `with_tables(|tables| ..)`, which keeps the `Arc` of
  the current version in a thread-local, so a hit costs no atomic
  operation. A closure must not enter another program. The program of a
  one-program process leaks its tables and reads them with no lock or
  thread-local.
- `program::release_program` frees the checker pool, the emit pool, the
  frontend and the tables of a version. The frontend `NewProgram` goes
  with its last `Rc` holder. Each checker worker frees its checker and the
  nodes that it made (`free_synthetic_nodes`), and each emit thread frees
  the nodes that it made. A worker, bind, emit or search thread gets a
  copy of the tables `Arc` in its `WorkerSeed` and keeps it until it ends,
  so a thread can finish its work after the release, as a Go goroutine
  that holds the program does. A read of a released version's tables on a
  thread with no copy panics ("program version N is released").
  `GOPORT_KEEP_VERSION_TABLES=1` keeps them (A/B runs and a field
  fallback). The `GoProgram` shell and the static files (below) stay
  leaked. A one-program process forgets its checkers and the nodes of both
  pools at the end, like Go. Watch mode uses
  `program::release_program_in_background`: the old checker pool stops
  without a wait, and the old checkers are freed on the pool threads while
  the new build runs. A full build keeps the old frontend program until
  after the status report, so its free is not in the rebuild time.
- The parse tasks of a load go with the loader. Go's garbage collector
  frees them. Here the `sub_tasks` and `loaded_task` links make an `Rc`
  cycle when files import each other, so the `FilesParser` drop takes
  those links out. A one-program process forgets the loader
  (`with_loader_state_forgotten`), so it does not pay for the free.
- Go's garbage collector frees old data in the background, never in a
  request. On the dispatch thread of the LSP server, the large frees
  wait until the answer is sent (`gostd::local::drop_later`): the tables
  and frontend program of a released version (`ls_program::release_now`)
  and the parse tasks of a load. The dispatch loop drops them after each
  message, while no message waits (`drop_garbage`); more than 16 are
  dropped even when messages wait. Other threads drop them at once.
- Static and freeable files (`ast/file_version.rs`). A static file lives
  until the process ends. All files of a one-program process are static.
  In a language server, API or watch process a later parse of a path is
  freeable (`ast::freeable_path`; `tsc --watch` and `tsc -b --watch` set
  `ast::set_watch_process`). In a language server or API process that
  released a program, the first parse of a path is freeable too, except for
  a lib (`ast::frees_first_parse`), so a session that opens and closes new
  files or projects does not grow. Before that release nothing can be given
  back, and the main project is faster with static files: they need no pin.
  A freeable file dies with its last `Arc`, as Go's GC frees a file. The
  holders are the parse caches, the frontend program, the `VersionTables` of
  each program version that has the file, an API lease, and what keeps
  diagnostics (below). An API lease (`acquire_source_file`) notes its path
  before the parse, so its file is always freeable.
  A file owns the memory of its parse, its bind and its caches (lazy JSDoc,
  tokens, API and language service data: `SourceFile::caches`), so all of
  it goes with the file. A read of a node does not ask the registry, so a
  thread reads the nodes of a freeable file only while a holder lives. Two
  guards help: a thread that reads a freeable file pins it, and the memory of
  a dead file stays until the second pin release after its death
  (`end_pin_epoch`: when a `ReleasedProgram` drops, and after the answer when
  a lease or a parse for auto-import ends). A pin release drops only the pins
  of the files that are in no live program (`Pin::is_old`), so an edit in one
  project does not make the next one pin its files again. A read of a dead
  file by its id panics ("file version N is released"). File ids are never
  used again.
  The nodes of a freeable file get their ids from the file (`node.rs`
  `FileIds`), in runs of 64, on first use as in a static file. The nodes of a
  new version of an open file get them at once. The runs come back with the
  memory of the file.
  `GOPORT_FREE_FILE_VERSIONS=0` makes all files static, and `=1` makes
  later parses freeable in any process (`goport_multiprog`).
- Parses that watch mode keeps (not in Go, for time). Go `tsc --watch`
  parses every file again after a config change. Here that build keeps the
  parse of a file whose text is the same and that has no diagnostics in
  the last snapshot (`WatchCompilerHost::reuse_parse`; Go's error summary
  groups errors by file object, and a copied diagnostic keeps the old
  one). Its parse options must be the same, or differ only in the module
  indicator options while the parse did not read them
  (`SourceFileInfo::is_parse_with`). The parse workers skip the parses
  that the host keeps (`CompilerHost::cached_source_files`) and parse the
  other files, as Go does on goroutines. A diagnostic that a watch build
  copies from the last build (Go `repopulateDiagnosticsOfFile`) points at
  the files of the build that made it, and Go prints it from them: the new
  snapshot holds them (`Snapshot::held_file_versions`).
  `tsc -b --watch`: Go parses every file of each project that it builds
  again in each cycle (`resetCaches`). Here a file keeps its parse while
  its modification time does not change, no watch event names it and no
  build wrote it since the parse (`BuildHost::watch_source_file`,
  `BuildHost::drop_written_watch_sources`), so a cycle parses only the
  changed files, on the loading thread.
  A `.d.ts` or `.json` file still comes through `source_files` (Go
  `sourceFiles`) first, which keeps the first parse of a cycle until the
  cycle ends, as in Go: a project that builds beside an upstream project
  (no reference) can read the upstream `.d.ts` before that build writes
  it, and a downstream project of the same cycle then gets the old parse
  (bwsig1, `build_watch_keeps_the_first_dts_parse_of_a_cycle`).
  A config change keeps the parses too
  (`BuildHost::keep_watch_sources_for_config_change`). When it gives a
  project other module indicator inputs (`ModuleIndicatorInputs`), the
  kept parses of that project's files that read their options go, unless
  the new inputs give the same options
  (`BuildHost::drop_kept_parses_whose_module_indicator_options_change`).
  An overflow drops all. The parse workers parse ahead in the first build
  and in the cycles with a config change or an overflow
  (`BuildHost::prefetch`).
  A task keeps the files that its errors point at until its next build or
  a reset of its status (`BuildTask::held_file_versions`).
- A `tsc -b` build (`goport_build`, `tsgo -b`) is a multi-program process,
  like Go: each project's program is a version made with `new_program` and
  `program::new_program_version`, and it is released when its task
  reports. The build host shares its parsed `.d.ts` and `.json` files
  between the programs, and the parse workers of a later program do not
  parse them again (`CompilerHost::cached_source_files`, not in Go). A file
  that one program parsed and left out (a deduplicated package) can be a
  program file of a later one. The programs are made on one
  thread, but each program's check starts on its own checker pool when
  the program is made (`incremental::Program::start_check`), and a
  released pool frees its checkers in the background
  (`program::release_program_in_background`). So the pools of up to 4
  started projects work at the same time, like Go's goroutines. A
  project's emit starts behind its check when `Program::start_emit`
  allows it, and its writes wait in a buffer
  (`buffer_early_emit_writes`) until the task finishes. The flush makes
  each write once, as Go's emit goroutines do, also after a failed write.
  When one failed, the files emit again from the start state and each
  write gives the flush's result with no write (`emit_files::Writes`), so
  the TS5033s, the emitted files, the d.ts signatures and the build info
  are Go's. The API build flushes on its orchestrator thread only
  (`flush_writes_on_this_thread`). Only that thread reaches its file
  system, so an API build emit with no early emit (noEmitOnError, F1 to
  F4, `GOPORT_EARLY_EMIT=0`, or no incremental state) also keeps its
  writes, and that thread flushes them when the emit ends, with the same
  replay (`EmitFilesHandler::emit_with_writes_here`). So a TS5033 is in
  its file's result, sorted and in `emitDiagnosticsPerFile`, as in Go.
  `tsc -b` and `tsc -p` write at once there. When each API write is a
  client `writeFile` call (`System::client_writes`), and the build is not
  single-threaded, the flush writes in rounds (each file's outputs before
  its declarations first), and after a failed write whose file's d.ts
  signature then panics it makes only the writes that Go's race mostly
  makes before that panic (`emit_files::flush_client_writes`, see Exit
  codes). A task finishes
  when its check and its early emit (when it has one) have ended (the
  barrier jobs behind them also
  wait for the emit pool, `program::send_checker_barrier`), in the order they end, or in build
  order when the outputs of the tasks overlap. A project's emit
  runs on its own checker threads and its own emit pool (see Threads):
  the emit resolver needs the file's checker, which lives on its worker
  thread.

  Known gaps (README "Known problems", K2). Go loads the programs of the
  started tasks at the same time; here they load one at a time on one
  thread. So a project that imports another project's output without a
  reference can read it before or after Go's reader does:
  - G1: the reader references a project that builds before the writer.
  - G2 (the rest): several large projects with the default builders.
    Their affected-file walks wait for the loading thread: for an
    emit-only task, and for a checked task too
    (`incremental::Program::start_check`; Go runs `collectAllAffectedFiles`
    on the task's goroutine). k2redis1 repro: 3 checked projects.
  - G3: a `noEmitOnError` project has no early emit. It finishes when its
    check ends, then emits and writes; Go's builder writes when that emit
    ends. Starting its emit when its check ends (k2gaps1 round 1) broke
    small shapes where Go and the port agreed (state note
    `k2gaps1-round2-2026-10-08`).
  - G4: a project that is not `incremental` or `composite` has no
    incremental state and no early emit. It finishes when its check ends,
    then emits and writes on the loading thread; Go's builder emits the
    whole program and writes when that emit ends. k2gaps1 rounds 1 and 2
    gave it an early emit of the whole program with buffered writes. That
    broke two things where Go and the port agreed (state note
    `k2gaps1-round3-2026-10-08`):
    - `--verbose` on a no-op build named another oldest output than Go:
      the buffered writes fall within about a millisecond.
    - Probe `inv_noeoe_noninc_m6` (`tsc -b p1 p2 p3 --builders 2`, none
      `incremental`): p1 is a large `noEmitOnError` writer, p2 a checked
      project, p3 reads p1's output without a reference. Go and the port
      give TS2305: p2 finishes first. With G4 fixed and G3 not, p2 under
      load finished after p1's check, so p3 read p1's new output. Fix G3
      and G4 together.
  - A large `noEmitOnError` project with a syntax error (k2gaps1 probes
    `noeoe_syn_comp`, `noeoe_syn_inc`): it has no checker work, so it
    finishes at once, in start order. This is G1's family.
  - G5: the other projects with no early emit finish when their check
    ends, then emit and write, as in G3; Go's builder writes when that
    emit ends. These are the projects where `check_cannot_see_outputs`
    fails (F1: node16 or nodenext with a checked relative module name
    without an extension; F2: a program file inside `outDir` or
    `declarationDir`; F3: a `node_modules` segment in either), and the
    other `early_emit_options_allow` cases: `preserveSymlinks` (F4),
    `outFile`, `--generateTrace`, and every project with
    `GOPORT_EARLY_EMIT=0`. `--singleThreaded` is not a gap: Go's build
    then runs one task at a time (execute/build/orchestrator.go:919
    `rangeTasks`).
  - C1 rate shift (int56; state note `int56-decision-2026-10-09`). C1
    makes a task with early emit finish when its emit pool jobs end
    (`program::send_checker_barrier`), as Go's task finishes
    when its emit ends. In probes `c1_fan_imp_b2` and `c1_fan_nc_k600_b2x`
    a small project k (one big file) and a big emit project w build
    together, and readers read w's output without a reference. On loaded
    zbook the rare answer (rc 0) came from int56 in 13 of 90 runs, from
    R184 in 1 of 90 and from Go in 2 of 90 (Fisher p about 0.001). The
    answer stays in Go's set, and quiet hosts gave one answer. Cause: in
    the full build the port's k finishes late (350 to 460 ms against Go's
    140 to 180 ms), so k and w almost tie, and C1 moves k a little later.
  - G6, partial writes: Go writes each output when the emit of its file
    ends, so a task that loads during that emit reads some files old and
    some new. The port keeps an early emit's writes until the task
    finishes (`buffer_early_emit_writes`), so it reads all old or all new.
    node-redis step 2: Go reads `commands/index.d.ts` old and
    `AGGREGATE.d.ts` and `CREATE.d.ts` new in 6 of 6 runs; the port reads
    all old (k2redis1). A Go clock for G1 alone does not fix this.
  - G7, beside-sources build order: when up-to-date projects write their
    outputs beside their sources, the port's build order rule
    (state note tscb-order-decision-ext-2026-10-01) changes which d.ts
    version a reader without a reference sees: in probe P3 Go reads all old
    in 6 of 6 runs and the port all new (k2sched/go-model-check.md). The
    rule changes output, not only speed.
  - G8, status checks on one thread: with `--builders 2` a slow status
    check on the loop thread delays the writer, so the reader reads old
    output where Go reads new in 6 of 6 runs (probe q1b2,
    k2sched/design-a-check.md). Go runs each status check on the builder
    that takes the task.
- `tsgo --lint` (not in Go) has many programs, and no file changes while it runs. So
  its programs share more than those of a build, and each one has a loading thread of
  its own (`lint/host.rs`): some load while others are checked. `SharedLoads`
  (`frontend/compiler/shared_loads.rs`) has one copy of each file, parsed and bound,
  one table for the file system and the package.json files, and the module
  resolutions of the programs with the same options. All files are freeable: a file
  goes with the last program that has it, when all programs are loaded. The threads
  decide the order of the binds, so the number in a private name is the place of its
  class in the program, not the id of the class (`PrivateNumbers`).
  The checkers of all programs share the CPUs (`lint/schedule.rs`). A program has 1 to 4
  of them by the nodes of its listed files, the same number on each machine, and not
  Go's 4. A tsconfig with `checkers` decides for itself. The thread of a checker waits
  for a CPU before it makes the checker (`program::set_checker_gate`).
- An incremental `noEmit` program of more than 32 files skips Go's d.ts
  walk (t3inc1, not in Go; `incremental/affected_files.rs`
  `skips_dts_walk`). When a changed file gets a new d.ts signature, Go's
  `collectFilesAffectedBy` emits the d.ts of each importer to
  see if its signature changed too (on its threads since ts#64659, one at a
  time when this was measured). After a fresh build every stored
  signature is a version, so the walk goes through the whole importer
  closure. On T3 Code apps/server one edit made 675 serial d.ts emits, and
  the incremental run took 1.6x the cold run (Go at the pin: 1.4x). A small
  closure can cost as much: in T3 Code packages/contracts an edit of a file
  with 11 importers made 11 d.ts emits that took 1.0 s, against 0.35 s for
  the cold run, because printing the inferred Effect Schema types costs
  more than checking them. The walk does not change which files are
  checked again: Go removes the cached diagnostics of the whole closure
  anyway. Under `noEmit` it sets only the stored signatures and the full
  pending emit kind of the files that it visits. So under `noEmit`, without
  `assumeChangesOnlyAffectDirectDependencies`, in a program with more than
  32 source files that are not declaration or JSON files, two rules apply
  (t3inc1, t3inc3):
  - Walk skip: each file of the closure of a changed file with a new d.ts
    signature is affected and stores its version as signature, with no
    d.ts emit. This gives the full emit kind to each file of the closure.
    Go gives it to the files that its walk visits, always the direct
    importers, and gives the d.ts kind of `handleDtsMayChangeOf` (none
    without declarations) to the deeper files. So the rule applies only
    when each deeper file that is not a changed file is already pending the
    JS part of the full kind (`walk_skip_keeps_pending_emit`).
  - Own signature: when more than 32 files import the changed file (directly
    or not), its own d.ts signature is still computed: when it did not change,
    only that file is affected, as in Go. With 32 or fewer, the changed file
    uses its version too, so its closure is checked again with no d.ts emit,
    unless it or a file of its closure affects the global scope (the version
    would then make every file of the program affected, where Go's d.ts emit
    may find no change and affect only the changed file) or its stored
    signature is its version (then its text did not change, and Go's emit
    decides). Go makes only the changed file pending when its d.ts did not
    change, so the rule applies only when each file of the closure that is not
    a changed file is already pending the full kind. In T3 Code
    packages/contracts the d.ts emit of orchestrationV2.ts alone took 0.63 s,
    against 0.36 s for a cold run: two of its inferred types exceed the length
    that the compiler serializes (TS7056).

  A fresh build makes every file pending with the full kind. A `noEmit`
  build emits no JS, and with declarations it clears only the d.ts errors
  part, when its d.ts errors pass runs: Go runs it only when the run reports
  no other diagnostic (program.go:2082). So in a project that never emits,
  the walk skip always applies. The own signature rule applies when the
  project has no declarations, and with declarations while the d.ts errors
  part stays pending (T3 Code apps/web, `composite`, keeps the full kind on
  every file; its runs report Effect suggestions). After an emitting build
  both give way to Go's walk until the files are pending again.

  In the run that takes a rule, the output, the diagnostics and the pending
  emit are Go's. The build info differs from Go's only in what the skipped
  d.ts emits give Go: in `fileInfos` these files store versions where Go
  stores d.ts hashes, and `packageJsons` and `missingPackageJsons` lack the
  package.json files that only those emits look up for module specifiers.
  Both are what a fresh build stores. The package.json lists only feed the
  up-to-date checks of `tsc -b` and watch. A change that affects the global
  scope makes every file compute its d.ts signature, as in Go, except the
  files that a rule gave their version in the same run (T3 Code apps/web, a
  global edit and a contracts edit in one run: 1,447 files, and 1 of 2,095
  missing package.json files).

  In a later run, a change of a file that stores its version and keeps its
  d.ts counts as a new signature, so its closure is checked again. Go checks
  only that file. When a file of that closure affects the global scope,
  every file is checked again, still under a cold run. When the changed file
  itself affects the global scope, every file also computes its d.ts
  signature (Go's global path): on T3 Code apps/web, after an export change
  of a utils.ts that skips the walk (2.40 s; Go's walk 4.70 s), the next
  body edit of a file with `declare global` took 4.74 s (Go's walk 0.29 s).
  The diagnostics stay Go's, but Go can keep an old error after a file is
  deleted, and ours does not. When an emitting build without declarations
  came in between (one with declarations stores the d.ts hashes again), that
  later run takes Go's walk from the versions, so `affectedFilesPendingEmit`
  also holds the files that import the changed file, and the next emitting
  build writes them again (the same bytes). Go writes only that file. In the
  t3inc3 matrix of 5 option sets and 9 sequences of `--noEmit` runs and
  emitting builds on 91 files (EMIT7 to EMIT9: body edits next to a file
  that affects the global scope), the emitting builds write the same files
  as with Go's walk (`GOPORT_DTS_WALK_FALLBACK=0`) in 43 of 45 cells, and
  never fewer files in any cell. (In 1,250 random projects with edits, 19
  runs wrote another set of files, one of them fewer files. No old file
  stayed on the disk.) The other 2 have no declarations (with and
  without `sourceMap`) and run a fresh `--noEmit` build, a `--noEmit` change
  of `Shape` that skips the walk, an emitting build, and a `--noEmit` body
  edit of b5.ts (it imports a.ts). The next emitting build then writes c5.js
  (it imports b5.ts) again, and its map with `sourceMap`.

  Go's tsc, tsbuild and tscWatch baselines never reach the limit: a
  program has at most 23 such files, and at most 6 in a baseline that uses
  `noEmit`. `GOPORT_DTS_WALK_FALLBACK=0` runs Go's walk and Go's
  signatures. `scripts/goport/t3-incremental-bench.sh` measures it.
- When a changed file that affects the global scope gets a new d.ts
  signature, every file makes its d.ts emit (Go
  `handleDtsMayChangeOfAffectedFile`), one at a time, where Go runs them on
  a work group (`collectAllAffectedFiles` loop 2). In T3 Code apps/web an
  edit of a component with `declare global` takes about 2x a cold run, on
  main and with the fallback (`t3-incremental-bench.sh -c web-global`, wall
  medians of 5 runs: 2.40 -> 4.97 s on main, 2.42 -> 5.18 s with it).

`program.rs` defines `load`, `bind_all`, the Go
`Program` methods as free functions with Go snake names (`get_resolved_module(file, name, mode)` ->
`*module.ResolvedModule` port as `Option<ResolvedModule>` struct with Go
fields, `get_source_file_for_resolved_module(name) -> Node`, ...), the
checker pool, and diagnostic sorting. `options.rs` defines Go-shaped
`CompilerOptions`; read it from `prog().options`.

## Exit codes

`tsgo`, `goport`, `goport_emit` and `goport_build` compile and report
through the shared `execute::execute_tsc` (Go execute/tsc.go) and
`execute::tsc` modules, as Go `tsc` does. `tsgo` returns the Go status, or
SIGINT or SIGTERM ends it ("Process start").
`goport` and `goport_emit` return the tsc status (Go
execute/tsc/emit.go:65): 0 success, 1 diagnostics with emit skipped, 2
diagnostics with emit not skipped. Under
noEmit, a program with no emittable file (no inputs, or only `.d.ts`
files) exits 2. `goport_build` returns the Go build status, which can also
be 3 or 4. Unported code, a failed check of the port (`assert!`,
`expect`, `std::panic!`) and a worker-thread failure
exit `execute::tsc::EXIT_UNPORTED` (70, `EX_SOFTWARE`). Go uses 0 to 6 (3
in cmd/tsc/sys.go:128, 4 in build mode, 5 NotImplemented, 6 cancelled), so a
harness must treat a goport exit of 70 as a crash, never as a tsgo status.

Two ends have no Rust panic:

- Out of memory: the text `error: out of memory`, and the limit when there is one (`ulimit -v`, `ulimit -d`). Then exit
  code 2, as Go. The heap has a limit of its own, 32 GiB, which Go does not have (`goport_cell/src/heap.rs`).
- A full stack: Rust prints `thread .. has overflowed its stack` and aborts, so a shell shows 134. Go exits 2. The frames
  of the port are smaller, so it needs deeper code for that (`gostd/stack.rs`).

`panic!` in the crates of the port is a macro of `gopanic.rs`: Go
`panic(text)` for a state that Go does not expect either. The guards treat
it as a port gap, so a server goes on, but a run of `tsgo` that it ends
gets the end of Go: `panic: <text>` (without the suffix below) and exit
code 2.

A site where the pinned Go panics on the same input uses
`core::go_panic(message)`, not `panic!`. It is not a port gap: the guards
that keep a run going pass it on (`core::resume_go_panic`), and the bins
end the run as the Go runtime does. The output written so far stays,
stderr gets `panic: <message>` (then the port site in place of the
goroutine trace), and the exit code is 2 (`core::EXIT_GO_PANIC`).

Go `sync.WaitGroup.Go(f)` recovers a panic in `f` and panics again, so the
runtime line ends with ` [recovered, repanicked]`. Where the port runs
such a goroutine on the dispatch thread (background queue tasks, their
timer continuations, the telemetry ticker, the idle auto-import warm), it
runs `f` under `core::go_wait_group_task`. Where the port runs it inline
inside work that a Go `recover()` guards (the auto-import registry build
under a request), it runs `f` under `core::go_wait_group_goroutine`: a Go
panic ends the process there, because Go's recover sees only its own
goroutine. Go's `Program.Emit` emits each file on a work group goroutine
unless the program is single-threaded. The port waits for its emit jobs
under `core::go_work_group_task` (`program_emit::wait_emit_jobs`), so a Go
panic in an emit (an `es_decorator` nil dereference, or the d.ts signature
of a file after a failed write, incremental/snapshot.go:411) gets the
suffix in `tsc -p`, `tsc -w`, `tsc -b` (also with `--builders 1`) and the
API build, and in the API build it ends the process with no answer and
exit 2, as Go does. With `--singleThreaded` Go emits on the caller's
goroutine: no suffix, and the API answers the request with the panic.
`tsc -b` also adds the suffix for its builder goroutine
(`BuildTask::keep_go_panic`).
The checkers of a program also run on work groups
(compiler/checkerpool.go:370, :453, :480), so a Go panic in a check gets the
suffix where the loading thread waits for the checkers
(`program::resume_work_group_panic`).

A Go nil dereference is a SIGSEGV that the runtime turns into a panic,
so Go prints a second line, `[signal SIGSEGV: segmentation violation
code=0x1 addr=<fault address> pc=<pc>]` (runtime `dopanic_m`), before the
goroutine trace. A site that knows Go's fault address uses
`core::go_nil_dereference_at(address)`, and the port prints the line with
`pc=0x0`: Go's `pc` is an instruction of its own binary (0xc1d449 in
tsgo-oracle-3e9236361fa9). The d.ts signature site
(`diagnostic_to_string_builder`) has it (0x58). gopanicout2 gave 39 more
sites their address: the CLI, build, checker, transformer, API and IPC
sites, and the LSP sites that a client message reaches (a nil element in
`changes` or `files`, a code lens without `data`). gopanicout3 gave the 2
sites of `initialized` theirs: before `initialize`, and a null workspace
folder (server.go:1717 and 1753). Each address is the
first load through the nil pointer in Go's compiled code, read from
`go tool objdump` of the pinned oracle; 6 of them are checked against
Go's own output (tests/go_nil_signal.rs). nilsig1 read every address
again at 3e9236361fa9: there `ast.Node` has no `data` field and
`checker.Type` has no `data` field (a `kind` byte at 0xc), so the d.ts
signature site went from 0x68 to 0x58, `get_emit_module_format_of_file`
from 0x60 to 0x50 and `get_type_of_mapped_symbol` from 0x28 to 0xc. The
other `go_nil_dereference()`
sites print no signal line: the `checker::types` accessors (Go returns a
nil pointer there, and the fault address is the field that each caller
reads) and LSP and project sites that no known input reaches (Go N'
answers a request or notification whose `params` is null with
InvalidParams, so the `params` sites are not reached). The signal stays with the goroutine
until a recovery completes, so a panic in the deferred function that
recovered a nil dereference keeps the line (`core::go_after_recover`).

In that panic case Go's other emit goroutines go on until the process
ends, so which of their outputs exist varies by timing (a file can also be
cut to 0 bytes). The port's written files are one of the sets that Go N'
gave in repeated runs. In the CLI modes, and in the API build without the
`writeFile` callback or single-threaded, this is every other file in full.
Only the panicking d.ts is not there: the flush leaves it out.
In the API build with the callback each write waits for a client answer,
so the panic mostly wins. Both the client's calls and the written files
are one of Go's results. After the failed write, `flush_client_writes`
makes the other outputs before the declarations and, for a failed
declaration output, the rest of its round, and no other declaration
(`--async`). With sync msgpack, whose calls go
one at a time, every file's first output is called; a failure there
writes the next file's first output too, and a later failure calls and
writes the next file's output of its round, and the round's earlier
writes are lost (`flush_serialized_client_writes`). A failed OS write
after a `useOS` answer dooms its file one round later, because Go tries
that write again after it makes the directory. In the next round the
file's output is called and written. The next file's output is called
without its write.

The LSP request recover (`Server::recover_guard`) and the API session
recover are `core::go_recover`: a Go `recover()` sees only its own
goroutine, so a Go panic in a work group task under a request ends the
process. The recover logs the port site of a Go panic in place of Go's
`debug.Stack()` text (`core::go_recovered_stack`), and so does the
recover of a cross-project queued function
(`ls::crossproject::panic_occured_text`).

## Where Go stops and the port goes on

For a few rare inputs the pinned Go ends with a panic. Most of these places stop the port in the same way, with
`core::go_panic` or `core::go_nil_dereference_at`. In the places below the port has an answer, and we keep it. We know
these. The lines are the ones of `37bcb0e907ba`.

`tsc`, where Go exits 2 with the text of the panic:

| Go | Input | The port |
|---|---|---|
| `checker/checker.go:3775` | `export as namespace foo` in a `.d.ts` file that comes first, and a global function `foo` with an overload in a second file and its body in a third one | TS2394, or no error |
| `checker/checker.go:12012` | a script with `class C { static b = globalThis.a; }` and then `var a = 1;`, when `useDefineForClassFields` is off (the default before ES2022) | TS2729 |
| `checker/checker.go:19169` | without `strictNullChecks`: `class C { static x; static { this.x = 1; } static y = this.x; }` | no error |
| `checker/relater.go:1007` | a value without a name of `export type *`, assigned to the type of this module | TS2739 |
| `checker.go`, `resolveAlias` | `class B { b = { ...n } }` and `new B().b.x`, where `n` is `import * as n` of a module with `export = SomeClass`, and `SomeClass` has a static member `x` or its namespace has an `x`. Without this `x` both stop | no error |
| `tspath/rooted_path.go:34` | an import such as `"./a https://example.com/?x/y"` | TS2307, or TS2882 for an import without names |
| `modulespecifiers/util.go:348` | a `.d.ts` file that names a type in a folder `^` of a linked package | `import("pkg/^/x")` |
| `incremental/buildInfo.go:493` | a build info with `null` in one of its lists | goes on |
| `build/buildtask.go:118` | `tsc -b -w` with a project that has no config file, and then an edit in another project | builds |
| `tsoptions/tsconfigparsing.go:1812` | an error about an option of a content mapper, with a negative index | the place of the option |

The language server and the API, where Go answers with an error:

| Go | Request | The port |
|---|---|---|
| `checker/services.go:1024` | `getPropertySymbolOfDestructuringAssignment` for a node without a grandparent | `null` |
| `checker/emitresolver.go:243` | `isImplementationOfOverload` for a function declaration, after `getContextualTypeForArgument` for the same node | `true` |
| `transpile/fs.go:24`, `:39` | `transpileDeclaration` and `transpileModule`, when the compiler looks for another file or folder | the text |
| `ls/codeactions_fixmissingtypeannotation.go:332` | a code action with an old TS9011 that fits no node | no action, or another one |
| `checker/jsx.go:744` | completions in the JSX of an `@example` | a list |

## Process start

`tsgo` starts as the Go runtime and the Go `syscall` package start a Go
process (bin/tsgo.rs `unblock_go_signals`, `go_runtime_start`).

- Signals (Linux, Go runtime/sigtab_linux_generic.go): the signals that Go
  drops when nothing asks for them (USR1, USR2, ALRM, CHLD, URG, XCPU,
  XFSZ, VTALRM, PROF, WINCH, IO, PWR and the real-time signals 35 to 64)
  get a handler that does nothing, also when they were ignored at start.
  It is not SIG_IGN, so a process that tsgo starts gets the default
  actions, as from Go, and a wait for a child works when the caller
  ignored SIGCHLD (the kernel reaps the children of a process that
  ignores it). SIGQUIT, SIGSTKFLT and SIGSYS print the Go name (`SIGQUIT:
  quit`) and exit 2, also when they were ignored at start (PORT: Go then
  prints the goroutines).
  SIGHUP ends the process by SIGHUP, as Go's `dieFromSignal`, unless it
  was ignored at start (`goport_cell::signal::is_ignored`; Go then
  keeps it ignored, so a process that tsgo starts gets it ignored too).
  PORT: SIGABRT and SIGTRAP keep their default actions. Other systems keep
  the default actions of all these signals.
- SIGINT and SIGTERM (all Unix systems, Go cmd/tsc/main.go
  `runWithSignals`, ts#64085). The first one cancels the context of the run
  in each mode. The run stops at its next step (`GoProgram::is_cancelled`),
  so it writes no more files and no statistics, then writes its profiles and
  ends its content mappers. Then the process ends by the signal, and the
  status of the run is lost. A second one ends the process at once. When
  SIGINT was ignored at start (a script that runs `tsc &`), the process exits
  130 in place of the end by SIGINT. Go waits 1 s before that, the port does
  not. The main thread waits for these signals and for those above on one
  pipe (bin/tsgo.rs `wait_signals`). Windows has Ctrl+C, Ctrl+Break and the
  end of the window or of the session in their place, and the process exits
  1 (`goport_cell::windows::on_end`).
- The pid 1 of a PID namespace (`docker run` without `--init`, `unshare
  -pf`, `bwrap --as-pid-1`): the kernel drops each signal with the default
  action that such a process gets from its namespace or sends itself. Go
  catches every signal above, so its SIGHUP still ends the run: Go's
  `dieFromSignal` raises the signal, and when that returns it exits
  128 + N, as a shell reports a process that a signal ended. tsgo does the
  same (bin/tsgo.rs `end_by_signal`): SIGHUP exits 129, and a launcher
  whose worker a signal ended exits 128 + N. PORT: std and rustix have no
  safe `SIG_DFL`, and signal-hook's default action calls `abort` when the
  raise returns, which ends a pid 1 by SIGSEGV (rc 139). So a pid 1 does
  not raise the signal; it exits 128 + N at once. So does the SIGPIPE of
  a broken stdout or stderr (execute/tsc/stdio.rs `sigpipe`): a pid 1 that
  runs the work itself (no worker) exits 141, as Go does.
- PORT: SIGILL, SIGBUS, SIGFPE and SIGSEGV keep their default actions,
  also when another process sends them (`kill`). Go throws a sent one
  (`sigFromUser`) as it throws SIGQUIT: it prints the name (`SIGSEGV:
  segmentation violation`), the PC line and the goroutines and exits 2. In
  the port the process ends by the signal (128 + N, a core dump where the
  limit allows it). A SIGILL, SIGBUS, SIGFPE, SIGABRT or SIGTRAP that was
  ignored at start stays ignored, also in a process that tsgo starts; Go
  catches it, so a process that Go starts gets the default action. There
  is no safe way to give the child the default actions: std `Command` has
  no attribute for them (it resets only SIGPIPE), rustix has no
  `posix_spawn`, a `pre_exec` hook is `unsafe`, and signal-hook refuses a
  handler for SIGILL and SIGFPE (and a handler that returns from a real
  fault runs the fault again). nix's `posix_spawn` (with
  `PosixSpawnAttr::set_sigdefault`) is safe, but its file actions have no
  `chdir`, which the content mapper start needs (Go `cmd.Dir`).
- The signal mask. At start, before any thread, tsgo unblocks the signals
  that Go unblocks on each of its threads (`GO_UNBLOCKED`: sigtab
  `_SigUnblock`, `_SigKill` or `_SigThrow`, and SIGURG: SIGHUP, SIGINT,
  SIGQUIT, SIGILL, SIGTRAP, SIGABRT, SIGBUS, SIGFPE, SIGSEGV, SIGTERM,
  SIGSTKFLT, SIGCHLD, SIGURG, SIGPROF and SIGSYS), so every thread of a
  launcher and of its worker gets them, as Go's threads do. Other blocked
  signals stay blocked. A process that tsgo starts gets the mask of the
  thread that starts it (std `Command` keeps it): the caller's mask
  without these signals, as Go gives its children the mask of the thread
  before the fork (`syscall_runtime_BeforeFork`). PORT: Go also unblocks
  the signals 32 to 34; nix's `SigSet` has no real-time signals, so a
  caller's blocked signal 34 stays blocked in tsgo and its children
  (glibc does not block 32 and 33). PORT: Go lets a caller block SIGURG
  under `GODEBUG=asyncpreemptoff=1`; tsgo does not read `GODEBUG`, and
  both drop SIGURG.
- PORT: `GOTRACEBACK` does nothing. With `GOTRACEBACK=crash`, Go ends a
  thrown signal or a fatal panic with SIGABRT (`crash`, a core dump) after
  the goroutines; the port exits 2 as with the default setting.
- The launcher (`launch`) runs the work in a second process. It exits when
  the output is written. So nobody waits until the kernel has unmapped the
  memory. By default it starts only on Linux before 5.9. On a newer kernel
  `goport_cell::exit` does the same with a child that shares the memory.
- The launcher drops the same signals and sends SIGINT,
  SIGTERM, SIGHUP and the thrown signals on to its worker. It takes
  them before the worker starts, but not a SIGHUP or SIGINT that the
  caller ignored, so the worker gets the caller's action for these (an
  exec keeps an ignored signal and gives a caught one its default
  action). When a signal ends the worker, the
  launcher ends by the same signal (a pid 1 exits 128 + N). The worker
  gets no environment variable and no file descriptor from the launcher,
  so its children get none: its `arg0` names the launcher, and at exit it
  opens the launcher's end of the pipe through /proc (first with
  `O_PATH`, so the type, device and inode check opens no file of another
  process).
  - A Ctrl+C reaches the launcher and the worker, and the launcher sends
    its copy on. The worker counts the signals of its launcher and the
    others apart. The larger number is how many came.
  - A forwarded signal waits until the worker catches it (its `SigCgt` in
    /proc), so a signal that comes before the worker's handlers does what
    it does in Go after the start: SIGINT and SIGTERM cancel the run, and
    SIGQUIT prints its name and exits 2. The wait ends
    2 s after the worker starts (`HOLD_LIMIT`); a later signal goes on at
    once. Each signal waits on its own, so one that waits does not hold a
    later one.
    PORT: signal-hook sets the handler (the bit) a moment before it
    publishes the action that the handler runs, so a signal sent on in
    between does nothing. Followups9 round b also waited for the worker's
    threads that started after the registration. A thread gets its name
    only when it first runs, so that wait held signals longer: with a
    launcher, an up-to-date `tsgo -b` under CPU load (zbook) lost 110 and
    134 of 1000 SIGQUIT and SIGHUP that came in its first 9 or 19 ms, where
    the same build without that wait (goport-int35) lost 81 and 90
    (followups9e).
  - The worker ends with its launcher: a parent-death SIGKILL, and a
    worker whose launcher died before that (its parent is not the named
    launcher, and the named launcher is gone or a zombie) kills itself. A
    killed Go tsgo stops at once. A process whose `arg0` names a live
    launcher that is not its parent runs as a plain tsgo.
  - The launcher and the worker read /proc/<pid> only when /proc is the
    one of their PID namespace (`own_proc`, the `NSpid` line of
    /proc/self/status). With the /proc of another namespace (`bwrap
    --unshare-pid` without `--proc`, `unshare -pf` without `--mount-proc`)
    /proc/<pid> is another process or none. There a signal goes on at once
    (no wait), the ended-launcher check uses `kill` with no signal (a gone
    launcher ends the worker, a zombie one gives a plain tsgo), and the
    launcher takes the code from the worker's exit, which waits for the
    worker's memory to unmap.
  - When the worker cannot start, the launcher runs the work itself.
    SIGINT, SIGTERM, SIGHUP, SIGQUIT and SIGSYS get their default actions back
    until the run sets its own handlers, as in a run that never was a
    launcher. PORT: SIGSTKFLT does nothing there (signal-hook has no
    default action for it). In a pid 1 they do nothing there, as their
    default actions do.
- Stdout (execute/tsc/stdio.rs): each write of the tsc output is one write
  of fd 1, in Go's pieces (Go `fmt.Fprint` on the unbuffered
  `os.Stdout`). PORT: when fd 1 is a regular file, the writes of one report
  (the diagnostics of an emit with the file list, the statistics table,
  the `--showConfig` value) are kept and go out together, at most 64 KiB
  at a time: the same bytes in fewer writes. A process that ends inside a
  report by SIGKILL, an OOM kill or `core::go_fatal_newosproc` loses the
  kept bytes (up to 64 KiB of that report); Go's file has the pieces
  written so far. A thrown signal, SIGHUP and a panic write them first.
- Open files (Go syscall/rlimit.go): the soft RLIMIT_NOFILE goes up to one
  below the hard limit. The content mapper and npm starts
  (execute/tsc/compile.rs, cmd/tsgo/lsp.rs) go through
  `gostd::rlimit::spawn`, so the child gets the original limit, as from
  Go. PORT: Go sets it in the child between fork and exec, which needs
  `unsafe`; the port sets its own soft limit back for the length of the
  start (Linux only; see there). The launcher does not raise its limit,
  so its worker starts with the original limit, as a Go child does.
- `GOMAXPROCS` (`gostd::runtime::gomaxprocs`): the variable, else the CPUs
  of the affinity mask, lowered to the CPU limit of the process's cgroup
  (rounded up, at least 2), as in Go 1.25 and later. It sizes the parse,
  bind and emit pools (`program::available_cores`), the auto-import
  checker pool and the search threads, and the LSP telemetry event
  reports it as `goMaxProcs` (Go runtime/metrics
  `/sched/gomaxprocs:threads`). PORT: the checker threads (`--checkers`)
  all run at once; Go runs them on GOMAXPROCS threads. Go reads the value
  again while it runs; the port reads it once.
- `GOGC` and `GOMEMLIMIT` (the VS Code `goMemLimit` setting) do nothing:
  the port has no garbage collector.

## Threads

- `prog()` is the current program of the thread. A one-program process
  calls `core::set_prog` once, and every thread with no current program
  reads that program. `WorkerSeed` sets it on checker and bind threads. A
  multi-program process (watch, `tsc -b`, language server, tests)
  registers each version with `core::register_program_version` and makes
  one current for a scope with `core::enter_program`. There, `prog()`
  panics on a thread with no current program.
- Programs and the program state are read only after load, so they hold
  only thread-safe data (`Arc`, `OnceLock`, `Mutex`).
- Files bind in parallel (`program::bind_all`). A bind writes only the
  memory of its file: the symbols, the flow nodes and the bind fields of
  the nodes. A file binds once (Go `BindOnce`), so a later program version
  binds only its new files.
- Each program has its own checker pool. Without `--fast` each checker is
  made on its own worker thread and stays there (Go `checkerPool`: 4
  checkers). The weight of a file and its imports decide which checker gets it
  (Go `getCheckerAssociationsInOrder`, here `ls_program::GoSplit`). With
  `--fast` the checkers are workers of one store of types and take the files
  from one queue: see
  [The store of `--fast`](#the-store-of---fast). The loading thread sends jobs
  and merges the results in file order. `program::release_program` joins the workers of
  the pool; the released program must not be current on the calling thread.
- Every thread can read the nodes of every parsed file, and of a synthetic
  tree while its owner lives (`ast/heaps.rs` has the owners). A worker
  starts with the current program and its tables (`WorkerSeed`).
- Symbol ids: as in Go, the id is on the symbol (`SymbolId::go_id`), and the
  first id stays. Go has two kinds (ts#64711). A read of `valueSymbolLinks` or
  `mergedSymbols` (ts#64869, each a Go `symbolLinkStore`) gives a symbol that
  has no id a block id: 2^48 + n, from a block of 256 ids that the store takes
  (`ast::SymbolIdGenerator`). An explicit `ast.GetSymbolId` call (node builder,
  symbol accessibility, key builder, enum relation key, emit resolver,
  `compareSymbols`, private names, LS, API) gives a global id. The port gives
  each kind where Go does: `Checker::value_symbol_links` and
  `Checker::get_merged_symbol` give the block ids. So most global ids are those
  of the classes with private names, from the bind. The `_without_id` forms are
  for a read that Go does not make, or makes after another one of the same
  symbol (a pushed type resolution).
  - Go's id has 64 bits, the port's has 32, and a language server gives
    559,616 for one edit of a large file. So the key of a symbol is its place
    in memory (`get_symbol_id`), and the id is only for what Go shows
    (`symbol_number`, and `symbol_handle_number` for the API). The ids are
    Go's for the first 2^29 of a process. Then only the symbols of files take
    ids from the counter of all checkers. Each checker counts its own symbols
    alone, after those of files. In Go the time decides: `compareSymbols` came
    to the ids of two symbols in 16 of 102,532 corpus runs and never in the
    LSP and API batteries, and each time the symbol of the file was first.
  - Ids reach output. A late-bound name holds an id (`__@k@<id>`), the node
    builder counts its length toward truncation, and `compareSymbols`
    compares names as text before ids (the member order of a mapped type over
    unique symbols). So the block offset is Go's (15 digits).
  - Go's node link stores also give block node ids. The port gives none, as
    no node id reaches output.
  - Go gives each class with private names an id at bind time
    (binder.go:375). A bind here gives no ids: the binder notes the class
    (`FileBindData::private_name_classes`), and `program::bind_all` gives the
    ids on the loading thread after the binds, in Go's `--singleThreaded`
    bind order (last file first; Go's parallel bind races). The names in our
    symbol tables hold a class key. So each text of `symbol.Name` that
    somebody can see, and each order of names, uses `Checker::go_name`. A
    property that is made from a literal type has such a name and no
    declaration, so `go_symbol_name` (code without a checker) is only for the
    symbols of files. The 4 check-time private name sites give an id to the
    symbol that they look in, as Go does
    (`Checker::private_identifier_symbol_name`).
  - With one checker each id comes where Go's does. With more checkers, or
    with more builders of `tsc -b`, the ids depend on the timing of the
    threads, as in Go.
- One thread can hold checkers of several programs (the language server's
  dispatch thread). Make a checker's program current while the checker runs
  (`core::enter_program`): the `program.rs` functions that checker code
  calls read `prog()`. Each program has its own module specifier caches
  (`modulespecifiers/host.rs`).
- The Go frontend program is not thread-safe. Only the loading thread reads
  it (one frontend per program version); checker code reads the maps that
  it shares with `program::go_frontend::GoSharedState`.
- Emit (`emitter/`, `transformers/`, `printer/`, `bin/goport_emit.rs`)
  transforms each file on its checker's thread with no checker borrowed
  (`program::run_on_checker_threads_for_files`); the emit resolver borrows
  the checker itself. The files of one checker go in reverse file order, as
  in Go (ts#64922), JS transforms first, so each checker gets the same calls
  in the same order with and without the emit pool. Each file has one emit context, which
  owns the memory of its nodes (`ast::heaps::NodeMemory`). A file that is
  done clears its memory and gives it to the next file
  (`program_emit::SpareMemory`).
- Each program also has an emit pool (not in Go; `program::emit_pool_sender`):
  up to 32 threads with no checker, one per core, made on the first emit
  that uses it. There is no pool when the cores are not more than the
  checkers: then it has no spare core and only slows the checker threads.
  The pool prints and writes each file after its transforms
  (`program_emit::FilePrint`), so the checker goes on with its next file.
  Any thread can read the nodes, so a print job takes the tree as it is.
  The outputs of a file are written in Go's order (map, JS, declaration
  map, d.ts).
- The whole JS part of a file runs on the pool when its transforms make no
  checker call (`emitter::emitter::js_emit_needs_checker`: Go's binder
  reference resolver case of `getScriptTransformers`, and no enum in the
  file). The emit host and the emit resolver of the pool have no checker
  (`emitter::no_checker`), so a wrong rule ends the run (exit 70) and
  cannot change an output. The binder reference resolver reads the
  program's binder symbols (`transformers::reference_resolver::BinderSymbols`),
  on every thread. The d.ts transforms of such a file wait for its JS
  transforms, and import what they wrote on parse-tree nodes (ts#64649: Go
  runs both parts of a file in one emit context;
  `printer::emit_context::ParseEmitNodes`). Its d.ts print waits for the
  JS part.
- After a panic in the transforms of a file, Go writes no output of it.
  Here a JS part that ran alone on the pool is written.
- The pool is off with `--singleThreaded`, `--generateTrace`, an emit
  called on a checker thread and `GOPORT_EMIT_THREADS=0` (the variable
  sets the thread count, also when no core is spare). The language server
  does not emit through `program_emit`. An emit of the API does, with checkers of its own, when its threads can know the
  files of the client (`can_emit_on_threads` in `api/session_p2.rs`). It runs on one thread, with the checkers of the project,
  when the client has callbacks or a full file system, or when its layer has links, removed paths or a package.json. For
  TypeORM that takes 1.7 to 1.9 s (Go: 1.0 to 1.2 s), and 0.37 to 0.43 s with threads (Go: 0.82 to 1.07 s; commit
  `1e55d084c`).
- The content mapper host is dispatch-thread state (`contentmapper`
  module docs). Each mapper connection (`contentmapper::muxconn::MuxConn`)
  reads on its own thread, as Go's `AsyncConn.Run` goroutine does, and
  answers a request from the mapper on a short thread (Go `handlers.Go`).
  Once the loader's transform of a first file of a mapper opened the
  mapper project, the parse workers send the transform requests of the
  later files of that mapper (`ConcurrentTransform`) and parse the virtual
  texts, as Go's parse goroutines do. The loader takes each result in load
  order (`take_prefetched_mapped`), so a file gets one request, and the
  ids, diagnostics and failure budget are those of a serial load. Mapped
  jobs have their own workers (`GOPORT_MAPPED_THREADS`, default the parse
  worker count), because such a job mostly waits for the mapper. The
  compiler host, the `tsc -b` project host and the watch host take part
  (`CompilerHost::prefetch_content_mapped`); the language server
  transforms on its dispatch thread. `GOPORT_MAPPED_PREFETCH=0` turns the
  worker transforms off.
- A thread that runs Go code (the work thread of a binary, the parse,
  bind, checker, emit, search and goroutine threads, the `tsc -b` config
  and build info threads, the file watcher thread and the LSP read thread)
  gets the stack size of `gostd::stack::max_stack_size`: 1 GiB, the Go
  maximum goroutine stack. A Rust stack does not grow, so it is reserved
  at the start. Under an address space or data limit (`ulimit -v`,
  `ulimit -d`), the size is 1/64 of the limit, so the threads start and the
  heap keeps room. The 1/64 share does not count the threads, so with many
  checkers a run under a low limit can still fail where Go runs (see
  `gostd/stack.rs`).
- `tsc -p` with an incremental program starts its emit with the check (not
  in Go; `incremental::Program::start_check_and_emit`). Go waits for the
  whole check, reads the global diagnostics again, then emits. Here the
  loading thread sends each checker its check job, its global diagnostics
  job and its emit jobs in that order, with no wait between them, and the
  pool jobs go out at the same time. Each checker thread runs the same jobs
  in the same order as with the waits, so each checker emits when its own
  check ends and the pool emits the JS parts during the check. All state
  that emit writes is per thread, per checker, per emit, loading thread
  only or a pure cache, except the file system: a check can probe files
  (the TS2834/TS2835 import extension suggestion, module specifiers in type
  text). `program_emit::emit_can_start_with_check` starts early only when
  no such probe can reach an output (no extensionless relative import in a
  checked file with node16 or nodenext, no program file in `outDir` or
  `declarationDir`, no `node_modules` in them, no `preserveSymlinks`, no
  `outFile`). `noEmit`, `noEmitOnError`, `--singleThreaded`, a trace and
  `GOPORT_EARLY_EMIT=0` keep Go's order. `tsc -b`, watch, the plain
  program and the goport bins do not start early. With the early start
  (and in `tsc -b`, which starts the check when it makes the program),
  `--extendedDiagnostics` "Check time" is the time that `start_check`
  spent on the affected files (`Program::take_started_check_time`) plus
  the wait for the check, less the nested declaration emit time, as in Go.
  "Emit time" is that nested emit time plus the wait for the rest of the
  emit.
- In `programToSnapshot` the referenced files job of each file also
  compares the new set with the old one (`ReferencedFiles::same_as_old`;
  t3inc2), as Go does in its per-file work group (programtosnapshot.go:111),
  not on the loading thread. The job gives back the old set when it has the
  same program files in another order
  (`ReferencedFileSet::same_as`): a set read from build info is in file id
  order, and no reader of a set of program files depends on its order (Go
  iterates a set in random order). On T3 Code apps/web after a contracts
  change (327,661 references), the loading thread's own work in the change
  loop went from about 29 ms to about 16 ms.
- Transformers return factory SourceFiles. A SourceFile that a factory
  makes from another one shares its `SourceFileInfo` (Go `copyFrom`), so
  every `source_file_*` function works for both. A transform writes to the
  fields with `update_source_file_info`. A read of a factory SourceFile
  takes a global lock, so do not do it for each node.

## The store of `--fast`

With `--fast` the checkers of a program are *workers*: they share one store of types (`checker/worker.rs`). A
type, a relation or a signature that one worker has made is there for all of them. They take the files from one
queue, and each file is a *job* (`checker/file_job.rs`, `program/fast_check.rs`). The answer for a file must not
depend on the worker, on the other files, or on time.

The code of the checker is the same in both modes. Without `--fast` (*exact mode*) each checker shares nothing,
and each value goes to its field at once, as in Go. So new checker code always follows the rules below. To test
the mode, ask `self.is_fast()`, not `fast_mode::enabled()`: a second check runs in exact mode.

**`--fast` is exact mode for a small program**, and in some other cases. Six places decide:

- `Size::pays_for_store` (`fast_mode.rs`): how large is the program, and how large is its largest file.
- `has_cores_for_store` (`fast_mode.rs`): a process with 4 or fewer CPUs has no store. The affinity mask and the limit of
  the cgroup count. `--checkers N` with N over 1 has one all the same.
- `has_files_to_share` (`program.rs`): the options `--singleThreaded`, `--checkers 1` and `--generateTrace`, and a
  process that has used more than half of its table of costs (a long `--watch`).
- `depends_on_split` (`effect/rulerunner.rs`): the Effect rule `apiStabilityLeak`, and the option `skipDisabledOptimization`.
- `note_busy_depths` (`execute/build/orchestrator.rs`) with `Size::pays_beside_others`: in `tsc -b`, a project that is not
  large, when it runs beside three others.
- `leave_store` (`program.rs`): the program leaves the store later, for example after an edit with old build state, or
  when a syntax error or an option error means that no file is checked.

A small test program with `--fast` shows nothing about the store, and on a small machine no program does. Set
`GOPORT_STORE_THREADS` in each test of the store: this and two other switches below turn it on for each size and each machine.
The training of the release build (`scripts/goport/pgo-train.sh`) sets it too, because it runs on one CPU. Without it the code
of the store has no profile, and the build makes it small and slow. So look there when you change one of these places.

Four words:

- A **fact** is a value that the checker computes at the first read and then keeps. Examples are the type of a
  symbol, the members of a type and the result of a comparison. Its place is a **slot**.
- **Unfinished state** is a thing that is still being computed. It can be a mark "in work", or a type on the
  resolution stack. It can also be the contextual type of an outer expression, or a comparison that is assumed to
  be true.
- A fact is **final** when it does not depend on unfinished state. Only final facts go to the other workers. The
  others stay **private** until the outer computation ends.
- A computation is **lost** when another worker was faster. It leaves nothing, and its caller goes on with the
  value of the other worker.

So a worker waits for no other worker, with one exception: the variances of types that refer to each other
(`checker/variances_in_work.rs`). They can take 100 ms, so a second worker waits for them and helps.

`checker/frames.rs` and `goport_cell/src/frames.rs` have the details in their heads.

### A fact

```rust
let mut t = self.get(slot);
if t.is_nil() {
    let frame = self.begin_fact(slot);
    let value = self.compute(..);
    t = self.finish(frame, slot, value);   // from here on use `t`, never `value`
}
```

| The fact | Calls |
|---|---|
| can read unfinished state | `begin_fact(slot)` before the first mark or read, `finish(frame, slot, value)`, or `end(frame)` where there is no value. Each way out ends the frame, also an early `return` |
| has a mark in Go ("in work") | `begin()`, `set_unfinished(slot, mark)`, then `settle(frame, slot, value)`, not `finish` |
| has a mark, and who reads it gets another answer (a circle) | the same with `set_unfinished_cycle(slot, mark)` |
| makes an identity: a declared type, a type parameter, a type reference | `finish_final(frame, slot, value)`, or `set_final(slot, value)` without a frame |
| reads only syntax, its key and final facts | no frame, `set_final(slot, value)`. This is the cheapest form |
| makes no mark, no error and no stack entry | `begin_light()`, `set(slot, value)`, `end_light(light)` |
| is mostly nil | read it with `get_optional(slot)` |

### Rules

1. Go on with the value that the call gives back. It can be the one of another worker.
2. Code that reads something open (a mark, a stack, a context) calls `sees_unfinished(time)` with the time of that
   thing.
3. An object has all its fields before its handle goes into a slot or a table. After that nobody writes to it, but
   to its slots. A list or a table that others can see never gets a new entry: make a new one and publish it.
4. An object that is found by its content has nothing that its key does not decide.
5. Report an error with `add_error`, and before `finish`. Each other change of the job goes through `FileJob` too:
   when the computation is lost, `FileJob::undo` takes the change back. A push to another list of the checker
   inside of a computation is a bug.
   An error that Go gives each caller with an error node is no part of a fact whose key has no such node. So
   add it after `finish` (`get_iteration_types_of_iterable`), or it stays when the caller is lost.
6. A change of open state that is older than the computation (an inference in the context of an outer call) needs
   `changes_older(time)` before it.
7. Where Go writes a field in several steps, a run inside of the computation changes the same field. Keep that.
8. Nothing is ordered by `id()` or by a handle (`bits()`), and no text shows one. This is so for the key of a table too,
   when its order decides something. Where Go orders by id, see `shared_rules.rs`. For two types that this job made,
   `number()` is their order.
9. An error that Go gives one time for each name goes through `report_once`. Whether a circle is an error is
   `reports_circles()`, not `no_implicit_any`.
10. A run that replaces a value which somebody can have read calls `lazy::change()` before and after it, as
   `run_with_inference_blocked_from_source_node` does. An object that keeps a mapper counts in `mapper_owners`.
11. Ask the checker with a node of the parse tree (`emit_context.most_original(node)`) when it keeps the answer. A node
   of an emit tree dies with the emit.
12. A cache that is not a fact is one of two kinds:
   - It ends with the computation: it keeps `low_for_cache()` with its value, gives it to `depends_on` at each
     hit, and is in `clear_unfinished_caches`.
   - It lives longer: it keeps a value only when `unfinished_reads()` and `asks()` did not move while the value was
     computed. (`asks()` counts what a job notes about its own order.) `infer_memo`, `union_calls` and
     `applicable_index_infos` are of this kind.
13. A cache that gives back an instantiation must count it (`checker/costs.rs`), or TS2589 gets lost.
14. An early answer that comes from a counter or from a depth of this job looks at no type. So it calls `never_final()`, or
   another job takes it for a fact.
15. A note such as "I have asked this before" is right for another job only when the value of the question is public. So
   look at the slot of the value (`ready()`), not at the note. In the same way, a short way of the store can leave out a
   question of Go only when the value that Go asks for is public. Else it can hide a circle, and its error is lost.

### When the answer can depend on other files

A second check costs time. So first try to settle the question where it is. When both answers end in the same
result, there is no question. `settle_doubt` does this for a comparison, and `try_out` runs a computation and takes it
back. When the results differ:

| Case | Call | What happens |
|---|---|---|
| A limit of Go, or an error that only the first asker gets | `reach_limit()` | all workers stop, and the whole program is checked again as in exact mode |
| A limit where Go reports no error | `reach_silent_limit()` | this file is checked again by a new checker |
| Which file asked first, or made an object first, decides | `first_decides()` | the same |
| The same, but no error and no limit shows it | `note_first(question, answer)`, from **each** file that asks, also when its value stays private | when the files got two answers, new checkers ask in the order of Go |
| A value needs itself | `cycle_decides()` | the file is checked again from the end, see `fast_check.rs` |
| Only who reads a value finds an error, for example while it makes a text | `report_to_reader(compute)` | each reader finds it. For another file it is a doubt |
| Go drops an error that it finds inside of another error | `hide_error(error)` | a doubt about the file of the error |
| The result is right only for this job | `never_final()` | nobody else gets it |

Three questions of this kind are easy to forget, because Go does not show them in one place:

- Go asks for the restrictive form of a conditional type when it makes an outer conditional type. A job that *finds* the
  outer type has not asked. So a comparison that uses the constraint of the inner type is a sign
  (`need_distributive_constraint`, `note_who_asks_first` in `job_order.rs`). Each value says what its computation has asked
  for (`asks.rs`). A value with more than 1,000 questions stays in its file.
- The first file decides where a chain of constraints is cut (`base_constraint_of_start`).
- Go gives the names of a parameter pattern the type of the parameter, when this checker has asked for it before, and the
  type of the default value if not. In a store another job can have asked (`has_type_of_initializer`).

A *doubt* (`FileDoubt`) is about another file. This job has found an error or a use there, and the check of that file can
find something else. When the job of that file does not settle it, the file is checked again.

The checks after a sign or a doubt are in `program/fast_check.rs`:

- `check_alone`: a new checker first checks the files that one checker of Go has before this one, then the file. It shares
  nothing. When these are too many, it takes only a few of them (`files_to_check_before`). Then its answer only tells if the
  order shows: when it is another one, the whole program is checked again.
- `check_in_lines`: the same for all files with a circle in one part of the program, and for a file with a doubt.
- `most_work` is the budget of these checks. It counts types, symbols and instantiations, not time, so it is the same in
  each run. When it is used up, or when an output depends on the order, the whole program is checked in exact mode
  (`program/second_check.rs`), with the 4 checkers of Go or with `--checkers N`.

### The order of two types

Go compares the ids of two types in some places: is a type nested too deep, which type of an identity comparison comes
first, does a walk of constraints repeat. In a store a type of another job has no order for this job. The rules are in
`job_order.rs` and `shared_rules.rs`:

- `is_newer` answers when each order of the files gives the same answer. The types of the start are the oldest. A type
  that contains the other one is newer. The three marker types of a generic type have a fixed order. For two types that
  this job made, the order of this job decides, and the result is `never_final()`.
- Else the question is open. A comparison (`settle_doubt`) or an inference (`infer_in_doubt`) runs again with the other
  answers. When it ends in the same way, nothing is left. When it does not, or takes too long, that is `first_decides()`.
- An open question in other code goes to `order_is_open`. Then the job checks the whole file again with the other answers
  (`check_in_other_order`).
- A chain of types that grows, such as `Box<Box<Box<..>>>`, is nested when enough of its levels stand in the order in
  which this checker made them (`levels_in_seen_order`). Go counts in this order, too.
- A test of the variances of a circle of types begins with no open results (`try_variances`). Two lists of variances say
  the same when they differ only at a parameter that relates each type (`say_the_same`). Go keeps each failure of such a
  test, also one from the time when a type of the circle had another result: `add_odd_failures` adds these.
- A run with other answers is a *guess* (`guess` in `shared_rules.rs`). A function that asks again inside of a guess counts
  this as work (`is_guess`, `count_work`) and gives no answer at the limit. Without this the work doubles with each level of a
  chain, and the check does not end.
- All guesses of a file have a limit (`MOST_GUESSED`). After it, the file is checked again (`first_decides()`). Its questions
  about other files have a smaller one (`MOST_FOR_OTHERS`). After it, `find_for_others` has no answer.

Each new place where Go compares two ids needs one of these calls.

### Find a wrong fact

All switches are for tests. Use the small program that fails, `--fast`, and a build with debug assertions
(`CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true`). Such a build stops at a frame that nobody ends, and at a write to
an object that others can see.

1. `GOPORT_STORE_THREADS=1`, then also `GOPORT_STORE_ORDER=rev` or `=<seed>` (another order of the files). A fault
   here is a missing call, not a race.
2. `GOPORT_STORE_THREADS=1 GOPORT_STORE_WORKERS=2`: two workers take turns in one thread, so each run is the same.
3. `GOPORT_STORE_THREADS=16`, at least 20 runs. A fault only here is a race. With `--features stress`,
   `GOPORT_STORE_PAUSE=<seed>` stops the threads at random places, `GOPORT_STORE_LOSE=<n>` loses one of `n`
   statements, and `GOPORT_STORE_REDO=1` checks each program a second time, as after a limit.
4. `GOPORT_STORE_PRIVATE=<kind>,<kind>` keeps the values of these kinds in each worker. Take half of the kinds,
   then half of that, until you have the kind that is wrong. The kinds are the names of `Place` in `frames.rs`.
5. `GOPORT_RECHECK=<part>:<seed>` computes one of `part` final facts again at the end and compares it.
6. `GOPORT_STORE_ASK=<seed>:<count>` (a debug build) asks random questions before each file, as another thread does. The
   output must be the same as without it.
7. `GOPORT_STORE_STATS=1` prints the lost computations, the private values, and why a file or the program was
   checked again. `GOPORT_SHARED_RULES=<names>` turns on only these rules of `shared_rules.rs`.

The real projects of the benchmark are not enough to test a change here. Random programs with circles of types over
several files found faults that no project showed. So also run all test cases of TypeScript with
`GOPORT_STORE_THREADS=16` and `=2`, and random programs against Go. A wrong answer is one that Go gives with no number
of checkers. Go's own answer can change with `--checkers` or with the order of the files.

A change of code that exact mode runs too must not change its counts: compare `--extendedDiagnostics` with Go for 1, 4
and 16 checkers.

## Release builds

- Correctness evidence (gate, bound runs, sweeps, corpus, oracle checks) uses
  plain `--release`: `scripts/run-cargo-capped.sh build --release -p ts_goport --bins`.
  Fat LTO does not change output, and it costs 7 to 20 minutes per build.
- Timing and shipped binaries use the workspace `goport` profile:
  `scripts/run-cargo-capped.sh build --profile goport -p ts_goport --bins`.
  It inherits `release` and adds `lto = "fat"` and `codegen-units = 1`.
  Other crates keep the default release settings. The binaries land in
  `<target>/goport/`, not `<target>/release/`.
- Allocator: `parts/goport_cell/src/alloc.rs` is the global allocator of the
  binaries and of the wasm module (see its header). `thp.rs` beside it
  decides about huge pages on Linux. Each binary calls `alloc::start` first
  in `main`. The parse and bind threads come from `program::ThreadBudget`,
  which each binary installs at start: one thread for each core, at most 8
  to bind and 8 to parse, or 12 to parse in `goport` and `tsgo` (the loading
  thread included). In those two a large program (128
  or more root tasks, `program::note_program_load`: hono, zod, effect,
  elysia) parses and binds on 16 threads when the process may run on 16 or
  more physical cores (the CPUs of `Cpus_allowed_list` with SMT siblings
  counted once).
- Release build: `scripts/build-release.sh <out-dir>` (its header has the steps, its comments the reason of
  each flag). It trains on the set of `scripts/goport/pgo-train.sh`. Output must stay
  byte-identical to the plain `goport` build; verify the release tsc like any other.
  It uses the llvm-tools of its own toolchain: an `llvm-profdata` of a newer LLVM
  writes a profile that rustc cannot read, and rustc then only warns.

### Panic frames of a stripped tsc

release.yml strips the tsc and keeps the unstripped tsc as the
`unstripped-tsc-<platform>` artifact (90 days). The tsc has no DWARF, so
its frame names come only from the symbol table.

The API and IPC panic answers (`panic: <value>`, then the stack), the LSP log
of a recovered panic and `GOPORT_TRACE` output print the stack with
`gostd::backtrace::text`. When every frame has a name, this is std's short
text, as before. A frame with no name prints its return address, and one line
before the frames identifies the binary:

```
panic: Debug failure. False expression.
build-id 6b82b2ae925496cd6bd0c8717925a8011cfb2956; gostd::backtrace::text at 0x1641380
   0: 0x1460850 - <unknown>
   1: 0x1460dbe - <unknown>
```

- `build-id <hex>` (ELF) or `uuid <UUID>` (Mach-O) is the same in the
  unstripped tsc. Windows prints no id. If tsc cannot read its own file (no
  free file descriptor), the line has no id.
- The load offset is the address of `gostd::backtrace::text` in the trace
  minus its address in the file. The Linux tsc is static and not PIE, so the
  offset is 0. macOS and Windows load the binary at a random address on each
  run.

To name the frames on Linux, use the unstripped tsc with the same build-id.
Look up each address minus the offset minus 1: a return address points after
the call, and std also looks up the address minus 1.

```sh
readelf -n tsc | grep 'Build ID'              # the build-id of the trace
nm -C tsc | grep 'gostd::backtrace::text$'    # the address in the file
grep -oE '0x[0-9a-f]+ - <unknown>' trace.txt | while read -r a _; do printf '%#x\n' $((a - 1)); done |
  addr2line -f -C -e tsc | sed -n 'p;n'
```

`llvm-symbolizer --obj=tsc --adjust-vma=$((offset + 1))` finds the same
functions, but LLVM does not demangle the legacy Rust names of a stable
build (`$u7b$`, `::h<hash>`). `addr2line` (binutils) does.

On Windows use the unstripped tsc.exe of the same release: the trace has no id.
`llvm-nm -C tsc.exe` gives the address in the file, and
`llvm-symbolizer --obj=tsc.exe` names each address minus the offset minus 1.
The build has DWARF names and no PDB file, so WinDbg and Visual Studio show
addresses only.

Not tested:

- macOS: check the id with `dwarfdump --uuid tsc`. Then use the same lookup
  with `llvm-nm -C` and `llvm-symbolizer`, or `atos -o tsc -l <0x100000000 +
  offset>`.

## Style

- No `unsafe` outside `parts/goport_cell` (the kernel). No new
  dependencies. Lints are relaxed crate-wide; still write clean Rust.
- Use `#[allow]` sparingly; do not add crate attributes.

## Language service

These rules add to the rules above for the language-service port: Go
`internal/{ls,lsp,project,format,astnav,api,fswatch,jsonrpc}`,
`cmd/tsc` (`cmd/tsgo` before pin N), and the small parts of other packages
they need. Where this section and a rule above differ, this section wins
for these files. The work plans of this part of the port are not in git.

- Never glob-export a language-service package into `src/prelude.rs` or
  `src/frontend/prelude.rs`.
- `checker/exports.go` and `checker/services.go` are ported: use them.

### Modules, files and imports

- A Go package becomes the Rust module at the same path:
  `internal/ls/lsutil` -> `crate::ls::lsutil`, `internal/lsp/lsproto` ->
  `crate::lsp::lsproto`, `internal/project/dirty` ->
  `crate::project::dirty`. Go `cmd/tsc` (`cmd/tsgo` before pin N) is
  `crate::cmd::tsgo`.
- A Go file becomes one Rust file with the Go base name in snake case
  (`importTracker.go` -> `import_tracker.rs`, `box.go` -> `box_.rs`). A Go
  file split by line ranges uses `_p1`, `_p2`, ... in Go order.
- Small parts of other Go packages are in these files:
  `src/frontend/core_*.rs` (Go `internal/core`),
  `src/frontend/stringutil_ls.rs`, `src/frontend/scanner/scanner_ls.rs`,
  `src/ast/source_file_ls.rs`, `src/program/ls_program.rs`.
- Every file of a language-service package starts with exactly one glob
  import, its own package prelude, by absolute path. Examples:
  `use crate::ls::prelude::*;`, `use crate::ls::lsutil::prelude::*;`,
  `use crate::lsp::lsproto::prelude::*;` (also in generated files),
  `use crate::project::dirty::prelude::*;`. Add no other glob. Import
  anything else by explicit path.
- A package prelude re-exports the crate prelude (not in `lsproto`, see
  below), every item of the package's own files, the packages that the Go
  package imports as module names, and `Context`, `GoError`, `LspAny`.
  When two globs export the same name, root adds an explicit pick in the
  prelude. The package's own item wins, as in Go.
- Module names in the preludes: `lsproto`, `jsonrpc`, `lsutil`, `lsconv`,
  `change`, `autoimport`, `astnav`, `format`, `ls`, `project`, `dirty`,
  `logging`, `background`, `ata`, `fswatch`, `lspwatcher`, `api`, `lsp`,
  `gostd`, `locale`, `compiler` (`frontend::compiler`), `tsoptions`,
  `tspath`, `vfs`, `module`, `packagejson`, `modulespecifiers`,
  `sourcemap`, `json_ext`, `scanner_ls`, `ls_program`
  (`program::ls_program`), `ipc` (api and contentmapper preludes),
  `spanmap` (api encoder and contentmapper preludes), `ast` (contentmapper
  prelude; the package's own `Diagnostic` and `MappedDiagnosticDirective`
  win there, so write `crate::core::Diagnostic` and
  `ast::MappedDiagnosticDirective` for the AST ones).
- Call another Go package through its name, as Go does:
  `lsproto::Hover`, `lsutil::UserPreferences`,
  `astnav::get_token_at_position(file, pos)`,
  `format::format_document(ctx, file)`. Always write
  `lsutil::UserPreferences` in full; `modulespecifiers` has its own
  `UserPreferences`.
- A new file in an existing module keeps that module's header:
  `use crate::prelude::*;` (checker, printer, ast, sourcemap,
  modulespecifiers), `use crate::frontend::prelude::*;` (frontend),
  `use crate::ipc::prelude::*;` (ipc),
  `use crate::contentmapper::prelude::*;` (contentmapper), or
  `use super::*;` (children of `program`).
- `lsproto` files do not see the crate prelude. It exports `Diagnostic`,
  `FormattingOptions` and `Message`, and lsproto defines the same names.
  The lsproto prelude holds the JSON items, `json_ext`, `IndexMap`, `Cow`,
  `gostd`, `tspath` and `unported`. Inside lsproto, write
  `crate::jsonrpc::X` in full (lsproto has its own `jsonrpc` module).
- A Go package-private name that another Go file of the same package uses
  is `pub` in Rust. Never rename a Go name to avoid a clash; the prelude
  picks.

### Threads

One thread runs all language-service state: the LSP dispatch thread. It
loads programs and owns the session, projects, file systems
(`Rc<dyn Fs>`), programs, checkers and language services. It runs every
request. These types use `Rc` and `RefCell` and are not `Send`. Other
threads (stdin reader, stdout writer, progress reporter, parent watchdog,
fswatch backends and debouncers, timer wake-ups) touch only `Send` data.
Factory nodes and cached tokens are thread-local, which is correct
because every request runs on the dispatch thread.

One exception: the cross-project search (`ls/crossproject.rs`,
`ls/search_thread.rs`). Go searches each project of a references,
implementations or rename request on its own goroutine. Here the search of
each project other than the default one runs on the search thread of its
program version:
- One long-lived thread per program version. It starts from a
  `program::WorkerSeed` taken after the program is bound, makes its own
  checker, drops it after 30 s with no job, and ends when the program is
  released (`ls::release_search_thread`).
- A job gets and returns only `Send` data. The thread reads the program
  through `ls::ProgramView` (a copy of the data the search reads) and
  program files from the AST store. Other reads go to the dispatch thread.
- Session calls, the default project's search and the merge stay on the
  dispatch thread. Items commit in queue order, so the results are those
  of a serial run in Go start order.
- The search code is generic over `ProgramView`
  (`LanguageService<P = NewProgram>` holds `Rc<P>`; the search code takes
  `&P`). Keep new code on that path generic, and keep `Rc` values and
  checkers on their thread.

### Go runtime (`crate::gostd`)

| Go | Rust |
|---|---|
| `ctx context.Context` param | `ctx: &Context` (`gostd::context::Context`, `Clone + Send + Sync`) |
| `context.Background`, `WithCancel`, `WithCancelCause`, `WithTimeout`, `WithDeadline`, `WithValue`, `AfterFunc`, `Cause` | `gostd::context::{background, with_cancel, with_cancel_cause, with_timeout, with_deadline, with_value, after_func, cause}` |
| `ctx.Err()`, `ctx.Done()` | `ctx.err() -> Option<GoError>`, `ctx.done() -> Option<Done>` (`None` is Go's nil channel) |
| context key and value | `pub static KEY: ContextKey<T> = ContextKey::new("goName");`, `with_value(&ctx, &KEY, v)`, `ctx.value(&KEY) -> Option<Arc<T>>` (`T: Send + Sync + 'static`) |
| `error` | `GoError` (`gostd::errors`, `Clone + Send + Sync`) |
| `(T, error)` / `error` result | `Result<T, GoError>` / `Result<(), GoError>`; an `error` param or field that can be nil is `Option<GoError>` |
| package var `errors.New("x")` | `pub static ERR_X: LazyLock<GoError> = LazyLock::new(\|\| errors::new("x"));` |
| `fmt.Errorf("..%w..", a, b)` | `errors::errorf(text, vec![a, b])`, text built with `format!` |
| typed error value (`lsproto.ErrorCode`, a struct) | `errors::from_value(v)` |
| `errors.Is`, `errors.As` / `AsType[T]`, `errors.Join` | `errors::is(&err, &target)`, `errors::as_type::<T>(&err)`, `errors::join(errs)` |
| `io.EOF`, `context.Canceled`, `context.DeadlineExceeded` | `errors::EOF`, `context::CANCELED`, `context::DEADLINE_EXCEEDED` |
| `err.Error()` | `err.error()` |
| `go f()` that touches dispatch-thread state | `gostd::local::go(Box::new(f))`: FIFO on the dispatch thread, run by `local::run_pending()` |
| `go f()` over `Send` data only | `std::thread::spawn(core::thread_main(f))`: the box keeps one copy of the start code |
| `go f()` that waits for other-thread work (a child process, a channel), then touches dispatch-thread state | the wait on a `std::thread::spawn` thread that calls `post()` on the handle of `gostd::local::post_later(Box::new(rest))` when it ends; `rest` then runs in `local::run_pending()`, with no poll before (ATA npm) |
| `sync.WaitGroup`, `wg.Go`, `core.WorkGroup`, `errgroup` over dispatch-thread state | serial, in Go start order, like Go's single-threaded `WorkGroup`; keep the `ctx.err()` checks (the cross-project search is the one exception, see "Threads") |
| `errgroup.WithContext` over `Send` loops | `gostd::errgroup` (real threads) |
| `chan T` with capacity n | `goport_cell::channel::sync_channel(n)` (the API of `std::sync::mpsc`, but one queue for all types; n is 1 or more); `select` with `default` is `try_send` / `try_recv`; `select` on `ctx.Done()` is a `recv_timeout` loop that checks `ctx.err()` (PORT note) |
| `sync.Mutex`, `RWMutex`, `atomic.*` on dispatch-thread data | a plain field, `Cell` or `RefCell` (drop the lock) |
| the same on cross-thread data | `std::sync::{Mutex, RwLock, atomic}` |
| `sync.Once`, `OnceValue`, `OnceFunc` | `OnceCell`, `OnceLock` and `LazyLock` of `goport_cell::once`, or a `Cell<bool>` guard |
| `time.AfterFunc(d, f)` that touches dispatch-thread state | `gostd::local::after_func(d, Box::new(f)) -> LocalTimer` (`stop() -> bool`, `reset(d)`); `f` runs on the dispatch thread |
| `time.Timer`, `Ticker`, `AfterFunc` over `Send` data | `gostd::timer::{Timer, Ticker, after_func}` |
| `time.Now`, `time.Since`, `time.Duration` | `std::time::{Instant, SystemTime, Duration}` |
| `defer f()` | an explicit call on every return path, or `core::with_defers`. A guard (a `Drop`) only when its drop cannot panic: in the release build a panic that leaves a drop ends the process (`-Zpanic-in-drop=abort`) |
| `recover()` | `core::catch(..)`; `unported!` panics are recovered like Go panics |
| `panic(x)` | `panic!` with the Go text |
| `slices.SortFunc`, `sort.Sort`, `sort.Slice` (not stable) | `gostd::slices::sort_func(&mut v, cmp)`, `gostd::slices::sort_slice(&mut v, less)` (Go pdqsort: equal elements end where Go puts them) |
| `slices.SortStableFunc`, `sort.Stable`, `sort.SliceStable` | `gostd::slices::sort_stable_func(&mut v, cmp)` |
| `slices.Sort`, `sort.Strings` (ordered values) | `gostd::slices::stable_sort_by(&mut v, Ord::cmp)`, or `stable_sort_by_u32` for a long list with a key of 32 bits (equal values are the same value) |
| any sort with a comparator | never std `sort_by`, `sort_by_key` or `sort_unstable_by`: they can panic when the comparator is not a total order, and Go's sorts do not. The `gostd::slices` sorts give Go's order for any comparator. A port-only sort on an `Ord` key uses `stable_sort_by`. The sorts of std are for tests: each type gets 4 KB of code. |
| `slices.BinarySearchFunc` | `gostd::slices::binary_search_func(&v, target, cmp) -> (usize, bool)` |
| `strconv.Quote`, `%q` | `gostd::strconv::quote(s)` |
| `net/url` (`Parse`, `PathEscape`, `QueryEscape`, `PathUnescape`), `net/netip.ParseAddr` | `gostd::url::{parse, path_escape, query_escape, path_unescape}`, `gostd::netip` |
| `regexp` with `\p{..}` classes, `unicode` range tables | `gostd::regexp`, `gostd::unicode` (go1.27.1, Unicode 17.0.0; the tables are `gostd/unicode_tables.rs`, generated by `scripts/goport/gen/unicode/gen.sh`, which `parts/goport_util/build.rs` packs) |
| `strings.ToLower`, `ToUpper`, `EqualFold`, `unicode.ToLower` | `gostd::strings`, `gostd::unicode`; never std `to_lowercase` or `to_uppercase` on text that can be non-ASCII: they are other mappings, and their tables are 27 KB in the binary |
| `compress/gzip`, `compress/zlib` | `gostd::compress` |
| `time.Local` | `gostd::local_time` |
| a table that most runs do not read | a pack: `parts/goport_util/build.rs` writes it, `packed::unpack_bytes` reads it on the first use |
| x/text `collate`, `unicode/norm` (organize imports) | `gostd::collate`, `gostd::norm` (x/text v0.42.0; tables in `gostd/data/`, generated: norm by `scripts/goport/gen/unicode/gen.sh`); `language.Compose`, `Parent`, `TypeForKey`, compact tags in `locale.rs` |
| `signal.Notify(ch, syscall.SIGINT, syscall.SIGTERM)` (cmd/tsc/platform.go) | bin/tsgo.rs `go_runtime_start`, `wait_signals` (`signal-hook`) |
| `panic(x)` that the pinned Go reaches on the same input and nothing recovers | `core::go_panic(text)`: the bins print `panic: <text>` and exit 2 |
| `%v`, `%+v`, `%T` in log text | `format!("{:?}", x)` with a PORT note (log text is not compared) |
| Go map iteration that reaches output | `IndexMap` in insertion order and `// PORT: Go map order is random`; the oracle compares that output without order |
| `collections.OrderedMap` | `IndexMap` (`Delete` is `shift_remove`) |
| `collections.SyncMap`, `SyncSet`, `Set`, `MultiMap` | `RefCell<FxHashMap>`, `FxHashSet`, `IndexMap<K, Vec<V>>` |
| `core.IfElse(c, a, b)` | `if c { a } else { b }`; evaluate both first only if an argument has a side effect (Go evaluates both) |
| `core.Filter`, `Map`, `Find`, `Some`, `Every`, `FlatMap`, `FirstOrNil`, ... | iterator code with the same order and the same nil-versus-empty result |
| `diagnostics.X.Localize(loc, args...)`, `locale.FromContext(ctx)` | `diagnostics_loc::message_localize(diag::X, &loc, &args![..])`, `locale::from_context(ctx)`; `Locale` is the Go `language.Tag` |
| `stringutil.Compare*`, `EquateStringCaseInsensitive`, `TruncateByRunes` | `crate::frontend::stringutil_ls` |
| `stringutil.IsLineBreak`, `IsWhiteSpace*`, `StripQuotes` | the existing `scanner_util` names |
| Go `string` indexes and positions | byte offsets (`as_bytes()`); decode runes with the `pub(crate)` `utf8_decode_rune_in_string` / `utf8_decode_last_rune_in_string` in `frontend/scanner/scanner_p1.rs`; never slice a `&str` inside a character |

Dispatch loop contract (lsp server and session): the server calls
`gostd::local::set_waker(f)` once. A due `LocalTimer` calls the waker from
its timer thread. The dispatch loop calls `local::run_pending()` after
each message and after each wake-up. Go `WaitForBackgroundTasks` runs
`local::run_pending()` until the queue is empty.

### Programs and checkers

- Go `*compiler.Program` in ls, project and api code is
  `Rc<compiler::NewProgram>` where it is stored (a project, a checker
  pool, a language service, the `ls_program` registry, `FRONTENDS`) and
  `&compiler::NewProgram` where code only reads it. Holding the `Rc`
  keeps the program alive, as a Go pointer does. Pointer equality is
  `Rc::ptr_eq` (`std::ptr::eq` for two borrows). A map key is the
  address only while the map's owner holds the `Rc`
  (`ls_program` registry, `programCounter`); a per-thread cache that can
  outlive the program uses the program version id
  (`ProgramView::identity`).
- Go `compiler.NewProgram(opts)` is `ls_program::new_program(opts,
  create_checker_pool)`; `p.UpdateProgram(..)` is
  `ls_program::update_program(p, ..)`. Go `ProgramOptions.CreateCheckerPool`
  is the extra `create_checker_pool` argument (PORT).
- Every program made by `ls_program::new_program` or
  `ls_program::update_program` is a program version of the process
  (`program::new_program_version`), as Go makes a new `Program` for each
  snapshot change. Versions share the file versions they have in common.
  The checkers of every version are made on the dispatch thread, except
  the checkers of the cross-project search threads (see "Threads").
- Current program: checker code reads `prog()`. `ls_program::enter(p)`
  makes `p` current while its `ProgramGuard` lives; the last guard that is
  still alive wins, so guards can drop in any order. A language service
  holds a guard for its program, the `get_type_checker*` functions return
  a `Release` that holds one, and the `ls_program` diagnostics functions
  enter `p`. A caller that uses several language services in turn calls
  `ls.enter_program()` for each. A checker from a pool of its own gets its
  guard with `ProgramGuard::with_release`.
- Release: `ls_program::release_program(p)` is Go's program drop (the
  snapshot `programCounter.Deref`). It frees the checker pools of `p`, its
  program version and the synthetic nodes that the dispatch thread made
  while the version was current, now or when the last guard of `p` drops.
  The version's tables go with it (see "Program"). The registry drops its
  `Rc` of `p`, so the `NewProgram` is freed with its last holder. The
  `GoProgram` shell and the static file versions stay leaked; a freeable
  file version goes with its last holder (see "Program"). A compiler
  host drops its data
  (`CompilerHost::release`, not in Go) when no live program uses it. A
  program uses its own host and the host of the load that made its files:
  a clone shares the old program's processed files (Go `UpdateProgram`),
  whose resolver reads that load's host. When that load host has no live
  program, the load's resolver caches go too
  (`NewProgram::release_resolver_caches`).
- When the release frees memory (not in Go: the GC frees it in the
  background): on the dispatch thread the program tables and the frontend
  program wait for `gostd::local::drop_garbage` after the answer. The
  checkers of a released pool and the version's synthetic chunks wait in
  the same way only for the first release after a client pause of 20 ms or
  more, and only when the client has not sent its next edit yet (no
  notification waits) and nothing from an earlier message waits
  (`gostd::local::drop_after_pause`). So only the releases of one message
  wait, and the check after a pause holds the old checkers too. Every other
  release frees them at once, because the next check then reuses their memory
  (freecheck1, freecheck2). Other threads free at once. Do not use a synthetic
  node of a released version in either case.
- Parse workers (`CompilerHost::prefetch_parses`, not in Go) run only for
  the first program load of a project. A later load gets its files from
  the parse cache.
- Go `*ast.SourceFile` is `Node` (the file root). An `Rc<ParsedSourceFile>`
  from a `NewProgram` method becomes `file.root`.
- Go `p.X(..)` on a program is the first of these that exists:
  `NewProgram::x`, `ls_program::x(p, ..)` (checker and diagnostics methods),
  the free function `program::x` (it reads the current program). When none
  exists, it is `unported!("Program.X")`.
- `c, done := p.GetTypeCheckerForFile(ctx, file); defer done()` becomes
  `let (checker, done) = ls_program::get_type_checker_for_file(p, ctx, file);`
  and `let c = &mut *checker.borrow_mut();`. Keep `done` (a `Release`
  guard) alive to the end of the scope; it releases once, on drop or on
  `done.call()`. Helper functions take `c: &mut Checker`, never the `Rc`.
  Never borrow the checker twice.
- Go `compiler.CheckerPool` is the trait `ls_program::CheckerPool`
  (`get_checker(&self, ctx: &Context, file: Node) -> (Rc<RefCell<Checker>>, Release)`,
  `file` may be `Node::NIL`). The project pool implements it. Go
  `checker.NewChecker(program)` is `ls_program::new_checker(program)`.
- Checker API names: `checker-api-tools/names_exports_services.tsv`
  (the new `checker/exports.rs` and `checker/services.rs`) and
  `checker-api-tools/ported_ls_names.tsv` (existing ports), both next to
  the maps. When Go calls an exported wrapper whose unexported twin also
  exists, the Rust name ends in `_exported`. Never call the twin in its
  place.
- Node builder `idToSymbol`: Go shares one map between the builder and its
  caller. Build with `new_node_builder_ex(c, ec, Some(FxHashMap::default()))`
  and read the filled map back from `nb.impl_.borrow().id_to_symbol`. For
  a printer, move the map into `Printer.id_to_symbol`. Add a PORT note.
- A file that the language server parses outside a program load (the
  parse cache, `getOrParseSourceFile` in sourcedefinition.go) can be read at
  once. `program::bind_file_outside_program` binds it (Go `BindSourceFile`).
- The autoimport `aliasResolver` (a checker over node_modules files that no
  program holds) makes its own program version
  (`program::new_alias_resolver_program`). As in Go, it reads and binds
  another file only when its checker asks for it.

### Scanning

- All code scans with the Go scanner `frontend::scanner::Scanner`.
- Go `scanner.GetScannerForSourceFile(f, pos)` is
  `scanner_ls::get_scanner_for_source_file(f, pos)` and
  `scanner.GetECMAPositionOfLineAndByteOffset` is
  `scanner_ls::get_ecma_position_of_line_and_byte_offset`. Other Go
  `scanner.X` free functions (`SkipTrivia`, `GetTokenPosOfNode`,
  `TokenToString`, ...) are the existing `scanner_util` names.

### Protocol types (`lsproto`)

- `src/lsp/lsproto/lsp_generated/*.rs` is generated by
  `src/lsp/lsproto/_generate/generate.mts` (a port of Go's generator) from
  the pinned `metaModel.json`. Never edit the output by hand. Change the
  generator, then run `node --experimental-strip-types generate.mts`.
- Names and shapes:
  - Type names keep the Go spelling (`HoverParams`, `URI`, `DocumentUri`). Fields are snake case
    (`text_document`, `type_`).
  - `*T` is `Option<T>`, and `Option<Box<T>>` only on a type cycle. `*[]T` is `Option<Vec<T>>`.
  - `[]T` and `[]*T` are `Vec<T>`. `map[K]V` is `IndexMap<K, V>`.
  - Another rule holds in a type that the server decodes. These are the params and the results from the client, and
    the types that they hold (`decodedTypes` of the generator). There `[]*T` is `Vec<Option<T>>`, also as the
    value of a map (`WorkspaceEdit.changes`), and `map[K]*V` is `IndexMap<K, Option<V>>`
    (`WorkspaceEdit.changeAnnotations`). A JSON null is Go's nil there, and nil encodes as null. Code that builds
    such a list wraps each element in `Some`.
  - LSPAny is `LspAny`.
  - A string enum is `pub struct MarkupKind(pub Cow<'static, str>)` with consts such as `MarkupKind::PLAIN_TEXT`. An
    int enum is `pub struct CompletionItemKind(pub i32)` with consts.
  - Method consts are `Method::TEXT_DOCUMENT_HOVER`. `TextDocumentHoverInfo` is
    `TEXT_DOCUMENT_HOVER_INFO: RequestInfo<HoverParams, HoverResponse>`.
  - A union is a struct of `Option` fields (all `None` is null). A literal is a unit struct. `*Response` aliases are
    `pub type`. `(v *X) resolve()` is `X::resolve(v: Option<&X>)`.
- Go `any` in `RequestMessage.Params` and `ResponseMessage.Result` is
  `AnyValue`: a box that knows the shape of its type. Make it with
  `AnyValue::new(v)`, read it with `downcast_ref::<HoverParams>()`.
- Client capabilities in a context:
  `lsproto::with_client_capabilities(&ctx, caps) -> Context` and
  `lsproto::get_client_capabilities(&ctx) -> Arc<ResolvedClientCapabilities>`.
- `lsproto::ErrorCode` is also a `GoError` value
  (`errors::from_value(code)`), so `errors::as_type::<lsproto::ErrorCode>`
  finds it in a wrap chain.

### JSON

- Each type with a JSON form has a table, its `Shape`
  (`goport_cell::shape`): the kind of the type, and the offset, JSON name
  and flags of each field. One engine reads and writes all of them, so a
  new type adds data and no code: `frontend/json_shape.rs` (the Go JSON v2
  default arshalers and the generated LSP methods), `json_map.rs` (maps),
  `json_union.rs` (LSP unions), `json_ext.rs` (`LspAny`, `JsonValue`,
  numbers and error texts) and `json.rs` (decoder and quote).
  `MarshalerTo` and `UnmarshalerFrom` exist for every type with a shape. Do
  not implement them by hand. No serde.
- A Go struct with `json:"..."` tags gets a `json_struct!` table with the
  fields in declaration order. A Go named string or number gets
  `shape_newtype!`. A Go type with its own JSON methods gets `Custom<Json>`
  and `shape_custom!`. Give each table the Go name of the type, also for a
  private type (`"packagejson" "typeScriptFields"`): error texts show it.
- The rules of the engine for a struct: `omitzero` skips the zero value;
  `omitempty` skips `null`, `""`, `[]` and `{}`; a non-omit `None` writes
  `null`; a non-omit nil slice or map writes `[]` or `{}`; input names match
  exactly and unknown names are skipped; `null` input sets the zero value.
- Go `json.Value` is `JsonValue(Vec<u8>)`. Go `map[string]any` is
  `IndexMap<String, LspAny>`.
- A `float64` field writes the ES6 number text (as v2). An integer field
  rejects `1.0` and `1e2` (as v2).
- `null`, `[]` and a missing key are different values. Maps write keys in
  insertion order. Go writes random order unless it sets
  `json.Deterministic(true)`; then sort the keys as Go does.

### `goport --lsp`

- `bin/goport.rs` sends `--lsp` and `--api` to `cmd::tsgo::run_main` before
  anything is written to stdout.
- A request that reaches `unported!` gets a `-32603` error response through
  the server's `recover`. At exit, goport returns the Go status (0 or 1)
  unless unported code ran; then it prints the unported report on stderr
  and exits 70 (`EXIT_UNPORTED`).

### Not ported

- Go's `wasip1` platform and its API for wasm hosts (`internal/api/wasmreactor`, ts#64174). Our module
  (`crates/ts_wasm`) runs the command line, and the JavaScript host gives it the files.
- Go's FSEvents FFI (macOS). The file watchers are ported with safe crates (D-W1, no `libc`, no `unsafe`):
  inotify and fanotify (`src/fswatch/{inotify,fanotify}_linux.rs` on the `unix.rs` shim: `nix::sys::fanotify`,
  `name-to-handle-at`, `rustix`, `std`), kqueue (`kqueue.rs` on `unix_bsd.rs`), FSEvents (`fsevents_darwin.rs`
  on the `notify` crate's `FsEventWatcher`) and Windows (`windows.rs` on `goport_cell::windows::FolderChanges`,
  because `notify` does not tell when Windows drops changes). `fsevents_darwin.rs` lists what `notify` changes:
  its stream flags and latency, no event IDs (the event list's own sequence), one event per flag (every remove
  and rename checks with lstat) and no stream for a root that is gone. This watcher has two known faults, and Go
  is right in both. A root whose name has another case than on the disk gets no events. A root that goes away
  just when another watch starts or ends can get no delete event. The server makes the in-process LSP watcher
  (`lsp/lspwatcher`) only when the default watcher has a fast recursive backend: on macOS and Windows, never on
  Linux (as in Go).
- Native path folding in fswatch (ts#64210, `pathcompare.rs`). Go ignores
  case only for fsevents and kqueue watches on a darwin volume that
  `pathconf` reports as case-insensitive, and folds with CoreFoundation.
  The port has no safe `pathconf` and no CoreFoundation, so its path
  comparer compares bytes on every target, as Go does on Linux.
- On Windows, a file or folder that is marked for deletion is gone in Go. In
  `frontend/vfs/osvfs.rs` it is still there until its last handle closes. The
  watcher knows it (`fswatch/windows.rs`, `is_directory`).
- The error for a file name with a NUL byte, for example in `outDir`, has the
  text of Rust (`file name contained an unexpected NUL byte`). Go's text is
  `invalid argument`.
- Small differences of the API:
  - An error text about a field with a path has the type `string`, where Go
    has `tspath.RootedFilePath`.
  - `symbolToParameterDeclaration` of a private member shows the key that our
    symbol tables have for it, not Go's name with a number.
  - A package.json that changes on the disk after the program was made, and
    before the first emit: Go names modules with the old text, the port with
    the new one.
- One dispatch thread (see "Threads"): the server answers requests in
  arrival order, where Go runs the async part of a request on a goroutine
  and answers in finish order. Timers and background tasks run at message
  boundaries. Without an API session, the results of LSP requests are
  Go's and only order and timing differ. With an API session, the limits
  below also change which messages are answered and when.
- The end of a run: when SIGINT, SIGTERM, the parent watchdog or the end
  of stdin ends the context while the dispatch thread runs work that Go
  runs on a goroutine (the async part of a request, an API session), Go's
  `Run` (`lsp/server.go:895`) returns without that work and the process
  ends at once. The port waits until that work ends, then ends by the signal
  or with Go's exit code and message. A request that the end cancels can also log
  "error handling method" on stderr. Go and the port both wait for the
  sync part of a handler (`lsp/server.go:1049`).
  - A fix ends the run from a watcher thread while the dispatch thread is
    in Go's goroutine work. So it tracks the phase of Go's dispatch
    goroutine: in `requestQueue.Get`, in the sync part of a handler, or in
    goroutine work.
  - Every dispatch level must set the phase of its own turn, and give the
    outer phase back when it returns. This includes the `dispatch_request`
    that runs while a request waits for a call to an API client
    (`ApiConnProtocol::read_message`).
  - The apisig1 lane (branch `goport-apisig1`, `lsp/run_end.rs`) set the
    phase only at the outermost level. With an API session connection
    open, the sync part of an LSP message ran in `Work`, so a signal or
    the end of stdin ended the run at once, where Go waits.
- API sessions of the LSP server (`custom/initializeAPISession`) are
  served on the dispatch thread too: each message of an API connection is
  an item of the request queue (`lsp/server.rs` `serve_api_message`). LSP
  messages and the requests of all API sessions do not run at the same
  time. These limits are more than order and timing:
  - While a request waits for a callback of an API client, the server serves
    `didChange`, `didClose`, `didSave` and `$/setTrace` in arrival order.
    Other LSP messages, and all messages after the first of them, wait
    until the client answers. `shutdown` and `exit` are served wherever
    they are in the queue, so the server still stops; a message that
    waits behind them is answered later, or not at all after `exit`. Go
    answers the waiting messages, except those that need the snapshot
    that an API request builds for the session.
  - The messages of the other API sessions wait for that callback too. A
    client that needs an answer of a second session before it answers the
    callback deadlocks.
  - `--api --async` and the API sessions run requests one at a time
    (`ipc/conn_async.rs`). A pipelined request sees the result of the one
    before it. Go runs them at the same time.
  - The API sessions read their next message only after the running
    request. So the end of the input during a request does not cancel the
    request's context: Go's read loop sees the end at once and returns
    (`ipc/conn_async.go:89-91`), and its deferred `cancelHandlers` (`:73`)
    cancels it, so a long check answers early with what it has. The port
    answers in full and then ends, with Go's exit code. `--api --async`
    reads on a thread of its own (`read_on_thread`) and cancels it as Go.
  - SIGINT and SIGTERM in `--api` (ts#64085, tests in
    `tests/tsgo_stdio_end.rs`): the signal ends each read of a client message
    and closes the connection. So a server that waits, also in a callback,
    ends at once, and no answer goes out. A request that runs ends first. A
    callback on a worker goroutine that panics then ends the process with
    exit code 2. Else the process ends by the signal.
  - The end of stdin in `--api --async`. The port holds a request that waits
    in a callback while a nested request runs (until that one returns), and a
    request read while another one runs (until that one returns). Go's
    goroutines go on at once. So each request has a Go clock: the port time
    less the time that the port held it (`ipc/conn_async.rs`, file header). A
    callback that Go made before the read loop ended writes its request and
    returns Go's error (`ipc: connection closed`), also when the port makes
    it after the end. A callback that Go made after the end writes nothing. A
    reply that the port read before the end goes to its call, also when a
    nested request holds that call at the end (Go's `Run` gives each reply to
    its call when it reads it).
  - Still different in `--api --async` (the requests run one at a time):
    - A held request answers, writes its later callback requests and
      crashes (a worker callback) only after the request that held it
      answers. Go does it at once, at the reply to its callback. So:
      - The answers come in another order (Go answers request 2 of a
        pipelined pair first, and a held request before the nested one).
      - When Go's held worker callback panics at the end of the read loop,
        Go ends at once with exit code 2, and the nested request never goes
        on. The port runs the nested request to its answer (with its
        callbacks), then the worker panics and the port ends with exit
        code 2.
      - A callback request that the port writes after the end of the
        read loop gets no reply (the read loop has ended). Go wrote it
        earlier, and its client could answer it before the end.
    - A clean that waits in a callback when stdin ends goes on and answers
      with all its files. Go cancels it, and it answers with status 6 and the
      files so far (`handle_clean_build`).
    - A worker makes one callback at a time, so fewer directoryExists or
      writeFile requests are out at the end (Go: 2 or more). The
      answers are the same. The apisig4 probes K14 and K17 found a build
      that wrote its outputs again after a failed write (with no signal
      too, and in R188); since emitretry1 the build makes each write
      once (see the flush in the build emit notes).
    - On wasm, which has no threads, the reads stay on the dispatch
      thread: a waiting callback wakes only at the next message.
- Go runtime profiles (pprof) have no samples: the port writes Go's file
  names, errors and log lines and valid empty profiles. `runtime.GC` is a
  no-op. `runtime/metrics` reads as `KindBad`, so the Go runtime fields of
  performance telemetry are 0.
- Windows named pipes (`--api --pipe` on Windows) use miow's safe
  `NamedPipe` (D-W1), not winio's overlapped I/O: `Close` does not end an
  `Accept` that waits on another thread (see `ipc/transport.rs`).
