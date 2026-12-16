//! Tests of the tables and facts that many threads use (`shared`, `record`
//! and `fact`), through their public functions. Miri runs them with small
//! numbers. A long run needs a release build:
//! `STRESS_SECONDS=1800 cargo test --release --test shared -- --ignored`

use goport_cell::cost::MAX_VALUE;
use goport_cell::fact::commit;
use goport_cell::heap::{Bump, raw, units};
use goport_cell::list::List;
use goport_cell::map::hash_words;
use goport_cell::record::RecordTable;
use goport_cell::shared::{HandleSet, PairMap, pair};
use std::collections::HashMap;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::ScopedJoinHandle;

goport_cell::heap_struct! {
    /// An object with a content: its number, and items made from it.
    struct Thing: (16) {
        number, set_number: u32 = 0;
        items, set_items: List<u32> = 4;
        maker, set_maker: u32 = 8;
    }
    /// An object with facts.
    struct Holder: (32) [
        first, publish_first, first_fact: Thing = 4;
        second, publish_second, second_fact: Thing = 8;
        third, publish_third, third_fact: Thing = 16;
    ] {
        id, set_id: u32 = 0;
        plain, set_plain: Thing = 24;
        other, set_other: Thing = 28;
    }
}

/// Miri is slow: small numbers there.
const fn size(normal: u32, miri: u32) -> u32 {
    if cfg!(miri) { miri } else { normal }
}

/// A random number generator (splitmix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u32) -> u32 {
        u32::try_from(self.next() % u64::from(n)).unwrap()
    }

    /// The numbers from 0 to `n`, in a random order.
    fn order(&mut self, n: u32) -> Vec<u32> {
        let mut numbers: Vec<u32> = (0..n).collect();
        for i in (1..n).rev() {
            let other = self.below(i + 1) as usize;
            numbers.swap(i as usize, other);
        }
        numbers
    }
}

fn item(number: u32, i: usize) -> u32 {
    number.wrapping_mul(31) ^ u32::try_from(i).unwrap()
}

fn make(heap: &Bump, number: u32, maker: u32) -> Thing {
    let thing = Thing::alloc(heap);
    thing.set_items(List::build(heap, number as usize % 4, |i| item(number, i)));
    thing.set_maker(maker);
    thing.set_number(number);
    thing
}

/// Reads all of `thing`. The items are read as a slice, without atomics, so
/// Miri finds a missing order of the threads here.
fn check(thing: Thing, number: u32) {
    assert_eq!(thing.number(), number);
    assert_eq!(thing.items().len(), number as usize % 4);
    for (i, &found) in thing.items().iter().enumerate() {
        assert_eq!(found, item(number, i));
    }
}

/// Runs `work` on each thread, with its number and random numbers. All start
/// at the same time. One more thread calls `read` until they end. It takes no
/// lock, so it is ordered with the others only by what it reads.
fn on_threads<R: Send>(
    threads: u32,
    seed: u64,
    work: impl Fn(u32, &mut Random) -> R + Sync,
    read: impl Fn(&mut Random) + Sync,
) -> Vec<R> {
    let start = Barrier::new(threads as usize + 1);
    let end = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let (start, end, work, read) = (&start, &end, &work, &read);
        let random = move |t: u32| Random(seed.wrapping_mul(1000) + u64::from(t));
        scope.spawn(move || {
            let mut random = random(threads);
            start.wait();
            while !end.load(Ordering::Relaxed) {
                read(&mut random);
            }
        });
        let running: Vec<_> = (0..threads)
            .map(|t| {
                scope.spawn(move || {
                    start.wait();
                    work(t, &mut random(t))
                })
            })
            .collect();
        let results = running
            .into_iter()
            .map(ScopedJoinHandle::join)
            .collect::<Vec<_>>();
        end.store(true, Ordering::Relaxed);
        results.into_iter().map(Result::unwrap).collect()
    })
}

/// Hashes from good to useless. The home of the last one is near the end of
/// each array.
const HASHES: [fn(u32) -> u32; 4] = [
    |number| hash_words([number]),
    |number| number * 8,
    |number| hash_words([number / 5]),
    |_| 268,
];

// ── One round of each type with many threads ──────────────────────────

/// All threads put the same contents into a set. There is one winner for
/// each content, each thread finds it from then on, and all of it is
/// visible.
fn set_round(threads: u32, n: u32, seed: u64, hash: fn(u32) -> u32) {
    let set = HandleSet::<Thing>::shared();
    let find = |number| set.find(hash(number), |thing: Thing| thing.number() == number);
    let read = |random: &mut Random| {
        let number = random.below(n);
        let thing = find(number);
        if thing.is_some() {
            check(thing, number);
        }
    };
    let work = |t, random: &mut Random| {
        let heap = Bump::new();
        let mut winners = vec![Thing::NIL; n as usize];
        let order = random.order(n);
        for (done, &number) in order.iter().enumerate() {
            let mut thing = Thing::NIL;
            if random.below(2) == 0 {
                thing = find(number);
            }
            if thing.is_nil() {
                let same = |thing: Thing| thing.number() == number;
                thing = if random.below(2) == 0 {
                    set.insert(hash(number), same, make(&heap, number, t))
                } else {
                    set.find_or_make(hash(number), same, || make(&heap, number, t))
                };
            }
            check(thing, number);
            winners[number as usize] = thing;
            let old = order[random.below(u32::try_from(done).unwrap() + 1) as usize];
            assert_eq!(find(old), winners[old as usize], "an entry got lost");
        }
        // The heap lives as long as the objects.
        (heap, winners)
    };
    let results = on_threads(threads, seed, work, read);
    for number in 0..n {
        let winner = find(number);
        check(winner, number);
        for (_, winners) in &results {
            assert_eq!(winners[number as usize], winner, "two winners");
        }
    }
    assert!(find(n).is_nil());
}

/// The threads write each key with one of the three forms. The values of the
/// first form are objects.
fn map_round(threads: u32, n: u32, seed: u64) {
    let (map, things) = (PairMap::<u32>::shared(), PairMap::<Thing>::shared());
    // Keys as they are in use: two handles, or one handle and small bits.
    let key = |i: u32| pair(i / 7 * 10 + 1, i % 7 * 10);
    let value = |t: u32, i: u32| t << 24 | (i & 0xFF_FFFF);
    let read = |random: &mut Random| {
        let i = random.below(n);
        match things.get(key(i)) {
            Some(thing) => check(thing, i),
            None => assert!(i % 3 != 2 || map.get(key(i)).unwrap_or(i) & 0xFF_FFFF == i),
        }
    };
    let work = |t: u32, random: &mut Random| {
        let heap = Bump::new();
        let mut winners = vec![Thing::NIL; n as usize];
        for i in random.order(n) {
            match i % 3 {
                0 => {
                    let thing = things.get(key(i));
                    let thing = thing.unwrap_or_else(|| things.insert(key(i), make(&heap, i, t)));
                    check(thing, i);
                    assert_eq!(things.get(key(i)), Some(thing));
                    winners[i as usize] = thing;
                }
                1 => {
                    let all = map.or(key(i), 1 << t);
                    assert_eq!(all >> t & 1, 1);
                    let now = map.get(key(i)).unwrap();
                    assert_eq!(now & all, all, "a bit got lost");
                }
                _ => {
                    map.set(key(i), value(t, i));
                    let now = map.get(key(i)).unwrap();
                    assert_eq!(now & 0xFF_FFFF, i & 0xFF_FFFF);
                    assert!(now >> 24 < threads);
                }
            }
        }
        (heap, winners)
    };
    let results = on_threads(threads, seed, work, read);
    for i in 0..n {
        let now = map.get(key(i));
        match i % 3 {
            0 => {
                let thing = things.get(key(i)).unwrap();
                assert!(results.iter().all(|(_, found)| found[i as usize] == thing));
                assert_eq!(now, None);
            }
            1 => assert_eq!(now, Some(u32::MAX >> (32 - threads))),
            _ => assert_eq!(now.unwrap() & 0xFF_FFFF, i & 0xFF_FFFF),
        }
    }
    assert_eq!(map.get(key(n + 7)), None);
    assert_eq!(map.get(0), None);
}

/// The threads publish records at the same indexes, from 0 on. `spread` is
/// the distance of the indexes.
fn table_round(threads: u32, n: u32, seed: u64, spread: u32) {
    let table = RecordTable::<Thing>::shared();
    let index = |number: u32| number * spread;
    let read = |random: &mut Random| {
        let number = random.below(n);
        let thing = table.get(index(number));
        if thing.is_some() {
            check(thing, number);
        }
    };
    let work = |t, random: &mut Random| {
        let heap = Bump::new();
        let mut winners = vec![Thing::NIL; n as usize];
        for number in random.order(n) {
            // The next memory of the table is often what another thread gave
            // back.
            make(&Bump::new(), number, t);
            let mut thing = table.get(index(number));
            if thing.is_nil() {
                thing = table.publish(index(number), make(&heap, number, t));
            }
            check(thing, number);
            winners[number as usize] = thing;
            assert_eq!(table.get(index(number)), thing);
        }
        (heap, winners)
    };
    let results = on_threads(threads, seed, work, read);
    for number in 0..n {
        let winner = table.get(index(number));
        check(winner, number);
        for (_, winners) in &results {
            assert_eq!(winners[number as usize], winner, "two winners");
        }
    }
    assert!(table.get(index(n)).is_nil() && table.get(u32::MAX).is_nil());
}

/// The threads commit groups that share facts. Group `g` has five facts from
/// `g * 2` on, so it shares facts with four others. All of a group is there
/// or nothing, for each reader at each time.
fn group_round(threads: u32, groups: u32, seed: u64) {
    const LEN: u32 = 5;
    let heap = Bump::new();
    let facts = groups * 2 + LEN;
    let holders: Vec<Holder> = (0..facts.div_ceil(3))
        .map(|_| Holder::alloc(&heap))
        .collect();
    let table = RecordTable::<Thing>::shared();
    // Each fourth fact is a table entry, the others are fields.
    let fact = |i: u32| {
        let holder = holders[i as usize / 3];
        match i % 4 {
            3 => table.fact(i),
            _ if i.is_multiple_of(3) => holder.first_fact(),
            _ if i % 3 == 1 => holder.second_fact(),
            _ => holder.third_fact(),
        }
    };
    let get = |i: u32| {
        if i % 4 == 3 {
            table.get(i)
        } else {
            fact(i).published()
        }
    };
    // The number of a value says its group and its fact.
    let number = |group: u32, i: u32| group * 10_000 + i;
    let read_all_of = |first: Thing| {
        let group = first.number() / 10_000;
        for i in group * 2..group * 2 + LEN {
            check(get(i), number(group, i));
        }
    };
    let read = |random: &mut Random| {
        let i = random.below(facts);
        let found = fact(i).ready().unwrap_or_else(|| get(i));
        if found.is_some() {
            read_all_of(found);
        }
    };
    let work = |t, random: &mut Random| {
        let heap = Bump::new();
        let mut done = Vec::new();
        for group in random.order(groups) {
            let mut writes: Vec<_> = (group * 2..group * 2 + LEN)
                .map(|i| fact(i).with(make(&heap, number(group, i), t)))
                .collect();
            // Two writes of one fact: the last one counts.
            let last = writes[2];
            writes.insert(0, fact(group * 2 + 2).with(make(&heap, 9_999, t)));
            writes.push(last);
            if commit(&mut writes, || {}) {
                done.push(group);
            }
            read(random);
        }
        (heap, done)
    };
    let results = on_threads(threads, seed, work, read);
    let mut done: Vec<u32> = results.iter().flat_map(|(_, done)| done.clone()).collect();
    done.sort_unstable();
    assert!(done.is_sorted_by(|a, b| a < b), "one group got in twice");
    let mut set = 0;
    for i in 0..facts {
        let found = get(i);
        if found.is_some() {
            read_all_of(found);
            assert!(done.contains(&(found.number() / 10_000)));
            set += 1;
        }
    }
    assert_eq!(set, done.len() * LEN as usize);
}

// ── Tests ─────────────────────────────────────────────────────────────

#[test]
fn threads_agree_on_one_object_for_each_content() {
    for (i, hash) in HASHES.into_iter().enumerate() {
        set_round(size(8, 3), size(3000, 14), i as u64, hash);
    }
}

#[test]
fn threads_agree_on_the_values_of_pairs() {
    map_round(size(8, 3), size(20_000, 21), 1);
}

#[test]
fn threads_agree_on_the_records_of_indexes() {
    table_round(size(8, 3), size(10_000, 8), 1, 1);
    table_round(size(8, 3), size(400, 40), 2, 64);
    table_round(size(8, 3), size(100, 5), 3, 700);
}

#[test]
fn a_group_of_facts_is_one_step() {
    group_round(size(8, 3), size(300, 5), 1);
}

#[test]
fn threads_agree_on_the_value_of_a_fact() {
    let heap = Bump::new();
    let holder = Holder::alloc(&heap);
    holder.set_id(9);
    let read = |_: &mut Random| {
        if holder.second().is_some() {
            check(holder.second(), 7);
        }
    };
    let work = |t, _: &mut Random| {
        let heap = Bump::new();
        assert_eq!(holder.id(), 9);
        let before = holder.second();
        let first = holder.publish_second(make(&heap, 7, t));
        check(first, 7);
        assert!(before.is_nil() || before == first);
        assert_eq!(holder.second(), first);
        (heap, first)
    };
    let results = on_threads(3, 1, work, read);
    assert!(results.iter().all(|(_, first)| *first == holder.second()));
    assert!(holder.first().is_nil() && holder.third().is_nil());
}

/// Two groups share a fact, and both have the same value for it.
#[test]
fn an_equal_value_does_not_stop_a_group() {
    let heap = Bump::new();
    let holder = Holder::alloc(&heap);
    let both = make(&heap, 1, 0);
    let work = |t, _: &mut Random| {
        let heap = Bump::new();
        let mine = make(&heap, 2 + t, t);
        let own = [holder.first_fact(), holder.third_fact()][t as usize];
        let mut group = [holder.second_fact().with(both), own.with(mine)];
        assert!(commit(&mut group, || {}));
        check(holder.second(), 1);
        heap
    };
    let read = |_: &mut Random| {
        let own = [holder.first(), holder.third()];
        for (thing, number) in own.into_iter().zip(2..) {
            if thing.is_some() {
                check(thing, number);
                check(holder.second(), 1);
            }
        }
    };
    let _heaps = on_threads(2, 1, work, read);
    check(holder.first(), 2);
    check(holder.third(), 3);
}

/// A fact has all numbers that a handle can be.
#[test]
fn a_fact_has_large_numbers() {
    let table = RecordTable::<u32>::shared();
    for (index, value) in [1, 5, 1 << 31, MAX_VALUE].into_iter().enumerate() {
        let index = u32::try_from(index).unwrap();
        let fact = table.fact(index);
        assert_eq!((fact.published(), fact.ready()), (0, None));
        assert_eq!(fact.publish(value), value);
        assert_eq!((fact.published(), fact.ready()), (value, Some(value)));
        assert_eq!(table.get(index), value);
        assert!(commit(&mut [fact.with(value)], || {}));
    }
}

/// A thread that sees a bit of `or32` sees all that was written before it.
#[test]
fn a_bit_announces_an_object() {
    let heap = Bump::new();
    let holder = Holder::alloc(&heap);
    let bits = |t: u32| raw::load32_acquire(holder.bits(), 0) >> t & 1;
    let things = [Holder::set_plain, Holder::set_other];
    let read = |_: &mut Random| {
        for (t, thing) in (0..).zip([Holder::plain, Holder::other]) {
            if bits(t) != 0 {
                check(thing(holder), 5 + t);
            }
        }
    };
    let work = |t, _: &mut Random| {
        let heap = Bump::new();
        things[t as usize](holder, make(&heap, 5 + t, t));
        raw::or32(holder.bits(), 0, 1 << t);
        heap
    };
    let _heaps = on_threads(2, 1, work, read);
    assert_eq!(holder.id(), 3);
}

/// The heap has 32 GiB of addresses. A process that makes and drops tables
/// all the time does not use them up, and a new table finds nothing in the
/// arrays that it got from an old one.
#[test]
fn dropped_tables_give_their_memory_back() {
    let probe = || {
        let heap = Bump::new();
        let at = heap.alloc_bytes(size(64 << 20, 8) as usize);
        (heap, at)
    };
    let (_first, start) = probe();
    let work = |t: u32, random: &mut Random| {
        for round in 0..size(600, 4) {
            let (set, map) = if (t + round).is_multiple_of(4) {
                (HandleSet::<u32>::shared(), PairMap::<u32>::shared())
            } else {
                (HandleSet::private(), PairMap::private())
            };
            // 500 to 4000 entries: small and large arrays.
            let n = size(500, 10) << random.below(4);
            for i in 1..=n {
                assert_eq!(set.find(i, |_| true), 0, "an entry of another table");
                assert_eq!(map.get(u64::from(i)), None, "an entry of another table");
                set.insert(i, |_| true, i * 8 + t);
                map.insert(u64::from(i), i ^ round);
            }
            for i in 1..=n {
                assert_eq!(set.find(i, |_| true), i * 8 + t);
                assert_eq!(map.get(u64::from(i)), Some(i ^ round));
            }
        }
    };
    on_threads(size(4, 2), 1, work, |_| std::thread::yield_now());
    let (_second, end) = probe();
    // The first probe has 64 MiB. The small arrays of all rounds have 330,
    // and the large ones 160.
    if !cfg!(miri) {
        assert!(end.abs_diff(start) < units(128 << 20), "the memory is lost");
    }
}

/// Two threads break the rule of a private table. The answers can be wrong,
/// but each access is still correct for the machine (Miri checks it), and
/// all calls return.
#[test]
fn two_threads_in_a_private_table_do_no_harm() {
    private_table_round(size(30_000, 40), 1);
    // The first array of a table is the shortest moment.
    for seed in 0..size(300, 4) {
        private_table_round(20, seed.into());
    }
}

fn private_table_round(n: u32, seed: u64) {
    let (set, map, table) = (
        HandleSet::<Thing>::private(),
        PairMap::<u32>::private(),
        RecordTable::<Thing>::private(),
    );
    let work = |t, random: &mut Random| {
        let heap = Bump::new();
        for number in random.order(n) {
            let same = |thing: Thing| thing.number() == number;
            let thing = set.insert(hash_words([number]), same, make(&heap, number, t));
            check(thing, number);
            let _ = set.find(hash_words([number]), same);
            map.or(pair(number, 1u32), 1 << t);
            let _ = map.get(pair(number, 1u32));
            check(table.publish(number, thing), number);
        }
        heap
    };
    let read = |random: &mut Random| {
        let number = random.below(100);
        let _ = set.find(hash_words([number]), |thing| thing.number() == number);
        let _ = map.get(pair(number, 1u32));
        let _ = table.get(number);
    };
    on_threads(2, seed, work, read);
    // An empty table reads the nil page. Nothing may write there.
    assert!((0..64).all(|word| raw::load64(0, word * 8) == 0));
}

/// Each type gives the same answers as a std map, in both modes.
#[test]
fn the_tables_match_std_on_one_thread() {
    let n = size(6000, 60);
    let heap = Bump::new();
    for (round, hash) in HASHES.into_iter().enumerate() {
        for set in [HandleSet::<Thing>::private(), HandleSet::shared()] {
            // A useless hash makes a search as long as the set.
            let n = if round == 3 { n / 10 } else { n };
            let mut random = Random(round as u64);
            let mut std = HashMap::new();
            for _ in 0..n * 2 {
                let number = random.below(n);
                let same = |thing: Thing| thing.number() == number;
                let found = set.find(hash(number), same);
                assert_eq!(found, *std.get(&number).unwrap_or(&Thing::NIL));
                if random.below(3) != 0 {
                    let mine = make(&heap, number, 0);
                    let winner = if random.below(2) == 0 {
                        set.insert(hash(number), same, mine)
                    } else {
                        set.find_or_make(hash(number), same, || mine)
                    };
                    assert_eq!(winner, *std.entry(number).or_insert(mine));
                }
            }
        }
    }
    for map in [PairMap::<u32>::private(), PairMap::shared()] {
        let mut random = Random(5);
        let mut std = HashMap::new();
        for _ in 0..n * 4 {
            let key = pair(random.below(n / 50 + 2), random.below(50) + 1);
            let value = random.below(8);
            assert_eq!(map.get(key), std.get(&key).copied());
            match random.below(6) {
                0 => {
                    let first = map.insert(key, value);
                    assert_eq!(first, *std.entry(key).or_insert(value));
                }
                1 => {
                    let all = std.entry(key).or_insert(0);
                    *all |= value;
                    assert_eq!(map.or(key, value), *all);
                }
                2 => {
                    map.set(key, value);
                    std.insert(key, value);
                }
                _ => {}
            }
        }
        assert!(std.iter().all(|(&key, &value)| map.get(key) == Some(value)));
    }
    let table = RecordTable::<u32>::private();
    let shared = RecordTable::<u32>::shared();
    let (mut std, mut first) = (HashMap::new(), HashMap::new());
    let mut random = Random(6);
    for _ in 0..n * 2 {
        let index = random.below(n) * (random.below(3) * 40 + 1);
        let value = random.below(5);
        assert_eq!(table.get(index), std.get(&index).copied().unwrap_or(0));
        table.set(index, value);
        std.insert(index, value);
        let winner = *first.entry(index).or_insert(value + 1);
        assert_eq!(shared.publish(index, value + 1), winner);
        assert_eq!(shared.get(index), winner);
        let other = if value == 0 { 9 } else { value };
        assert_eq!(table.publish(index, 9), other);
        std.insert(index, other);
    }
    let copy = table.copy();
    table.set(1, 77);
    for (&index, &value) in &std {
        assert_eq!(copy.get(index), value);
        assert_eq!(
            copy.get(index + 64),
            std.get(&(index + 64)).copied().unwrap_or(0)
        );
    }
}

/// `same` can use the set that calls it.
#[test]
fn a_set_can_grow_inside_a_compare() {
    let heap = Bump::new();
    for set in [HandleSet::<Thing>::private(), HandleSet::shared()] {
        let add = |number: u32| {
            let same = |thing: Thing| thing.number() == number;
            set.insert(hash_words([number]), same, make(&heap, number, 0))
        };
        // Another content with the same hash, so that the compare runs.
        let first = set.insert(hash_words([1000]), |_| false, make(&heap, 2000, 0));
        let same = |thing: Thing| {
            for number in 0..size(5000, 40) {
                add(number);
            }
            thing.number() == 1000
        };
        let second = set.insert(hash_words([1000]), same, make(&heap, 1000, 0));
        assert_ne!(first, second);
        let same = |thing: Thing| thing.number() == 1000;
        assert_eq!(set.find(hash_words([1000]), same), second);
    }
}

#[test]
fn wrong_arguments_panic() {
    fn panics(f: impl FnOnce() + std::panic::UnwindSafe) {
        assert!(std::panic::catch_unwind(f).is_err());
    }
    panics(|| {
        HandleSet::<u32>::shared().insert(1, |_| true, 0);
    });
    panics(|| {
        PairMap::<u32>::shared().insert(0, 1);
    });
    panics(|| {
        RecordTable::<u32>::shared().publish(1, 0);
    });
    panics(|| {
        RecordTable::<u32>::private().publish(1, u32::MAX);
    });
    panics(|| RecordTable::<u32>::shared().set(1, 1));
    panics(|| {
        let table = RecordTable::<u32>::shared();
        let mut group = [table.fact(1).with(5), table.fact(2).with(0)];
        commit(&mut group, || {});
    });
    panics(|| {
        let _ = Holder::NIL.publish_first(Thing::of(100));
    });
}

/// Rounds of all kinds and sizes until the time is over.
#[test]
#[ignore = "long: STRESS_SECONDS, in a release build"]
fn stress() {
    let seconds = std::env::var("STRESS_SECONDS").map_or(10, |s| s.parse().unwrap());
    let seed = std::env::var("STRESS_SEED").map_or(1, |s| s.parse().unwrap());
    let start = std::time::Instant::now();
    let mut random = Random(seed);
    let mut rounds = 0u64;
    while start.elapsed().as_secs() < seconds {
        let threads = [2, 4, 16, 16][random.below(4) as usize];
        // Mostly small tables, which get larger arrays all the time.
        let n = match random.below(100) {
            0 => 300_000,
            1..10 => 20_000,
            10..40 => 1000,
            _ => 1 + random.below(150),
        };
        let seed = random.next() >> 20;
        match random.below(4) {
            0 => {
                let hash = random.below(4) as usize;
                let n = if hash == 3 { n.min(1000) } else { n };
                set_round(threads, n, seed, HASHES[hash]);
            }
            1 => map_round(threads, n, seed),
            2 => table_round(threads, n, seed, [1, 64, 1000][random.below(3) as usize]),
            _ => group_round(threads, 1 + n.min(900), seed),
        }
        rounds += 1;
    }
    println!("{rounds} rounds");
}
