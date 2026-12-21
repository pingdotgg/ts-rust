//! Port of Go `api/encoder/encoder.go`: the binary AST encoder.
//!
//! PORT notes for the whole file:
//! - Go `int` byte lengths and offsets are `usize` (they index byte buffers).
//! - Go `appendUint32s` and the msgpack writers return the grown slice; here
//!   they append to a `&mut Vec<u8>` in place.
//! - Go walks the tree with a `NodeVisitor` that returns each node as it is.
//!   Here the walk is a loop over `Node::child_fields_in_encoding_order`.

use crate::api::encoder::prelude::*;

use crate::ast::source_file_ls::{SourceFileDataKey, new_source_file_data_key};
use crate::frontend::core_binarysearch::binary_search_unique_func;
use crate::frontend::parser::ExternalModuleIndicatorOptions;
use crate::scanner_util::contains_go_string_marker;
use goport_cell::once::{LazyLock, OnceLock};
use std::cell::LazyCell;
use std::sync::Arc;
use xxhash_rust::xxh3::xxh3_128;

// Go: api/encoder/encoder.go:16 init
// PORT: the Go `init()` guard is a compile-time assertion.
const _: () = assert!(
    SyntaxKind::LAST_UNARY_OPERATOR.0 <= 0x3f,
    "KindLastUnaryOperator exceeds the 6-bit commonData capacity (max 63)"
);

// Go: api/encoder/encoder.go:21 NodeOffsetKind ... NodeSize
pub const NODE_OFFSET_KIND: usize = 0;
pub const NODE_OFFSET_POS: usize = 4;
pub const NODE_OFFSET_END: usize = 8;
pub const NODE_OFFSET_NEXT: usize = 12;
pub const NODE_OFFSET_PARENT: usize = 16;
pub const NODE_OFFSET_DATA: usize = 20;
pub const NODE_OFFSET_FLAGS: usize = 24;
/// NodeSize is the number of bytes that represents a single node in the encoded format.
pub const NODE_SIZE: usize = 28;

// Go: api/encoder/encoder.go:33 NodeDataTypeChildren ...
pub const NODE_DATA_TYPE_CHILDREN: u32 = 0 << 30;
pub const NODE_DATA_TYPE_STRING: u32 = 1 << 30;
pub const NODE_DATA_TYPE_EXTENDED_DATA: u32 = 2 << 30;

// Go: api/encoder/encoder.go:39 NodeDataTypeMask ...
pub const NODE_DATA_TYPE_MASK: u32 = 0xc0_00_00_00;
pub const NODE_DATA_CHILD_MASK: u32 = 0x00_00_00_ff;
pub const NODE_DATA_STRING_INDEX_MASK: u32 = 0x00_ff_ff_ff;

// Go: api/encoder/encoder.go:47 SyntaxKindNodeList
pub const SYNTAX_KIND_NODE_LIST: u32 = u32::MAX;

// Go: api/encoder/encoder.go:49 HeaderOffsetMetadata ... HeaderSize
pub const HEADER_OFFSET_METADATA: usize = 0;
pub const HEADER_OFFSET_HASH_LO0: usize = 4;
pub const HEADER_OFFSET_HASH_LO1: usize = 8;
pub const HEADER_OFFSET_HASH_HI0: usize = 12;
pub const HEADER_OFFSET_HASH_HI1: usize = 16;
pub const HEADER_OFFSET_PARSE_OPTIONS: usize = 20;
pub const HEADER_OFFSET_STRING_OFFSETS: usize = 24;
pub const HEADER_OFFSET_STRING_DATA: usize = 28;
pub const HEADER_OFFSET_EXTENDED_DATA: usize = 32;
pub const HEADER_OFFSET_STRUCTURED_DATA: usize = 36;
pub const HEADER_OFFSET_NODES: usize = 40;
// ts#64434: source file ID and lease ID (uint64 each) and the binder data
// offset.
pub const HEADER_OFFSET_SOURCE_FILE_ID: usize = 44;
pub const HEADER_OFFSET_SOURCE_FILE_LEASE: usize = 52;
pub const HEADER_OFFSET_BINDER_DATA: usize = 60;
pub const HEADER_SIZE: usize = 64;

// Go: api/encoder/encoder.go:71 ProtocolVersion
// ts#63957: 7 -> 8. ts#64434: 8 -> 9.
pub const PROTOCOL_VERSION: u8 = 9;

// Source File Binary Format
// =========================
//
// The following defines a protocol for serializing TypeScript SourceFile objects to a compact binary format. All integer
// values are little-endian.
//
// Overview
// --------
//
// The format comprises seven sections:
//
// | Section            | Length             | Description                                                                                     |
// | ------------------ | ------------------ | ----------------------------------------------------------------------------------------------- |
// | Header             | 64 bytes           | Contains the content hash, parse options, flags, file metadata, and byte offsets to the start of each section. |
// | String offsets     | 8 bytes per string | Pairs of starting byte offsets and ending byte offsets into the **string data** section.        |
// | String data        | variable           | UTF-8 encoded string data.                                                                      |
// | Extended node data | variable           | Extra data for some kinds of nodes.                                                             |
// | Structured data    | variable           | Msgpack-encoded metadata blobs (e.g. file references).                                         |
// | Nodes              | 28 bytes per node  | Defines the AST structure of the file, with references to strings and extended data.            |
//
// Header (64 bytes)
// -----------------
//
// The header contains the following fields:
//
// | Byte offset | Type      | Field                                             |
// | ----------- | --------- | ------------------------------------------------- |
// | 0           | uint8     | Protocol version                                  |
// | 1-3         |           | Reserved                                          |
// | 4-19        | uint128   | Source file content hash (xxh3, LE)               |
// | 20-23       | uint32    | Parse options (bitmask; bit 0: JSX, bit 1: Force) |
// | 24-27       | uint32    | Byte offset to string offsets section             |
// | 28-31       | uint32    | Byte offset to string data section                |
// | 32-35       | uint32    | Byte offset to extended node data section         |
// | 36-39       | uint32    | Byte offset to structured data section            |
// | 40-43       | uint32    | Byte offset to nodes section                      |
// | 44-51       | uint64    | Source file ID (0 = none)                          |
// | 52-59       | uint64    | Source file lease ID (0 = none)                    |
// | 60-63       | uint32    | Byte offset to binder data (0 = none)              |
//
// String offsets (8 bytes per string)
// -----------------------------------
//
// Each string offset entry consists of two 4-byte unsigned integers, representing the start and end byte offsets into the
// **string data** section.
//
// String data (variable)
// ----------------------
//
// The string data section contains UTF-8 encoded string data, with WTF-8 used for JS strings containing lone UTF-16
// surrogates. In typical cases, the entirety of the string data is the source file text, and individual nodes with
// string properties reference their positional slice of the file text. In cases where a node's string property is not
// equal to the slice of file text at its position, the unique string is appended to the string data section after the
// file text.
//
// Extended node data (variable)
// -----------------------------
//
// The extended node data section contains additional data for specific node types. The length and meaning of each entry
// is defined by the node type.
//
// Currently, the only node types that use this section are `TemplateHead`, `TemplateMiddle`, `TemplateTail`, and
// `SourceFile`. The extended data format for the first three is:
//
// | Byte offset | Type   | Field                                            |
// | ----------- | ------ | ------------------------------------------------ |
// | 0-4         | uint32 | Index of `text` in the string offsets section    |
// | 4-8         | uint32 | Index of `rawText` in the string offsets section |
// | 8-12        | uint32 | Value of `templateFlags`                         |
//
// and for `SourceFile` is:
//
// | Byte offset | Type   | Field                                                          |
// | ----------- | ------ | -------------------------------------------------------------- |
// | 0-4         | uint32 | Index of `text` in the string offsets section                  |
// | 4-8         | uint32 | Index of `fileName` in the string offsets section              |
// | 8-12        | uint32 | Index of `path` in the string offsets section                  |
// | 12-16       | uint32 | Value of `languageVariant`                                    |
// | 16-20       | uint32 | Value of `scriptKind`                                         |
// | 20-24       | uint32 | Byte offset of `referencedFiles` in structured data section   |
// | 24-28       | uint32 | Byte offset of `typeReferenceDirectives` in structured data   |
// | 28-32       | uint32 | Byte offset of `libReferenceDirectives` in structured data    |
// | 32-36       | uint32 | Byte offset of `imports` node index array in structured data  |
// | 36-40       | uint32 | Byte offset of `moduleAugmentations` node index array         |
// | 40-44       | uint32 | Byte offset of `ambientModuleNames` string array              |
// | 44-48       | uint32 | Node index of `externalModuleIndicator` (0 = nil)             |
// | 48-52       | uint32 | Index of `originalText` in the string offsets section         |
// | 52-56       | uint32 | Byte offset of `spanMap` in structured data                    |
// | 56-60       | uint32 | Byte offset of `supplementalSourceFileNames` in structured data |
// | 60-64       | uint32 | Index of `canonicalSourceFileName`, or noStructuredData         |
// | 64-68       | uint32 | Index of `contentMapper`, or noStructuredData                   |
// | 68-72       | uint32 | Index of `virtualFileName`, or noStructuredData                 |
// | 72-76       | uint32 | Byte offset of `diagnosticDirectives` in structured data       |
//
// Structured data (variable)
// --------------------------
//
// The structured data section contains msgpack-encoded metadata blobs. Each blob is a self-contained
// msgpack value. File reference arrays use the following tuple format:
//
//   [pos: uint, end: uint, fileName: string, resolutionMode: uint, preserve: bool]
//
// Node index arrays (imports, moduleAugmentations) are msgpack arrays of uint values, where each
// value is a node index into the nodes section. String arrays (ambientModuleNames) are msgpack
// arrays of string values.
//
// Span maps are msgpack arrays of tuples in UTF-16 coordinates:
//
//   [virtualStart: uint, virtualLength: uint, originalStart: uint, originalLength: uint, kind: uint, features?: uint]
//
// Diagnostic directives are msgpack arrays of normalized tuples in UTF-16 coordinates:
//
//   [originalStart: uint, originalLength: uint, virtualStart: uint, virtualLength: uint, policy: uint, unusedCode: uint]
//
// An offset of 0xFFFFFFFF indicates no data (empty array).
//
// Nodes (28 bytes per node)
// -------------------------
//
// The nodes section contains the AST structure of the file. Nodes are represented in a flat array in source order,
// heavily inspired by https://marvinh.dev/blog/speeding-up-javascript-ecosystem-part-11/. Each node has the following
// structure:
//
// | Byte offset | Type   | Field                      |
// | ----------- | ------ | -------------------------- |
// | 0-4         | uint32 | Kind                       |
// | 4-8         | uint32 | Pos                        |
// | 8-12        | uint32 | End                        |
// | 12-16       | uint32 | Node index of next sibling |
// | 16-20       | uint32 | Node index of parent       |
// | 20-24       |        | Node data                  |
// | 24-28       | uint32 | Node flags                 |
//
// The first 28 bytes of the nodes section are zeros representing a nil node, such that nodes without a parent or next
// sibling can unambiuously use `0` for those indices.
//
// NodeLists are represented as normal nodes with the special `kind` value `0xff_ff_ff_ff`. They are considered the parent
// of their contents in the encoded format. A client reconstructing an AST similar to TypeScript's internal representation
// should instead set the `parent` pointers of a NodeList's children to the NodeList's parent. A NodeList's `data` field
// is the uint32 length of the list, and does not use one of the data types described below. A NodeList's `flags` field
// is not used for AST node flags (NodeLists have none); bit 0 instead encodes `HasTrailingComma`.
//
// For node types other than NodeList, the node data field encodes one of the following, determined by the first 2 bits of
// the field:
//
// | Value | Data type | Description                                                                          |
// | ----- | --------- | ------------------------------------------------------------------------------------ |
// | 0b00  | Children  | Disambiguates which named properties of the node its children should be assigned to. |
// | 0b01  | String    | The index of the node's string property in the **string offsets** section.           |
// | 0b10  | Extended  | The byte offset of the node's extended data into the **extended node data** section. |
// | 0b11  | Reserved  | Reserved for future use.                                                             |
//
// In all node data types, the remaining 6 bits of the first byte are used to encode small values specific to the node
// type. For most node types, these are individual boolean flags. For unary expressions, all 6 bits encode the operator's
// SyntaxKind value (e.g., PlusPlusToken=45, TildeToken=54), which fits because KindLastUnaryOperator (54) <= 0x3f (63).
//
// | Node type                    | Bits 0-5                              | Notes                          |
// | ---------------------------- | ------------------------------------- | ------------------------------ |
// | `ImportSpecifier`            | Bit 0: `isTypeOnly`                   |                                |
// | `ImportClause`               | Bit 0: `isTypeOnly`, Bit 1: `isDefer` |                                |
// | `ExportSpecifier`            | Bit 0: `isTypeOnly`                   |                                |
// | `ImportEqualsDeclaration`    | Bit 0: `isTypeOnly`                   |                                |
// | `ExportDeclaration`          | Bit 0: `isTypeOnly`                   |                                |
// | `ImportTypeNode`             | Bit 0: `isTypeOf`                     |                                |
// | `ExportAssignment`           | Bit 0: `isExportEquals`               |                                |
// | `Block`                      | Bit 0: `multiline`                    |                                |
// | `ArrayLiteralExpression`     | Bit 0: `multiline`                    |                                |
// | `ObjectLiteralExpression`    | Bit 0: `multiline`                    |                                |
// | `JsxText`                    | Bit 0: `containsOnlyTriviaWhiteSpaces`|                                |
// | `JSDocTypeLiteral`           | Bit 0: `isArrayType`                  |                                |
// | `JsDocPropertyTag`           | Bit 0: `isBracketed`, Bit 1: `isNameFirst` |                           |
// | `JsDocParameterTag`          | Bit 0: `isBracketed`, Bit 1: `isNameFirst` |                           |
// | `VariableDeclarationList`    | Bit 0: is `let`, Bit 1: is `const`    |                                |
// | `ImportAttributes`           | Bit 0: `multiline`, Bit 1: is `assert`|                                |
// | `PrefixUnaryExpression`      | Bits 0-5: operator SyntaxKind         | e.g., `!`, `~`, `++`, `--`    |
// | `PostfixUnaryExpression`     | Bits 0-5: operator SyntaxKind         | e.g., `++`, `--`               |
//
// The remaining 3 bytes of the node data field vary by data type:
//
// ### Children (0b00)
//
// If a node has fewer children than its type allows, additional data is needed to determine which properties the children
// correspond to. The last byte of the 4-byte data field is a bitmask representing the child properties of the node type,
// in visitor order, where `1` indicates that the child at that property is present and `0` indicates that the property is
// nil. For example, a `MethodDeclaration` has the following child properties:
//
// | Property name  | Bit position |
// | -------------- | ------------ |
// | modifiers      | 0            |
// | asteriskToken  | 1            |
// | name           | 2            |
// | postfixToken   | 3            |
// | typeParameters | 4            |
// | parameters     | 5            |
// | returnType     | 6            |
// | body           | 7            |
//
// A bitmask with value `0b01100101` would indicate that the next four direct descendants (i.e., node records that have a
// `parent` set to the node index of the `MethodDeclaration`) of the node are its `modifiers`, `name`, `parameters`, and
// `body` properties, in that order. The remaining properties are nil. (To reconstruct the node with named properties, the
// client must consult a static table of each node type's child property names.)
//
// The bitmask may be zero for node types that can only have a single child, since no disambiguation is needed.
// Additionally, the children data type may be used for nodes that can never have children, but do not require other
// data types.
//
// ### String (0b01)
//
// The string data type is used for nodes with a single string property. (Currently, the name of that property is always
// `text`.) The last three bytes of the 4-byte data field form a single 24-bit unsigned integer (i.e.,
// `uint32(0x00_ff_ff_ff & node.data)`) _N_ that is an index into the **string offsets** section. The *N*th 32-bit
// unsigned integer in the **string offsets** section is the byte offset of the start of the string in the **string data**
// section, and the *N+1*th 32-bit unsigned integer is the byte offset of the end of the string in the
// **string data** section.
//
// ### Extended (0b10)
//
// The extended data type is used for nodes with properties that don't fit into either the children or string data types.
// The last three bytes of the 4-byte data field form a single 24-bit unsigned integer (i.e.,
// `uint32(0x00_ff_ff_ff & node.data)`) _N_ that is a byte offset into the **extended node data** section. The length and
// meaning of the data at that offset is defined by the node type. See the **Extended node data** section for details on
// the format of the extended data for specific node types.
//
// Encoding Arbitrary Nodes
// ------------------------
//
// The same binary format can be used to encode an arbitrary subtree of a SourceFile, not just a whole SourceFile. When
// encoding a non-SourceFile node, the format is identical with the following differences:
//
// - The content hash fields in the header (bytes 4-19) are zero.
// - The parse options field in the header (bytes 20-23) is zero.
// - The root node in the nodes section uses its actual node kind and data encoding (via getNodeData) rather than the
//   SourceFile-specific extended data format.
//
// The string data section contains only the strings referenced by nodes in the subtree, rather than the full source
// file text. The EncodeNode function provides this entrypoint.

/// Go `sourceFile.Hash`: the hash that a parse cache of the project gave the
/// file (project/parsecache.rs), else 0.
// PORT: Go hashes the Go bytes of the file content. The port's file handles
// hash the port form. They differ only for a text with a marker unit (an
// invalid byte, a WTF-8 surrogate or a real U+FDD0, see
// `scanner_util::GO_STRING_MARKER`), and the API is the only place where Go
// shows the value. So the hash of such a text is made again here. The hash of
// a content-mapped file is that of its cache key, not of its text, so it
// stays: Go's key has Go's hash of the raw content (project/parsecache.go:44),
// which the port does not give for a content with a marker unit.
fn content_hash(source_file: Node) -> u128 {
    let file = crate::ast::source_file(source_file);
    let Some(&hash) = file.hash.get() else {
        return 0;
    };
    // PERF: the search reads the whole text, and an answer can ask for the
    // hash of the same file for each of its symbols.
    file.content_hash(|| {
        let text = file.text();
        if contains_go_string_marker(text) && hash == xxh3_128(text.as_bytes()) {
            return xxh3_128(&go_string_bytes(text));
        }
        hash
    })
}

/// Go `%v` of an `ast.Kind` (the generated stringer): "KindX", or "Kind(N)"
/// out of range.
// PORT: `SyntaxKind::as_str` gives the Go names without the `Kind` prefix. Go
// `ast.Kind` is an `int16`.
pub fn go_kind_string(kind: i16) -> String {
    if kind >= 0
        && let Ok(k) = SyntaxKind::try_from(kind as u16)
    {
        return format!("Kind{}", k.as_str());
    }
    format!("Kind({kind})")
}

// Go: api/encoder/encoder.go:313 SourceFileHash
/// SourceFileHash returns the 128-bit content hash for a source file as a hex string.
pub fn source_file_hash(source_file: Node) -> String {
    format!("{:032x}", content_hash(source_file))
}

// Go: api/encoder/encoder.go:319 encodeParseOptions
/// encodeParseOptions encodes the per-file ExternalModuleIndicatorOptions as a uint32 bitmask.
fn encode_parse_options(opts: ExternalModuleIndicatorOptions) -> u32 {
    let mut bits: u32 = 0;
    if opts.jsx {
        bits |= 1;
    }
    if opts.force {
        bits |= 2;
    }
    bits
}

// Go: api/encoder/encoder.go:331 NodeIndexTable
/// NodeIndexTable maps between AST nodes and their encoder indices for O(1) node handle resolution.
// PORT: Go `sortedOnce sync.Once` and `sortedIdx []uint32` are one `OnceLock`.
pub struct NodeIndexTable {
    /// index → node (for resolution). `Node::NIL` for a NodeList slot.
    pub nodes: Vec<Node>,
    /// indices into Nodes, sorted by node; built lazily
    sorted_idx: OnceLock<Vec<u32>>,
}

// Go: api/encoder/encoder.go:337 nodeIndexTableKey
static NODE_INDEX_TABLE_KEY: LazyLock<SourceFileDataKey<Arc<NodeIndexTable>>> =
    LazyLock::new(new_source_file_data_key::<Arc<NodeIndexTable>>);

impl NodeIndexTable {
    fn new(nodes: Vec<Node>) -> Arc<Self> {
        Arc::new(Self {
            nodes,
            sorted_idx: OnceLock::new(),
        })
    }

    // Go: api/encoder/encoder.go:343 (*NodeIndexTable).GetIndex
    /// GetIndex returns the encoder index for the given node.
    /// On the first call the sortedIdx array is built (O(n log n) sort on a flat []uint32),
    /// then subsequent calls use binary search (O(log n)). This turns out to be much faster than
    /// building a map[*ast.Node]uint32 and not significantly slower for lookups.
    // PORT: Go sorts by node id. The handle needs no id (`sort_by_node`).
    pub fn get_index(&self, node: Node) -> u32 {
        let bits = |&i: &u32| self.nodes[i as usize].bits();
        let sorted_idx = self.sorted_idx.get_or_init(|| sort_by_node(&self.nodes));
        match sorted_idx.binary_search_by_key(&node.bits(), bits) {
            Ok(i) => sorted_idx[i],
            Err(_) => 0,
        }
    }
}

/// The indexes of `nodes`, the nodes of a file, sorted by node. Each node is
/// there one time, with the index that Go finds for it.
// PORT: a node of a JSDoc comment is in the tree two times when the parser
// also made a declaration of it. Which of the two indexes Go finds follows
// from its sort and from the ids, so this does the same steps. The file has
// an id when a response named it (Go `sourceFileNodeID`), and each other node
// gets one at its first compare. A node that Go's checker saw before has
// another id. This is not known here, so then the index can be the other one.
fn sort_by_node(nodes: &[Node]) -> Vec<u32> {
    let node = |i: u32| nodes[i as usize];
    let indexes: Vec<u32> = (0..nodes.len() as u32)
        .filter(|&i| node(i).is_some())
        .collect();
    let mut by_node = indexes.clone();
    gostd::slices::stable_sort_by_u32(&mut by_node, |&i| node(i).bits());
    if by_node
        .windows(2)
        .any(|pair| node(pair[0]) == node(pair[1]))
    {
        let mut ids = FxHashMap::default();
        if nodes[1].known_id() != 0 {
            ids.insert(nodes[1], 0);
        }
        let mut id = |i: u32| {
            let next = ids.len();
            *ids.entry(node(i)).or_insert(next)
        };
        let mut by_id = indexes;
        gostd::slices::sort_func(&mut by_id, |&a, &b| id(a).cmp(&id(b)) as i32);
        by_node.dedup_by_key(|i| node(*i));
        for i in &mut by_node {
            let target = id(*i);
            let (place, _) = binary_search_unique_func(&by_id, |_, el| id(el).cmp(&target) as i32);
            *i = by_id[place as usize];
        }
    }
    by_node
}

// Go: api/encoder/encoder.go:386 BuildNodeIndexTable
/// BuildNodeIndexTable walks the AST in the same order as encodeTree and builds
/// a NodeIndexTable without performing the full binary encoding. This is used to
/// eagerly create index tables for files that need node handles before getSourceFile
/// is called. The indices produced are guaranteed to match those from EncodeSourceFile.
pub fn build_node_index_table(source_file: Node) -> Arc<NodeIndexTable> {
    fn visit(node: Node, source_file: Node, nodes: &mut Vec<Node>) {
        nodes.push(node);
        for field in node.child_fields_in_encoding_order() {
            let list = match field {
                ChildField::Node(child) | ChildField::FullSignature(child) => {
                    if child.is_some() {
                        visit(child, source_file, nodes);
                    }
                    continue;
                }
                ChildField::Slice(children) => {
                    for child in children {
                        visit(child, source_file, nodes);
                    }
                    continue;
                }
                ChildField::List(list) => list,
                ChildField::Modifiers(modifiers) if modifiers.nodes().is_empty() => continue,
                ChildField::Modifiers(modifiers) => modifiers.node_list(),
            };
            if list.is_some() {
                nodes.push(Node::NIL); // NodeLists are not *ast.Node
                for child in list.nodes() {
                    visit(child, source_file, nodes);
                }
            }
        }
        for jsdoc in node.js_doc(source_file) {
            visit(jsdoc, source_file, nodes);
        }
    }
    let mut nodes = Vec::with_capacity(source_file_info(source_file).node_count + 1);
    nodes.push(Node::NIL); // index 0 = nil sentinel
    // Index 1 = root node (matches encodeTree)
    visit(source_file, source_file, &mut nodes);
    NodeIndexTable::new(nodes)
}

// Go: api/encoder/encoder.go:432 GetNodeIndexTable
pub fn get_node_index_table(source_file: Node) -> Arc<NodeIndexTable> {
    crate::ast::source_file_ls::source_file_get_or_compute_data(
        source_file,
        &NODE_INDEX_TABLE_KEY,
        build_node_index_table,
    )
}

// Go: api/encoder/encoder.go:438 EncodeSourceFile
/// EncodeSourceFile encodes an entire source file AST into the binary format.
/// Returns the encoded bytes and a NodeIndexTable mapping encoder indices to AST nodes.
pub fn encode_source_file(source_file: Node) -> Result<(Vec<u8>, Arc<NodeIndexTable>), GoError> {
    let (data, node_table) = encode_tree(source_file, source_file)?;
    let node_table = crate::ast::source_file_ls::source_file_get_or_compute_data(
        source_file,
        &NODE_INDEX_TABLE_KEY,
        |_: Node| node_table,
    );
    Ok((data, node_table))
}

// Go: api/encoder/encoder.go SetSourceFileLease (ts#64434)
/// SetSourceFileLease sets the session-scoped lease ID in an encoded source file.
pub fn set_source_file_lease(data: &mut [u8], lease: u64) {
    data[HEADER_OFFSET_SOURCE_FILE_LEASE..HEADER_OFFSET_SOURCE_FILE_LEASE + 8]
        .copy_from_slice(&lease.to_le_bytes());
}

// Go: api/encoder/encoder.go:455 SetSourceFileID (ts#64518)
/// SetSourceFileID sets the source file node ID used to validate remote references.
pub fn set_source_file_id(data: &mut [u8], id: u64) {
    data[HEADER_OFFSET_SOURCE_FILE_ID..HEADER_OFFSET_SOURCE_FILE_ID + 8]
        .copy_from_slice(&id.to_le_bytes());
}

// Go: api/encoder/encoder.go:463 EncodeNode
/// EncodeNode encodes an arbitrary AST node and its descendants into the binary format.
/// The sourceFile is needed to provide the source text for efficient string encoding.
/// When encoding a non-SourceFile node, the header hash and parse options fields will be zero.
/// Returns the encoded bytes and a NodeIndexTable mapping encoder indices to AST nodes.
// PORT: Go nil `sourceFile` is `Node::NIL`.
pub fn encode_node(
    node: Node,
    source_file: Node,
) -> Result<(Vec<u8>, Arc<NodeIndexTable>), GoError> {
    encode_tree(node, source_file)
}

// Go: api/encoder/encoder.go:467 encodeTree
fn encode_tree(
    root_node: Node,
    source_file: Node,
) -> Result<(Vec<u8>, Arc<NodeIndexTable>), GoError> {
    let root_file =
        (root_node.kind() == SyntaxKind::SourceFile).then(|| source_file_info(source_file));
    let strs = match &root_file {
        Some(file) => new_string_table(file.text.clone(), file.text_count),
        None => new_string_table("", 0),
    };
    let (file_position_map, empty_position_map);
    let mut initial_node_count = 0;
    let position_map: &PositionMap = if source_file.is_some() {
        initial_node_count = source_file_info(source_file).node_count;
        file_position_map = source_file_get_position_map(source_file);
        &file_position_map
    } else {
        empty_position_map = compute_position_map("");
        &empty_position_map
    };
    let mut encoder = TreeEncoder {
        parent_index: 0,
        prev_index: 0,
        extended_data: Vec::new(),
        structured_data: Vec::new(),
        strs,
        position_map,
        nodes: Vec::with_capacity((initial_node_count + 1) * NODE_SIZE),
        node_table: Vec::with_capacity(initial_node_count + 1),
        node_index_map: FxHashMap::default(),
        source_file,
    };
    // Index 0 is a nil sentinel; real nodes start at index 1.
    encoder.node_table.push(Node::NIL);
    encoder.nodes.extend_from_slice(&[0; NODE_SIZE]);
    if let Some(sf) = &root_file {
        // Build a small map of nodes we need to track indices for (imports + moduleAugmentations).
        // Values start at 0 and are filled in during the walk.
        let indicator = sf.external_module_indicator;
        encoder.node_index_map = sf
            .imports
            .iter()
            .chain(sf.module_augmentations)
            .chain((indicator.is_some() && indicator != root_node).then_some(indicator))
            .map(|node| (node, 0))
            .collect();
    }

    encoder.visit(root_node);

    let TreeEncoder {
        mut extended_data,
        mut structured_data,
        strs,
        nodes,
        node_table,
        node_index_map,
        ..
    } = encoder;

    let mut hash: u128 = 0;
    let mut parse_opts: u32 = 0;
    if let Some(sf) = &root_file {
        hash = content_hash(source_file);
        parse_opts = encode_parse_options(sf.parse_options().external_module_indicator_options);

        // Encode imports, moduleAugmentations, and ambientModuleNames into structured data,
        // and patch the placeholder offsets in the SourceFile extended data, which is the first.
        let imports_offset =
            encode_node_index_array(&sf.imports, &node_index_map, &mut structured_data);
        let module_augmentations_offset = encode_node_index_array(
            &sf.module_augmentations,
            &node_index_map,
            &mut structured_data,
        );
        let ambient_module_names_offset =
            encode_string_array(&sf.ambient_module_names, &mut structured_data);
        // Patch the 3 placeholder uint32s at 32, 36, 40
        put_uint32(&mut extended_data, 32, imports_offset);
        put_uint32(&mut extended_data, 36, module_augmentations_offset);
        put_uint32(&mut extended_data, 40, ambient_module_names_offset);
        // Patch externalModuleIndicator node index at offset 44
        let indicator = sf.external_module_indicator;
        let external_module_indicator_index = if indicator == root_node {
            1 // root node index
        } else {
            node_index_map.get(&indicator).copied().unwrap_or(0)
        };
        put_uint32(&mut extended_data, 44, external_module_indicator_index);
    }

    let metadata = (PROTOCOL_VERSION as u32) << 24;
    let offset_string_table_offsets = HEADER_SIZE;
    let offset_string_table_data = HEADER_SIZE + strs.offsets.len() * 4;
    let offset_extended_data = offset_string_table_data + strs.string_length();
    let offset_structured_data = offset_extended_data + extended_data.len();
    let offset_nodes = offset_structured_data + structured_data.len();

    let header: [u32; 16] = [
        metadata,
        hash as u32,
        (hash >> 32) as u32,
        (hash >> 64) as u32,
        (hash >> 96) as u32,
        parse_opts,
        offset_string_table_offsets as u32,
        offset_string_table_data as u32,
        offset_extended_data as u32,
        offset_structured_data as u32,
        offset_nodes as u32,
        // ts#64434
        0,
        0, // source file ID
        0,
        0, // source file lease ID
        0, // binder data offset
    ];

    let mut header_bytes: Vec<u8> = Vec::new();
    append_uint32s(&mut header_bytes, &header);

    Ok((
        [
            header_bytes,
            strs.encode(),
            extended_data,
            structured_data,
            nodes,
        ]
        .concat(),
        NodeIndexTable::new(node_table),
    ))
}

/// The local variables of Go `encodeTree` and its visitor. Go `nodeCount` is
/// `node_table.len() - 1`.
struct TreeEncoder<'a> {
    parent_index: u32,
    prev_index: u32,
    extended_data: Vec<u8>,
    structured_data: Vec<u8>,
    strs: StringTable,
    position_map: &'a PositionMap,
    nodes: Vec<u8>,
    /// Build node index table for O(1) handle resolution.
    node_table: Vec<Node>,
    node_index_map: FxHashMap<Node, u32>,
    source_file: Node,
}

impl TreeEncoder<'_> {
    /// Adds the entry of `node`, or of a list when `node` is nil. Returns its
    /// index.
    fn add_entry(&mut self, node: Node, kind: u32, loc: TextRange, data: u32, flags: u32) -> u32 {
        let index = self.node_table.len() as u32;
        self.node_table.push(node);
        if self.prev_index != 0 {
            // this is the next sibling of `prevNode`
            let next = self.prev_index as usize * NODE_SIZE + NODE_OFFSET_NEXT;
            put_uint32(&mut self.nodes, next, index);
        }
        let utf16 = |pos: i32| self.position_map.utf8_to_utf16(pos) as u32;
        let (pos, end) = (utf16(loc.pos()), utf16(loc.end()));
        // PERF: one append of 28 bytes, not 7 of 4 bytes.
        let mut entry = [0u8; NODE_SIZE];
        for (chunk, value) in
            entry
                .chunks_exact_mut(4)
                .zip([kind, pos, end, 0, self.parent_index, data, flags])
        {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        self.nodes.extend_from_slice(&entry);
        index
    }

    // Go: api/encoder/encoder.go:503 (visitor.Hooks.VisitNodes of encodeTree)
    fn visit_list(&mut self, list: NodeList) {
        let nodes = list.nodes();
        let current_index = self.add_entry(
            Node::NIL, // NodeLists are not *ast.Node
            SYNTAX_KIND_NODE_LIST,
            list.loc(),
            nodes.len() as u32,
            u32::from(list.has_trailing_comma()), // ts#63957
        );
        let save_parent_index = std::mem::replace(&mut self.parent_index, current_index);
        self.prev_index = 0;
        for node in nodes {
            self.visit(node);
        }
        self.prev_index = current_index;
        self.parent_index = save_parent_index;
    }

    // Go: api/encoder/encoder.go:540 (visitor.Visit of encodeTree)
    fn visit(&mut self, node: Node) {
        let kind = node.kind();
        let data = self.node_data(node, kind);
        let flags = node.flags().without(NodeFlags::NOT_IN_GO);
        let current_index = self.add_entry(node, u32::from(kind.0), node.loc(), data, flags.0);
        if let Some(index) = self.node_index_map.get_mut(&node) {
            *index = current_index;
        }

        let save_parent_index = std::mem::replace(&mut self.parent_index, current_index);
        self.prev_index = 0;
        let mask = self.visit_each_child(node);
        if data & NODE_DATA_TYPE_MASK == NODE_DATA_TYPE_CHILDREN {
            self.nodes[current_index as usize * NODE_SIZE + NODE_OFFSET_DATA] |= mask;
        }
        if self.source_file.is_some() {
            for jsdoc in node.js_doc(self.source_file) {
                self.visit(jsdoc);
            }
        }
        self.prev_index = current_index;
        self.parent_index = save_parent_index;
    }

    /// Go `visitor.VisitEachChild(node)`. Returns Go
    /// `getChildrenPropertyMask(node)` (api/encoder/encoder_generated.go:36):
    /// one bit for each field, in the same order, which is set when the field
    /// is not nil. `FullSignature` has no bit.
    fn visit_each_child(&mut self, node: Node) -> u8 {
        let mut mask = 0;
        let mut bit = 1u8;
        for field in node.child_fields_in_encoding_order() {
            let present = match field {
                ChildField::Node(child) => {
                    if child.is_some() {
                        self.visit(child);
                    }
                    child.is_some()
                }
                ChildField::FullSignature(child) => {
                    if child.is_some() {
                        self.visit(child);
                    }
                    continue;
                }
                ChildField::List(list) => {
                    if list.is_some() {
                        self.visit_list(list);
                    }
                    list.is_some()
                }
                // Go `hasModifiers`: an empty list counts as nil.
                ChildField::Modifiers(modifiers) => {
                    let present = !modifiers.nodes().is_empty();
                    if present {
                        self.visit_list(modifiers.node_list());
                    }
                    present
                }
                ChildField::Slice(children) => {
                    for child in children {
                        self.visit(child);
                    }
                    !children.is_empty()
                }
            };
            if present {
                mask |= bit;
            }
            bit <<= 1;
        }
        mask
    }

    // Go: api/encoder/encoder.go:683 getNodeData
    /// `visit` adds the mask of the children.
    fn node_data(&mut self, node: Node, kind: SyntaxKind) -> u32 {
        let t = get_node_data_type(kind);
        t | get_node_common_data(node, kind)
            | match t {
                NODE_DATA_TYPE_CHILDREN => 0,
                // Go: api/encoder/encoder_generated.go:666 recordNodeStrings
                NODE_DATA_TYPE_STRING => self.strs.add(node.text(), kind, node.pos(), node.end()),
                _ => self.record_extended_data(node, kind),
            }
    }

    // Go: api/encoder/encoder_generated.go:687 recordExtendedData
    /// The text, the raw text of a template part, and the flags of a literal,
    /// or the fields of a SourceFile. Returns the offset of the record.
    fn record_extended_data(&mut self, node: Node, kind: SyntaxKind) -> u32 {
        let offset = self.extended_data.len() as u32;
        if kind == SyntaxKind::SourceFile {
            self.record_source_file(node);
            return offset;
        }
        let (pos, end) = (node.pos(), node.end());
        let text_index = self.strs.add(node.text(), kind, pos, end);
        self.extended_data
            .extend_from_slice(&text_index.to_le_bytes());
        if matches!(
            kind,
            SyntaxKind::TemplateHead | SyntaxKind::TemplateMiddle | SyntaxKind::TemplateTail
        ) {
            let raw_text_index = self.strs.add(node.raw_text(), kind, pos, end);
            self.extended_data
                .extend_from_slice(&raw_text_index.to_le_bytes());
        }
        // A literal has one of the two flags.
        let flags = node.token_flags() | node.template_flags();
        self.extended_data.extend_from_slice(&flags.0.to_le_bytes());
        offset
    }

    // Go: api/encoder/encoder.go:699 recordExtendedData_SourceFile
    fn record_source_file(&mut self, sf: Node) {
        let file = crate::ast::source_file(sf);
        let unknown = SyntaxKind::Unknown;
        let strs = &mut self.strs;
        let structured_data = &mut self.structured_data;
        let positions = self.position_map;
        let text_index = strs.add(file.text(), sf.kind(), sf.pos(), sf.end());
        let content_mapper = file.content_mapper();
        let original_text = file.original_text();
        let mut original_text_index = text_index;
        // PERF: only a mapped file has another original text.
        if !content_mapper.is_empty() && original_text != file.text() {
            original_text_index = strs.add(original_text, unknown, 0, 0);
        }
        let file_name_index = strs.add(file.file_name(), unknown, 0, 0);
        let path_index = strs.add(file.path(), unknown, 0, 0);
        let referenced_files_offset =
            encode_file_references(&file.referenced_files, positions, structured_data);
        let type_ref_directives_offset =
            encode_file_references(&file.type_reference_directives, positions, structured_data);
        let lib_ref_directives_offset =
            encode_file_references(&file.lib_reference_directives, positions, structured_data);
        // PORT: Go makes this map two times, for each file. The output is the
        // same.
        let original_positions = LazyCell::new(|| compute_position_map(original_text));
        let mut span_map_offset = NO_STRUCTURED_DATA;
        if let Some(span_map) = file.span_map() {
            span_map_offset =
                encode_span_map(span_map, positions, &original_positions, structured_data);
        }
        let supplemental_file_names: Vec<&str> = source_file_supplemental_source_files(sf)
            .iter()
            .map(|&file| source_file_file_name(file))
            .collect();
        let supplemental_file_names_offset =
            encode_string_array(&supplemental_file_names, structured_data);
        let mut canonical_file_name_index = NO_STRUCTURED_DATA;
        let canonical = source_file_canonical_source_file(sf);
        if canonical.is_some() {
            canonical_file_name_index = strs.add(source_file_file_name(canonical), unknown, 0, 0);
        }
        let mut content_mapper_index = NO_STRUCTURED_DATA;
        if !content_mapper.is_empty() {
            content_mapper_index = strs.add(content_mapper, unknown, 0, 0);
        }
        let mut virtual_file_name_index = NO_STRUCTURED_DATA;
        let virtual_file_name = file.virtual_file_name();
        if !virtual_file_name.is_empty() {
            virtual_file_name_index = strs.add(virtual_file_name, unknown, 0, 0);
        }
        let mut diagnostic_directives_offset = NO_STRUCTURED_DATA;
        let directives = file.diagnostic_directives();
        if !directives.is_empty() {
            diagnostic_directives_offset = encode_diagnostic_directives(
                directives,
                positions,
                &original_positions,
                structured_data,
            );
        }
        // imports, moduleAugmentations, ambientModuleNames offsets are placeholders;
        // they will be patched after the tree walk when node indices are known.
        append_uint32s(
            &mut self.extended_data,
            &[
                text_index,
                file_name_index,
                path_index,
                file.language_variant.0 as u32,
                file.script_kind.0 as u32,
                referenced_files_offset,
                type_ref_directives_offset,
                lib_ref_directives_offset,
                NO_STRUCTURED_DATA,
                NO_STRUCTURED_DATA,
                NO_STRUCTURED_DATA,
                0,
                original_text_index,
                span_map_offset,
                supplemental_file_names_offset,
                canonical_file_name_index,
                content_mapper_index,
                virtual_file_name_index,
                diagnostic_directives_offset,
            ],
        );
    }
}

// Go: api/encoder/encoder.go:676 appendUint32s
pub fn append_uint32s(buf: &mut Vec<u8>, values: &[u32]) {
    for &value in values {
        buf.extend_from_slice(&value.to_le_bytes());
    }
}

/// Go `binary.LittleEndian.PutUint32(buf[offset:], value)`.
fn put_uint32(buf: &mut [u8], offset: usize, value: u32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

// Go: api/encoder/encoder.go:697 noStructuredData
const NO_STRUCTURED_DATA: u32 = 0xFFFFFFFF;

// Go: api/encoder/encoder.go:771 encodeFileReferences
/// encodeFileReferences encodes a slice of FileReferences as a msgpack array of tuples
/// into the structured data buffer. Returns the byte offset into the buffer, or
/// noStructuredData (0xFFFFFFFF) if the slice is empty.
fn encode_file_references(
    refs: &[FileReference],
    position_map: &PositionMap,
    buf: &mut Vec<u8>,
) -> u32 {
    if refs.is_empty() {
        return NO_STRUCTURED_DATA;
    }
    let offset = buf.len() as u32;
    msgpack_write_array_header(buf, refs.len());
    for r in refs {
        // Each entry is a 5-element tuple: [pos, end, fileName, resolutionMode, preserve]
        msgpack_write_array_header(buf, 5);
        msgpack_write_uint(buf, position_map.utf8_to_utf16(r.range.pos()) as u32);
        msgpack_write_uint(buf, position_map.utf8_to_utf16(r.range.end()) as u32);
        msgpack_write_string(buf, &r.file_name);
        msgpack_write_uint(buf, r.resolution_mode.0 as u32);
        msgpack_write_bool(buf, r.preserve);
    }
    offset
}

// Go: api/encoder/encoder.go:792 encodeNodeIndexArray, :807 encodeModuleAugmentations
/// encodeNodeIndexArray encodes a slice of LiteralLikeNodes as a msgpack array of
/// uint node indices. Returns the byte offset into the buffer, or noStructuredData
/// if the slice is empty.
fn encode_node_index_array(
    nodes: &[Node],
    index_map: &FxHashMap<Node, u32>,
    buf: &mut Vec<u8>,
) -> u32 {
    if nodes.is_empty() {
        return NO_STRUCTURED_DATA;
    }
    let offset = buf.len() as u32;
    msgpack_write_array_header(buf, nodes.len());
    for node in nodes {
        msgpack_write_uint(buf, index_map[node]);
    }
    offset
}

// Go: api/encoder/encoder.go:821 encodeStringArray
/// encodeStringArray encodes a slice of strings as a msgpack array of strings.
/// Returns the byte offset into the buffer, or noStructuredData if the slice is empty.
fn encode_string_array(strs: &[impl AsRef<str>], buf: &mut Vec<u8>) -> u32 {
    if strs.is_empty() {
        return NO_STRUCTURED_DATA;
    }
    let offset = buf.len() as u32;
    msgpack_write_array_header(buf, strs.len());
    for s in strs {
        msgpack_write_string(buf, s.as_ref());
    }
    offset
}

// Go: api/encoder/encoder.go:833 encodeSpanMap
fn encode_span_map(
    m: &spanmap::SpanMap,
    virtual_positions: &PositionMap,
    original_positions: &PositionMap,
    buf: &mut Vec<u8>,
) -> u32 {
    let segments = spanmap::SpanMap::segments(Some(m));
    let offset = buf.len() as u32;
    msgpack_write_array_header(buf, segments.len());
    for segment in &segments {
        let mut tuple_length = 5;
        if segment.features != spanmap::Feature::ALL {
            tuple_length = 6;
        }
        msgpack_write_array_header(buf, tuple_length);
        let virtual_start = virtual_positions.utf8_to_utf16(segment.virtual_start);
        let virtual_end = virtual_positions.utf8_to_utf16(segment.virtual_end);
        let original_start = original_positions.utf8_to_utf16(segment.original_start);
        let original_end = original_positions.utf8_to_utf16(segment.original_end);
        msgpack_write_uint(buf, virtual_start as u32);
        msgpack_write_uint(buf, (virtual_end - virtual_start) as u32);
        msgpack_write_uint(buf, original_start as u32);
        msgpack_write_uint(buf, (original_end - original_start) as u32);
        msgpack_write_uint(buf, segment.kind.0 as u32);
        if tuple_length == 6 {
            msgpack_write_uint(buf, segment.features.0 as u32);
        }
    }
    offset
}

// Go: api/encoder/encoder.go:862 encodeDiagnosticDirectives
fn encode_diagnostic_directives(
    directives: &[MappedDiagnosticDirective],
    virtual_positions: &PositionMap,
    original_positions: &PositionMap,
    buf: &mut Vec<u8>,
) -> u32 {
    let offset = buf.len() as u32;
    msgpack_write_array_header(buf, directives.len());
    for directive in directives {
        msgpack_write_array_header(buf, 6);
        let original_start = original_positions.utf8_to_utf16(directive.original_range.pos());
        let original_end = original_positions.utf8_to_utf16(directive.original_range.end());
        let virtual_start = virtual_positions.utf8_to_utf16(directive.virtual_range.pos());
        let virtual_end = virtual_positions.utf8_to_utf16(directive.virtual_range.end());
        msgpack_write_uint(buf, original_start as u32);
        msgpack_write_uint(buf, (original_end - original_start) as u32);
        msgpack_write_uint(buf, virtual_start as u32);
        msgpack_write_uint(buf, (virtual_end - virtual_start) as u32);
        msgpack_write_uint(buf, u32::from(directive.policy.0));
        msgpack_write_uint(buf, directive.unused_code as u32);
    }
    offset
}

// Minimal msgpack writers for the structured data section.

// Go: api/encoder/encoder.go:886 msgpackWriteArrayHeader
fn msgpack_write_array_header(buf: &mut Vec<u8>, length: usize) {
    if length <= 0x0f {
        buf.push(0x90 | length as u8);
        return;
    }
    if length <= 0xffff {
        buf.extend_from_slice(&[0xdc, (length >> 8) as u8, length as u8]);
        return;
    }
    buf.extend_from_slice(&[
        0xdd,
        (length >> 24) as u8,
        (length >> 16) as u8,
        (length >> 8) as u8,
        length as u8,
    ]);
}

// Go: api/encoder/encoder.go:896 msgpackWriteUint
fn msgpack_write_uint(buf: &mut Vec<u8>, value: u32) {
    if value <= 0x7f {
        buf.push(value as u8);
        return;
    }
    if value <= 0xff {
        buf.extend_from_slice(&[0xcc, value as u8]);
        return;
    }
    if value <= 0xffff {
        buf.extend_from_slice(&[0xcd, (value >> 8) as u8, value as u8]);
        return;
    }
    buf.extend_from_slice(&[
        0xce,
        (value >> 24) as u8,
        (value >> 16) as u8,
        (value >> 8) as u8,
        value as u8,
    ]);
}

// Go: api/encoder/encoder.go:909 msgpackWriteString
fn msgpack_write_string(buf: &mut Vec<u8>, s: &str) {
    let n = s.len();
    if n <= 0x1f {
        buf.push(0xa0 | n as u8);
    } else if n <= 0xff {
        buf.extend_from_slice(&[0xd9, n as u8]);
    } else if n <= 0xffff {
        buf.extend_from_slice(&[0xda, (n >> 8) as u8, n as u8]);
    } else {
        buf.extend_from_slice(&[
            0xdb,
            (n >> 24) as u8,
            (n >> 16) as u8,
            (n >> 8) as u8,
            n as u8,
        ]);
    }
    buf.extend_from_slice(s.as_bytes());
}

// Go: api/encoder/encoder.go:923 msgpackWriteBool
fn msgpack_write_bool(buf: &mut Vec<u8>, value: bool) {
    if value {
        buf.push(0xc3);
        return;
    }
    buf.push(0xc2);
}
