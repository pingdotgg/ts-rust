//! Random pauses at the places where threads can meet. They make rare orders
//! of events frequent, so a wrong rule shows in few runs. Only a build with
//! the feature `stress` has them, and only after `set_pauses`.

/// A place where a pause can be.
#[derive(Clone, Copy, Debug)]
pub enum Place {
    /// A computation has begun.
    Begin,
    /// A thread has a group of values, and commits it next.
    Commit,
    /// It has taken all facts of the group, and none has its value yet.
    Taken,
    /// One fact of the group has its value, and others have none.
    Values,
    /// A thread has a value for one fact, and publishes it next.
    Publish,
    /// A new object is in a table, and its maker goes on.
    Insert,
    /// The job of a file starts.
    Job,
}

/// Pauses in all threads from now on. A seed of 0: none. `level` 0 is for a
/// large program. Each level more makes a pause two times as likely, so 6 to
/// 10 is for a program of some lines.
#[cfg(feature = "stress")]
pub fn set_pauses(seed: u64, level: u32) {
    pauses::LEVEL.store(level.min(11), std::sync::atomic::Ordering::Relaxed);
    pauses::SEED.store(seed, std::sync::atomic::Ordering::Relaxed);
}

/// One of `count` statements is lost once from now on, in all threads. 0: none.
#[cfg(feature = "stress")]
pub fn set_losses(count: u64) {
    pauses::LOSSES.store(count, std::sync::atomic::Ordering::Relaxed);
}

/// True when the statement that ends now shall be lost, without a reason. It
/// runs again and must find the same.
#[cfg(feature = "stress")]
#[must_use]
pub fn loses_statement() -> bool {
    pauses::loses_statement()
}

/// Stops this thread for a moment, or not.
#[cfg(feature = "stress")]
#[inline(never)]
pub fn pause_at(place: Place) {
    pauses::pause_at(place);
}

#[cfg(not(feature = "stress"))]
#[inline(always)]
pub fn pause_at(_: Place) {}

#[cfg(feature = "stress")]
mod pauses {
    use super::Place;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
    use std::time::{Duration, Instant};

    pub static SEED: AtomicU64 = AtomicU64::new(0);
    pub static LEVEL: AtomicU32 = AtomicU32::new(0);
    pub static LOSSES: AtomicU64 = AtomicU64::new(0);
    static THREADS: AtomicU64 = AtomicU64::new(0);

    /// So many pauses has a thread at most. So a high level does not take
    /// minutes in a program that computes much.
    const MOST: u32 = 5_000;

    thread_local! {
        static RANDOM: Cell<u64> = const { Cell::new(0) };
        static PAUSES: Cell<u32> = const { Cell::new(0) };
    }

    /// splitmix64
    fn next(state: &Cell<u64>) -> u64 {
        state.set(state.get().wrapping_add(0x9E37_79B9_7F4A_7C15));
        let mut z = state.get();
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// The next random number of this thread.
    fn number() -> u64 {
        RANDOM.with(|random| {
            if random.get() == 0 {
                let thread = THREADS.fetch_add(1, Relaxed) + 1;
                random.set(SEED.load(Relaxed) ^ thread.wrapping_mul(0xD134_2543_DE82_EF95));
            }
            next(random)
        })
    }

    pub fn loses_statement() -> bool {
        let count = LOSSES.load(Relaxed);
        count != 0 && number().is_multiple_of(count)
    }

    pub fn pause_at(place: Place) {
        if SEED.load(Relaxed) == 0 {
            return;
        }
        let level = LEVEL.load(Relaxed);
        // Computations and objects are many, groups and jobs are few.
        let chance = match place {
            Place::Begin | Place::Insert | Place::Publish => 2048 >> level,
            Place::Commit | Place::Taken | Place::Values | Place::Job => 16 >> level.min(3),
        };
        let number = number();
        if !number.is_multiple_of(chance) || PAUSES.get() == MOST {
            return;
        }
        PAUSES.set(PAUSES.get() + 1);
        // Mostly short. A long one lets others end whole computations.
        match (number >> 32) % 16 {
            0 => std::thread::sleep(Duration::from_micros(200 << (level / 3))),
            1..=4 => std::thread::yield_now(),
            turns => {
                let end = Instant::now() + Duration::from_micros(turns * 2);
                while Instant::now() < end {
                    std::hint::spin_loop();
                }
            }
        }
    }
}
