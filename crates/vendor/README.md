# Vendored crates

| Directory | Crate | License |
|---|---|---|
| `hashbrown` | [hashbrown](https://github.com/rust-lang/hashbrown) 0.17.1 | MIT or Apache-2.0 (`LICENSE-*` in the directory) |
| `rustc-hash` | [rustc-hash](https://github.com/rust-lang/rustc-hash) 2.1.2 | MIT or Apache-2.0 (`LICENSE-*` in the directory) |

`[patch.crates-io]` in the root `Cargo.toml` puts them in the place of the crates of crates.io.
They are not members of the workspace.

## Why

The compiler has hundreds of types of hash maps. Rust makes a copy of the table code for each of
them. Here all maps of the type `FxHashMap` or `FxHashSet` run one copy. This made `tsc` 556 KB
smaller (opt-level z). An operation of a shared map costs more there. So the hot caches of the
checker are `FlatMap` or `ClearMap` (`crates/ts_goport/src/checker/flat_map.rs`), and a check needs
as many instructions as before: with one thread at most 0.14% more with opt-level z, and fewer with
opt-level 3.

## What we changed

- `rustc-hash/src/lib.rs`: `FxHashMap` and `FxHashSet` are maps of `hashbrown` with the marker
  `Shared`, not maps of `std`.
- `hashbrown/src/raw/shared.rs` (new): the shared code. Its head tells how it works.
- `hashbrown/src/alloc.rs`: the marker `Shared`. A map with it runs the shared code. A map with
  `Global` (the default) has its own copy, as upstream. The features `nightly` and
  `allocator-api2` do not work: their `Allocator` trait has no place for the marker.
- `hashbrown/src/raw.rs`, `map.rs`, `set.rs`: each operation has an early branch to the shared
  code. The step of an iterator is one function for all maps.
- `hashbrown/src/control/bitmask.rs`: the step of a bit mask is always inlined, also with
  opt-level z.
- `map.rs`, `set.rs`: `entry`, `replace`, `union` and `Difference::size_hint` do what the maps of
  `std` do. This keeps the iteration order that the compiler had with `std`: see below.
- `map.rs`: `and_replace_entry_with` and `replace_entry_with` are gone. They make a vacant entry
  without room for its value, and `VacantEntry::insert` now trusts that there is room.

The first commit of this directory has the files as published, without benches, CI files and lock
files. This shows all our changes:

```sh
git diff $(git log --format=%h --reverse -- crates/vendor/hashbrown | head -1) -- crates/vendor
```

## The iteration order is part of the contract

The order of some maps can reach the output of the compiler. The order of a map comes from the
hashes, the capacity and the history of its table. So a shared map must grow, probe and leave
tombstones as `std` does. `std` 1.95 has hashbrown 0.17 inside, with its own `entry`.

## Tests

The first two run random operations on a shared map and on a map with its own copy. They compare
the results, the capacity and the order. Run them after each change here, also under Miri.

```sh
cargo test -p goport_cell --lib shared_map
cargo +nightly miri test -p goport_cell --lib shared_map
(cd crates/vendor/hashbrown && cargo test --lib --tests)    # the tests of upstream
(cd crates/vendor/rustc-hash && cargo test)
```

To run the tests of upstream on the shared code, set `SHARED` of `Global` to `true` in `alloc.rs`,
and take the field `inner` out of `DefaultHashBuilder` in `hasher.rs`: its `build_hasher` can use
`foldhash::fast::FixedState::default()`. Do not commit that.
