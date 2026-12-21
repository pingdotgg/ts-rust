//! Go `compress/gzip` and `compress/zlib`, as far as tsgo uses them, on
//! `miniz_oxide` alone: `flate2` adds 33 KB to the binary for its stream
//! types and a CRC table.
// PORT: `BestSpeed` and `BestCompression` are the miniz levels 1 and 9. They
// give other bytes than Go for the same input, and the same payload.

use miniz_oxide::{deflate, inflate};

/// The header that Go `gzip.Writer` writes when `Header` is not set: no
/// optional field, no time and an unknown OS. The byte before the last one
/// is XFL: 2 for `BestCompression` and 4 for `BestSpeed`.
const GZIP_HEADER: [u8; 10] = [0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 4, 0xFF];

/// Go `gzip.NewWriterLevel(w, gzip.BestSpeed)`: `data` as a gzip file.
#[must_use]
pub fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = GZIP_HEADER.to_vec();
    out.extend(deflate::compress_to_vec(data, 1));
    out.extend(crc32(data).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out
}

/// Go `gzip.NewReader` and `io.ReadAll`: the data of a gzip file as Go
/// writes it (one member, no optional header field).
///
/// # Errors
///
/// When `file` is not such a file, or its checksum is wrong.
pub fn gunzip(file: &[u8]) -> Result<Vec<u8>, &'static str> {
    let body = match file.split_first_chunk::<10>() {
        Some((header, body)) if header[..4] == GZIP_HEADER[..4] => body,
        _ => return Err("invalid gzip header"),
    };
    let (body, size) = body.split_last_chunk().ok_or("unexpected end of file")?;
    let (stream, crc) = body.split_last_chunk().ok_or("unexpected end of file")?;
    let data = inflate::decompress_to_vec(stream).map_err(|_| "corrupt deflate stream")?;
    if (data.len() as u32).to_le_bytes() != *size || crc32(&data).to_le_bytes() != *crc {
        return Err("corrupt gzip stream does not have a matching checksum");
    }
    Ok(data)
}

/// Go `zlib.NewWriterLevel(w, zlib.BestCompression)`: `data` as a zlib
/// stream.
#[must_use]
pub fn zlib(data: &[u8]) -> Vec<u8> {
    deflate::compress_to_vec_zlib(data, 9)
}

/// Go `crc32.ChecksumIEEE`: 8 bytes a step, with tables that are made here
/// (they take 5 us, and 8 KB in a binary).
fn crc32(data: &[u8]) -> u32 {
    let mut tables = [[0u32; 256]; 8];
    for byte in 0..256 {
        let mut crc = byte as u32;
        for table in &mut tables {
            for _ in 0..8 {
                crc = (crc >> 1) ^ ((crc & 1) * 0xEDB8_8320);
            }
            table[byte] = crc;
        }
    }
    let (chunks, rest) = data.as_chunks::<8>();
    let crc = chunks.iter().fold(u32::MAX, |crc, chunk| {
        let bytes = (u64::from_le_bytes(*chunk) ^ u64::from(crc)).to_be_bytes();
        let sums = tables.iter().zip(bytes);
        sums.fold(0, |sum, (table, byte)| sum ^ table[byte as usize])
    });
    !rest.iter().fold(crc, |crc, byte| {
        (crc >> 8) ^ tables[0][(crc as u8 ^ byte) as usize]
    })
}
