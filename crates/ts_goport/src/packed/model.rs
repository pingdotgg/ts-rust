//! The coder of the packs in the wasm module. It takes less space than LZMA
//! and as much time.
//!
//! A pack is a list of symbols, which are numbers from 1. A `Model` guesses
//! the next symbol from the ones before it, and the pack says whether a guess
//! is right. An arithmetic coder writes these answers: one that its `Chance`
//! expects takes much less space than a bit.
//!
//! The code that reads a pack also writes it (see `Coder`), so the build
//! script compiles this file too.
// PORT: not in Go.

/// The chance that a bit is 1, of 65536: never 0, and never all of it. The low
/// 4 bits count the bits that it has learned from, up to 15.
#[derive(Clone, Copy)]
pub struct Chance(u16);

impl Chance {
    pub const EVEN: Self = Self(1 << 15);

    /// The part of `range` that stands for a 1.
    pub fn of(self, range: u32) -> u32 {
        (range >> 16) * u32::from(self.0)
    }

    /// Learns from a bit that came. The first bits count most.
    pub fn learn(&mut self, bit: bool) {
        /// 1 / (count + 2.5), of 65536.
        const STEPS: [i32; 16] = [
            26214, 18724, 14563, 11915, 10082, 8738, 7710, 6898, 6241, 5698, 5242, 4854, 4519,
            4228, 3971, 3744,
        ];
        let goal = if bit { 65536 - 400 } else { 400 };
        let count = self.0 & 15;
        let chance = i32::from(self.0);
        let chance = chance + ((goal - chance) * STEPS[usize::from(count)] >> 16);
        self.0 = chance as u16 & !15 | (count + 1).min(15);
    }
}

/// Reads or writes a pack. A writer knows the numbers that come next, a reader
/// finds them, and both run the same code between them.
pub trait Coder {
    /// The next number of list `list`. A reader gives 0.
    fn wanted(&mut self, list: usize) -> usize;

    /// The next number of `size` bits, the high bit first. The bits before a
    /// bit select its chance: `chances` has 2^`size` - 1. The first `zeros` bits
    /// are 0 and not in the pack. A writer writes `number`, a reader ignores it.
    fn number(&mut self, chances: &mut [Chance], size: usize, zeros: usize, number: usize)
    -> usize;

    /// The next bit. A writer writes `bit`, a reader ignores it.
    fn bit(&mut self, chance: &mut Chance, bit: bool) -> bool {
        self.number(std::slice::from_mut(chance), 1, 0, bit.into()) != 0
    }
}

/// An arithmetic decoder.
pub struct Reader<'a> {
    packed: std::slice::Iter<'a, u8>,
    range: u32,
    /// The place of the pack in `range`.
    place: u32,
}

impl<'a> Reader<'a> {
    pub fn new(packed: &'a [u8]) -> Self {
        let mut reader = Self {
            packed: packed.iter(),
            range: u32::MAX,
            place: 0,
        };
        for _ in 0..4 {
            reader.place = reader.place << 8 | reader.next_byte();
        }
        reader
    }

    fn next_byte(&mut self) -> u32 {
        self.packed.next().map_or(0, |&byte| byte.into())
    }
}

impl Coder for Reader<'_> {
    fn wanted(&mut self, _: usize) -> usize {
        0
    }

    fn number(&mut self, chances: &mut [Chance], size: usize, zeros: usize, _: usize) -> usize {
        let (mut range, mut place) = (self.range, self.place);
        let mut number = 1 << zeros;
        while number >> size == 0 {
            let chance = &mut chances[number - 1];
            let part = chance.of(range);
            let bit = place < part;
            if bit {
                range = part;
            } else {
                range -= part;
                place -= part;
            }
            while range < 1 << 24 {
                range <<= 8;
                place = place << 8 | self.next_byte();
            }
            chance.learn(bit);
            number = number << 1 | usize::from(bit);
        }
        (self.range, self.place) = (range, place);
        number - (1 << size)
    }
}

/// The last symbols that came after some other symbols.
#[derive(Clone, Copy)]
struct Guesses {
    /// The better guess first. 0 for none.
    symbols: [u16; 2],
    /// How often the first one was right, up to 3.
    sure: u16,
}

impl Guesses {
    fn learn(&mut self, symbol: u16) {
        let first = self.symbols[0];
        if symbol == first {
            self.sure = (self.sure + 1).min(3);
        } else if self.sure >= 2 {
            self.symbols[1] = symbol;
            self.sure -= 1;
        } else {
            self.symbols = [symbol, first];
            self.sure = 0;
        }
    }
}

/// A list of symbols that guesses the next one.
pub struct Model {
    symbols: Vec<u16>,
    /// The guesses after each last symbol, then the guesses after each symbol
    /// before the last one, then the guesses after both, by their hash.
    guesses: Box<[Guesses]>,
    /// Where three symbols came last, by their hash: the place after them.
    places: Box<[u32]>,
    /// The place of the guess, when a longer part of the list repeats. Or 0.
    repeat: usize,
    /// How many symbols repeated so far, up to 3.
    repeated: usize,
    /// The number of bits of a symbol.
    size: usize,
    /// The chances that the repeated symbol is right, then that a guess is
    /// right, that the symbol is a new one, and of each bit of a symbol that
    /// was not guessed.
    chances: Box<[Chance]>,
}

/// The size of a model of bytes (`packed::unpack_bytes`), and the last symbol
/// of it, which is no byte.
pub const BYTE_SIZE: usize = 9;
pub const NO_BYTE: usize = (1 << BYTE_SIZE) - 1;

/// How many guesses can be wrong before the pack gives the symbol.
const TRIES: usize = 4;

/// Where these chances start in `Model::chances`.
const GUESS: usize = 8;
const NEW: usize = GUESS + 144;
const SYMBOL: usize = NEW + 2;

impl Model {
    /// A model of symbols below 2^`size`.
    pub fn new(size: usize) -> Self {
        let none = Guesses {
            symbols: [0; 2],
            sure: 0,
        };
        Self {
            symbols: vec![0; 2],
            guesses: vec![none; 6 << size].into(),
            places: vec![0; 2 << size].into(),
            repeat: 0,
            repeated: 0,
            size,
            chances: vec![Chance::EVEN; SYMBOL + (2 << size)].into(),
        }
    }

    /// The next symbol. It is at most `new`, which is a symbol that did not come
    /// before. The chances depend on `kind`, 0 or 1. A writer writes `wanted`.
    pub fn next(
        &mut self,
        coder: &mut impl Coder,
        kind: usize,
        new: usize,
        wanted: usize,
    ) -> usize {
        let past = &self.symbols[..];
        let now = past.len();
        let last = usize::from(past[now - 1]);
        let before = usize::from(past[now - 2]);
        let pair = hash(last << 16 | before);
        let contexts = [
            (2 << self.size) + (pair >> (30 - self.size)) as usize,
            last,
            (1 << self.size) + before,
        ];
        let mut wrong = [0; TRIES];
        let mut count = 0;

        if self.repeat != 0 {
            let guess = past[self.repeat];
            let agrees = self.guesses[contexts[0]].symbols[0] == guess;
            let chance = &mut self.chances[self.repeated * 2 + usize::from(agrees)];
            if coder.bit(chance, usize::from(guess) == wanted) {
                self.repeat += 1;
                self.repeated = (self.repeated + 1).min(3);
                self.symbols.push(guess);
                return guess.into();
            }
            self.repeat = 0;
            wrong[0] = guess;
            count = 1;
        }

        let guesses = [
            &self.guesses[contexts[0]],
            &self.guesses[contexts[1]],
            &self.guesses[contexts[2]],
        ];
        let mut found = 0;
        'guess: for rank in 0..2 {
            for context in 0..3 {
                let Guesses { symbols, sure } = guesses[context];
                let guess = symbols[rank];
                if guess == 0 || wrong[..count].iter().any(|&wrong| wrong == guess) {
                    continue;
                }
                // How many of the other contexts guess the same.
                let mut same = 0;
                if rank == 0 {
                    same += usize::from(guesses[1].symbols[0] == guess);
                    same += usize::from(guesses[2].symbols[0] == guess);
                }
                let chance = ((rank * 3 + context) * 4 + usize::from(*sure)) * 3 + same;
                let chance = &mut self.chances[GUESS + chance * 2 + kind];
                if coder.bit(chance, usize::from(guess) == wanted) {
                    found = guess;
                    break 'guess;
                }
                wrong[count] = guess;
                count += 1;
                if count == TRIES {
                    break 'guess;
                }
            }
        }
        if found == 0 {
            found = if coder.bit(&mut self.chances[NEW + kind], wanted == new) {
                new as u16
            } else {
                let chances = &mut self.chances[SYMBOL + (kind << self.size)..];
                let zeros = self.size - (usize::BITS - new.leading_zeros()) as usize;
                coder.number(chances, self.size, zeros, wanted) as u16
            };
        }

        for context in contexts {
            self.guesses[context].learn(found);
        }
        let place = (pair ^ hash(found.into())) >> (31 - self.size);
        let repeat = std::mem::replace(&mut self.places[place as usize], now as u32 + 1) as usize;
        if repeat != 0 && past[repeat - 1] == found {
            self.repeat = repeat;
            self.repeated = 0;
        }
        self.symbols.push(found);
        found.into()
    }
}

fn hash(n: usize) -> u32 {
    (n as u32).wrapping_mul(0x9E37_79B1)
}
