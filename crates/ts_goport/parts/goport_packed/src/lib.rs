//! Packs of texts and tables for the wasm module: `parts/goport_util/build.rs`
//! writes them, and `goport_util::packed` reads them.
//!
//! `model` has the coder. A pack of bytes is a list for one `Model`, and `text`
//! says what a pack of texts is.
// PORT: not in Go.

// The numbers of a pack have few bits.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

mod model;
mod text;
mod writer;

pub use text::{COMMENT, END};
pub use writer::{pack_bytes, pack_text};

/// The size of the model of a pack of bytes. The symbol of a byte is the number
/// above it, and the last symbol is no byte.
const BYTE_SIZE: usize = 9;
const NO_BYTE: usize = (1 << BYTE_SIZE) - 1;

/// The `size` bytes in a pack of `pack_bytes`.
#[must_use]
pub fn unpack_bytes(packed: &[u8], size: usize) -> Vec<u8> {
    let mut reader = model::Reader::new(packed);
    let mut model = model::Model::new(BYTE_SIZE);
    let mut next = || model.next(&mut reader, 0, NO_BYTE, 0) - 1;
    (0..size).map(|_| next() as u8).collect()
}

/// Reads the texts in a pack of `pack_text`, one after the other.
pub struct Texts<'a>(text::Texts<model::Reader<'a>>);

impl<'a> Texts<'a> {
    /// `size` is the one of `pack_text`.
    #[must_use]
    pub fn new(packed: &'a [u8], size: usize) -> Self {
        Self(text::Texts::new(model::Reader::new(packed), size))
    }

    /// The next text. It has room for `size` bytes.
    pub fn next(&mut self, size: usize) -> String {
        self.0.next(size)
    }
}
