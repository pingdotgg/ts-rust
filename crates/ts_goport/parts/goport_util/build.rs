//! Packs data that most runs do not read. `src/packed.rs` unpacks each pack
//! in `OUT_DIR` on its first use:
//! - `text_list_<n>.bin`: lists of texts, for `packed::TextList`. For wasm they
//!   are one `text_lists.bin`. `text_lists.rs` has their statics.
//! - `message_codes.bin` (2 KB, not packed): the codes, the categories and the
//!   flags of the messages in `src/diagnostics/catalog.rs` and
//!   `effect_catalog.rs`. Their texts are lists.
//! - `unicode.bin`: the categories of `src/gostd/unicode_tables.rs`, and the
//!   tables of `src/scanner_util/identifier_tables.rs` as categories with
//!   exceptions, for `src/gostd/unicode.rs`. `scripts.bin` has the scripts and
//!   the folding tables, for its `\p{...}`.
//! - `js_case.bin`: what `src/scanner_util/js_case_tables.rs` has beside the
//!   case mapping of `src/gostd/unicode_tables.rs`, for `src/scanner_util.rs`.
//! - `locale_parse.bin` and `locale_match.bin`: the tables of
//!   `src/locale/tables.rs`, for `src/locale.rs`. `known_subtags.bin` has only
//!   which subtags there are, for `src/locale/valid.rs`.
//! - `norm_nfc.bin` and `norm_nfkc.bin`: the tables of
//!   `src/gostd/norm.rs`.
//!
//! `case_tables.bin` (2 KB), the case mapping of `src/gostd/unicode_tables.rs`,
//! has the same number form, but is not packed, because more runs read it.
//!
//! For a wasm target without `noembed`, `libs.bin` has the
//! `crates/ts_goport/libs/lib.*.d.ts` files without their comments as one pack
//! of `text_packer.rs`, and `libs.rs` their paths, sizes and hashes in the
//! order of the pack. `src/frontend/bundled/embed.rs` unpacks the libs up to
//! the last one that a run reads. The pack is 0.09 MB: lib.webworker.d.ts
//! repeats much of lib.dom.d.ts, and most of a lib is comments. Native builds
//! embed the libs as they are.

// As in the crates whose files this script compiles.
#![allow(clippy::pedantic, clippy::all)]

mod catalog_source;
#[path = "../../src/packed/model.rs"]
mod model;
#[path = "../../src/packed/text.rs"]
mod text;
mod text_packer;

// Generated tables of Go as Rust statics. Only this script and tests compile
// the tables; the crates read the packs.
#[path = "../../src/scanner_util/identifier_tables.rs"]
mod identifier_tables;
#[allow(dead_code)]
#[path = "../../src/scanner_util/js_case_tables.rs"]
mod js_case_tables;
#[path = "../../src/locale/tables.rs"]
mod locale_tables;
#[path = "../../src/frontend/scanner/unicode_property_names.rs"]
mod unicode_property_names;
#[allow(dead_code)]
#[path = "../../src/gostd/unicode_tables.rs"]
mod unicode_tables;

use catalog_source::{SourceMessage, catalog_messages};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use unicode_tables::RangeTable;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    pack_text_lists();
    pack_unicode_tables();
    pack_js_case_tables();
    pack_locale_tables();
    pack_norm_tables();
    if is_wasm() && std::env::var_os("CARGO_FEATURE_NOEMBED").is_none() {
        pack_libs();
    }
}

fn is_wasm() -> bool {
    std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("wasm")
}

/// Packs the libs. A run unpacks them up to the last one that it reads. The
/// first ones are those of the default target without the DOM, then the DOM,
/// then the libs of the newer targets, and last the webworker libs.
fn pack_libs() {
    let libs = PathBuf::from(env("CARGO_MANIFEST_DIR")).join("../../libs");
    println!("cargo:rerun-if-changed={}", libs.display());
    let mut names: Vec<String> = std::fs::read_dir(&libs)
        .expect("read crates/ts_goport/libs")
        .map(|entry| entry.expect("read crates/ts_goport/libs").file_name())
        .filter_map(|name| name.into_string().ok())
        .filter(|name| name.starts_with("lib.") && name.ends_with(".d.ts"))
        .collect();
    let group = |name: &str| {
        let is = |start: &str| name["lib.".len()..].starts_with(start);
        if is("dom") || is("scripthost") || is("webworker.importscripts") {
            1
        } else if is("es2026") || is("esnext") {
            2
        } else if is("webworker") {
            3
        } else {
            0
        }
    };
    names.sort_by(|a, b| (group(a), a).cmp(&(group(b), b)));
    let (mut texts, mut comments) = (String::new(), Vec::new());
    let mut originals = Vec::new();
    let mut index = String::from("static PACKED_LIBS: &[(&str, usize)] = &[\n");
    let mut hashes = String::from("static LIB_HASHES: &[u128] = &[\n");
    for name in &names {
        let path = libs.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let lib = std::fs::read_to_string(path).expect("read a lib");
        writeln!(index, "    (\"libs/{name}\", {}),", lib.len()).expect("write to a String");
        let hash = xxhash_rust::xxh3::xxh3_128(lib.as_bytes());
        writeln!(hashes, "    {hash:#x},").expect("write to a String");
        take_out_comments(&lib, &mut texts, &mut comments);
        texts.push(text::END.into());
        originals.push(lib);
    }
    let packed = text_packer::pack_text(&texts, comments, 14);
    let mut unpacked = text::Texts::new(model::Reader::new(&packed), 14);
    for lib in originals {
        // Each character is in its place, or a blank is.
        let mut places = places(&lib);
        let blanked = unpacked.next(lib.len());
        assert_eq!(blanked.len(), lib.len());
        assert!(self::places(&blanked).all(|place| places.any(|other| other == place)));
    }
    write_out("libs.bin", &packed);
    write_out("libs.rs", format!("{index}];\n{hashes}];\n").as_bytes());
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

/// Appends `lib` to `out` with a `COMMENT` in place of each comment that is
/// alone on its lines. It also stands for the line break after the comment and
/// the same indentation again. `comments` gets the two numbers of the comment
/// (`text::COMMENTS`).
fn take_out_comments(lib: &str, out: &mut String, comments: &mut Vec<usize>) {
    assert!(!lib.contains(|c: char| c.is_control() && c != '\n'));
    let mut rest = lib;
    while !rest.is_empty() {
        let indent = rest.len() - rest.trim_start_matches(' ').len();
        let next_line = format!("\n{}", &rest[..indent]);
        out.push_str(&rest[..indent]);
        rest = &rest[indent..];
        while let Some((comment, after)) = split_comment(rest)
            && let Some(after) = after.strip_prefix(&next_line)
        {
            let lines = comment.matches('\n').count() + 1;
            let wide = comment.len() - comment.encode_utf16().count();
            assert!(lines < 32);
            comments.extend([lines + 32 * wide, comment.len() + 1 - 2 * wide]);
            out.push(text::COMMENT.into());
            rest = after;
        }
        let (line, after) = rest.split_at(rest.find('\n').map_or(rest.len(), |i| i + 1));
        out.push_str(line);
        rest = after;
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

/// Packs the messages of the generated catalogs (`catalog_source.rs`): one list
/// of their codes and kinds, and the texts, at most 256 in each pack. A run that
/// prints one message, such as `--version`, then unpacks 17 KB of texts and not
/// 154 KB (0.5 ms). The parts add 7 KB to the packs.
///
/// A wasm build has the texts in one pack, as texts of 64 messages. A run
/// unpacks them up to the last one that it reads.
/// A list of texts that `packed::TextList` reads.
struct TextList {
    /// The lists with a lower rank come first in the pack for wasm: a read of a
    /// list unpacks the lists before it too.
    rank: usize,
    /// The texts, each ended by U+001F.
    texts: String,
}

impl TextList {
    fn new<'a>(rank: usize, texts: impl IntoIterator<Item = &'a str>) -> Self {
        let texts = texts.into_iter().map(|text| format!("{text}\u{1f}"));
        Self {
            rank,
            texts: texts.collect(),
        }
    }
}

/// Packs the lists of texts, and writes the static of each one.
fn pack_text_lists() {
    // `--version`, the last line of a run with errors, and some frequent
    // errors. Then what the checker reads for some errors, the other messages
    // of the command line, the other errors, and what few runs read.
    const FIRST: [u32; 9] = [6029, 6217, 2322, 2304, 2554, 2741, 7006, 1005, 18048];
    const CHECKER: usize = FIRST.len();
    const RARE: usize = CHECKER + 3;
    let rank = |messages: &[SourceMessage]| {
        let has = |code| messages.iter().any(|message| message.code == code);
        let first = FIRST.into_iter().position(has);
        first.unwrap_or(CHECKER + if messages[0].code / 1000 == 6 { 1 } else { 2 })
    };

    let per_list = if is_wasm() { 64 } else { 256 };
    let mut statics = Vec::new();
    let (mut codes, mut last) = (Vec::new(), 0);
    for (name, catalog) in [
        ("TYPESCRIPT_MESSAGES", "catalog.rs"),
        ("EFFECT_MESSAGES", "effect_catalog.rs"),
    ] {
        let messages = catalog_messages(&read_text(&format!("diagnostics/{catalog}")));
        for message in &messages {
            assert!(message.code < 1 << 19, "a message code has 19 bits");
            write_int(&mut codes, (message.code - last) << 5 | message.kind);
            last = message.code;
        }
        let lists = messages.chunks(per_list).map(|messages| {
            let texts = messages.iter().map(|message| message.text.as_str());
            TextList::new(rank(messages), texts)
        });
        statics.push((name, lists.collect()));
    }
    write_out("message_codes.bin", &codes);

    let mut add = |name, rank, texts: &[&str]| {
        statics.push((name, vec![TextList::new(rank, texts.iter().copied())]));
    };
    use unicode_property_names::*;
    rerun_if_changed("frontend/scanner/unicode_property_names.rs");
    add(
        "BINARY_UNICODE_PROPERTIES",
        CHECKER,
        BINARY_UNICODE_PROPERTIES,
    );
    add("SCRIPT_VALUES", CHECKER, SCRIPT_VALUES);
    add("GENERAL_CATEGORY_VALUES", CHECKER, GENERAL_CATEGORY_VALUES);
    let features = read_text("checker/feature_map.txt");
    let features = features.lines().filter(|line| !line.starts_with('#'));
    add("FEATURE_MAP", CHECKER, &features.collect::<Vec<_>>());
    let apis = read_text("effect/rules/outdated_api_db.txt");
    let apis = apis.lines().filter(|line| line.contains('\t'));
    add("OUTDATED_APIS", RARE, &apis.collect::<Vec<_>>());
    // `pub const JsDocText: Self = Self(310);`, in the order of the numbers.
    // The names that Go starts with "JS" start with "Js" there.
    let kinds = read_text("astdata/syntax_kind.rs");
    let kinds = kinds
        .replace("JsDoc", "JSDoc")
        .replace("JsImport", "JSImport");
    let kinds = kinds.replace("JsType", "JSType");
    let kinds = kinds.lines().filter_map(|line| {
        let (name, _) = line.split_once(": Self = Self(")?;
        name.trim().strip_prefix("pub const ")
    });
    add("KIND_NAMES", RARE, &kinds.collect::<Vec<_>>());
    let per_list = format!("pub const MESSAGES_PER_LIST: usize = {per_list};\n");
    write_out(
        "text_lists.rs",
        (per_list + &pack_lists(&statics)).as_bytes(),
    );
}

/// Writes the packs of the lists. Gives the Rust text of their statics: a list,
/// or an array of the lists of messages.
fn pack_lists(statics: &[(&str, Vec<TextList>)]) -> String {
    let lists: Vec<&TextList> = statics.iter().flat_map(|(_, lists)| lists).collect();
    let mut order: Vec<usize> = (0..lists.len()).collect();
    order.sort_by_key(|&i| lists[i].rank);
    if is_wasm() {
        let mut texts = String::new();
        for &i in &order {
            texts += &lists[i].texts;
            texts.push(text::END.into());
        }
        let packed = text_packer::pack_text(&texts, Vec::new(), 13);
        let mut unpacked = text::Texts::new(model::Reader::new(&packed), 13);
        for &i in &order {
            assert_eq!(unpacked.next(0), lists[i].texts);
        }
        write_out("text_lists.bin", &packed);
    }

    let mut packs = lists.iter().enumerate().map(|(i, list)| {
        let packed = if is_wasm() {
            let place = order.iter().position(|&other| other == i);
            place.expect("each list has a place").to_string()
        } else {
            write_out(&format!("text_list_{i}.bin"), &pack(list.texts.as_bytes()));
            format!("include_bytes!(concat!(env!(\"OUT_DIR\"), \"/text_list_{i}.bin\"))")
        };
        format!("TextList::new({packed})")
    });
    let mut out = String::new();
    for (name, lists) in statics {
        let packs: Vec<String> = packs.by_ref().take(lists.len()).collect();
        let packs = packs.join(",\n    ");
        out += &if name.ends_with("MESSAGES") {
            let len = lists.len();
            format!("pub static {name}: [TextList; {len}] = [\n    {packs},\n];\n")
        } else {
            format!("pub static {name}: TextList = {packs};\n")
        };
    }
    out
}

fn pack_unicode_tables() {
    use identifier_tables::{
        UNICODE_CASE_IGNORABLE_RANGES, UNICODE_CASED_RANGES, UNICODE_ES_NEXT_IDENTIFIER_PART,
        UNICODE_ES_NEXT_IDENTIFIER_START,
    };
    use unicode_tables::{
        CASE_ORBIT, CASE_RANGES, CATEGORIES, CATEGORY_ALIASES, FOLD_CATEGORY, FOLD_SCRIPT, SCRIPTS,
    };
    rerun_if_changed("gostd/unicode_tables.rs");
    rerun_if_changed("scanner_util/identifier_tables.rs");
    let mut out = Vec::new();
    // Every other category is a union of categories with two-letter names.
    let categories = CATEGORIES.iter().copied();
    let categories = categories.filter(|&(name, _)| name.len() == 2 && name != "LC");
    let (names, category_of) = partition(categories);
    write_partition(&mut out, &names, &category_of);
    // In the order of `unicode::Property`, with the categories that have few
    // exceptions.
    let properties: [(_, &[&str]); 4] = [
        (UNICODE_ES_NEXT_IDENTIFIER_START, &["L", "Nl"]),
        (
            UNICODE_ES_NEXT_IDENTIFIER_PART,
            &["L", "Nl", "Mn", "Mc", "Nd", "Pc"],
        ),
        (UNICODE_CASED_RANGES, &["Lu", "Ll", "Lt"]),
        (
            UNICODE_CASE_IGNORABLE_RANGES,
            &["Mn", "Me", "Cf", "Lm", "Sk"],
        ),
    ];
    write_int(&mut out, properties.len());
    for (table, prefixes) in properties {
        let mut in_table = vec![false; category_of.len()];
        for r in code_points(table.iter().copied()) {
            in_table[r as usize] = true;
        }
        let has = |set: usize| {
            prefixes
                .iter()
                .any(|&prefix| names[set].starts_with(prefix))
        };
        let categories = (0..names.len()).filter(|&set| has(set));
        write_int(&mut out, categories.map(|set| 1_u32 << set).sum::<u32>());
        let exceptions = (0..category_of.len()).filter(|&r| in_table[r] != has(category_of[r]));
        write_ranges(&mut out, &runs(exceptions.map(|r| r as u32)));
    }
    write_out("unicode.bin", &pack(&out));

    let mut out = Vec::new();
    let (names, script_of) = partition(SCRIPTS.iter().copied());
    write_partition(&mut out, &names, &script_of);
    write_int(&mut out, FOLD_CATEGORY.len() + FOLD_SCRIPT.len());
    for (name, table) in FOLD_CATEGORY.iter().chain(FOLD_SCRIPT) {
        write_text(&mut out, name);
        write_ranges(&mut out, &runs(code_points(range_table(table))));
    }
    write_int(&mut out, CATEGORY_ALIASES.len());
    for (alias, category) in CATEGORY_ALIASES {
        write_text(&mut out, alias);
        write_text(&mut out, category);
    }
    write_out("scripts.bin", &pack(&out));

    let mut out = Vec::new();
    let ranges: Vec<_> = CASE_RANGES.iter().map(|&(lo, hi, _)| (lo, hi)).collect();
    write_ranges(&mut out, &ranges);
    for (_, _, [upper, lower, _title]) in CASE_RANGES {
        for delta in [upper, lower] {
            write_signed(&mut out, *delta);
        }
    }
    write_int(&mut out, CASE_ORBIT.len());
    for &(from, to) in CASE_ORBIT {
        write_int(&mut out, from);
        write_int(&mut out, to);
    }
    write_out("case_tables.bin", &out);
}

/// The names of `sets`, after "" for a code point that is in none, and which of
/// them has each code point.
fn partition<'a>(
    sets: impl Iterator<Item = (&'a str, &'a RangeTable)>,
) -> (Vec<&'a str>, Vec<usize>) {
    let mut names = vec![""];
    let mut set_of = vec![0; 0x11_0000];
    for (name, table) in sets {
        for r in code_points(range_table(table)) {
            assert_eq!(set_of[r as usize], 0, "{r:#x} is in {name} and another set");
            set_of[r as usize] = names.len();
        }
        names.push(name);
    }
    (names, set_of)
}

/// Writes the names, and the runs of code points in one set: the sets of all
/// runs, and then their lengths.
fn write_partition(out: &mut Vec<u8>, names: &[&str], set_of: &[usize]) {
    write_int(out, names.len());
    for name in names {
        write_text(out, name);
    }
    let runs: Vec<&[usize]> = set_of.chunk_by(|a, b| a == b).collect();
    write_int(out, runs.len());
    for run in &runs {
        write_int(out, run[0]);
    }
    for run in &runs {
        write_int(out, run.len());
    }
}

/// Packs what `special_casing_mapping` in `src/scanner_util.rs` needs beside
/// the case mapping of `src/gostd/unicode.rs`.
fn pack_js_case_tables() {
    use js_case_tables::{CASE_RANGES, SPECIAL_CASE_MAPPINGS, UPPER_LOWER};
    rerun_if_changed("scanner_util/js_case_tables.rs");
    // The mapping of each code point to lower and to upper case.
    let js = CASE_RANGES
        .iter()
        .map(|&(lo, hi, lower, upper)| (lo, hi, [lower, upper]));
    let js = case_mappings(js, UPPER_LOWER);
    let go = unicode_tables::CASE_RANGES.iter();
    let go = go.map(|&(lo, hi, [upper, lower, _title])| (lo, hi, [lower, upper]));
    let mut go = case_mappings(go, unicode_tables::UPPER_LOWER);
    for (code, ..) in SPECIAL_CASE_MAPPINGS {
        go.remove(code);
    }
    for (code, mapping) in &js {
        assert_eq!(go.get(code), Some(mapping), "the case of {code:#x}");
    }
    let mut out = Vec::new();
    // Go's table for JavaScript is older than its other one.
    let newer = go.keys().copied().filter(|code| !js.contains_key(code));
    write_ranges(&mut out, &runs(newer));
    write_int(&mut out, SPECIAL_CASE_MAPPINGS.len());
    for &(code, lower, upper) in SPECIAL_CASE_MAPPINGS {
        write_int(&mut out, code);
        write_text(&mut out, lower);
        write_text(&mut out, upper);
    }
    write_out("js_case.bin", &pack(&out));
}

/// The code points that `ranges` maps to another one, with the lower and the
/// upper case of each. In a range with the delta `upper_lower` the two cases
/// take turns.
fn case_mappings(
    ranges: impl Iterator<Item = (u32, u32, [i32; 2])>,
    upper_lower: i32,
) -> BTreeMap<u32, [u32; 2]> {
    let mut mappings = BTreeMap::new();
    for (lo, hi, deltas) in ranges {
        for code in lo..=hi {
            let upper = lo + (code - lo & !1);
            let mapping = if deltas[0] == upper_lower {
                [upper + 1, upper]
            } else {
                deltas.map(|delta| code.wrapping_add_signed(delta))
            };
            if mapping != [code; 2] {
                mappings.insert(code, mapping);
            }
        }
    }
    mappings
}

fn pack_locale_tables() {
    use locale_tables::*;
    rerun_if_changed("locale/tables.rs");
    let mut out = Vec::new();
    for table in [
        LANG,
        SCRIPT,
        REGION_ISO,
        LANG_NO_INDEX,
        ALT_LANG_ISO3,
        ALT_REGION_ISO3,
        SUPPRESS_SCRIPT,
    ] {
        write_bytes(&mut out, table);
    }
    write_rows(&mut out, ALIAS_MAP, |&(from, to)| [from, to]);
    write_rows(&mut out, ALIAS_TYPES, |&kind| [kind as u16]);
    write_rows(&mut out, M49, |&code| [code as u16]);
    write_rows(&mut out, FROM_M49, |&code| [code]);
    write_rows(&mut out, M49_INDEX, |&index| [index]);
    write_int(&mut out, VARIANT_INDEX.len());
    for &(variant, index) in VARIANT_INDEX {
        write_text(&mut out, variant);
        write_int(&mut out, index);
    }
    write_out("locale_parse.bin", &pack(&out));

    let mut out = Vec::new();
    write_bytes(&mut out, REGION_INCLUSION);
    write_bytes(&mut out, REGION_TO_GROUPS);
    write_rows(&mut out, LIKELY_SCRIPT, |&(a, b)| [a, b]);
    for table in [
        LIKELY_LANG,
        LIKELY_LANG_LIST,
        LIKELY_REGION,
        LIKELY_REGION_LIST,
    ] {
        write_rows(&mut out, table, |&(a, b, flags)| [a, b, flags.into()]);
    }
    write_rows(&mut out, LIKELY_REGION_GROUP, |&(a, b, c)| [a, b, c]);
    write_rows(&mut out, MATCH_LANG, |&(a, b, distance, oneway)| {
        [a, b, distance.into(), oneway.into()]
    });
    write_rows(&mut out, MATCH_SCRIPT, |&(a, b, c, d, distance)| {
        [a, b, c.into(), d.into(), distance.into()]
    });
    write_out("locale_match.bin", &pack(&out));

    pack_known_subtags();
}

/// Packs the subtags that Go knows, for `src/locale/valid.rs`: the languages,
/// the scripts and the regions as numbers, and the variants in Go's order.
fn pack_known_subtags() {
    use locale_tables::*;
    /// `number` of `src/locale/valid.rs`. Some rows are not a code.
    fn number(code: &[u8]) -> Option<u32> {
        let digit = |byte: &u8| (byte | 32).checked_sub(b'a').filter(|&digit| digit < 26);
        let mut code = code.iter();
        code.try_fold(2, |n, byte| Some(n * 26 + u32::from(digit(byte)?)))
    }
    fn write_codes(out: &mut Vec<u8>, codes: impl IntoIterator<Item = u32>) {
        let mut codes: Vec<u32> = codes.into_iter().collect();
        codes.sort_unstable();
        codes.dedup();
        write_ranges(out, &runs(codes));
    }
    // A row has a code of two letters and the end of its code of three letters.
    // A language without the short code has all three letters and a 0.
    let long = |row: &[u8]| number(&[row[0], row[2], row[3]]);
    let mut out = Vec::new();

    let rows = LANG.chunks(4).flat_map(|row| {
        let first = if row[3] == 0 { &row[..3] } else { &row[..2] };
        [number(first), long(row)]
    });
    let more = ALT_LANG_ISO3.chunks(4).map(|row| number(&row[..3]));
    let others = (0..26 * 26 * 26).filter(|&n| LANG_NO_INDEX[n / 8] >> (n % 8) & 1 != 0);
    let others = others.map(|n| 2 * 26 * 26 * 26 + n as u32);
    write_codes(&mut out, rows.chain(more).flatten().chain(others));

    write_codes(&mut out, SCRIPT.chunks(4).filter_map(number));

    let rows = REGION_ISO.chunks(4);
    let rows = rows.flat_map(|row| [number(&row[..2]), long(row)]);
    let more = ALT_REGION_ISO3.chunks(3).map(number);
    let digits = M49_INDEX.windows(2).enumerate().flat_map(|(i, range)| {
        let rows = &FROM_M49[range[0].into()..range[1].into()];
        rows.iter()
            .map(move |row| i as u32 * 128 + u32::from(row >> 9))
    });
    write_codes(&mut out, rows.chain(more).flatten().chain(digits));

    let mut variants = VARIANT_INDEX.to_vec();
    variants.sort_by_key(|&(_, index)| index);
    let variants: Vec<&str> = variants.iter().map(|&(variant, _)| variant).collect();
    write_text(&mut out, &variants.join(" "));
    write_out("known_subtags.bin", &pack(&out));
}

/// The entries `(lo, hi, stride)` of a Go `RangeTable`.
fn range_table(table: &RangeTable) -> impl Iterator<Item = (u32, u32, u32)> {
    let r16 = table.r16.iter();
    r16.map(|&(lo, hi, stride)| (lo.into(), hi.into(), stride.into()))
        .chain(table.r32.iter().copied())
}

fn code_points(table: impl Iterator<Item = (u32, u32, u32)>) -> impl Iterator<Item = u32> {
    table.flat_map(|(lo, hi, stride)| (lo..=hi).step_by(stride as usize))
}

fn pack_norm_tables() {
    let tables = |form: &str| {
        let names = ["values", "index", "sparse_values", "sparse_offset"];
        let tables = names.map(|name| read_source(&format!("gostd/data/norm_{form}_{name}.bin")));
        tables.concat()
    };
    let mut nfc = tables("nfc");
    nfc.extend(read_source("gostd/data/norm_decomps.bin"));
    write_out("norm_nfc.bin", &pack(&nfc));
    write_out("norm_nfkc.bin", &pack(&tables("nfkc")));
}

/// The path of file `path` of `crates/ts_goport/src`. A change of the file
/// runs this script again.
fn rerun_if_changed(path: &str) -> PathBuf {
    let path = PathBuf::from(env("CARGO_MANIFEST_DIR"))
        .join("../../src")
        .join(path);
    println!("cargo:rerun-if-changed={}", path.display());
    path
}

/// The file `path` of `crates/ts_goport/src`.
fn read_source(path: &str) -> Vec<u8> {
    let path = rerun_if_changed(path);
    std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// The text file `path` of `crates/ts_goport/src`.
fn read_text(path: &str) -> String {
    String::from_utf8(read_source(path)).expect("a source file is UTF-8")
}

fn write_out(name: &str, data: &[u8]) {
    std::fs::write(PathBuf::from(env("OUT_DIR")).join(name), data).expect("write to OUT_DIR");
}

/// Writes a number as `packed::Reader::int` reads it: LEB128.
fn write_int(out: &mut Vec<u8>, n: impl TryInto<u32>) {
    let mut n = n
        .try_into()
        .unwrap_or_else(|_| panic!("a number under 2^32"));
    while n > 0x7F {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Writes a number as `packed::Reader::signed` reads it.
fn write_signed(out: &mut Vec<u8>, n: i32) {
    write_int(out, n.unsigned_abs() << 1 | u32::from(n < 0));
}

/// Writes a table as `packed::Reader::rows` reads it.
fn write_rows<T, const N: usize>(out: &mut Vec<u8>, table: &[T], row: impl Fn(&T) -> [u16; N]) {
    write_int(out, table.len());
    for column in 0..N {
        for entry in table {
            write_int(out, row(entry)[column]);
        }
    }
}

/// Writes a text as `packed::Reader::text` reads it.
fn write_text(out: &mut Vec<u8>, text: &str) {
    write_bytes(out, text.as_bytes());
}

/// Writes bytes as `packed::Reader::bytes` reads them.
fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    write_int(out, bytes.len());
    out.extend(bytes);
}

/// The ranges (first, last) of sorted `numbers`.
fn runs(numbers: impl IntoIterator<Item = u32>) -> Vec<(u32, u32)> {
    let numbers: Vec<u32> = numbers.into_iter().collect();
    let runs = numbers.chunk_by(|a, b| a + 1 == *b);
    runs.map(|run| (run[0], run[run.len() - 1])).collect()
}

/// Writes sorted ranges (first, last) as `packed::Reader::ranges` reads them.
fn write_ranges(out: &mut Vec<u8>, ranges: &[(u32, u32)]) {
    write_int(out, ranges.len());
    let mut end = 0;
    for &(first, last) in ranges {
        write_int(out, first - end);
        write_int(out, last - first);
        end = last;
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"))
}

/// `data` as `packed::unpack_bytes` reads it on the target: its size (4 bytes,
/// little endian) and its pack.
fn pack(data: &[u8]) -> Vec<u8> {
    let size = u32::try_from(data.len()).expect("data under 4 GB");
    let mut packed = size.to_le_bytes().to_vec();
    packed.extend(if is_wasm() {
        text_packer::pack_bytes(data)
    } else {
        miniz_oxide::deflate::compress_to_vec(data, 10)
    });
    packed
}
