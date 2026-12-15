//! Data that `parts/goport_util/build.rs` packed: data that most runs do not
//! read. Each user unpacks its data once, on the first use, and keeps it.
//!
//! A native build packs with deflate, whose decoder is in the binary for the
//! `loc/*.json.gz` files (`diagnostics_loc.rs`). It is 7 times faster than
//! LZMA, and LZMA saves less than its decoder adds. The wasm build has the
//! LZMA decoder for the libs (`frontend/bundled/embed.rs`), and no deflate.
// PORT: not in Go.

/// The bytes of `packed`: their number (4 bytes, little endian) and a raw
/// deflate stream.
#[cfg(not(target_family = "wasm"))]
#[must_use]
pub fn unpack_bytes(packed: &[u8]) -> Vec<u8> {
    let (len, stream) = packed.split_first_chunk().expect("a size");
    let mut bytes = vec![0; u32::from_le_bytes(*len) as usize];
    let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
        &mut bytes,
        std::iter::once(stream),
        false,
        true,
    );
    assert_eq!(written, Ok(bytes.len()), "build.rs packs the data");
    bytes
}

/// The bytes of `packed`: an `.lzma` stream.
#[cfg(target_family = "wasm")]
#[must_use]
pub fn unpack_bytes(packed: &[u8]) -> Vec<u8> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    lzma_rust2::LzmaReader::new_mem_limit(packed, u32::MAX, None)
        .and_then(|mut reader| reader.read_to_end(&mut bytes))
        .expect("build.rs packs the data");
    bytes
}

/// The text of `packed`.
#[must_use]
pub fn unpack(packed: &[u8]) -> String {
    String::from_utf8(unpack_bytes(packed)).expect("a packed text is UTF-8")
}
