//! Times the tables of `shared` and `record` against the maps of `map`.
//!
//! `shared_bench one [entries]...`: one thread, nanoseconds for each call. The
//! inserts are for tables that are made, filled and dropped one by one.
//! `shared_bench new [entries]...`: the same inserts in a process of its own
//! that keeps all tables, and the memory of an entry.
//! `shared_bench threads [entries]...`: 16 threads, 95% finds, 5% inserts.
//! `shared_bench facts`: one thread, facts of objects and groups of them.
//! `shared_bench perf <table> <hit|miss|insert> <entries>`: one measurement.
//! It turns the counters of `perf stat --control` on and off through the
//! fifos in `PERF_CTL` and `PERF_ACK`.

#![allow(clippy::pedantic)]

use goport_cell::fact::{Fact, commit};
use goport_cell::heap::Bump;
use goport_cell::map::{self, HMap, HashIndex, hash_words};
use goport_cell::record::RecordTable;
use goport_cell::shared::{HandleSet, PairMap, pair};
use std::hint::black_box;
use std::io::{Read, Write};
use std::sync::Barrier;
use std::time::Instant;

goport_cell::heap_struct! {
    /// An object with a content of two words.
    pub struct Thing: (16) {
        number, set_number: u32 = 0;
        other, set_other: u32 = 4;
    }
    /// An object with four facts.
    pub struct Holder: (16) [
        a, publish_a, a_fact: u32 = 0;
        b, publish_b, b_fact: u32 = 4;
        c, publish_c, c_fact: u32 = 8;
        d, publish_d, d_fact: u32 = 12;
    ] {}
}

const THREADS: usize = 16;

/// One use of each table, as in the checker. `nm` gives their sizes.
mod uses {
    use super::{HMap, HandleSet, HashIndex, PairMap, RecordTable, Thing, hash_words, map, pair};

    /// The content of an entry is its number and a word made from it.
    #[inline(always)]
    pub fn same(thing: Thing, number: u32) -> bool {
        thing.number() == number && thing.other() == !number
    }
    #[inline(never)]
    pub fn handle_set_find(set: &HandleSet<Thing>, number: u32) -> Thing {
        set.find(hash_words([number]), |thing| same(thing, number))
    }
    #[inline(never)]
    pub fn handle_set_insert(set: &HandleSet<Thing>, number: u32, thing: Thing) -> Thing {
        set.insert(hash_words([number]), |thing| same(thing, number), thing)
    }
    /// Without a read of the entry, as `HMap`.
    #[inline(never)]
    pub fn handle_set_key_find(set: &HandleSet<Thing>, number: u32) -> Thing {
        set.find(number, |_| true)
    }
    #[inline(never)]
    pub fn hash_index_find(index: &HashIndex, number: u32) -> u32 {
        index.find(hash_words([number]), |h| same(Thing::of(h), number))
    }
    #[inline(never)]
    pub fn hash_index_add(index: &mut HashIndex, number: u32, thing: Thing) {
        index.add(hash_words([number]), thing.bits());
    }
    #[inline(never)]
    pub fn hmap_get(map: &HMap<u32, Thing>, number: u32) -> Option<Thing> {
        map.get(number)
    }
    #[inline(never)]
    pub fn hmap_insert(map: &mut HMap<u32, Thing>, number: u32, thing: Thing) {
        map.insert(number, thing);
    }
    #[inline(never)]
    pub fn pair_map_get(map: &PairMap, a: u32, b: u32) -> Option<u32> {
        map.get(pair(a, b))
    }
    #[inline(never)]
    pub fn pair_map_insert(map: &PairMap, a: u32, b: u32, value: u32) -> u32 {
        map.insert(pair(a, b), value)
    }
    #[inline(never)]
    pub fn old_pair_map_get(map: &map::PairMap<u32, u32, u32>, a: u32, b: u32) -> Option<u32> {
        map.get(a, b)
    }
    #[inline(never)]
    pub fn old_pair_map_insert(map: &mut map::PairMap<u32, u32, u32>, a: u32, b: u32, value: u32) {
        map.insert(a, b, value);
    }
    #[inline(never)]
    pub fn record_table_get(table: &RecordTable<Thing>, index: u32) -> Thing {
        table.get(index)
    }
    #[inline(never)]
    pub fn record_table_publish(table: &RecordTable<Thing>, index: u32, thing: Thing) -> Thing {
        table.publish(index, thing)
    }
}

/// The key of an entry in each form.
#[derive(Clone, Copy)]
struct Key {
    /// From 1 on, without holes.
    number: u32,
    /// As a handle: ascending, at irregular distances.
    handle: u32,
}

impl Key {
    /// The key of a relation: 16 targets for each source.
    #[inline(always)]
    fn parts(self) -> (u32, u32) {
        (self.handle, self.number % 16 * 12 + 2000)
    }
}

/// A table under test.
trait Table {
    fn insert(&mut self, key: Key, thing: Thing);
    /// Not 0 when `key` is there.
    fn find(&self, key: Key) -> u32;
}

macro_rules! tables {
    ($($name:ident: $ty:ty, $new:expr;
        |$t:ident, $n:ident, $thing:ident| $insert:expr; |$s:ident, $m:ident| $find:expr;)*) => {
        $(
            struct $name($ty);
            impl Table for $name {
                #[inline(always)]
                fn insert(&mut self, $n: Key, $thing: Thing) {
                    let $t = &mut self.0;
                    $insert;
                }
                #[inline(always)]
                fn find(&self, $m: Key) -> u32 {
                    let $s = &self.0;
                    $find
                }
            }
        )*
        const NAMES: &[&str] = &[$(stringify!($name)),*];
        fn run(name: &str, bench: &mut Bench, operation: &str) {
            match name {
                $(stringify!($name) => bench.run(operation, || $name($new)),)*
                _ => panic!("no table {name}: {NAMES:?}"),
            }
        }
    };
}

#[inline(always)]
fn set_find(set: &HandleSet<Thing>, k: Key) -> u32 {
    set.find(hash_words([k.handle]), |thing| uses::same(thing, k.handle))
        .bits()
}
#[inline(always)]
fn set_insert(set: &HandleSet<Thing>, k: Key, thing: Thing) -> u32 {
    set.insert(
        hash_words([k.handle]),
        |other| uses::same(other, k.handle),
        thing,
    )
    .bits()
}

tables! {
    HandleSetPrivate: HandleSet<Thing>, HandleSet::private();
        |t, k, thing| set_insert(t, k, thing); |t, k| set_find(t, k);
    HandleSetShared: HandleSet<Thing>, HandleSet::shared();
        |t, k, thing| set_insert(t, k, thing); |t, k| set_find(t, k);
    HashIndexNow: HashIndex, HashIndex::new();
        |t, k, thing| t.add(hash_words([k.handle]), thing.bits());
        |t, k| t.find(hash_words([k.handle]), |thing| uses::same(Thing::of(thing), k.handle));
    KeysHandleSet: HandleSet<Thing>, HandleSet::private();
        |t, k, thing| t.insert(k.handle, |_| true, thing);
        |t, k| t.find(k.handle, |_| true).bits();
    KeysHMapNow: HMap<u32, Thing>, HMap::new();
        |t, k, thing| t.insert(k.handle, thing);
        |t, k| t.at(k.handle).bits();
    KeysRecordTable: RecordTable<Thing>, RecordTable::private();
        |t, k, thing| t.publish(k.number, thing);
        |t, k| t.get(k.number).bits();
    KeysRecordTableShared: RecordTable<Thing>, RecordTable::shared();
        |t, k, thing| t.publish(k.number, thing);
        |t, k| t.get(k.number).bits();
    PairMapPrivate: PairMap, PairMap::private();
        |t, k, thing| t.insert(pair(k.parts().0, k.parts().1), thing.bits());
        |t, k| t.get(pair(k.parts().0, k.parts().1)).unwrap_or(0);
    PairMapShared: PairMap, PairMap::shared();
        |t, k, thing| t.insert(pair(k.parts().0, k.parts().1), thing.bits());
        |t, k| t.get(pair(k.parts().0, k.parts().1)).unwrap_or(0);
    PairMapNow: map::PairMap<u32, u32, Thing>, map::PairMap::new();
        |t, k, thing| t.insert(k.parts().0, k.parts().1, thing);
        |t, k| t.get(k.parts().0, k.parts().1).unwrap_or(Thing::NIL).bits();
}

struct Random(u64);

impl Random {
    fn new() -> Self {
        Self(0x9E37_79B9_7F4A_7C15)
    }

    #[inline(always)]
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (((self.0 >> 32) * u64::from(n)) >> 32) as u32
    }
}

/// Two sets of `n` keys, each in a random order.
fn keys(n: u32, random: &mut Random) -> [Vec<Key>; 2] {
    let mut handle = 5000;
    let mut all: Vec<Key> = (1..=n * 2)
        .map(|number| {
            handle += 2 + random.below(16);
            Key { number, handle }
        })
        .collect();
    let mut second = all.split_off(n as usize);
    // The handles of both are from one range.
    for (a, b) in all.iter_mut().zip(&mut second) {
        if random.below(2) == 0 {
            std::mem::swap(&mut a.handle, &mut b.handle);
        }
    }
    for keys in [&mut all, &mut second] {
        for i in (1..n).rev() {
            keys.swap(i as usize, random.below(i + 1) as usize);
        }
    }
    [all, second]
}

fn make(heap: &Bump, key: Key) -> Thing {
    let thing = Thing::alloc(heap);
    thing.set_number(key.handle);
    thing.set_other(!key.handle);
    thing
}

/// Turns the counters of `perf stat` on or off.
fn counters(command: &str) {
    let (Ok(control), Ok(answer)) = (std::env::var("PERF_CTL"), std::env::var("PERF_ACK")) else {
        return;
    };
    let mut control = std::fs::File::options().write(true).open(control).unwrap();
    writeln!(control, "{command}").unwrap();
    let mut answer = std::fs::File::open(answer).unwrap();
    answer.read_exact(&mut [0; 5]).unwrap();
}

struct Bench {
    /// The entries of a table.
    n: usize,
    /// The objects of many tables, in the order of the inserts. No table is
    /// like another one, or the processor learns the way through it.
    things: Vec<(Key, Thing)>,
    /// Keys of the first table, and keys that it does not have.
    hits: Vec<Key>,
    misses: Vec<Key>,
    result: Vec<f64>,
}

impl Bench {
    fn new(heap: &Bump, n: u32) -> Self {
        let mut random = Random::new();
        let (mut things, mut misses) = (Vec::new(), Vec::new());
        for _ in 0..1_000_000u32.div_ceil(n) {
            let [first, second] = keys(n, &mut random);
            things.extend(first.iter().map(|&key| (key, make(heap, key))));
            if misses.is_empty() {
                misses = second;
            }
        }
        let calls = 0..n.max(100_000);
        let mut some = |all: &dyn Fn(u32) -> Key| -> Vec<Key> {
            calls.clone().map(|_| all(random.below(n))).collect()
        };
        Self {
            n: n as usize,
            hits: some(&|i| things[i as usize].0),
            misses: some(&|i| misses[i as usize]),
            things,
            result: Vec::new(),
        }
    }

    #[inline(never)]
    fn run<T: Table>(&mut self, operation: &str, new: impl Fn() -> T) {
        let make = |things: &[(Key, Thing)]| {
            let mut table = new();
            for &(key, thing) in things {
                table.insert(key, thing);
            }
            table
        };
        let tables = || self.things.chunks(self.n);
        if operation == "new" {
            let mut all = Vec::with_capacity(tables().len());
            let before = resident();
            let start = Instant::now();
            all.extend(tables().map(make));
            let nanos = start.elapsed().as_secs_f64() * 1e9;
            let bytes = (resident() - before) as f64;
            let entries = self.things.len() as f64;
            self.result.extend([nanos / entries, bytes / entries]);
            std::mem::forget(all);
            return;
        }
        let repeats = if std::env::var("PERF_CTL").is_ok() {
            1
        } else {
            5
        };
        let mut nanos = Vec::new();
        if operation == "insert" {
            drop(make(&self.things[..self.n]));
            counters("enable");
            for _ in 0..repeats {
                let start = Instant::now();
                for things in tables() {
                    black_box(make(things));
                }
                nanos.push(start.elapsed().as_secs_f64() * 1e9 / self.things.len() as f64);
            }
            counters("disable");
        } else {
            let hit = operation == "hit";
            let keys = if hit { &self.hits } else { &self.misses };
            let table = make(&self.things[..self.n]);
            let rounds = 5_000_000usize.div_ceil(keys.len());
            let mut found = 0;
            counters("enable");
            for _ in 0..repeats {
                let start = Instant::now();
                for _ in 0..rounds {
                    for &key in keys {
                        found += usize::from(table.find(key) != 0);
                    }
                }
                nanos.push(start.elapsed().as_secs_f64() * 1e9 / (rounds * keys.len()) as f64);
            }
            counters("disable");
            assert_eq!(found, usize::from(hit) * keys.len() * rounds * repeats);
        }
        nanos.sort_by(f64::total_cmp);
        self.result.push(nanos[nanos.len() / 2]);
    }
}

fn one_thread(entries: &[u32]) {
    for &n in entries {
        let heap = Bump::new();
        let mut bench = Bench::new(&heap, n);
        println!(
            "{n} entries: ns for each call\n{:24}{:>8}{:>8}{:>8}",
            "", "insert", "hit", "miss"
        );
        for name in NAMES {
            for operation in ["insert", "hit", "miss"] {
                run(name, &mut bench, operation);
            }
            let row = std::mem::take(&mut bench.result);
            println!("{name:24}{:8.2}{:8.2}{:8.2}", row[0], row[1], row[2]);
        }
    }
}

/// Each table in a new process, which gets all memory from the system. The
/// fastest of 5.
fn new_process(entries: &[u32]) {
    let program = std::env::current_exe().unwrap();
    for &n in entries {
        println!("{n} entries: ns for an insert, bytes for an entry");
        for name in NAMES {
            let one = |_| -> (f64, f64) {
                let mut child = std::process::Command::new(&program);
                let output = child.args(["perf", name, "new", &n.to_string()]).output();
                let text = String::from_utf8(output.unwrap().stdout).unwrap();
                let (nanos, bytes) = text.trim().split_once(' ').unwrap();
                (nanos.parse().unwrap(), bytes.parse().unwrap())
            };
            let (nanos, bytes) = (0..5).map(one).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            println!("{name:24}{nanos:8.2}{bytes:8.1}");
        }
    }
}

/// Each thread finds entries that are there, and each 20th call inserts a new
/// one, which another thread inserts too. Returns the nanoseconds of one
/// call and those of the slowest insert.
fn mixed<T: Sync>(
    n: u32,
    table: &T,
    find: impl Fn(&T, Key) -> u32 + Sync,
    insert: impl Fn(&T, Key, Thing) -> u32 + Sync,
) -> (f64, f64) {
    const CALLS: usize = 4_000_000;
    const NEW: usize = CALLS / 20 * THREADS / 2;
    let heap = Bump::new();
    let [old, new] = keys(n.max(NEW as u32), &mut Random::new());
    let old = &old[..n as usize];
    for &key in old {
        insert(table, key, make(&heap, key));
    }
    let start = Barrier::new(THREADS);
    let times: Vec<(f64, f64)> = std::thread::scope(|scope| {
        let (start, find, insert, new) = (&start, &find, &insert, &new);
        let running: Vec<_> = (0..THREADS)
            .map(|t| {
                scope.spawn(move || {
                    let heap = Bump::new();
                    let mut random = Random(t as u64 * 1000 + 77);
                    let mut slowest = 0.0f64;
                    start.wait();
                    let begin = Instant::now();
                    for call in 0..CALLS {
                        if call % 20 == 0 {
                            let key = new[call / 20 * (THREADS / 2) + t / 2];
                            let at = Instant::now();
                            black_box(insert(table, key, make(&heap, key)));
                            slowest = slowest.max(at.elapsed().as_secs_f64() * 1e9);
                        } else {
                            let key = old[random.below(n) as usize];
                            assert!(find(table, key) != 0);
                        }
                    }
                    let time = begin.elapsed().as_secs_f64() * 1e9 / CALLS as f64;
                    heap.leak();
                    (time, slowest)
                })
            })
            .collect();
        running.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let mean = times.iter().map(|&(time, _)| time).sum::<f64>() / THREADS as f64;
    (
        mean,
        times
            .iter()
            .map(|&(_, slowest)| slowest)
            .fold(0.0, f64::max),
    )
}

fn threads(entries: &[u32]) {
    for &n in entries {
        println!("{n} entries, {THREADS} threads: ns for each call, slowest insert in us");
        let show = |name: &str, (nanos, slowest): (f64, f64)| {
            println!("{name:24}{nanos:8.2}{:10.1}", slowest / 1000.0);
        };
        show(
            "HandleSet",
            mixed(n, &HandleSet::shared(), set_find, set_insert),
        );
        // It does not read the object, as `HMap`.
        let time = mixed(
            n,
            &HandleSet::<Thing>::shared(),
            |t, k| t.find(k.handle, |_| true).bits(),
            |t, k, thing| t.insert(k.handle, |_| true, thing).bits(),
        );
        show("HandleSet, key only", time);
        let time = mixed(
            n,
            &PairMap::<u32>::shared(),
            |t, k| t.get(pair(k.parts().0, k.parts().1)).unwrap_or(0),
            |t, k, thing| t.insert(pair(k.parts().0, k.parts().1), thing.bits()),
        );
        show("PairMap", time);
        let time = mixed(
            n,
            &RecordTable::<Thing>::shared(),
            |t, k| t.get(k.number).bits(),
            |t, k, thing| t.publish(k.number, thing).bits(),
        );
        show("RecordTable", time);
        // The usual way: 64 parts of the present map, each with a lock.
        let locks: Vec<std::sync::RwLock<HMap<u32, Thing>>> =
            (0..64).map(|_| std::sync::RwLock::default()).collect();
        let time = mixed(
            n,
            &locks,
            |t, k| {
                t[k.number as usize % 64]
                    .read()
                    .unwrap()
                    .at(k.handle)
                    .bits()
            },
            |t, k, thing| {
                let mut map = t[k.number as usize % 64].write().unwrap();
                if let Some(first) = map.get(k.handle) {
                    return first.bits();
                }
                map.insert(k.handle, thing);
                thing.bits()
            },
        );
        show("64 HMap with RwLock", time);
        // No sharing: each thread has a map of its own.
        let start = Barrier::new(THREADS);
        let time: f64 = std::thread::scope(|scope| {
            let running: Vec<_> = (0..THREADS as u64)
                .map(|t| {
                    let start = &start;
                    scope.spawn(move || {
                        let [old, new] = keys(n.max(200_000), &mut Random::new());
                        let old = &old[..n as usize];
                        let mut map = HMap::<u32, u32>::new();
                        for key in old {
                            map.insert(key.handle, key.number);
                        }
                        let mut random = Random(t * 1000 + 77);
                        start.wait();
                        let begin = Instant::now();
                        for call in 0..4_000_000 {
                            if call % 20 == 0 {
                                map.insert(new[call / 20].handle, 1);
                            } else {
                                assert!(map.at(old[random.below(n) as usize].handle) != 0);
                            }
                        }
                        begin.elapsed().as_secs_f64() * 1e9 / 4e6
                    })
                })
                .collect();
            running.into_iter().map(|t| t.join().unwrap()).sum()
        });
        show("an HMap for each thread", (time / THREADS as f64, 0.0));
    }
}

/// The time to write 40,000 facts in each way, for one fact.
fn facts() {
    const HOLDERS: usize = 10_000;
    let heap = Bump::new();
    let time = |name: &str, write: &mut dyn FnMut(&[Fact<u32>])| {
        let mut nanos: Vec<f64> = (0..50)
            .map(|_| {
                let facts: Vec<Fact<u32>> = (0..HOLDERS)
                    .map(|_| Holder::alloc(&heap))
                    .flat_map(|h| [h.a_fact(), h.b_fact(), h.c_fact(), h.d_fact()])
                    .collect();
                let start = Instant::now();
                write(&facts);
                let time = start.elapsed().as_secs_f64() * 1e9 / facts.len() as f64;
                assert!(facts.iter().all(|fact| fact.published() == 7));
                time
            })
            .collect();
        nanos.sort_by(f64::total_cmp);
        println!("{name:24}{:8.2}", nanos[nanos.len() / 2]);
    };
    println!("ns for each fact");
    time("set", &mut |facts| {
        facts.iter().for_each(|fact| fact.init(7))
    });
    time("publish", &mut |facts| {
        for fact in facts {
            black_box(fact.publish(7));
        }
    });
    for size in [1, 4, 16, 64, 1000] {
        let mut group = Vec::new();
        time(&format!("commit of {size}"), &mut |facts| {
            for facts in facts.chunks(size) {
                group.clear();
                group.extend(facts.iter().rev().map(|fact| fact.with(7)));
                assert!(commit(&mut group, || {}));
            }
        });
    }
}

/// The resident memory of the process.
fn resident() -> usize {
    let status = std::fs::read_to_string("/proc/self/statm").unwrap();
    let pages: usize = status.split(' ').nth(1).unwrap().parse().unwrap();
    pages * 4096
}

/// Keeps the functions of `uses` in the program.
fn keep_uses() {
    let heap = Bump::new();
    let n = black_box(1);
    let key = Key {
        number: n,
        handle: n,
    };
    let thing = make(&heap, key);
    let (set, pairs) = (HandleSet::private(), PairMap::private());
    let table = RecordTable::private();
    let (mut index, mut map, mut old) = (HashIndex::new(), HMap::new(), map::PairMap::new());
    uses::handle_set_insert(&set, n, thing);
    uses::hash_index_add(&mut index, n, thing);
    uses::hmap_insert(&mut map, n, thing);
    uses::pair_map_insert(&pairs, n, n, n);
    uses::old_pair_map_insert(&mut old, n, n, n);
    uses::record_table_publish(&table, n, thing);
    black_box((
        uses::handle_set_find(&set, n),
        uses::handle_set_key_find(&set, n),
        uses::hash_index_find(&index, n),
        uses::hmap_get(&map, n),
        uses::pair_map_get(&pairs, n, n),
        uses::old_pair_map_get(&old, n, n),
        uses::record_table_get(&table, n),
    ));
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let numbers = |from: usize| -> Vec<u32> {
        let given: Vec<u32> = arguments[from..]
            .iter()
            .map(|n| n.parse().unwrap())
            .collect();
        if given.is_empty() {
            vec![100, 1000, 10_000, 1_000_000, 5_000_000]
        } else {
            given
        }
    };
    keep_uses();
    match arguments.first().map(String::as_str) {
        Some("one") => one_thread(&numbers(1)),
        Some("new") => new_process(&numbers(1)),
        Some("threads") => threads(&numbers(1)),
        Some("facts") => facts(),
        Some("perf") => {
            let heap = Bump::new();
            let mut bench = Bench::new(&heap, arguments[3].parse().unwrap());
            run(&arguments[1], &mut bench, &arguments[2]);
            if let [nanos, bytes] = bench.result[..] {
                println!("{nanos} {bytes}");
            }
        }
        _ => println!("shared_bench one|new|threads|facts|perf ... (see the source)"),
    }
}
