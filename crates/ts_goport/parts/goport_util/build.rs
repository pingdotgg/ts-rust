//! The wasm build packs the bundled libs and the diagnostic message texts.
//! For a wasm target, this writes:
//! - the `crates/ts_goport/libs/lib.*.d.ts` files (not with `noembed`)
//!   without their comments as one LZMA stream to `OUT_DIR/libs.lzma`, and
//!   their paths, sizes and hashes in stream order to `OUT_DIR/libs.rs`.
//!   `src/frontend/bundled/embed.rs` unpacks the whole stream once, at the
//!   first lib that a run reads. One stream is 0.12 MB. With the comments it
//!   was 0.31 MB, and with one stream per lib 0.48 MB: lib.webworker.d.ts
//!   repeats much of lib.dom.d.ts.
//! - the texts of `src/diagnostics/catalog.rs`, in catalog order and ended
//!   by NUL, as one LZMA stream to `OUT_DIR/diagnostic_texts.lzma`.
//!   `src/diagnostics/mod.rs` unpacks it on the first text read: 44 KB, not
//!   151 KB.
//!
//! Native builds embed the texts as they are, so this does nothing for them.

#[path = "../../src/frontend/bundled/blanks.rs"]
mod blanks;
mod catalog_texts;
#[path = "../../src/unlzma.rs"]
mod unlzma;

use lzma_rust2::{EncodeMode, LzmaOptions, LzmaWriter, MfType};
use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() != Ok("wasm") {
        return;
    }
    pack_diagnostic_texts();
    if std::env::var_os("CARGO_FEATURE_NOEMBED").is_some() {
        return;
    }
    pack_libs();
}

/// Packs the libs into one stream, the webworker libs last: first the size of
/// each comment (`Comments`), then the texts. embed.rs unpacks all of it at
/// the first lib that a run reads, so the order does not change what a run
/// unpacks.
fn pack_libs() {
    let libs = PathBuf::from(env("CARGO_MANIFEST_DIR")).join("../../libs");
    println!("cargo:rerun-if-changed={}", libs.display());
    let mut names: Vec<String> = std::fs::read_dir(&libs)
        .expect("read crates/ts_goport/libs")
        .map(|entry| entry.expect("read crates/ts_goport/libs").file_name())
        .filter_map(|name| name.into_string().ok())
        .filter(|name| name.starts_with("lib.") && name.ends_with(".d.ts"))
        .collect();
    let webworker = |name: &str| {
        name.starts_with("lib.webworker.") && name != "lib.webworker.importscripts.d.ts"
    };
    names.sort_by(|a, b| (webworker(a), a).cmp(&(webworker(b), b)));
    let (mut texts, mut originals) = (String::new(), String::new());
    let mut comments = Comments::default();
    let mut index = String::from("static PACKED_LIBS: &[(&str, usize)] = &[\n");
    let mut hashes = String::from("static LIB_HASHES: &[u128] = &[\n");
    for name in &names {
        let path = libs.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read_to_string(path).expect("read a lib");
        writeln!(index, "    (\"libs/{name}\", {}),", text.len()).expect("write to a String");
        let hash = xxhash_rust::xxh3::xxh3_128(text.as_bytes());
        writeln!(hashes, "    {hash:#x},").expect("write to a String");
        comments.take_out(&text, &mut texts);
        originals.push_str(&text);
    }
    index.push_str("];\n");
    let count = comments.lines.len();
    writeln!(index, "{hashes}];\nconst COMMENTS: usize = {count};").expect("write to a String");
    let stream = [
        comments.lines,
        comments.size_low,
        comments.size_high,
        comments.wide,
        texts.into_bytes(),
    ]
    .concat();
    // Each character is in its place, or a blank is.
    let mut places = places(&originals);
    let blanked = blanks::put_blanks(&stream, count);
    assert_eq!(blanked.len(), originals.len());
    assert!(self::places(&blanked).all(|place| places.any(|other| other == place)));
    let out = PathBuf::from(env("OUT_DIR"));
    std::fs::write(out.join("libs.lzma"), pack(&stream)).expect("write the libs");
    std::fs::write(out.join("libs.rs"), index).expect("write the lib index");
}

/// The characters of `text` that are not blank, each with its position, its
/// line, and its position in UTF-16 units.
fn places(text: &str) -> impl Iterator<Item = (usize, usize, usize, char)> {
    let (mut line, mut units) = (0, 0);
    text.char_indices()
        .map(move |(at, c)| {
            line += usize::from(c == '\n');
            units += c.len_utf16();
            (at, line, units, c)
        })
        .filter(|place| !place.3.is_whitespace())
}

/// The comments that are not in the pack, in the order of the texts: for
/// each one its line breaks, its bytes (low and high byte), and how many
/// bytes more than UTF-16 units it has. `blanks.rs` puts blanks in its place.
#[derive(Default)]
struct Comments {
    lines: Vec<u8>,
    size_low: Vec<u8>,
    size_high: Vec<u8>,
    wide: Vec<u8>,
}

impl Comments {
    /// Appends the lib `text` to `out` with a 1 byte in place of each
    /// comment that is alone on its lines. The 1 byte also stands for the line
    /// break after it and the same indentation again.
    fn take_out(&mut self, text: &str, out: &mut String) {
        assert!(!text.contains('\u{1}') && !text.contains('\r'));
        let mut rest = text;
        while !rest.is_empty() {
            let indent = rest.len() - rest.trim_start_matches(' ').len();
            let next_line = format!("\n{}", &rest[..indent]);
            out.push_str(&rest[..indent]);
            rest = &rest[indent..];
            while let Some((comment, after)) = split_comment(rest)
                && let Some(after) = after.strip_prefix(&next_line)
            {
                self.add(comment);
                out.push('\u{1}');
                rest = after;
            }
            let (line, after) = rest.split_at(rest.find('\n').map_or(rest.len(), |i| i + 1));
            out.push_str(line);
            rest = after;
        }
    }

    fn add(&mut self, comment: &str) {
        let lines = comment.matches('\n').count();
        let wide = comment.len() - comment.encode_utf16().count();
        assert!(lines + 2 * wide <= comment.len());
        let [low, high] = u16::try_from(comment.len())
            .expect("a comment is below 64 KB")
            .to_le_bytes();
        self.lines
            .push(u8::try_from(lines).expect("a comment has less than 256 lines"));
        self.size_low.push(low);
        self.size_high.push(high);
        self.wide
            .push(u8::try_from(wide).expect("a comment has few wide characters"));
    }
}

/// The comment at the start of `text`, when the compiler does not read it: no
/// `/// <reference>`, and no `@see` or `@link`, whose names it looks up.
fn split_comment(text: &str) -> Option<(&str, &str)> {
    let end = if text.starts_with("/*") {
        text.find("*/")? + 2
    } else if text.starts_with("//") && !text.starts_with("///") {
        text.find('\n')?
    } else {
        return None;
    };
    let (comment, after) = text.split_at(end);
    (!comment.contains("@see") && !comment.contains("@link")).then_some((comment, after))
}

/// Packs the message texts of the generated catalog (`catalog_texts`).
fn pack_diagnostic_texts() {
    let catalog = PathBuf::from(env("CARGO_MANIFEST_DIR")).join("../../src/diagnostics/catalog.rs");
    println!("cargo:rerun-if-changed={}", catalog.display());
    let source = std::fs::read_to_string(&catalog).expect("read the diagnostic catalog");
    let out = PathBuf::from(env("OUT_DIR")).join("diagnostic_texts.lzma");
    std::fs::write(out, pack(catalog_texts::catalog_texts(&source).as_bytes()))
        .expect("write the diagnostic texts");
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"))
}

/// `data` for `src/unlzma.rs`: its size (4 bytes, little endian) and a raw
/// LZMA stream. The dictionary holds all of it. lc 3, lp 0, pb 0 and the
/// longest match length gave the smallest libs.
fn pack(data: &[u8]) -> Vec<u8> {
    let size = u32::try_from(data.len()).expect("less than 4 GB of data");
    let options = LzmaOptions::new(
        size.next_power_of_two().max(4096),
        3,
        0,
        0,
        EncodeMode::Normal,
        LzmaOptions::NICE_LEN_MAX,
        MfType::Bt4,
        512,
    );
    let mut writer = LzmaWriter::new_no_header(size.to_le_bytes().to_vec(), &options, false)
        .expect("start an LZMA stream");
    writer.write_all(data).expect("pack the data");
    let packed = writer.finish().expect("pack the data");
    assert_eq!(unlzma::unlzma(&packed), data);
    packed
}
