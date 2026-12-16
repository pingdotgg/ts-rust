//! Data that `parts/goport_util/build.rs` packed: data that most runs do not
//! read. Each user unpacks its data once, on the first use, and keeps it.
//!
//! A native build packs with deflate, whose decoder is in the binary for the
//! `loc/*.json.gz` files (`diagnostics_loc.rs`). The wasm build has its own
//! packs, for texts (`text`) and for bytes. They take 25% less space, and
//! `model` reads both.
// PORT: not in Go.

#[cfg(target_family = "wasm")]
mod model;
#[cfg(target_family = "wasm")]
mod text;

use goport_cell::once::OnceLock;
#[cfg(target_family = "wasm")]
use std::sync::{Mutex, PoisonError};

/// The JavaScript case tables of `scanner_util.rs`, packed.
pub static JS_CASE_TABLES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/js_case.bin"));

/// The tables of `locale/tables.rs` that parse a language tag, packed.
pub static LOCALE_PARSE_TABLES: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/locale_parse.bin"));

/// The tables of `locale/tables.rs` that match a language tag, packed.
pub static LOCALE_MATCH_TABLES: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/locale_match.bin"));

/// The subtags of a language tag, for `locale/valid.rs`, packed.
#[cfg(any(test, target_family = "wasm"))]
pub static KNOWN_SUBTAGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/known_subtags.bin"));

/// The bytes of `packed`: their number (4 bytes, little endian), and then a raw
/// deflate stream or a pack of `model`.
#[must_use]
pub fn unpack_bytes(packed: &[u8]) -> Vec<u8> {
    let (size, stream) = packed.split_first_chunk().expect("a size");
    unpack_stream(stream, u32::from_le_bytes(*size) as usize)
}

#[cfg(not(target_family = "wasm"))]
fn unpack_stream(stream: &[u8], size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
        &mut bytes,
        std::iter::once(stream),
        false,
        true,
    );
    assert_eq!(written, Ok(bytes.len()), "build.rs packs the data");
    bytes
}

/// Each byte is the symbol above it.
#[cfg(target_family = "wasm")]
fn unpack_stream(stream: &[u8], size: usize) -> Vec<u8> {
    let mut reader = model::Reader::new(stream);
    let mut model = model::Model::new(model::BYTE_SIZE);
    let mut next = || model.next(&mut reader, 0, model::NO_BYTE, 0) - 1;
    (0..size).map(|_| next() as u8).collect()
}

/// A list of texts that build.rs packed. The first read unpacks it.
pub struct TextList {
    packed: PackedTexts,
    texts: OnceLock<Vec<&'static str>>,
}

/// Bytes for `unpack_bytes`.
#[cfg(not(target_family = "wasm"))]
type PackedTexts = &'static [u8];
/// The place of the list in `TEXT_LISTS`.
#[cfg(target_family = "wasm")]
type PackedTexts = usize;

impl TextList {
    const fn new(packed: PackedTexts) -> Self {
        Self {
            packed,
            texts: OnceLock::new(),
        }
    }

    pub fn texts(&'static self) -> &'static [&'static str] {
        self.texts.get_or_init(|| {
            #[cfg(not(target_family = "wasm"))]
            let texts = std::str::from_utf8(unpack_bytes(self.packed).leak());
            #[cfg(not(target_family = "wasm"))]
            let texts = texts.expect("build.rs packs texts");
            #[cfg(target_family = "wasm")]
            let texts = TEXT_LISTS.text(self.packed, &|_| 0);
            texts.split_terminator('\u{1f}').collect()
        })
    }
}

// The lists, from build.rs:
// - `TYPESCRIPT_MESSAGES` and `EFFECT_MESSAGES`: the messages of the diagnostics,
//   `MESSAGES_PER_LIST` in each list, for `diagnostics/mod.rs`
// - `BINARY_UNICODE_PROPERTIES`, `SCRIPT_VALUES` and `GENERAL_CATEGORY_VALUES`:
//   the lists of `frontend/scanner/unicode_property_names.rs`
// - `FEATURE_MAP`: the lines of `checker/feature_map.txt`
// - `OUTDATED_APIS`: the lines of `effect/rules/outdated_api_db.txt` that have a
//   hint
// - `KIND_NAMES`: the names in Go of the constants of `SyntaxKind`
include!(concat!(env!("OUT_DIR"), "/text_lists.rs"));

/// The texts of the libs, in the order of `PACKED_LIBS`.
#[cfg(target_family = "wasm")]
pub static LIBS: LazyTexts =
    LazyTexts::new(include_bytes!(concat!(env!("OUT_DIR"), "/libs.bin")), 14);

#[cfg(target_family = "wasm")]
static TEXT_LISTS: LazyTexts = LazyTexts::new(
    include_bytes!(concat!(env!("OUT_DIR"), "/text_lists.bin")),
    13,
);

/// A pack of texts. The first read of a text unpacks the texts before it too.
#[cfg(target_family = "wasm")]
pub struct LazyTexts {
    packed: &'static [u8],
    /// For `Texts::new`.
    size: usize,
    /// The texts so far, and the reader of the rest.
    unpacked: Mutex<Option<(Vec<&'static str>, text::Texts<model::Reader<'static>>)>>,
}

#[cfg(target_family = "wasm")]
impl LazyTexts {
    const fn new(packed: &'static [u8], size: usize) -> Self {
        Self {
            packed,
            size,
            unpacked: Mutex::new(None),
        }
    }

    /// Text `index`. `size` gives the size of a text in bytes, or less.
    pub fn text(&self, index: usize, size: &dyn Fn(usize) -> usize) -> &'static str {
        let mut unpacked = self.unpacked.lock().unwrap_or_else(PoisonError::into_inner);
        let (texts, rest) = unpacked.get_or_insert_with(|| {
            let reader = model::Reader::new(self.packed);
            (Vec::new(), text::Texts::new(reader, self.size))
        });
        while texts.len() <= index {
            let text = rest.next(size(texts.len()));
            texts.push(Box::leak(text.into_boxed_str()));
        }
        texts[index]
    }
}

/// Reads the packed tables: what the writers of build.rs wrote (`write_int`,
/// `write_ranges`, `write_rows`, `write_bytes`).
pub struct Reader(pub &'static [u8]);

impl Reader {
    /// An unsigned number: LEB128.
    pub fn int(&mut self) -> u32 {
        let (mut n, mut shift) = (0, 0);
        loop {
            let (&byte, rest) = self.0.split_first().expect("a packed number");
            self.0 = rest;
            n |= u32::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return n;
            }
            shift += 7;
        }
    }

    /// A signed number: twice its size, and the sign in the low bit.
    pub fn signed(&mut self) -> i32 {
        let n = self.int();
        let size = (n >> 1) as i32;
        if n & 1 == 0 { size } else { -size }
    }

    /// Sorted ranges (first, last): their number, and for each one its
    /// distance from the range before it and its length.
    pub fn ranges(&mut self) -> Vec<(u32, u32)> {
        let mut end = 0;
        (0..self.int())
            .map(|_| {
                let start = end + self.int();
                end = start + self.int();
                (start, end)
            })
            .collect()
    }

    /// The rows of a table of numbers: their number, and then the columns.
    pub fn rows<const N: usize, T>(&mut self, row: impl FnMut([u16; N]) -> T) -> Vec<T> {
        let mut rows = vec![[0; N]; self.int() as usize];
        for column in 0..N {
            for row in &mut rows {
                row[column] = self.int() as u16;
            }
        }
        rows.into_iter().map(row).collect()
    }

    /// Bytes, after their number.
    pub fn bytes(&mut self) -> &'static [u8] {
        let len = self.int() as usize;
        let (bytes, rest) = self.0.split_at(len);
        self.0 = rest;
        bytes
    }

    /// A text, in the form of `bytes`.
    pub fn text(&mut self) -> &'static str {
        std::str::from_utf8(self.bytes()).expect("a packed text is UTF-8")
    }
}
