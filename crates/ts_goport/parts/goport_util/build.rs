//! Packs data that most runs do not read. `src/packed.rs` unpacks each pack
//! in `OUT_DIR` on its first use:
//! - `diagnostic_texts.bin` and `effect_texts.bin`: the texts of
//!   `src/diagnostics/catalog.rs` and `effect_catalog.rs`, in catalog order,
//!   each ended by NUL.
//!
//! For a wasm target without `noembed`, `libs.lzma` has the
//! `crates/ts_goport/libs/lib.*.d.ts` files as one LZMA stream, and `libs.rs`
//! their paths and sizes in stream order. `src/frontend/bundled/embed.rs`
//! unpacks the whole stream at the first lib that a run reads. One stream is
//! 0.31 MB, where one stream per lib was 0.48 MB: lib.webworker.d.ts repeats
//! much of lib.dom.d.ts. Native builds embed the libs as they are.

mod catalog_texts;

use lzma_rust2::{EncodeMode, LzmaOptions, LzmaWriter, MfType};
use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    pack_diagnostic_texts("catalog.rs", "diagnostic_texts.bin");
    pack_diagnostic_texts("effect_catalog.rs", "effect_texts.bin");
    if is_wasm() && std::env::var_os("CARGO_FEATURE_NOEMBED").is_none() {
        pack_libs();
    }
}

fn is_wasm() -> bool {
    std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("wasm")
}

/// Packs the libs into one stream, the webworker libs last. embed.rs
/// unpacks all of it (3.79 MB) at the first lib that a run reads, so the
/// order does not change what a run unpacks.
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
    let mut texts = Vec::new();
    let mut index = String::from("static PACKED_LIBS: &[(&str, usize)] = &[\n");
    for name in &names {
        let path = libs.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read(path).expect("read a lib");
        writeln!(index, "    (\"libs/{name}\", {}),", text.len()).expect("write to a String");
        texts.extend_from_slice(&text);
    }
    index.push_str("];\n");
    let out = PathBuf::from(env("OUT_DIR"));
    std::fs::write(out.join("libs.lzma"), lzma(&texts)).expect("write the libs");
    std::fs::write(out.join("libs.rs"), index).expect("write the lib index");
}

/// Packs the message texts of the generated `catalog` (`catalog_texts`).
fn pack_diagnostic_texts(catalog: &str, out: &str) {
    let catalog = PathBuf::from(env("CARGO_MANIFEST_DIR"))
        .join("../../src/diagnostics")
        .join(catalog);
    println!("cargo:rerun-if-changed={}", catalog.display());
    let source = std::fs::read_to_string(&catalog).expect("read a diagnostic catalog");
    let texts = catalog_texts::catalog_texts(&source);
    std::fs::write(
        PathBuf::from(env("OUT_DIR")).join(out),
        pack(texts.as_bytes()),
    )
    .expect("write the diagnostic texts");
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"))
}

/// `data` in the form that `src/packed.rs` unpacks on the target.
fn pack(data: &[u8]) -> Vec<u8> {
    if is_wasm() {
        return lzma(data);
    }
    let len = u32::try_from(data.len()).expect("data under 4 GB");
    let mut packed = len.to_le_bytes().to_vec();
    packed.extend(miniz_oxide::deflate::compress_to_vec(data, 10));
    packed
}

/// `text` as an `.lzma` stream with its size in the header, which
/// `LzmaReader::new_mem_limit` reads. The dictionary holds the whole text.
/// lc 0, pb 0 and the longest match length gave the smallest libs (one
/// stream per lib: 478 KB; xz -9e gave 484 KB).
fn lzma(text: &[u8]) -> Vec<u8> {
    let len = u32::try_from(text.len()).expect("a text under 4 GB");
    let options = LzmaOptions::new(
        len.next_power_of_two().max(4096),
        0,
        0,
        0,
        EncodeMode::Normal,
        LzmaOptions::NICE_LEN_MAX,
        MfType::Bt4,
        512,
    );
    let mut writer = LzmaWriter::new_use_header(Vec::new(), &options, Some(u64::from(len)))
        .expect("start an LZMA stream");
    writer.write_all(text).expect("pack a text");
    writer.finish().expect("pack a text")
}
