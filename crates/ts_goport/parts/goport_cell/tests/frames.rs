//! A model of the checker: threads compute facts that need each other, with
//! `goport_cell::frames` and `fact::commit`. The programs are random. Miri
//! runs small ones. A long run needs a release build:
//! `STRESS_SECONDS=1800 cargo test --release --test frames -- --ignored`

use goport_cell::fact::{Write, commit, wait_for};
use goport_cell::frames::{Ended, FINAL, Frames, Private, Time};
use goport_cell::heap::{Bump, raw};
use goport_cell::list::List;
use std::collections::{HashMap, HashSet};
use std::sync::Barrier;

goport_cell::heap_struct! {
    /// The value of a fact. It is made from the values of other facts.
    struct Thing: (16) {
        /// The number of the fact.
        number, set_number: u32 = 0;
        parts, set_parts: List<Thing> = 4;
        maker, set_maker: u32 = 8;
    }
    /// The place of a fact: one word, or three words with a flag. `guard`
    /// says which thread writes the others. It is the empty list for half of
    /// the facts, so two threads often have the same guard for different
    /// words. The flag is in the first word.
    struct Slot: (32) [
        word, publish_word, word_fact: Thing = 4;
        guard, publish_guard, guard_fact: List<Thing> = 8;
    ] {
        a, set_a: Thing = 12;
        b, set_b: Thing = 16;
    }
}

const WIDE: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Word(Slot),
    Wide(Slot),
    /// A table of the thread itself.
    Table(u32),
    /// Only a memo of the thread has the value. The place just says "this is
    /// being computed", and it stays nil for the others.
    Memo(Slot),
}

/// What the computation of a fact does.
#[derive(Clone, Copy)]
enum Step {
    Ask(u32),
    /// It reads unfinished state of a computation around it.
    Context,
    /// It runs a statement that asks for one fact.
    Statement(u32),
}

struct Definition {
    steps: Vec<Step>,
    /// Other facts can have the object while its parts are computed, as the
    /// type of a class. Else such a read is an error: a real cycle.
    early: bool,
}

struct World {
    /// Some facts have no final value, because of a cycle or a limit.
    cycles: bool,
    definitions: Vec<Definition>,
    slots: Vec<Place>,
}

struct Random(u64);

impl Random {
    /// splitmix64
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        usize::try_from((z ^ (z >> 31)) % n as u64).unwrap()
    }
}

impl World {
    fn new(heap: &Bump, random: &mut Random, facts: usize, cycles: bool) -> Self {
        let definition = |i: usize, random: &mut Random| Definition {
            steps: (0..random.below(5))
                .map(|_| match random.below(13) {
                    12 => Step::Statement(random.below(facts) as u32),
                    0 => Step::Context,
                    // Mostly later facts, so not all is one cycle.
                    1..=3 => Step::Ask(random.below(facts) as u32),
                    _ => Step::Ask((i + random.below(facts - i)) as u32),
                })
                .collect(),
            early: !cycles || random.below(4) != 0,
        };
        Self {
            cycles,
            definitions: (0..facts).map(|i| definition(i, random)).collect(),
            slots: (0..facts)
                .map(|i| match random.below(10) {
                    0 => Place::Table(i as u32),
                    1 => Place::Memo(Slot::alloc(heap)),
                    2..=5 => Place::Word(Slot::alloc(heap)),
                    _ => Place::Wide(Slot::alloc(heap)),
                })
                .collect(),
        }
    }

    /// The value that all threads see.
    fn load(&self, place: Place) -> Thing {
        match place {
            Place::Word(slot) => slot.word(),
            Place::Wide(slot) => {
                if !slot.is_wide() {
                    return Thing::NIL;
                }
                let guard = slot.guard();
                assert_eq!(slot.a(), slot.b(), "words of two threads");
                assert!(guard.is_empty() || guard[0] == slot.a());
                slot.a()
            }
            Place::Table(_) | Place::Memo(_) => Thing::NIL,
        }
    }

    /// As `load`, but it waits for the end of a commit.
    fn settled(&self, place: Place) -> Thing {
        match place {
            Place::Wide(slot) if slot.guard().is_some() => self.wait(place),
            _ => self.load(place),
        }
    }

    /// As `load`, for a fact that a thread has won. That thread can be before
    /// its last step, the flag.
    fn wait(&self, place: Place) -> Thing {
        let load = || Some(self.load(place)).filter(|thing| thing.is_some());
        let mut turns = 0..1_000_000;
        wait_for(|| load().or_else(|| turns.next().is_none().then_some(Thing::NIL)))
    }

    /// The value is right and final, and so is all that it refers to.
    fn check(&self, thing: Thing, done: &mut HashSet<Thing>) {
        if !done.insert(thing) {
            return;
        }
        assert!(thing.is_some());
        let i = thing.number();
        let place = self.slots[i as usize];
        // A thread has its own values for these.
        if !matches!(place, Place::Table(_) | Place::Memo(_)) {
            assert_eq!(thing, self.wait(place), "a value of a lost group");
        }
        let steps = self.definitions[i as usize].steps.iter();
        let asked = steps.filter_map(|step| match step {
            Step::Ask(other) => Some(*other),
            Step::Context | Step::Statement(_) => None,
        });
        assert!(thing.parts().iter().map(|part| part.number()).eq(asked));
        for part in thing.parts() {
            self.check(part, done);
        }
    }
}

impl Slot {
    fn is_wide(self) -> bool {
        raw::load32_acquire(self.bits(), 0) & WIDE != 0
    }
    fn mark_wide(self) {
        raw::or32(self.bits(), 0, WIDE);
    }
}

/// How often a rule was needed.
#[derive(Clone, Copy, Debug, Default)]
struct Count {
    groups: u32,
    lost: u32,
    mixed: u32,
    statements: u32,
}

struct Thread<'a> {
    world: &'a World,
    heap: &'a Bump,
    number: u32,
    random: Random,
    frames: Frames<Place>,
    table: HashMap<u32, Thing>,
    /// The values that are computed now and are not `early`: their times, and
    /// whether another one has asked for them.
    open: HashMap<u32, (Time, bool)>,
    /// The values of `Place::Memo` with their `low`.
    memo: HashMap<u32, (Thing, Time)>,
    /// The start of the statement.
    context: Time,
    /// It runs with `keep`, and so does each statement inside of it.
    keep: bool,
    /// The values whose computation has found an error in the statement.
    reports: Vec<Thing>,
    /// The number of statements that have seen two values of a fact, in the
    /// outermost one.
    mixed: u32,
    depth: u32,
    count: Count,
}

impl Thread<'_> {
    fn pause(&mut self) {
        if self.random.below(8) == 0 {
            std::thread::yield_now();
        }
    }

    fn load(&self, place: Place) -> Thing {
        match place {
            Place::Table(i) => self.table.get(&i).copied().unwrap_or(Thing::NIL),
            // No wait: a fact that another thread commits now is nil here.
            Place::Word(slot) => slot.word_fact().ready().unwrap_or(Thing::NIL),
            Place::Wide(_) | Place::Memo(_) => self.world.load(place),
        }
    }

    fn get(&self, i: u32) -> Thing {
        let value = self.load(self.world.slots[i as usize]);
        if value.is_nil() && self.frames.may_have(u64::from(i)) {
            return Thing::of(self.frames.get(u64::from(i)));
        }
        value
    }

    fn set(&mut self, i: u32, value: Thing) -> Thing {
        let place = self.world.slots[i as usize];
        if self.frames.low() != FINAL {
            let known = self.load(place);
            if known.is_some() && !self.frames.has(u64::from(i)) {
                self.frames.drop_result();
                return known;
            }
            self.frames.put(u64::from(i), place, value.bits());
            return value;
        }
        self.publish_one(place, value)
    }

    fn publish_one(&mut self, place: Place, value: Thing) -> Thing {
        match place {
            Place::Word(slot) => slot.publish_word(value),
            Place::Wide(_) | Place::Table(_) => {
                self.commit(&[(place, value)]);
                wait_for(|| Some(self.load(place)).filter(|thing| thing.is_some()))
            }
            Place::Memo(_) => unreachable!(),
        }
    }

    fn finish(&mut self, i: u32, value: Thing) -> Thing {
        if self.frames.end_alone(u64::from(i)) {
            self.pause();
            let known = self.publish_one(self.world.slots[i as usize], value);
            if known != value {
                self.lose_memos();
            }
            return known;
        }
        let value = self.set(i, value);
        if !self.end(Some(i)) {
            return value;
        }
        let value = self.get(i);
        assert!(value.is_some());
        value
    }

    fn end(&mut self, head: Option<u32>) -> bool {
        let Some(group) = self.frames.end() else {
            return false;
        };
        self.pause();
        if !self.publish(&group.values) {
            let known = |place: Place| self.load(place).is_some();
            if !head.is_some_and(|i| known(self.world.slots[i as usize])) {
                let known = (group.values.iter()).map(|private| known(private.place));
                let known: Vec<bool> = known.collect();
                self.frames.lose(group, &known);
            } else {
                self.frames.drop_lost(group);
            }
            self.lose_memos();
        }
        true
    }

    fn lose_memos(&mut self) {
        self.memo.retain(|_, &mut (_, low)| low == FINAL);
    }

    fn publish(&mut self, values: &[Private<Place>]) -> bool {
        let values: Vec<_> = (values.iter())
            .map(|private| (private.place, Thing::of(private.value)))
            .collect();
        self.count.groups += 1;
        let won = self.commit(&values);
        self.count.lost += u32::from(!won);
        won
    }

    fn commit(&mut self, values: &[(Place, Thing)]) -> bool {
        let mut writes: Vec<Write> = Vec::new();
        for &(place, value) in values {
            match place {
                Place::Word(slot) | Place::Memo(slot) => {
                    writes.push(slot.word_fact().with(value));
                }
                Place::Wide(slot) => {
                    let guard = match value.number() % 2 {
                        0 => List::EMPTY,
                        _ => List::new(self.heap, &[value]),
                    };
                    writes.push(slot.guard_fact().with_first(guard));
                }
                Place::Table(_) => {}
            }
        }
        if !commit(&mut writes) {
            return false;
        }
        for &(place, value) in values {
            match place {
                Place::Word(_) | Place::Memo(_) => {}
                Place::Wide(slot) => {
                    self.pause();
                    slot.set_a(value);
                    slot.set_b(value);
                    slot.mark_wide();
                }
                Place::Table(i) => {
                    self.table.insert(i, value);
                }
            }
        }
        true
    }

    /// The value of fact `i`, or nil in a cycle.
    fn ask(&mut self, i: u32) -> Thing {
        let value = self.get(i);
        if value.is_some() {
            return value;
        }
        if let Some((time, asked)) = self.open.get_mut(&i) {
            *asked = true;
            self.frames.depends_on(*time);
            return Thing::NIL;
        }
        if let Some(&(value, low)) = self.memo.get(&i) {
            self.frames.depends_on(low);
            return value;
        }
        let world = self.world;
        if world.cycles && self.depth == 20 {
            // A limit.
            self.frames.depends_on(0);
            return Thing::NIL;
        }
        let definition = &world.definitions[i as usize];
        self.depth += 1;
        self.frames.begin();
        let thing = Thing::alloc(self.heap);
        thing.set_number(i);
        thing.set_maker(self.number);
        if definition.early {
            let place = world.slots[i as usize];
            self.frames
                .put_unfinished(u64::from(i), place, thing.bits());
        } else {
            self.open.insert(i, (self.frames.now(), false));
        }
        let mut parts = Vec::new();
        for &step in &definition.steps {
            self.pause();
            match step {
                Step::Ask(other) => parts.push(self.ask(other)),
                Step::Context => self.frames.depends_on(self.context),
                Step::Statement(other) => {
                    self.statement(&[other]);
                }
            }
        }
        thing.set_parts(List::new(self.heap, &parts));
        if !self.keep && self.is_mixed(&[thing]) {
            // A computation that has read facts of two threads can find an
            // error that is none. An error is for the statement, so the value
            // is never final.
            self.frames.depends_on(0);
            self.reports.push(thing);
        }
        self.depth -= 1;
        if self.open.remove(&i).is_some_and(|(_, asked)| asked) {
            self.frames.depends_on(0);
        }
        if matches!(world.slots[i as usize], Place::Memo(_)) {
            let low = self.frames.low();
            self.end(None);
            self.memo.insert(i, (thing, low));
            return thing;
        }
        self.finish(i, thing)
    }

    /// Asks for some facts, as a statement of a program does. Gives back what
    /// it has seen.
    fn statement(&mut self, asks: &[u32]) -> Vec<Thing> {
        let (context, kept, before) = (self.context, self.keep, self.mixed);
        let outer_reports = std::mem::take(&mut self.reports);
        for round in 0.. {
            self.count.statements += 1;
            // Its values are not final, so only where that can be.
            self.keep = kept || self.world.cycles && round == 3;
            let statement = self.frames.begin_statement(self.keep);
            self.context = self.frames.now();
            let seen: Vec<_> = asks.iter().map(|&i| self.ask(i)).collect();
            let mixed = (self.frames).first_mixed(|place| self.world.settled(place).bits());
            self.count.mixed += u32::from(mixed != usize::MAX);
            let good = match self.frames.end_statement(statement, mixed) {
                Ended::Final => true,
                Ended::Group(group) => {
                    let won = self.publish(&group.values);
                    if !won {
                        self.frames.drop_lost(group);
                    }
                    won
                }
                Ended::Lost => false,
            };
            // A time means nothing after the statement.
            self.lose_memos();
            if good {
                self.reports.extend(&seen);
                self.mixed += u32::from(!self.keep && self.is_mixed(&self.reports));
                self.reports = outer_reports;
                self.context = context;
                self.keep = kept;
                return seen;
            }
            // The statements inside run again, too.
            self.mixed = before;
            self.reports.clear();
        }
        unreachable!()
    }

    /// True when there are two objects for one fact in what a statement has
    /// seen, also in a computation with an error. Its errors are then wrong.
    fn is_mixed(&self, seen: &[Thing]) -> bool {
        let mut facts = HashMap::new();
        let mut done = HashSet::new();
        let mut open = seen.to_vec();
        while let Some(thing) = open.pop() {
            // Nil: a cycle or a limit.
            if thing.is_nil() || !done.insert(thing) {
                continue;
            }
            let place = self.world.slots[thing.number() as usize];
            if matches!(place, Place::Word(_) | Place::Wide(_))
                && *facts.entry(thing.number()).or_insert(thing) != thing
            {
                return true;
            }
            open.extend(thing.parts().iter());
        }
        false
    }

    /// Runs a statement that is in no other one.
    fn outermost_statement(&mut self) {
        let facts = self.world.slots.len();
        let asks: Vec<_> = (0..1 + self.random.below(4))
            .map(|_| self.random.below(facts) as u32)
            .collect();
        for thing in self.statement(&asks) {
            // Without cycles each value is final now.
            if !self.world.cycles {
                self.world.check(thing, &mut HashSet::new());
            }
        }
        assert_eq!(self.mixed, 0, "a statement has seen two values of a fact");
    }
}

/// Runs a random program on `threads` threads and checks the store after it.
fn round(threads: u32, facts: usize, cycles: bool, seed: u64) -> Count {
    let heap = Bump::new();
    let mut random = Random(seed);
    let world = World::new(&heap, &mut random, facts, cycles);
    let start = Barrier::new(threads as usize);
    let run = |number: u32| {
        let heap = Bump::new();
        let mut thread = Thread {
            world: &world,
            heap: &heap,
            number,
            random: Random(seed << 8 | u64::from(number)),
            frames: Frames::new(true),
            table: HashMap::new(),
            open: HashMap::new(),
            memo: HashMap::new(),
            context: 0,
            keep: false,
            reports: Vec::new(),
            mixed: 0,
            depth: 0,
            count: Count::default(),
        };
        start.wait();
        for _ in 0..facts {
            thread.outermost_statement();
        }
        (thread.count, heap)
    };
    // The heaps live as long as the values in the store.
    let ended: Vec<(Count, Bump)> = std::thread::scope(|scope| {
        let run = &run;
        let threads: Vec<_> = (0..threads)
            .map(|number| scope.spawn(move || run(number)))
            .collect();
        (threads.into_iter())
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    let done = &mut HashSet::new();
    for &place in &world.slots {
        let value = world.load(place);
        if value.is_some() {
            world.check(value, done);
        }
        if let Place::Memo(slot) = place {
            assert!(slot.word().is_nil(), "an unfinished value went out");
        }
    }
    (ended.iter()).fold(Count::default(), |all, (count, _)| Count {
        groups: all.groups + count.groups,
        lost: all.lost + count.lost,
        mixed: all.mixed + count.mixed,
        statements: all.statements + count.statements,
    })
}

fn rounds(n: u64, threads: u32, facts: usize) {
    let (mut lost, mut mixed) = (0, 0);
    for seed in 0..n {
        let size = 1 + Random(seed).below(facts);
        let count = round(threads, size, seed % 2 == 1, seed);
        lost += count.lost;
        mixed += count.mixed;
    }
    assert!(lost > 0, "no group was lost");
    assert!(cfg!(miri) || mixed > 0, "no statement has seen a mix");
}

#[test]
fn threads_agree_on_the_values_of_random_programs() {
    if cfg!(miri) {
        rounds(12, 3, 8);
    } else {
        rounds(400, 8, 60);
    }
}

/// Fact 0 has no mark that says "this is being computed". It asks for fact 1,
/// which asks for fact 0 again. With one thread the outer computation of fact
/// 0 is the last one that writes its value. So no thread may see the inner
/// value, which only the unfinished fact 1 has given.
#[test]
fn a_value_does_not_go_out_inside_of_a_computation_of_the_same_place() {
    const THREADS: usize = 4;
    for _ in 0..if cfg!(miri) { 5 } else { 2_000 } {
        let heap = Bump::new();
        let slots: [Slot; 2] = std::array::from_fn(|_| Slot::alloc(&heap));
        let start = Barrier::new(THREADS);
        let run = || {
            let heap = Bump::new();
            let make = |number| {
                let thing = Thing::alloc(&heap);
                thing.set_number(number);
                thing.bits()
            };
            let mut frames = Frames::<usize>::new(true);
            start.wait();
            frames.begin_place(1);
            frames.begin();
            frames.put_unfinished(2, 1, make(1));
            if slots[0].word_fact().ready().is_none_or(Thing::is_nil) {
                frames.begin_place(1);
                assert_ne!(frames.get(2), 0);
                let inner = make(100);
                frames.put(1, 0, inner);
                assert!(frames.end().is_none());
                assert_eq!(frames.get(1), inner);
                frames.put(2, 1, make(1));
                assert!(frames.end().is_none(), "a part of fact 0 went out");
            } else {
                frames.end();
            }
            frames.put(1, 0, make(0));
            let group = frames.end().map_or(Vec::new(), |group| group.values);
            let mut writes: Vec<Write> = (group.iter())
                .map(|it| slots[it.place].word_fact().with(Thing::of(it.value)))
                .collect();
            commit(&mut writes);
            heap
        };
        // The heaps live as long as the values in the slots.
        let _heaps: Vec<Bump> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..THREADS).map(|_| scope.spawn(run)).collect();
            (threads.into_iter())
                .map(|thread| thread.join().unwrap())
                .collect()
        });
        assert_eq!(slots.map(|slot| slot.word().number()), [0, 1]);
    }
}

/// A long run: see the start of the file.
#[test]
#[ignore = "it takes as long as you say"]
fn stress() {
    let seconds = std::env::var("STRESS_SECONDS").map_or(10, |s| s.parse().unwrap());
    let end = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    let mut all = Count::default();
    let mut seed = 1_000;
    while std::time::Instant::now() < end {
        seed += 1;
        let mut random = Random(seed);
        let threads = 2 + random.below(15) as u32;
        let count = round(threads, 1 + random.below(200), seed % 2 == 1, seed);
        all.groups += count.groups;
        all.lost += count.lost;
        all.mixed += count.mixed;
        all.statements += count.statements;
    }
    println!("{} programs, {all:?}", seed - 1_000);
}
