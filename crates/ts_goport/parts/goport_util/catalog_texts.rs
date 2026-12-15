//! The message texts of the generated diagnostic catalogs
//! (`src/diagnostics/catalog.rs` and `effect_catalog.rs`), for `build.rs`.
//! The tests in `src/diagnostics/mod.rs` check them against the catalogs.

/// The code and the text of each message in the catalog source `source`, in
/// catalog order. Each `Message::catalog(` call has its arguments on their own
/// lines; the code is the first and the text is the fourth. The generators
/// escape only `"`, `\\` and line feeds.
pub fn catalog_texts(source: &str) -> Vec<(u32, String)> {
    let mut texts = Vec::new();
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        if line.trim() != "Message::catalog(" {
            continue;
        }
        let code = lines
            .next()
            .and_then(|line| {
                line.trim()
                    .trim_end_matches(',')
                    .replace('_', "")
                    .parse()
                    .ok()
            })
            .expect("a catalog code is a number");
        let literal = lines
            .nth(2)
            .and_then(|line| line.trim().strip_prefix('"')?.strip_suffix("\","))
            .expect("a catalog text is a string literal");
        let mut text = String::new();
        let mut chars = literal.chars();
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
        texts.push((code, text));
    }
    texts
}
