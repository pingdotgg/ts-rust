//! The packs of texts: the libs, and the messages of the diagnostics.
//!
//! A text is a list of words: a name, what is between two names, or a phrase,
//! which is two words that often come together. A new word is a list of parts
//! (`HTML`, `Element`), a new part is a list of letters, and a new letter is a
//! byte. A `Model` guesses the next symbol of each list.
//!
//! The last byte of a word can be a mark: `COMMENT`, `SELF`, `INTERFACE` or
//! `END`.

use super::model::{Chance, Coder, Model};
use std::ops::Range;

/// A comment, which is not in the pack (`Texts::blanks`).
pub const COMMENT: u8 = 2;
/// The name of the interface.
pub const SELF: u8 = 3;
/// `interface `. The next word is its name.
pub const INTERFACE: u8 = 4;
/// The end of a text.
pub const END: u8 = 5;

// The lists of numbers in a pack (`Coder::wanted`). The first three are the
// levels of a `Texts`: letters, parts and words.
pub const LETTERS: usize = 0;
pub const WORDS: usize = 2;
/// For each part of a new word that starts with a letter: which of its letters
/// are upper case. 0 for none, 1 for the first one, 2 for all.
pub const CASES: usize = 3;
/// The byte of each new letter, or 1 when two known letters are a new one.
pub const BYTES: usize = 4;
/// Two numbers for each comment: its line breaks with the one after it, plus
/// 32 for each character that has one byte more than UTF-16 units, and then
/// the number of its other bytes.
pub const COMMENTS: usize = 5;

/// More than all numbers of `BYTES` and `COMMENTS`.
const NO_NUMBER: usize = (1 << 11) - 1;

/// The symbol after the last letter of a part, and after the last part of a
/// word.
pub const STOP: usize = 1;

/// The letters, the parts or the words that came so far.
struct Level {
    model: Model,
    /// The names of the symbols.
    names: String,
    /// Where the name of each symbol starts, and where the last one ends.
    starts: Vec<u32>,
    last: usize,
}

impl Level {
    fn new(size: usize) -> Self {
        Self {
            model: Model::new(size),
            names: String::new(),
            // Symbol 0 is none, and 1 is `STOP`.
            starts: vec![0; 3],
            last: 0,
        }
    }

    fn range(&self, symbol: usize) -> Range<usize> {
        let starts = &self.starts[symbol..];
        starts[0] as usize..starts[1] as usize
    }

    fn name(&self, symbol: usize) -> &str {
        &self.names[self.range(symbol)]
    }

    /// The next symbol of list `list`, and whether it is new. Then it has no
    /// name yet.
    fn next(&mut self, coder: &mut impl Coder, list: usize) -> (usize, bool) {
        let name = &self.names.as_bytes()[self.range(self.last)];
        let after_name = name
            .last()
            .is_some_and(|&byte| byte.is_ascii_alphanumeric() || byte == SELF);
        let new = self.starts.len() - 1;
        let wanted = coder.wanted(list);
        let symbol = self.model.next(coder, after_name.into(), new, wanted);
        if symbol != new {
            self.last = symbol;
        }
        (symbol, symbol == new)
    }

    /// Reads the name of a new symbol that is two known ones.
    fn join(&mut self, coder: &mut impl Coder, list: usize) {
        for _ in 0..2 {
            let (half, _) = self.next(coder, list);
            self.names.extend_from_within(self.range(half));
        }
    }
}

/// Reads the texts of a pack.
pub struct Texts<C> {
    pub coder: C,
    levels: [Level; 3],
    /// The numbers of `BYTES` and `COMMENTS`.
    numbers: Model,
    case_chances: [Chance; 64],
    /// The last case of each part plus 1.
    cases: Vec<u8>,
    /// The word after the last `INTERFACE`.
    interface: usize,
    /// More than a comment has.
    spaces: String,
}

impl<C: Coder> Texts<C> {
    /// The pack has less than 2^`size` words, and half as many parts.
    pub fn new(coder: C, size: usize) -> Self {
        Self {
            coder,
            levels: [9, size - 1, size].map(Level::new),
            numbers: Model::new(11),
            case_chances: [Chance::EVEN; 64],
            cases: vec![0; 1 << (size - 1)],
            interface: 0,
            spaces: " ".repeat(2048),
        }
    }

    /// The next text. It has room for `size` bytes.
    pub fn next(&mut self, size: usize) -> String {
        let mut text = String::with_capacity(size);
        while self.word(&mut text) {}
        text
    }

    /// Adds the next word to `text`. False at the end of the text.
    // Not inlined: V8 changes to its optimized code at a call, and the text of
    // `lib.dom.d.ts` is one long loop.
    #[inline(never)]
    fn word(&mut self, text: &mut String) -> bool {
        let word = self.symbol(WORDS);
        let name = self.levels[WORDS].name(word);
        let mark = name.as_bytes()[name.len() - 1];
        if mark > END {
            text.push_str(name);
            return true;
        }
        text.push_str(&name[..name.len() - 1]);
        match mark {
            END => return false,
            COMMENT => {
                self.blanks(text);
                return true;
            }
            INTERFACE => {
                self.interface = self.symbol(WORDS);
                text.push_str("interface ");
            }
            _ => {}
        }
        text.push_str(self.levels[WORDS].name(self.interface));
        true
    }

    /// Adds blanks in place of a comment, the line break after it and the same
    /// indentation again. They have as many bytes, UTF-16 units and line
    /// breaks, so what follows them keeps its position, line and column.
    fn blanks(&mut self, text: &mut String) {
        let indent = text.bytes().rev().take_while(|&byte| byte == b' ').count();
        let lines = self.number(COMMENTS, 0);
        let size = self.number(COMMENTS, 1);
        for _ in 0..lines / 32 {
            text.push('\u{a0}');
        }
        text.push_str(&self.spaces[..size - lines % 32]);
        for _ in 0..lines % 32 {
            text.push('\n');
        }
        text.push_str(&self.spaces[..indent]);
    }

    fn number(&mut self, list: usize, kind: usize) -> usize {
        let wanted = self.coder.wanted(list);
        self.numbers.next(&mut self.coder, kind, NO_NUMBER, wanted)
    }

    /// The next symbol of a level. A new one is spelled after it.
    fn symbol(&mut self, level: usize) -> usize {
        let (symbol, is_new) = self.levels[level].next(&mut self.coder, level);
        if is_new {
            let spelled = self.spell(level);
            let list = level;
            let level = &mut self.levels[level];
            if !spelled {
                level.join(&mut self.coder, list);
            }
            level.starts.push(level.names.len() as u32);
            level.last = symbol;
        }
        symbol
    }

    /// Reads the name of a new symbol. False when it has none.
    fn spell(&mut self, level: usize) -> bool {
        if level == LETTERS {
            let byte = self.number(BYTES, 0) as u8;
            if byte != 1 {
                self.levels[level].names.push(byte.into());
            }
            return byte != 1;
        }
        let mut spelled = false;
        let mut case = 3;
        loop {
            let part = self.symbol(level - 1);
            if part == STOP {
                return spelled;
            }
            spelled = true;
            let (below, above) = self.levels.split_at_mut(level);
            let name = below[level - 1].name(part);
            let names = &mut above[0].names;
            let start = names.len();
            names.push_str(name);
            if level == WORDS {
                case = if name.as_bytes()[0].is_ascii_lowercase() {
                    let chances = usize::from(self.cases[part]) * 4 + case;
                    let chances = &mut self.case_chances[chances * 4..];
                    let wanted = self.coder.wanted(CASES);
                    let case = self.coder.number(chances, 2, 0, wanted);
                    self.cases[part] = case as u8 + 1;
                    let upper = [0, 1, name.len()][case];
                    names[start..start + upper].make_ascii_uppercase();
                    case
                } else {
                    3
                };
            }
        }
    }
}
