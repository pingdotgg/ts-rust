# Vendored crates

| Directory | Crate | License |
|---|---|---|
| `hashbrown` | [hashbrown](https://github.com/rust-lang/hashbrown) 0.17.1 | MIT or Apache-2.0 (`LICENSE-*` in the directory) |
| `rustc-hash` | [rustc-hash](https://github.com/rust-lang/rustc-hash) 2.1.2 | MIT or Apache-2.0 (`LICENSE-*` in the directory) |

`[patch.crates-io]` in the root `Cargo.toml` puts them in the place of the crates of crates.io.
They are not members of the workspace.

## Why

The compiler has hundreds of types of hash maps. Rust makes a copy of the table code for each of
them. Here all maps of the type `FxHashMap` or `FxHashSet` run one copy. This made `tsc` about
0.5 MB smaller (opt-level z). An operation of a shared map can cost more. So the hot caches of the
checker are not shared maps: `FlatMap` is a table with its own copy of the code, and `ClearMap` is a
table of our own (`crates/ts_goport/src/checker/flat_map.rs`). A check needs fewer instructions than
before.

A build with opt-level z must build `hashbrown` with opt-level 3, and `goport_cell` too, which has
the other shared containers: see the root `Cargo.toml`. Else such a build needs about 1% more
instructions.

A map does what a map of `std` does, also after a panic in the code of a key or a value. But some
operations take longer, because the shared code calls a function for each element: a step of an
iterator and `entry` (2 to 4 times, or 1 to 3 ns), and the clone of a large map of plain values
(about 10 times).

## What we changed

In `rustc-hash`:

- `src/lib.rs`: `FxHashMap` and `FxHashSet` are maps of `hashbrown` with the marker `Shared`, not
  maps of `std`. `Cargo.toml`: the dependency on `hashbrown`.
- `src/lib.rs`, only on 32-bit targets (wasm): a hash is rotated by 22 bits, not by 15. With 15, a
  table of more than 32,768 slots of node addresses had all its keys in one part, and a program with
  many emitted names took up to 9 times longer. The expected values of the tests are rotated too.

In `hashbrown`:

- `src/raw/shared.rs` (new): the shared code. Its head tells how it works.
- `src/alloc.rs`: the marker `Shared`. A map with it runs the shared code. A map with `Global` (the
  default) has its own copy, as upstream: `FlatMap` and the maps of tests. `src/lib.rs` exports
  `Shared`.
- `Cargo.toml`: the features `nightly` and `allocator-api2` do not work: their `Allocator` trait has
  no place for the marker. So `allocator-api2` is no default feature.
- `src/raw.rs`, `src/map.rs`, `src/set.rs`: each operation has an early branch to the shared code.
  A map or set with `Shared` has its own `with_hasher` and `with_capacity_and_hasher`.
- `src/raw.rs`, also for a map with `Global`: the step of an iterator is one function for all
  element types, so `Bucket` and `RawIterRange` have a fixed layout. `reserve_rehash_inner` is not
  always inlined, so all types share it. `resize_inner` copies a small element without a call of
  `memcpy`. `insert_no_grow` has no feature.
- `src/raw.rs`, only for a map with `Global` on x86-64: `find` loads the first slot of a key while it
  reads the control bytes. A table that does not fit in the cache had two cache misses, one after the
  other. This made a check 1.4% shorter (cycles).
- `src/control/bitmask.rs`: the step of a bit mask is always inlined, also with opt-level z.
- `src/map.rs`, `src/set.rs`: `entry`, `replace`, `union` and `Difference::size_hint` do what the
  maps of `std` do. This keeps the iteration order that the compiler had with `std`: see below.
- `src/map.rs`: `and_replace_entry_with` and `replace_entry_with` are gone, with their tests. They
  make a vacant entry without room for its value, and `VacantEntry::insert` now trusts that there is
  room. Without them `OccupiedEntry` needs no hash.
- `src/set.rs`, `tests/hasher_unwind.rs`: two tests of upstream name the type of their map, because
  `with_hasher` is now there for two types.

The first commit of this directory has the files as published, without benches, CI files and lock
files. This shows all our changes:

```sh
git diff $(git log --format=%h --reverse -- crates/vendor/hashbrown | head -1) -- crates/vendor
```

## The iteration order is part of the contract

The order of some maps can reach the output of the compiler. The order of a map comes from the
hashes, the capacity and the history of its table. So a shared map must grow, probe and leave
tombstones as `std` does. `std` has a hashbrown inside, with its own `entry`: 0.16.1 in Rust 1.95.0,
0.17.1 in 1.98.1 and 1.100.1. The order is the same with all three (random operations, compared
after each step).

## Tests

The first two run random operations on a shared map and on a map with its own copy. They compare
the results, the capacity and the order. Run them after each change here, also under Miri.

```sh
cargo test -p goport_cell --lib shared_map
MIRIFLAGS=-Zmiri-ignore-leaks cargo +nightly miri test -p goport_cell --lib shared_map
(cd crates/vendor/hashbrown && cargo test --lib --tests)    # the tests of upstream
(cd crates/vendor/rustc-hash && cargo test)
```

Miri needs the flag because `goport_cell` never frees its heap region (`heap.rs`). The test counts
the values that are not dropped.

To run the tests of upstream on the shared code, set `SHARED` of `Global` to `true` in `alloc.rs`,
and take the field `inner` out of `DefaultHashBuilder` in `hasher.rs`: its `build_hasher` can use
`foldhash::fast::FixedState::default()`. Do not commit that.
