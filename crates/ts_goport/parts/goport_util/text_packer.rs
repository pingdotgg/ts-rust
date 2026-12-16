//! Packs texts and tables for the wasm module (`src/packed/text.rs` and
//! `src/packed/model.rs`).

use super::model::{BYTE_SIZE, Chance, Coder, Model, NO_BYTE};
use super::text::{END, INTERFACE, SELF, STOP, Texts};
use std::cmp::Reverse;
use std::collections::HashMap;

/// An arithmetic encoder.
struct Writer {
    packed: Vec<u8>,
    low: u64,
    range: u32,
    /// What is left of the lists of numbers.
    lists: Vec<std::vec::IntoIter<usize>>,
}

impl Writer {
    fn new(lists: Vec<Vec<usize>>) -> Self {
        Self {
            packed: Vec::new(),
            low: 0,
            range: u32::MAX,
            lists: lists.into_iter().map(Vec::into_iter).collect(),
        }
    }

    /// Writes the high byte of `low`.
    fn next_byte(&mut self) {
        if self.low >> 32 != 0 {
            for byte in self.packed.iter_mut().rev() {
                *byte = byte.wrapping_add(1);
                if *byte != 0 {
                    break;
                }
            }
        }
        self.packed.push((self.low >> 24) as u8);
        self.low = self.low << 8 & 0xFFFF_FFFF;
        self.range <<= 8;
    }

    fn finish(mut self) -> Vec<u8> {
        for _ in 0..4 {
            self.next_byte();
        }
        // The reader reads zeros after the last byte.
        while self.packed.last() == Some(&0) {
            self.packed.pop();
        }
        self.packed
    }
}

impl Coder for Writer {
    fn wanted(&mut self, list: usize) -> usize {
        self.lists[list].next().expect("a number for each symbol")
    }

    fn number(
        &mut self,
        chances: &mut [Chance],
        size: usize,
        zeros: usize,
        number: usize,
    ) -> usize {
        for place in (0..size - zeros).rev() {
            let chance = &mut chances[((1 << size | number) >> (place + 1)) - 1];
            let part = chance.of(self.range);
            let bit = number >> place & 1 == 1;
            if bit {
                self.range = part;
            } else {
                self.low += u64::from(part);
                self.range -= part;
            }
            while self.range < 1 << 24 {
                self.next_byte();
            }
            chance.learn(bit);
        }
        number
    }
}

/// Packs `bytes` for `packed::unpack_bytes`.
pub fn pack_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    let mut model = Model::new(BYTE_SIZE);
    for &byte in bytes {
        model.next(&mut writer, 0, NO_BYTE, usize::from(byte) + 1);
    }
    writer.finish()
}

/// Packs `text` for `Texts::new(_, size)`. It is ASCII. Each text in it ends
/// with `END`, and `comments` has the two numbers of each `COMMENT` in it.
pub fn pack_text(text: &str, comments: Vec<usize>, size: usize) -> Vec<u8> {
    let texts = text.matches(char::from(END)).count();
    let text = mark_interfaces(text);
    let mut words = Symbols::new(words(&text));
    words.join();
    let (words, spelled) = words.numbers();
    let (mut parts, mut cases) = (Vec::new(), Vec::new());
    for word in spelled {
        for (part, case) in word_parts(&word) {
            parts.push(part);
            cases.extend(case);
        }
        parts.push(String::new());
    }
    let (parts, spelled) = Symbols::new(parts).numbers();
    let mut letters = Vec::new();
    for part in spelled {
        letters.extend(part.chars().map(String::from));
        letters.push(String::new());
    }
    let mut letters = Symbols::new(letters);
    letters.join();
    let (letters, spelled) = letters.numbers();
    let byte = |letter: String| letter.bytes().next().unwrap_or(1).into();
    let bytes = spelled.into_iter().map(byte).collect();
    for (level, size) in [(&letters, 9), (&parts, size - 1), (&words, size)] {
        let last = level.iter().max().expect("a text has symbols");
        assert!(last + 1 < 1 << size, "{last} symbols need a larger size");
    }
    let lists = vec![letters, parts, words, cases, bytes, comments];
    let mut writer = Texts::new(Writer::new(lists), size);
    for _ in 0..texts {
        writer.next(0);
    }
    writer.coder.finish()
}

/// The names in `text`, and what is between them. A mark ends a word.
fn words(text: &str) -> impl Iterator<Item = &str> {
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || b"_$".contains(&byte);
    text.as_bytes()
        .chunk_by(move |&a, &b| is_name(a) == is_name(b) && a > END)
        .map(|word| std::str::from_utf8(word).expect("the texts are ASCII"))
}

/// `text` with the marks `INTERFACE` and `SELF`.
fn mark_interfaces(text: &str) -> String {
    let words: Vec<&str> = words(text).collect();
    let mut words = &words[..];
    let mut interface = "";
    let mut marked = String::new();
    while let [word, rest @ ..] = words {
        words = rest;
        if *word == "interface"
            && let [" ", name, rest @ ..] = rest
        {
            interface = name;
            words = rest;
            marked.push(INTERFACE.into());
            marked += name;
        } else if *word == interface {
            marked.push(SELF.into());
        } else {
            marked += word;
            if word.ends_with(char::from(END)) {
                interface = "";
            }
        }
    }
    marked
}

/// The parts of a word in lower case, each with its case (`text::CASES`).
fn word_parts(mut word: &str) -> Vec<(String, Option<usize>)> {
    let mut parts = Vec::new();
    while !word.is_empty() {
        let count = |text: &str, is: fn(&u8) -> bool| text.bytes().take_while(is).count();
        let upper = count(word, u8::is_ascii_uppercase);
        let lower = count(&word[upper..], u8::is_ascii_lowercase);
        let (len, case) = match (upper, lower) {
            (0, 0) => (count(word, |byte| !byte.is_ascii_alphabetic()), None),
            (0, _) => (lower, Some(0)),
            (1, _) => (1 + lower, Some(1)),
            (_, 0) => (upper, Some(2)),
            // `HTMLElement`: the last capital letter starts the next part.
            _ => (upper - 1, Some(2)),
        };
        let (part, rest) = word.split_at(len);
        parts.push((part.to_ascii_lowercase(), case));
        word = rest;
    }
    parts
}

/// A list of symbols, which are places in `names`. An empty name is `STOP`.
struct Symbols {
    list: Vec<usize>,
    names: Vec<String>,
    places: HashMap<String, usize>,
    /// The two halves of the symbols that `join` made.
    halves: HashMap<usize, [usize; 2]>,
}

impl Symbols {
    fn new<T: Into<String>>(names: impl IntoIterator<Item = T>) -> Self {
        let mut symbols = Self {
            list: Vec::new(),
            names: Vec::new(),
            places: HashMap::new(),
            halves: HashMap::new(),
        };
        for name in names {
            let symbol = symbols.symbol(name.into());
            symbols.list.push(symbol);
        }
        symbols
    }

    fn symbol(&mut self, name: String) -> usize {
        let names = &mut self.names;
        *self.places.entry(name).or_insert_with_key(|name| {
            names.push(name.clone());
            names.len() - 1
        })
    }

    /// Makes one symbol of each of the `PAIRS` pairs of symbols that come most
    /// often, and at least `LEAST` times, and then the same again.
    fn join(&mut self) {
        const ROUNDS: usize = 5;
        const PAIRS: usize = 60;
        const LEAST: usize = 30;
        for _ in 0..ROUNDS {
            let mut counts: HashMap<[usize; 2], usize> = HashMap::new();
            for at in 0..self.list.len() {
                if let Some(pair) = self.pair(at) {
                    *counts.entry(pair).or_default() += 1;
                }
            }
            let mut counts: Vec<_> = counts.into_iter().collect();
            counts.retain(|&(_, count)| count >= LEAST);
            counts.sort_by_key(|&(pair, count)| (Reverse(count), pair));
            counts.truncate(PAIRS);
            let mut joined = HashMap::new();
            for (pair, _) in counts {
                let symbol = self.symbol(pair.map(|half| &self.names[half][..]).concat());
                self.halves.entry(symbol).or_insert(pair);
                joined.insert(pair, symbol);
            }
            let mut list = Vec::new();
            let mut at = 0;
            while at < self.list.len() {
                let pair = self.pair(at).and_then(|pair| joined.get(&pair));
                list.push(*pair.unwrap_or(&self.list[at]));
                at += if pair.is_some() { 2 } else { 1 };
            }
            self.list = list;
        }
    }

    /// The symbol at `at` and the next one, when they can be one symbol. `Texts`
    /// reads the word after a mark on its own.
    fn pair(&self, at: usize) -> Option<[usize; 2]> {
        let last = |at: usize| self.names[self.list[at]].bytes().last();
        let after_interface = at > 0 && last(at - 1) == Some(INTERFACE);
        let can_join = !after_interface && last(at)? > END && at + 1 < self.list.len();
        (can_join && last(at + 1).is_some()).then(|| [self.list[at], self.list[at + 1]])
    }

    /// The numbers that the reader gives to the symbols, in the order in which
    /// it reads them, and the names that it spells: an empty one for a symbol
    /// of two halves. The halves are known before it.
    fn numbers(self) -> (Vec<usize>, Vec<String>) {
        let (mut numbers, mut spelled) = (Vec::new(), Vec::new());
        let mut known = HashMap::new();
        let mut next = self.list;
        next.reverse();
        while let Some(symbol) = next.pop() {
            let new = STOP + 1 + known.len();
            let halves = self.halves.get(&symbol);
            if self.names[symbol].is_empty() {
                numbers.push(STOP);
            } else if let Some(&number) = known.get(&symbol) {
                numbers.push(number);
            } else if let Some(&[first, second]) = halves {
                if known.contains_key(&first) && known.contains_key(&second) {
                    numbers.push(new);
                    known.insert(symbol, new);
                    spelled.push(String::new());
                }
                next.extend([second, first]);
            } else {
                numbers.push(new);
                known.insert(symbol, new);
                spelled.push(self.names[symbol].clone());
            }
        }
        (numbers, spelled)
    }
}
