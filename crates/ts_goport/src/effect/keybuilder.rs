//! Port of Effect-TS/tsgo `internal/keybuilder`: the deterministic keys of
//! service, tag and error declarations.

use crate::effect::etscore::KeyPattern;
use crate::effect::typeparser::*;
use crate::gostd::strings;
use crate::prelude::*;

// Go: keybuilder/keybuilder.go Cyrb53
/// Cyrb53 computes a fast non-cryptographic hash of the input string,
/// producing a 16-character zero-padded hex string from two uint32 halves.
/// This is a Go port of the cyrb53 function from the reference TS implementation.
pub fn cyrb53(str: &str) -> String {
    let mut h1: u32 = 0xdead_beef;
    let mut h2: u32 = 0x41c6_ce57;

    for &b in str.as_bytes() {
        let ch = u32::from(b);
        h1 = imul(h1 ^ ch, 2_654_435_761);
        h2 = imul(h2 ^ ch, 1_597_334_677);
    }

    h1 = imul(h1 ^ (h1 >> 16), 2_246_822_507);
    h1 ^= imul(h2 ^ (h2 >> 13), 3_266_489_909);
    h2 = imul(h2 ^ (h2 >> 16), 2_246_822_507);
    h2 ^= imul(h1 ^ (h1 >> 13), 3_266_489_909);

    format!("{h2:08x}{h1:08x}")
}

// Go: keybuilder/keybuilder.go imul
/// imul emulates JavaScript's Math.imul: 32-bit integer multiplication
/// that discards overflow (keeps only the lower 32 bits).
fn imul(a: u32, b: u32) -> u32 {
    a.wrapping_mul(b)
}

// Go: keybuilder/keybuilder.go CreateString
/// CreateString computes the expected key string for a class declaration.
/// It takes the source file name, package name, package directory, class name,
/// and target category, and returns the expected key string using the first
/// matching key pattern. Returns empty string if no pattern matches.
pub fn create_string(
    source_file_name: &str,
    package_name: &str,
    package_directory: &str,
    class_name: &str,
    target: &str,
    key_patterns: &[KeyPattern],
) -> String {
    let Some(pattern) = key_patterns.iter().find(|p| p.target == target) else {
        return String::new();
    };

    // The file name without its extension. A file "index" has the name of
    // its directory.
    let name = source_file_name.rsplit('/').next().unwrap_or_default();
    let name = name.rsplit_once('.').map_or(name, |(name, _)| name);
    let is_index = strings::to_lower(name) == "index";
    let name = if is_index { "" } else { name };

    // The directory below the one of the package.
    let directory = crate::frontend::tspath::get_directory_path(source_file_name);
    let Some(directory) = directory.strip_prefix(package_directory) else {
        return String::new();
    };
    let slash = if directory.ends_with('/') { "" } else { "/" };
    let directory = [directory, slash].concat();
    let directory = directory.strip_prefix('/').unwrap_or(&directory);
    let mut folders = pattern.skip_leading_path.iter().flatten();
    let below = folders.find_map(|folder| directory.strip_prefix(folder));
    let (package_name, directory, name) = match pattern.pattern {
        "package-identifier" => (package_name, "", name),
        "identifier" => ("", "", ""),
        // "default" and "default-hashed"
        _ => (package_name, below.unwrap_or(directory), name),
    };

    let same = crate::fswatch::pathcompare::equal_fold(name, class_name);
    let class_name = if same { "" } else { class_name };
    let mut key = String::new();
    for part in [package_name, directory, name, class_name] {
        let part = part.strip_prefix('/').unwrap_or(part);
        let part = part.strip_suffix('/').unwrap_or(part);
        if !part.trim().is_empty() {
            key += if key.is_empty() { "" } else { "/" };
            key += part;
        }
    }
    if pattern.pattern == "default-hashed" {
        return cyrb53(&key);
    }
    key
}
