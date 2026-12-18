//! A model of the checker: threads compute facts that need each other, with
//! `goport_cell::frames` and `fact::commit`. The programs are random. Miri
//! runs small ones. A long run needs a release build:
//! `STRESS_SECONDS=1800 cargo test --release --test frames -- --ignored`
//! With `--features stress` the threads stop at random places.

#![allow(clippy::cast_possible_truncation, clippy::unused_self)]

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
    /// words. The flag is in the first word. The bit `KNOWN` is there when
    /// the fact has a value.
    struct Slot: (32) [
        word, publish_word, word_fact: Thing = 4;
        guard, publish_guard, guard_fact: List<Thing> = 8;
    ] {
        a, set_a: Thing = 12;
        b, set_b: Thing = 16;
    }
}

const WIDE: u32 = 1;
const KNOWN: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Word(Slot),
    Wide(Slot),
    /// A table of the thread itself (`Frames::keep_own`).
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
    /// It changes the state of a statement around it, as an inference in the
    /// context of an outer call. 0 is the innermost one.
    Change(usize),
    /// It runs a statement that asks for one fact.
    Statement(u32),
    /// It reports an error.
    Report,
}

struct Definition {
    steps: Vec<Step>,
    /// Other facts can have the object while its parts are computed, as the
    /// type of a class. Else such a read is an error: a real cycle.
    early: bool,
    /// The object says which fact it is, and nothing about the facts that its
    /// computation has read. So it goes out at once.
    identity: bool,
    /// When another thread is faster, the computation takes that value for its
    /// own result, as the one of a call.
    takes_known: bool,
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

/// The code of the place of fact `i`.
fn code(i: u32) -> u64 {
    u64::from(i) + 1
}

impl World {
    fn new(heap: &Bump, random: &mut Random, facts: usize, cycles: bool) -> Self {
        let definition = |i: usize, random: &mut Random| Definition {
            steps: (0..random.below(5))
                .map(|_| match random.below(15) {
                    14 => Step::Change(random.below(3)),
                    13 if cycles && i.is_multiple_of(4) => Step::Report,
                    12 => Step::Statement(random.below(facts) as u32),
                    0 => Step::Context,
                    // Mostly later facts, so not all is one cycle.
                    1..=3 => Step::Ask(random.below(facts) as u32),
                    _ => Step::Ask((i + random.below(facts - i)) as u32),
                })
                .collect(),
            early: !cycles || random.below(4) != 0,
            identity: false,
            takes_known: random.below(4) == 0,
        };
        let mut definitions: Vec<_> = (0..facts).map(|i| definition(i, random)).collect();
        for definition in &mut definitions {
            let reports = |step: &Step| matches!(step, Step::Report);
            definition.identity = random.below(8) == 0 && !definition.steps.iter().any(reports);
        }
        Self {
            cycles,
            definitions,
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
                if raw::load32_acquire(slot.bits(), 0) & WIDE == 0 {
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
        let definition = &self.definitions[i as usize];
        let steps = definition.steps.iter();
        let asked = steps.filter_map(|step| match step {
            Step::Ask(other) if !definition.identity => Some(*other),
            Step::Report => panic!("a value with an error went out"),
            _ => None,
        });
        assert!(thing.parts().iter().map(|part| part.number()).eq(asked));
        for part in thing.parts() {
            self.check(part, done);
        }
    }
}

impl Slot {
    /// Who sees the bit finds the value: `World::settled`.
    fn is_known(self) -> bool {
        raw::load32_acquire(self.bits(), 0) & KNOWN != 0
    }
    fn mark(self, bit: u32) {
        raw::or32(self.bits(), 0, bit);
    }
}

const MIXED: u32 = u32::MAX;
const LATE: u32 = MIXED - 1;

/// How often a rule was needed.
#[derive(Clone, Copy, Debug, Default)]
struct Count {
    groups: u32,
    lost: u32,
    /// Lost computations, and the errors that they have taken back.
    computations: u32,
    errors: u32,
    mixed: u32,
    statements: u32,
}

/// The state of a statement that the facts inside of it can change.
struct Context {
    time: Time,
    /// The times of the changes.
    changes: Vec<Time>,
    /// A computation has changed it and is lost.
    is_broken: bool,
}

struct Thread<'a> {
    world: &'a World,
    heap: &'a Bump,
    number: u32,
    random: Random,
    frames: Frames<Place>,
    /// The facts that have reported an error, `MIXED` for each statement that
    /// has seen two values of a fact, and `LATE` for each computation that
    /// ended after the one of another thread.
    errors: Vec<u32>,
    /// The values that are computed now and are not `early`: their times, and
    /// whether another one has asked for them.
    open: HashMap<u32, (Time, bool)>,
    /// The values of `Place::Memo` with their `low`.
    memo: HashMap<u32, (Thing, Time)>,
    /// The start of the statement.
    context: Time,
    /// Of the statement and those around it.
    contexts: Vec<Context>,
    /// The start of a statement that has ended well with a broken context, or
    /// `FINAL`. Then something around it must be lost.
    broken: Time,
    /// It runs with `keep`, and so does each statement inside of it.
    keep: bool,
    depth: u32,
    count: Count,
}

impl Thread<'_> {
    fn pause(&mut self) {
        if self.random.below(8) == 0 {
            std::thread::yield_now();
        }
    }

    /// The value that all threads see. When another thread commits it now,
    /// this waits: other facts of that group are visible already.
    fn load(&self, place: Place) -> Thing {
        match place {
            Place::Table(i) => Thing::of(self.frames.get_own(code(i))),
            Place::Word(slot) => {
                let fact = slot.word_fact();
                fact.ready().unwrap_or_else(|| fact.published())
            }
            Place::Wide(_) | Place::Memo(_) => self.world.settled(place),
        }
    }

    fn get(&self, i: u32) -> Thing {
        let place = self.world.slots[i as usize];
        let is_known = match place {
            Place::Word(slot) | Place::Wide(slot) => slot.is_known(),
            Place::Table(_) | Place::Memo(_) => false,
        };
        let value = self.load(place);
        assert!(value.is_some() || !is_known, "a bit came before its fact");
        if value.is_nil() && self.frames.may_have(code(i)) {
            return Thing::of(self.frames.get(code(i)));
        }
        value
    }

    fn publish_one(&mut self, place: Place, value: Thing) -> Thing {
        match place {
            Place::Word(slot) => {
                let winner = slot.publish_word(value);
                slot.mark(KNOWN);
                winner
            }
            Place::Wide(_) | Place::Table(_) => {
                self.commit(&[(place, value)]);
                self.load(place)
            }
            Place::Memo(_) => unreachable!(),
        }
    }

    fn finish(&mut self, i: u32, value: Thing) -> Thing {
        let place = self.world.slots[i as usize];
        let is_alone = self.frames.is_alone(code(i));
        // It has lost, also with an equal value: what it has made can refer to
        // an object that it has dropped for that one.
        if is_alone && self.frames.low() != FINAL {
            let known = self.load(place);
            if known.is_some() {
                return self.lose_running(known);
            }
        }
        if is_alone || self.frames.low() == FINAL {
            self.pause();
            let known = self.publish_one(place, value);
            if known != value {
                return self.lose_running(known);
            }
            if is_alone {
                self.frames.end_alone();
            } else {
                assert!(self.frames.end().is_none());
            }
            return known;
        }
        let known = self.load(place);
        if known.is_some() {
            return self.lose_running(known);
        }
        self.frames.put(code(i), place, value.bits());
        self.end(Some(i)).unwrap_or(value)
    }

    /// The value goes out at once. `errors`: how many there were at `begin`.
    fn finish_final(&mut self, i: u32, value: Thing, errors: usize) -> Thing {
        let known = self.publish_one(self.world.slots[i as usize], value);
        if known != value {
            return self.lose_running(known);
        }
        self.frames.drop_all(code(i));
        if self.frames.low() < self.frames.start() {
            self.lose_memos();
        }
        if let Some(group) = self.frames.end_final()
            && !self.publish(&group.values)
        {
            self.frames.drop_group(&group);
            self.lose_memos();
            // The errors of the values that are gone stay, and can come a
            // second time.
            let mut at = 0..;
            self.errors
                .retain(|&error| at.next() < Some(errors) || error == MIXED);
        }
        value
    }

    /// The running computation is lost: another thread has the value `known`.
    fn lose_running(&mut self, known: Thing) -> Thing {
        self.break_contexts(self.frames.start());
        let errors = self.frames.lose_running();
        self.undo(errors);
        known
    }

    /// The computation that began at `start` is lost.
    fn break_contexts(&mut self, start: Time) {
        for context in &mut self.contexts {
            let was_changed = context.changes.iter().any(|&time| time >= start);
            context.is_broken |= context.time < start && was_changed;
        }
        if self.broken >= start {
            self.broken = FINAL;
        }
    }

    fn undo(&mut self, errors: u32) {
        self.count.computations += 1;
        self.count.errors += self.errors.len() as u32 - errors;
        self.errors.truncate(errors as usize);
        self.lose_memos();
    }

    /// Gives back the value of another thread when the computation is lost.
    fn end(&mut self, head: Option<u32>) -> Option<Thing> {
        let group = self.frames.end()?;
        self.pause();
        if self.publish(&group.values) {
            return None;
        }
        let head = head.map_or(Thing::NIL, |i| self.load(self.world.slots[i as usize]));
        if head.is_some() {
            self.break_contexts(group.start);
            let errors = self.frames.lose_group(&group);
            self.undo(errors);
            return Some(head);
        }
        let known = (group.values.iter()).map(|private| self.load(private.place).is_some());
        let known: Vec<bool> = known.collect();
        self.frames.lose_statement(group, &known);
        self.lose_memos();
        None
    }

    fn begin(&mut self) {
        self.frames.begin(self.errors.len() as u32, 0);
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
        let fill = || {
            for &(place, value) in values {
                match place {
                    Place::Word(slot) => slot.mark(KNOWN),
                    Place::Wide(slot) => {
                        slot.set_a(value);
                        slot.set_b(value);
                        slot.mark(KNOWN);
                    }
                    Place::Table(_) | Place::Memo(_) => {}
                }
            }
        };
        if !commit(&mut writes, fill) {
            return false;
        }
        for &(place, value) in values {
            match place {
                Place::Word(_) | Place::Memo(_) => {}
                Place::Wide(slot) => {
                    self.pause();
                    slot.mark(WIDE);
                }
                Place::Table(i) => self.frames.keep_own(code(i), value.bits()),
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
        let errors = self.errors.len();
        self.begin();
        let thing = Thing::alloc(self.heap);
        thing.set_number(i);
        thing.set_maker(self.number);
        if definition.early {
            let place = world.slots[i as usize];
            (self.frames).put_unfinished(code(i), place, thing.bits(), false);
        } else {
            self.open.insert(i, (self.frames.now(), false));
        }
        let mut parts = Vec::new();
        for &step in &definition.steps {
            self.pause();
            match step {
                Step::Ask(other) => parts.push(self.ask(other)),
                Step::Context => self.frames.depends_on(self.context),
                Step::Change(around) => {
                    let at = self.contexts.len().saturating_sub(1 + around);
                    let now = self.frames.now();
                    let context = &mut self.contexts[at];
                    context.changes.push(now);
                    self.frames.depends_on(context.time);
                    self.frames.changes_older(context.time);
                }
                Step::Statement(other) => {
                    self.statement(&[other]);
                }
                Step::Report => {
                    self.errors.push(i);
                    self.frames.depends_on(0);
                }
            }
        }
        if definition.identity {
            parts.clear();
        }
        thing.set_parts(List::new(self.heap, &parts));
        let mut result = thing;
        if let place @ (Place::Word(_) | Place::Wide(_)) = world.slots[i as usize]
            && let known = self.load(place)
            && known.is_some()
        {
            if self.random.below(2) == 0 {
                // It can have read what the other one has left, as the types
                // of the parameters of a lambda. The errors that come from
                // that are none.
                self.errors.push(LATE);
                self.frames.depends_on(0);
            }
            if definition.takes_known {
                result = known;
            }
        }
        self.depth -= 1;
        if self.open.remove(&i).is_some_and(|(_, asked)| asked) {
            self.frames.depends_on(0);
        }
        if definition.identity && !matches!(world.slots[i as usize], Place::Memo(_)) {
            return self.finish_final(i, thing, errors);
        }
        if matches!(world.slots[i as usize], Place::Memo(_)) {
            let low = self.frames.low();
            self.end(None);
            self.memo.insert(i, (thing, low));
            return thing;
        }
        self.finish(i, result)
    }

    /// Asks for some facts, as a statement of a program does. Gives back what
    /// it has seen.
    fn statement(&mut self, asks: &[u32]) -> Vec<Thing> {
        let (context, kept) = (self.context, self.keep);
        let mut errors = self.errors.len();
        let older = self.frames.len();
        for round in 0.. {
            self.count.statements += 1;
            // Its values are not final, so only where that can be.
            self.keep = kept || self.world.cycles && round == 3;
            let statement = self.frames.begin_statement(self.keep);
            self.context = self.frames.now();
            self.contexts.push(Context {
                time: self.context,
                changes: Vec::new(),
                is_broken: false,
            });
            let start = self.context;
            let mut seen = Vec::new();
            for &i in asks {
                seen.push(self.ask(i));
                if self.random.below(4) == 0 {
                    // A statement directly in this one, as in the body of a function.
                    let inner = self.random.below(self.world.slots.len());
                    self.statement(&[inner as u32]);
                }
            }
            let good = self.frames.end_quiet_statement(&statement) || {
                let mixed = (self.frames).first_mixed(|place| self.world.settled(place).bits());
                self.count.mixed += u32::from(mixed != usize::MAX);
                match self.frames.end_statement(statement, mixed) {
                    // The statement around a lost one runs again, with this one.
                    Ended::Final | Ended::LostAround => true,
                    Ended::Group(group) => {
                        let won = self.publish(&group.values);
                        if !won {
                            self.frames.lose_group(&group);
                        }
                        won
                    }
                    // Nothing here depends on the order of the statements.
                    Ended::Lost | Ended::AllLost => false,
                }
            };
            // A time means nothing after the statement.
            self.lose_memos();
            let is_broken = self.contexts.pop().unwrap().is_broken;
            if !good {
                self.break_contexts(start);
            }
            if good && !self.keep && is_broken {
                self.broken = self.broken.min(start);
            }
            if good {
                if !self.keep && self.is_mixed(&seen) {
                    self.errors.push(MIXED);
                }
                self.context = context;
                self.keep = kept;
                // Who takes a fact around the statement does not run it.
                self.frames.depends_on(self.frames.waits_since(older));
                return seen;
            }
            // The statements inside run again, too.
            self.errors.truncate(errors);
            if self.frames.is_idle() && self.frames.is_empty() {
                // The values of the statements before this one are gone, too.
                // Their errors stay, and can come a second time.
                self.errors.clear();
                errors = 0;
            }
        }
        unreachable!()
    }

    /// True when there are two objects for one fact in what a statement has
    /// seen. Its errors are then wrong.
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
        let asks: Vec<_> = (0..=self.random.below(4))
            .map(|_| self.random.below(facts) as u32)
            .collect();
        for thing in self.statement(&asks) {
            // Without cycles each value is final now.
            if !self.world.cycles {
                self.world.check(thing, &mut HashSet::new());
            }
        }
        assert!(
            !self.errors.contains(&MIXED),
            "a statement has seen two values of a fact"
        );
        assert!(!self.errors.contains(&LATE), "a wrong error stays");
        assert!(self.broken == FINAL, "a change of a lost computation stays");
        self.check_errors();
    }

    /// Each value with an error is still there, and each error belongs to one.
    fn check_errors(&mut self) {
        let world = self.world;
        let facts = (0..).zip(world.definitions.iter().zip(&world.slots));
        let reports = facts.filter(|(_, (definition, place))| {
            let report = |step: &Step| matches!(step, Step::Report);
            definition.steps.iter().any(report) && !matches!(place, Place::Memo(_))
        });
        for (i, (definition, _)) in reports {
            let report = |step: &&Step| matches!(step, Step::Report);
            let has_value = self.frames.has(code(i));
            let expected = usize::from(has_value) * definition.steps.iter().filter(report).count();
            let found = self.errors.iter().filter(|&&error| error == i).count();
            assert_eq!(found, expected, "the errors of fact {i}");
        }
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
            errors: Vec::new(),
            open: HashMap::new(),
            memo: HashMap::new(),
            context: 0,
            contexts: Vec::new(),
            broken: FINAL,
            keep: false,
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
        computations: all.computations + count.computations,
        errors: all.errors + count.errors,
        mixed: all.mixed + count.mixed,
        statements: all.statements + count.statements,
    })
}

fn rounds(n: u64, threads: u32, facts: usize) {
    #[cfg(feature = "stress")]
    goport_cell::stress::set_pauses(n, 0);
    let (mut lost, mut mixed, mut computations, mut errors) = (0, 0, 0, 0);
    for seed in 0..n {
        let size = 1 + Random(seed).below(facts);
        let count = round(threads, size, seed % 2 == 1, seed);
        lost += count.lost;
        mixed += count.mixed;
        computations += count.computations;
        errors += count.errors;
    }
    assert!(cfg!(miri) || lost > 0, "no group was lost");
    assert!(cfg!(miri) || computations > 0, "no computation was lost");
    assert!(cfg!(miri) || mixed > 0, "no statement has seen a mix");
    assert!(cfg!(miri) || errors > 0, "no error was taken back");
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
            frames.begin_place(1, 0, 0);
            frames.begin(0, 0);
            frames.put_unfinished(2, 1, make(1), false);
            if slots[0].word_fact().ready().is_none_or(Thing::is_nil) {
                frames.begin_place(1, 0, 0);
                assert_ne!(frames.get(2), 0);
                let inner = make(100);
                frames.put(1, 0, inner);
                assert!(frames.end().is_none());
                assert_eq!(frames.get(1), inner);
                frames.put(2, 1, make(1));
                assert!(frames.end().is_none(), "a part of fact 0 went out");
            } else {
                // Another thread has fact 0, so the mark was not read.
                frames.forget(2, 1);
                assert!(frames.end().is_none());
            }
            if frames.low() == FINAL {
                slots[0].publish_word(Thing::of(make(0)));
                assert!(frames.end().is_none());
                return heap;
            }
            frames.put(1, 0, make(0));
            let group = frames.end().expect("fact 0 is final").values;
            let mut writes: Vec<Write> = (group.iter())
                .map(|it| slots[it.place].word_fact().with(Thing::of(it.value)))
                .collect();
            commit(&mut writes, || {});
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

/// A statement in a computation makes a value that waits for an older one. The
/// computation has not read it, but it can ask what is left.
#[test]
fn a_statement_leaves_a_value_that_waits() {
    let mut frames = Frames::<usize>::new(true);
    frames.begin(0, 0);
    let oldest = frames.now();
    frames.begin(0, 0);
    let older = frames.len();
    let statement = frames.begin_statement(false);
    // Nobody waits for a mark, and a value that is never final waits for nothing.
    frames.put_unfinished(1, 1, 1, false);
    frames.put_for_job(2, 2, 1);
    assert_eq!(frames.waits_since(older), FINAL);
    frames.begin(0, 0);
    frames.depends_on(oldest);
    frames.put(3, 3, 1);
    assert!(frames.end().is_none());
    let ended = frames.end_statement(statement, usize::MAX);
    assert!(matches!(ended, Ended::Final));
    assert_eq!((frames.low(), frames.waits_since(older)), (FINAL, oldest));
    frames.depends_on(oldest);
    assert!(frames.end().is_none());
    let group = frames.end().expect("the oldest computation has ended");
    assert!(group.values.iter().map(|it| it.place).eq([3]));
}

/// A long run: see the start of the file. `STRESS_SEED`: the first program.
#[test]
#[ignore = "it takes as long as you say"]
fn stress() {
    let seconds = std::env::var("STRESS_SECONDS").map_or(10, |s| s.parse().unwrap());
    #[cfg(feature = "stress")]
    goport_cell::stress::set_pauses(1, 0);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    let mut all = Count::default();
    let first = std::env::var("STRESS_SEED").map_or(1_000, |s| s.parse().unwrap());
    let mut seed = first;
    while std::time::Instant::now() < end {
        seed += 1;
        let mut random = Random(seed);
        let threads = 2 + random.below(15) as u32;
        let count = round(threads, 1 + random.below(200), seed % 2 == 1, seed);
        all.groups += count.groups;
        all.lost += count.lost;
        all.computations += count.computations;
        all.errors += count.errors;
        all.mixed += count.mixed;
        all.statements += count.statements;
    }
    println!("{} programs, {all:?}", seed - first);
}
