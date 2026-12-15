//! Port of Effect-TS/tsgo `internal/typeparser/reconstruct.go`.

use crate::effect::typeparser::*;
use crate::prelude::*;

// Go: typeparser/reconstruct.go nodeText
/// nodeText extracts the source text of a node from the source file.
pub fn node_text(sf: Node, node: Node) -> String {
    if node.is_nil() || sf.is_nil() {
        return String::new();
    }
    let text = source_file_text(sf);
    let pos = node.pos();
    let end = node.end();
    if pos >= 0 && end >= pos && end as usize <= text.len() {
        return go_cut_slice(&text, pos as usize, end as usize).into_owned();
    }
    String::new()
}
