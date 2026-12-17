//! Port of Go `api/encoder/decoder.go`: rebuilds AST nodes from the binary
//! format that `encoder.rs` writes.
//!
//! PORT notes for the whole file:
//! - Go `int` is 64-bit. The decoder reads offsets and node indices from
//!   untrusted `uint32` fields, so Go `int` is `i64` here and keeps Go's range
//!   checks (`readLE32` returns 0 out of range; a bad index panics in both).
//! - Go `nodeArena` and `allocNodeSlice` batch-allocate the node slices. Here
//!   each slice is its own `Vec`.

use crate::api::encoder::prelude::*;

use crate::frontend::parser::{ExternalModuleIndicatorOptions, SourceFileParseOptions};
use crate::frontend::tspath::Path;
use crate::gostd::errors;
use crate::scanner_util::{go_string_from_bytes, go_value_from_bytes};

// Go: api/encoder/decoder.go:14 astDecoder
/// astDecoder reconstructs real *ast.Node objects from binary-encoded data.
pub struct AstDecoder<'d> {
    pub raw: &'d [u8],
    pub str_table: u32,
    pub str_data: u32,
    pub ext_data: u32,
    pub node_off: u32,
    pub node_count: i64,
    pub factory: NodeFactory,
    pub child_buf: Vec<i64>,
    /// Single Go string covering all string data; substrings are zero-alloc slices.
    // PORT: the raw bytes; `get_string` makes each substring.
    pub all_string_data: &'d [u8],
    // Results
    pub nodes: Vec<Node>,
    pub node_lists: Vec<NodeList>,
}

// Go: api/encoder/decoder.go:34 DecodeSourceFile
/// DecodeSourceFile decodes binary-encoded data into an *ast.SourceFile.
pub fn decode_source_file(data: &[u8]) -> Result<Node, GoError> {
    let node = decode_nodes(data)?;
    if node.kind() != SyntaxKind::SourceFile {
        return Err(errors::errorf(
            format!(
                "expected SourceFile root, got {}",
                go_kind_string(node.kind().0 as i16)
            ),
            Vec::new(),
        ));
    }
    Ok(node)
}

// Go: api/encoder/decoder.go:46 DecodeNodes
/// DecodeNodes decodes binary-encoded AST data into a tree of *ast.Node objects.
pub fn decode_nodes(data: &[u8]) -> Result<Node, GoError> {
    decode_nodes_with_callback(data, &mut |_, _| {})
}

// Go: api/encoder/decoder.go:50 DecodeNodesWithCallback
// PORT: the callback goes to `decode`, not into the decoder.
pub fn decode_nodes_with_callback(
    data: &[u8],
    on_node_decoded: &mut dyn FnMut(Node, usize),
) -> Result<Node, GoError> {
    let mut d = new_ast_decoder(data)?;
    d.decode(on_node_decoded)
}

// Go: api/encoder/decoder.go:58 newASTDecoder
pub fn new_ast_decoder(data: &[u8]) -> Result<AstDecoder<'_>, GoError> {
    if data.len() < HEADER_SIZE {
        return Err(errors::errorf(
            format!("data too short for header: {} bytes", data.len()),
            Vec::new(),
        ));
    }
    let version = data[HEADER_OFFSET_METADATA + 3];
    if version != PROTOCOL_VERSION {
        return Err(errors::errorf(
            format!("unsupported protocol version {version} (expected {PROTOCOL_VERSION})"),
            Vec::new(),
        ));
    }

    let str_table = read_le32(data, HEADER_OFFSET_STRING_OFFSETS as i64);
    let str_data = read_le32(data, HEADER_OFFSET_STRING_DATA as i64);
    let ext_data = read_le32(data, HEADER_OFFSET_EXTENDED_DATA as i64);
    let node_off = read_le32(data, HEADER_OFFSET_NODES as i64);

    let data_len = data.len() as u32;

    // Validate that all offsets are within the buffer.
    if str_table > data_len || str_data > data_len || ext_data > data_len || node_off > data_len {
        return Err(errors::errorf(
            format!("invalid AST header offsets: offsets exceed data length ({data_len})"),
            Vec::new(),
        ));
    }

    // Validate monotonic non-decreasing order of regions.
    if !(str_table <= str_data && str_data <= ext_data && ext_data <= node_off) {
        return Err(errors::errorf(
            format!(
                "invalid AST header offsets: expected strTable <= strData <= extData <= nodeOff (got {str_table}, {str_data}, {ext_data}, {node_off})"
            ),
            Vec::new(),
        ));
    }

    let mut d = AstDecoder {
        raw: data,
        str_table,
        str_data,
        ext_data,
        node_off,
        node_count: 0,
        factory: NodeFactory::new(),
        child_buf: Vec::new(),
        all_string_data: &[],
        nodes: Vec::new(),
        node_lists: Vec::new(),
    };

    d.node_count = (data.len() as i64 - d.node_off as i64) / NODE_SIZE as i64;

    // Convert entire string data region to a single Go string upfront.
    // Substringing a Go string shares the backing array, so subsequent
    // getString calls produce substrings with zero allocations.
    d.all_string_data = &data[d.str_data as usize..d.ext_data as usize];

    Ok(d)
}

impl AstDecoder<'_> {
    // Go: api/encoder/decoder.go:113 (*astDecoder).nodeField
    /// nodeField reads a uint32 field from node i at the given field offset.
    pub fn node_field(&self, i: i64, field: usize) -> u32 {
        read_le32(
            self.raw,
            self.node_off as i64 + i * NODE_SIZE as i64 + field as i64,
        )
    }

    // Go: api/encoder/decoder.go:117 (*astDecoder).getString
    // PORT: Go substrings may hold any bytes. This is their value form (see
    // `gostring`): a lone surrogate of the client is one unit.
    pub fn get_string(&self, idx: u32) -> Result<String, GoError> {
        self.get_string_bytes(idx)
            .map(|bytes| go_value_from_bytes(bytes).into_owned())
    }

    /// PORT: Go `getString(idx)` for the text of a source file. It is in the
    /// form of a file that was read, which the position map counts in.
    fn get_file_text(&self, idx: u32) -> Result<String, GoError> {
        self.get_string_bytes(idx)
            .map(|bytes| go_string_from_bytes(bytes.to_vec()))
    }

    /// PORT: the bytes of Go `getString(idx)`, for a Go `%q` of them.
    fn get_string_bytes(&self, idx: u32) -> Result<&[u8], GoError> {
        let off_base = i64::from(self.str_table) + i64::from(idx) * 4;
        if off_base + 8 > i64::from(self.str_data) {
            return Err(errors::new(format!(
                "invalid string index {idx}: offset pair exceeds string offsets section"
            )));
        }
        let start = read_le32(self.raw, off_base);
        let end = read_le32(self.raw, off_base + 4);
        self.all_string_data
            .get(start as usize..end as usize)
            .ok_or_else(|| {
                errors::new(format!(
                    "invalid string offsets for index {idx}: [{start}:{end}] exceeds string data length {}",
                    self.all_string_data.len()
                ))
            })
    }

    // Go: api/encoder/decoder.go:132 (*astDecoder).collectChildren
    /// collectChildren returns indices of direct children of node i.
    /// The returned slice is reused across calls; callers must not retain it.
    // PORT: the reused buffer moves out to the caller, which puts it back in
    // `child_buf` when it is done with it.
    pub fn collect_children(&mut self, i: i64) -> Vec<i64> {
        let mut child_buf = std::mem::take(&mut self.child_buf);
        child_buf.clear();
        if i + 1 >= self.node_count {
            return child_buf;
        }
        let first_child = i + 1;
        if self.node_field(first_child, NODE_OFFSET_PARENT) != i as u32 {
            return child_buf;
        }
        child_buf.push(first_child);
        let mut next = self.node_field(first_child, NODE_OFFSET_NEXT) as i64;
        while next != 0 {
            child_buf.push(next);
            next = self.node_field(next, NODE_OFFSET_NEXT) as i64;
        }
        child_buf
    }

    // Go: api/encoder/decoder.go:150 (*astDecoder).decode
    pub fn decode(
        &mut self,
        on_node_decoded: &mut dyn FnMut(Node, usize),
    ) -> Result<Node, GoError> {
        if self.node_count < 2 {
            return Err(errors::new("no nodes to decode"));
        }

        self.nodes = vec![Node::NIL; self.node_count as usize];
        self.node_lists = vec![NodeList::NIL; self.node_count as usize];

        // Encoded positions are UTF-16 offsets into the root source file's text.
        let position_map = self.root_position_map()?;
        // A synthesized position is negative and stays as it is.
        let position = |encoded: u32| match &position_map {
            Some(map) if encoded as i32 >= 0 => map.utf16_to_utf8(encoded as i32),
            _ => encoded as i32,
        };

        // Process bottom-up so children exist before parents.
        for i in (1..self.node_count).rev() {
            let kind = self.node_field(i, NODE_OFFSET_KIND);
            let pos = self.node_field(i, NODE_OFFSET_POS);
            let end = self.node_field(i, NODE_OFFSET_END);
            let data = self.node_field(i, NODE_OFFSET_DATA);
            let loc = TextRange::new(position(pos), position(end));
            let child_indices = self.collect_children(i);

            if kind == SYNTAX_KIND_NODE_LIST {
                let child_nodes: Vec<Node> = child_indices
                    .iter()
                    .map(|&ci| self.nodes[ci as usize])
                    .filter(|node| node.is_some())
                    .collect();
                self.node_lists[i as usize] =
                    self.factory.new_node_list_with_loc(&child_nodes, loc);
                self.child_buf = child_indices;
                continue;
            }

            let result = self.create_node(SyntaxKind(kind as u16), data, &child_indices);
            self.child_buf = child_indices;
            let node = match result {
                Ok(node) => node,
                Err(err) => {
                    return Err(errors::errorf(
                        format!(
                            "at node {i} (kind {}): {}",
                            go_kind_string(kind as i16),
                            err.error()
                        ),
                        vec![err],
                    ));
                }
            };
            let flags = NodeFlags(self.node_field(i, NODE_OFFSET_FLAGS));
            set_node_loc(node, loc);
            set_node_flags(node, flags);
            // ts#64320
            if kind == u32::from(SyntaxKind::SourceFile.0) {
                update_source_file_info(node, |source_file| {
                    source_file.is_declaration_file = flags.intersects(NodeFlags::AMBIENT);
                });
            }
            on_node_decoded(node, i as usize);
            self.nodes[i as usize] = node;
        }

        Ok(self.nodes[1])
    }

    // Go: api/encoder/decoder.go:219 (*astDecoder).rootPositionMap
    /// rootPositionMap returns the position map of the root source file's text, or nil if the
    /// root is not a source file or its UTF-16 and UTF-8 offsets are identical.
    fn root_position_map(&self) -> Result<Option<PositionMap>, GoError> {
        if self.node_field(1, NODE_OFFSET_KIND) != u32::from(SyntaxKind::SourceFile.0) {
            return Ok(None);
        }
        let data = self.node_field(1, NODE_OFFSET_DATA) & NODE_DATA_STRING_INDEX_MASK;
        let ext_off = i64::from(self.ext_data) + i64::from(data);
        let text = self.get_file_text(read_le32(self.raw, ext_off))?;
        let position_map = compute_position_map(&text);
        Ok((!position_map.is_ascii_only()).then_some(position_map))
    }

    // Go: api/encoder/decoder.go:236 (*astDecoder).getModifierList
    /// getModifierList creates a *ast.ModifierList from a child index that is a NodeList.
    pub fn get_modifier_list(&self, ci: i64) -> ModifierList {
        let nl = self.node_lists[ci as usize];
        if nl.is_nil() {
            return ModifierList::NIL;
        }
        self.factory
            .new_modifier_list_with_loc(&nl.nodes(), nl.loc())
    }
}

// Go: api/encoder/decoder.go:247 childIterator
/// childIterator helps walk through children based on a bitmask.
pub struct ChildIterator<'a> {
    indices: &'a [i64],
    pos: i64,
}

// Go: api/encoder/decoder.go:252 newChildIter
pub fn new_child_iter(indices: &[i64]) -> ChildIterator<'_> {
    ChildIterator { indices, pos: 0 }
}

impl ChildIterator<'_> {
    // Go: api/encoder/decoder.go:257 (*childIterator).next
    /// next returns the index of the next child, advancing the position.
    pub fn next(&mut self) -> i64 {
        if self.pos >= self.indices.len() as i64 {
            return 0;
        }
        let ci = self.indices[self.pos as usize];
        self.pos += 1;
        ci
    }

    // Go: api/encoder/decoder.go:267 (*childIterator).nextIf
    /// nextIf returns the index of the next child if the corresponding mask bit is set.
    pub fn next_if(&mut self, mask: u8, bit: u8) -> i64 {
        if mask & (1 << bit) == 0 {
            return 0;
        }
        self.next()
    }
}

impl AstDecoder<'_> {
    // Go: api/encoder/decoder.go:274 (*astDecoder).nodeAt
    pub fn node_at(&self, ci: i64) -> Node {
        if ci == 0 {
            return Node::NIL;
        }
        self.nodes[ci as usize]
    }

    // Go: api/encoder/decoder.go:281 (*astDecoder).nodeListAt
    pub fn node_list_at(&self, ci: i64) -> NodeList {
        if ci == 0 {
            return NodeList::NIL;
        }
        self.node_lists[ci as usize]
    }

    // Go: api/encoder/decoder.go:288 (*astDecoder).modifierListAt
    pub fn modifier_list_at(&self, ci: i64) -> ModifierList {
        if ci == 0 {
            return ModifierList::NIL;
        }
        self.get_modifier_list(ci)
    }

    // Go: api/encoder/decoder.go:295 (*astDecoder).createNode
    pub fn create_node(
        &self,
        kind: SyntaxKind,
        data: u32,
        child_indices: &[i64],
    ) -> Result<Node, GoError> {
        let data_type = data & NODE_DATA_TYPE_MASK;
        let common_data = ((data >> 24) & 0x3f) as u8;

        match data_type {
            NODE_DATA_TYPE_STRING => self.create_string_node(kind, data, common_data),
            NODE_DATA_TYPE_EXTENDED_DATA => self.create_extended_node(kind, data, child_indices),
            _ => self.create_children_node(kind, data, child_indices, common_data),
        }
    }

    // Go: api/encoder/decoder.go:309 (*astDecoder).decodeExtendedData_SourceFile
    pub fn decode_extended_data_source_file(
        &self,
        data: u32,
        child_indices: &[i64],
    ) -> Result<Node, GoError> {
        let ext_off = self.ext_data as i64 + (data & NODE_DATA_STRING_INDEX_MASK) as i64;

        let text_idx = read_le32(self.raw, ext_off);
        let file_name_idx = read_le32(self.raw, ext_off + 4);
        let path_idx = read_le32(self.raw, ext_off + 8);
        // ts#64320
        let language_variant = LanguageVariant(read_le32(self.raw, ext_off + 12) as i32);
        let script_kind = ScriptKind(read_le32(self.raw, ext_off + 16) as i32);
        let text = self.get_file_text(text_idx)?;
        let file_name = self.get_string(file_name_idx)?;
        let path = self.get_string(path_idx)?;
        // ts#64159 (Go N' api/encoder/decoder.go:270): the path is a
        // canonical path key and the file name a rooted normalized path.
        if !crate::api::try_path_key_from_canonical(&path) {
            return Err(errors::new(format!(
                "invalid source file path {}",
                crate::gostd::strconv::quote_bytes(self.get_string_bytes(path_idx)?)
            )));
        }
        // ts#64216
        if !crate::api::try_rooted_path_from_normalized(&file_name) {
            // Go `%q` of the name's bytes.
            return Err(errors::new(format!(
                "invalid source file name {}",
                crate::gostd::strconv::quote_bytes(self.get_string_bytes(file_name_idx)?)
            )));
        }

        // Recover parse options from header.
        let parse_opts = read_le32(self.raw, HEADER_OFFSET_PARSE_OPTIONS as i64);
        let opts = SourceFileParseOptions {
            file_name,
            path: Path::from(path),
            external_module_indicator_options: ExternalModuleIndicatorOptions {
                jsx: parse_opts & 1 != 0,
                force: parse_opts & 2 != 0,
            },
        };

        // Collect children: first is statements NodeList, second is EndOfFile.
        let mut stmts = NodeList::NIL;
        let mut end_of_file = Node::NIL;
        for &ci in child_indices {
            if self.node_field(ci, NODE_OFFSET_KIND) == SYNTAX_KIND_NODE_LIST {
                stmts = self.node_list_at(ci);
            } else if self.nodes[ci as usize].is_some()
                && self.nodes[ci as usize].kind() == SyntaxKind::EndOfFile
            {
                end_of_file = self.nodes[ci as usize];
            }
        }
        if end_of_file.is_nil() {
            end_of_file = self.factory.new_token(SyntaxKind::EndOfFile);
        }
        let text = FileText::new(text, /*freeable*/ true);
        let node = self
            .factory
            .new_source_file(&opts, text, stmts, end_of_file);
        // ts#64320
        update_source_file_info(node, |source_file| {
            source_file.language_variant = language_variant;
            source_file.script_kind = script_kind;
        });
        Ok(node)
    }

    // Go: api/encoder/decoder.go:417 (*astDecoder).singleChild
    pub fn single_child(&self, child_indices: &[i64]) -> Node {
        if child_indices.is_empty() {
            return Node::NIL;
        }
        self.nodes[child_indices[0] as usize]
    }

    // Go: api/encoder/decoder.go:424 (*astDecoder).singleNodeListChild
    pub fn single_node_list_child(&self, child_indices: &[i64]) -> NodeList {
        if child_indices.is_empty() {
            return NodeList::NIL;
        }
        self.node_lists[child_indices[0] as usize]
    }
}

// Go: api/encoder/decoder.go:431 readLE32
pub(super) fn read_le32(data: &[u8], offset: i64) -> u32 {
    if offset < 0 || offset + 4 > data.len() as i64 {
        return 0;
    }
    let o = offset as usize;
    u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags::ScriptKind;
    use crate::frontend::parser;

    // Go `%q` of a bad source file name quotes its bytes (decoder.go:271,
    // wrapped at :172). The encoder writes the Go bytes of the name
    // (`StringTable`); the test then makes the name relative. A byte that is
    // not valid UTF-8 is `\x..` and a real U+FDD0 stays one char.
    #[test]
    fn a_bad_file_name_is_quoted_from_its_go_bytes() {
        let go_name: &[u8] = b"/x\xff\xef\xb7\x90\xef\xb7\x90.ts";
        let name = go_string_from_bytes(go_name.to_vec());
        let file = parser::parse_source_file(
            &SourceFileParseOptions {
                file_name: name.clone(),
                path: Path::from(name),
                ..Default::default()
            },
            "let x = 1;",
            ScriptKind::TS,
        );
        let (mut buf, _) = crate::api::encoder::encode_source_file(file.root).expect("encode");
        let at = buf
            .windows(go_name.len())
            .position(|bytes| bytes == go_name)
            .expect("the name's Go bytes in the string data");
        buf[at] = b'_';
        assert_eq!(
            decode_source_file(&buf).expect_err("a bad name").error(),
            r#"at node 1 (kind KindSourceFile): invalid source file name "_x\xff\ufdd0\ufdd0.ts""#
        );
    }
}
