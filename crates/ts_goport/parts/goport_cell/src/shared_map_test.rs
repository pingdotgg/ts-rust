//! `FxHashMap` and `FxHashSet` run one copy of the table code for all types
//! (`crates/vendor/README.md`). Here such a map and a map of the same crate
//! with its own copy get the same random operations. The results, the capacity
//! and the iteration order must be the same, because the order of a map can
//! reach the output of the compiler. Each value must be dropped once.
//!
//! Run it under Miri after a change of the shared code:
//! `cargo +nightly miri test -p goport_cell --lib`.

use crate::index_map::IndexMap;
use hashbrown::hash_map::Entry;
use rustc_hash::{FxBuildHasher, FxHashMap};
use std::fmt::Debug;
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

/// `key` and `value` can put a copy of the `Rc` in the element: it counts the
/// elements that are not dropped.
fn compare<K, V>(range: u32, key: fn(&Rc<()>, u32) -> K, value: fn(&Rc<()>, u32) -> V)
where
    K: Clone + Hash + Eq + Debug,
    V: Clone + Eq + Debug,
{
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = move |n: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as u32 % n
    };
    let count = Rc::new(());
    let mut shared: FxHashMap<K, V> = FxHashMap::default();
    let mut typed: hashbrown::HashMap<K, V, FxBuildHasher> = hashbrown::HashMap::default();
    // Does the same to both maps and compares the results.
    macro_rules! both {
        ($map:ident => $operation:expr) => {{
            let $map = &mut shared;
            let result = $operation;
            let $map = &mut typed;
            assert_eq!(result, $operation);
        }};
    }
    for _ in 0..if cfg!(miri) { 500 } else { 20_000 } {
        let k = key(&count, random(range));
        let (v, w) = (value(&count, random(1000)), value(&count, random(1000)));
        let (hash, n) = (FxBuildHasher, random(4));
        let some = |k: &K| std::hash::BuildHasher::hash_one(&hash, k) % 4 == u64::from(n);
        match random(24) {
            0..7 => both!(map => map.insert(k.clone(), v.clone())),
            7..10 => both!(map => map.remove_entry(&k)),
            10..12 => both!(map => match map.entry(k.clone()) {
                Entry::Occupied(entry) => entry.remove(),
                Entry::Vacant(entry) => entry.insert(v.clone()).clone(),
            }),
            // A vacant entry makes room also when it gets no value.
            12 => both!(map => matches!(map.entry(k.clone()), Entry::Vacant(_))),
            13 => both!(map => map.entry(k.clone()).or_insert(v.clone()).clone()),
            14 => both!(map => map.get_mut(&k).map(|old| std::mem::replace(old, v.clone()))),
            15 => both!(map => map.get_key_value(&k).map(|(k, v)| (k.clone(), v.clone()))),
            16 => both!(map => map.retain(|k, _| !some(k))),
            17 => both!(map => map.extract_if(|k, _| some(k)).collect::<Vec<_>>()),
            18 => both!(map => *map = map.clone()),
            19 => both!(map => map.reserve(n as usize * 9)),
            20 => both!(map => map.shrink_to_fit()),
            21 => both!(map => map.extend([(k.clone(), v.clone()), (key(&count, n), w.clone())])),
            22 if n == 0 => both!(map => map.clear()),
            22 => both!(map => *map = std::mem::take(map).into_iter().collect()),
            _ => both!(map => map.drain().take(3).collect::<Vec<_>>()),
        }
        assert_eq!(shared.capacity(), typed.capacity());
        assert!(shared.iter().eq(typed.iter()));
        assert_eq!(shared.contains_key(&k), typed.contains_key(&k));
    }
    drop((shared, typed));
    assert_eq!(Rc::strong_count(&count), 1);
}

#[test]
fn shared_map_is_equal_to_typed_map() {
    compare(300, |_, n| n, |_, n| n);
    compare(300, |_, n| n.to_string(), |_, _| ());
    compare(60, |count, n| (count.clone(), n), |_, n| n.to_string());
    compare(9, |_, n| n.to_le_bytes()[0], |count, n| (n, count.clone()));
    compare(
        60,
        |_, n| u128::from(n) << 90,
        |count, n| [Some(count.clone()), None].map(|c| (c, n)),
    );
    compare(1, |_, _| (), |count, _| count.clone());
    compare(1, |_, _| (), |_, _| ());
}

/// The shared code gets the key and the value of `insert` as pointers. It must
/// drop them when the hash function panics.
#[test]
fn a_panic_in_a_hash_drops_the_key_and_the_value() {
    #[derive(PartialEq, Eq)]
    struct Key(Rc<()>);
    impl Hash for Key {
        fn hash<H: Hasher>(&self, _: &mut H) {
            panic!("a test panic");
        }
    }
    let inserts: [fn(Key, Rc<()>); 2] = [
        |key, value| drop(FxHashMap::default().insert(key, value)),
        |key, value| drop(IndexMap::default().insert(key, value)),
    ];
    let count = Rc::new(());
    for insert in inserts {
        let (key, value) = (Key(count.clone()), count.clone());
        let panics = AssertUnwindSafe(|| insert(key, value));
        assert!(catch_unwind(panics).is_err());
        assert_eq!(Rc::strong_count(&count), 1);
    }
}
