//! The messages of the generated diagnostic catalogs
//! (`src/diagnostics/catalog.rs` and `effect_catalog.rs`), for `build.rs`.
//! The tests in `src/diagnostics/mod.rs` check them against the catalogs.

pub struct SourceMessage {
    pub code: u32,
    /// The category (2 bits) and the three flags of a `Message`.
    pub kind: u32,
    pub text: String,
}

/// The messages in the catalog source `source`, in catalog order. Each
/// `Message::catalog(` call has its arguments on their own lines: the code, the
/// category, the key, the text and three flags. The generators escape only `"`,
/// `\\` and line feeds.
pub fn catalog_messages(source: &str) -> Vec<SourceMessage> {
    let mut messages = Vec::new();
    let mut lines = source.lines().map(|line| line.trim().trim_end_matches(','));
    while let Some(line) = lines.next() {
        if line != "Message::catalog(" {
            continue;
        }
        let mut argument = || lines.next().expect("a catalog message has 7 arguments");
        let code = argument().replace('_', "");
        let category = argument();
        let categories = ["Warning", "Error", "Suggestion", "Message"];
        let category = categories
            .iter()
            .position(|&name| category.strip_prefix("Category::") == Some(name));
        let _key = argument();
        let text = argument();
        let mut kind = category.expect("a catalog message has a category") as u32;
        for flag in 2..5 {
            let is_set: bool = argument().parse().expect("a catalog flag is a bool");
            kind |= u32::from(is_set) << flag;
        }
        messages.push(SourceMessage {
            code: code.parse().expect("a catalog code is a number"),
            kind,
            text: string_literal(text),
        });
    }
    messages
}

fn string_literal(literal: &str) -> String {
    let literal = literal
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'));
    let mut text = String::new();
    let mut chars = literal.expect("a catalog text is a string literal").chars();
    while let Some(c) = chars.next() {
        text.push(match c {
            '\\' => match chars.next() {
                Some(c @ ('"' | '\\')) => c,
                Some('n') => '\n',
                other => panic!("escape {other:?} in a catalog text"),
            },
            c => c,
        });
    }
    text
}
