//! The wasm module has the libs without most of their comments (`Comments` of
//! `parts/goport_util/build.rs`). This puts blanks in place of the comments.
//! build.rs uses it too, to check each pack that it makes.
// PORT: not in Go.

/// The texts of a pack, one after the other. `count` is the number of
/// comments that build.rs took out. The blanks for a comment have its size, its
/// number of line breaks and its number of UTF-16 units, so what follows them
/// keeps its position, line and column.
pub fn put_blanks(pack: &[u8], count: usize) -> String {
    let (comments, texts) = pack.split_at(4 * count);
    let mut out = Vec::with_capacity(pack.len());
    for (i, part) in texts.split(|&byte| byte == 1).enumerate() {
        if let Some(i) = i.checked_sub(1) {
            let [lines, low, high, wide] =
                [0, 1, 2, 3].map(|plane| usize::from(comments[plane * count + i]));
            let indent = out.iter().rev().take_while(|&&byte| byte == b' ').count();
            let end = out.len() + low + (high << 8);
            for _ in 0..wide {
                out.extend("\u{a0}".bytes());
            }
            out.resize(end - lines, b' ');
            // The line break after the comment, and the indentation again.
            out.resize(end + 1, b'\n');
            out.resize(end + 1 + indent, b' ');
        }
        out.extend_from_slice(part);
    }
    String::from_utf8(out).expect("the libs are UTF-8")
}
