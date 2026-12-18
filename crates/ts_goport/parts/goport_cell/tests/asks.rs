//! What the running computation has asked for (`Frames::note_asks`), against a
//! simple model. The programs are random. A long run:
//! `ASKS_PROGRAMS=5000000 cargo test --release --test asks`

#![allow(clippy::cast_possible_truncation)]

use goport_cell::frames::{ASKED, FINAL, Frames, Statement, Time};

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

/// Up to 8 questions in the order in which they came, each one once: a number from
/// 1 to 8 in each group of 4 bits, the first one in the lowest.
fn join(first: u32, then: u32) -> u32 {
    let groups = |list: u32| {
        (0..8)
            .map(move |i| list >> (4 * i) & 15)
            .take_while(|&it| it != 0)
    };
    groups(then).fold(first, |all, question| {
        if groups(all).any(|it| it == question) {
            return all;
        }
        all | question << (4 * groups(all).count())
    })
}

enum Kind {
    Fact,
    Light((Time, Time)),
    /// With `asks_noted` at its start.
    Part(Time, u64),
    Statement(Statement),
}

struct Level {
    kind: Kind,
    start: Time,
    asks: u32,
    /// It has read something that is not final.
    is_open: bool,
}

/// Values that a cache got: the time, and what each has asked for.
type Cache = Vec<(Time, u32)>;

fn end(frames: &mut Frames<u32>, levels: &mut Vec<Level>, cache: &mut Cache, is_lost: bool) {
    let Some(level) = levels.pop() else { return };
    match level.kind {
        Kind::Fact if is_lost => {
            frames.lose_running();
            cache.retain(|&(time, _)| time < level.start);
            return;
        }
        Kind::Fact => drop(frames.end()),
        Kind::Light(light) => frames.end_light(light),
        Kind::Part(part, noted) => frames.end_part(part, noted != frames.asks_noted()),
        Kind::Statement(statement) => {
            if !frames.end_quiet_statement(&statement) {
                let _ = frames.end_statement(statement, usize::MAX);
            }
        }
    }
    if let Some(around) = levels.last_mut() {
        around.asks = join(around.asks, level.asks);
    }
}

fn run(random: &mut Random) {
    let mut frames = Frames::new(true);
    let mut levels: Vec<Level> = Vec::new();
    let mut cache = Cache::new();
    for _ in 0..60 {
        if levels.is_empty() {
            let _ = frames.take_all();
            cache.clear();
        }
        let at = random.below(levels.len().max(1));
        match (random.below(12), levels.last_mut()) {
            (0..=2, last) if at < 12 => {
                let kind = match (random.below(7), last.is_some()) {
                    (0, true) => Kind::Light(frames.begin_light()),
                    (1, true) => {
                        let noted = frames.asks_noted();
                        Kind::Part(frames.begin_part(), noted)
                    }
                    (2..=3, _) => Kind::Statement(frames.begin_statement(false)),
                    _ => {
                        frames.begin(0, 0);
                        Kind::Fact
                    }
                };
                levels.push(Level {
                    kind,
                    start: frames.now(),
                    asks: 0,
                    is_open: false,
                });
            }
            (3..=5, Some(level)) => {
                let questions = 0..=random.below(3);
                let asks = questions.fold(0, |all, _| join(all, random.below(5) as u32 + 1));
                let both = join(level.asks, asks);
                assert!(frames.note_asks(asks) || both == level.asks);
                level.asks = both;
            }
            (6, Some(level)) if frames.low_for_cache() == ASKED => {
                cache.push((frames.now(), level.asks));
            }
            (7, Some(level)) if !cache.is_empty() => {
                let (time, asks) = cache[random.below(cache.len())];
                if time >= frames.asks_start() {
                    frames.depends_on(ASKED);
                    assert_eq!(join(level.asks, asks), level.asks, "it does not say those");
                }
            }
            (8, Some(_)) => {
                let around = &levels[at];
                if !matches!(around.kind, Kind::Light(_) | Kind::Part(..)) {
                    frames.depends_on(around.start);
                    levels.last_mut().unwrap().is_open = true;
                }
            }
            (9.., _) => end(&mut frames, &mut levels, &mut cache, random.below(6) == 0),
            _ => {}
        }
        let Some(level) = levels.last() else { continue };
        assert_eq!(frames.has_asks(), level.asks != 0);
        if random.below(3) == 0 {
            assert_eq!(frames.asks(join), level.asks);
        }
        let low = frames.low_for_cache();
        assert!(low != FINAL || level.asks == 0 && !level.is_open);
        assert!(low != ASKED || level.asks != 0);
    }
}

#[test]
fn asks_are_those_of_the_model() {
    let programs = std::env::var("ASKS_PROGRAMS").map_or(20_000, |it| it.parse().unwrap());
    for seed in 0..programs {
        let run = || run(&mut Random(seed));
        assert!(std::panic::catch_unwind(run).is_ok(), "program {seed}");
    }
}
