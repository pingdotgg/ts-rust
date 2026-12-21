//! Port of Go `astnav/tokens.go`.
//!
//! PORT: two Go closures that update the same locals become closures over
//! `Cell` and `RefCell` locals. Recursive Go closures (`find`) become nested
//! `fn`s that take the captured values as parameters. Scanning uses the
//! literal Go scanner through `scanner_ls::get_scanner_for_source_file`.

use crate::astnav::prelude::*;
use crate::frontend::core_binarysearch::binary_search_unique_func;
use crate::frontend::scanner::Scanner;
use crate::frontend::scanner::scanner_ls;
use crate::gostd::strings::memmem;
use std::borrow::Cow;
use std::cell::Cell;

// Go: astnav/tokens.go:14 shouldRescanLessThanLessThanToken
fn should_rescan_less_than_less_than_token(
    s: &Scanner,
    containing_node: Node,
    token: SyntaxKind,
) -> bool {
    token == SyntaxKind::LessThanLessThanToken && is_jsx_child(containing_node)
}

// Go: astnav/tokens.go:18 scanNavigationToken
fn scan_navigation_token(s: &mut Scanner, containing_node: Node) -> SyntaxKind {
    let token = s.token();
    if should_rescan_less_than_less_than_token(s, containing_node, token) {
        return s.re_scan_jsx_token(true /*allowMultilineJsxText*/);
    }
    token
}

// Go: astnav/tokens.go:26 GetTouchingPropertyName
pub fn get_touching_property_name(source_file: Node, position: i32) -> Node {
    get_token_at_position_unexported(
        source_file,
        position,
        false, /*allowPositionInLeadingTrivia*/
        Some(&|node: Node| -> bool {
            is_property_name_literal(node)
                || is_keyword_kind(node.kind())
                || is_private_identifier(node)
        }),
    )
}

// Go: astnav/tokens.go:32 GetPossibleSymbolReferenceNodes
pub fn get_possible_symbol_reference_nodes(
    source_file: Node,
    symbol_name: &str,
    container: Node,
) -> Vec<Node> {
    // core.MapNonNil
    let mut result = Vec::new();
    for pos in get_possible_symbol_reference_positions(source_file, symbol_name, container) {
        let reference_location = get_touching_property_name(source_file, pos);
        if reference_location.is_some() && reference_location != source_file {
            result.push(reference_location);
        }
    }
    result
}

/// The first or the last char of a text, as Go `utf8.DecodeRuneInString` and
/// `DecodeLastRuneInString`: a byte that is not valid UTF-8 is U+FFFD.
fn rune_at_edge(text: &[u8], last: bool) -> char {
    (1..=text.len().min(4))
        .find_map(|size| {
            let part = if last {
                &text[text.len() - size..]
            } else {
                &text[..size]
            };
            std::str::from_utf8(part).ok()?.chars().next()
        })
        .unwrap_or(char::REPLACEMENT_CHARACTER)
}

// Go: astnav/tokens.go:41 GetPossibleSymbolReferencePositions
// PORT: Go indexes the text by byte. The search runs on the bytes, because
// `position + symbolNameLength + 1` can fall inside a multi-byte character,
// where a `&str` slice would panic.
// PORT: Go searches the Go bytes. The text is in the source form and a
// string literal's name in the value form (see
// `scanner_util::GO_STRING_MARKER`): a lone surrogate is 3 invalid byte
// units in the text and one surrogate unit in the name, so a port search
// does not find it. A name with a marker unit, or with a char that can be
// the second char of one (lead byte 0xF4), is searched on the Go bytes
// (`go_string_bytes`) and the Go positions are mapped back
// (`port_byte_offset`, with one scan for all of them: `GoOffsets`).
// Otherwise the port search finds the same positions: each is a match of
// whole chars. A marker unit next to a match is no identifier part, and
// neither is the U+FFFD that Go reads there.
// PERF: Go `strings.Index` is one `memmem::Finder`, built once per call. It
// returns the same first index. A byte-by-byte compare cost 29% to 56% of
// find-references time on large files such as lib.dom.d.ts.
pub fn get_possible_symbol_reference_positions(
    source_file: Node,
    symbol_name: &str,
    container: Node,
) -> Vec<i32> {
    let mut positions: Vec<i32> = Vec::new();

    // TODO: Cache symbol existence for files to save text search
    // Also, need to make this work for unicode escapes.

    // Be resilient in the face of a symbol with no name or zero length name
    if symbol_name.is_empty() {
        return positions;
    }

    let port_text = source_file_text(source_file);

    let container = if container.is_nil() {
        source_file
    } else {
        container
    };

    let go_search =
        contains_go_string_marker(symbol_name) || symbol_name.as_bytes().contains(&0xF4);
    let (text, symbol_name, container_pos, end_pos) = if go_search {
        (
            go_string_bytes(&port_text),
            go_string_bytes(symbol_name),
            go_byte_offset(&port_text, container.pos()),
            go_byte_offset(&port_text, container.end()),
        )
    } else {
        (
            Cow::Borrowed(port_text.as_bytes()),
            Cow::Borrowed(symbol_name.as_bytes()),
            container.pos(),
            container.end(),
        )
    };
    let source_length = text.len();
    let symbol_name_length = symbol_name.len();
    let finder = memmem::Finder::new(&symbol_name);

    let mut start_index = container_pos as usize;
    while let Some(found_index) = finder.find(&text[start_index..]) {
        let position = start_index + found_index;
        if position >= end_pos as usize {
            break;
        }
        // We found a match. Make sure the runes before and after it are not identifier parts.
        let end_position = position + symbol_name_length;
        if (position == 0 || !is_identifier_part(rune_at_edge(&text[..position], true)))
            && (end_position == source_length
                || !is_identifier_part(rune_at_edge(&text[end_position..], false)))
        {
            // Found a real match.  Keep searching.
            positions.push(position as i32);
        }
        start_index = position + symbol_name_length + 1;
        if start_index > source_length {
            break;
        }
    }

    if go_search {
        let offsets = GoOffsets::new(&port_text);
        for position in &mut positions {
            *position = offsets.port_offset(*position);
        }
    }
    positions
}

// Go: astnav/tokens.go:91 GetTouchingToken
pub fn get_touching_token(source_file: Node, position: i32) -> Node {
    get_token_at_position_unexported(
        source_file,
        position,
        false, /*allowPositionInLeadingTrivia*/
        None,
    )
}

// Go: astnav/tokens.go:95 GetTokenAtPosition
pub fn get_token_at_position(source_file: Node, position: i32) -> Node {
    get_token_at_position_unexported(
        source_file,
        position,
        true, /*allowPositionInLeadingTrivia*/
        None,
    )
}

// PORT: Go `getTokenAtPosition` has the same snake name as the exported
// `GetTokenAtPosition`. The exported one keeps the plain name because other
// packages call it; this private one gets the `_unexported` suffix.
// Go: astnav/tokens.go:99 getTokenAtPosition
fn get_token_at_position_unexported(
    source_file: Node,
    position: i32,
    allow_position_in_leading_trivia: bool,
    include_preceding_token_at_end_position: Option<&dyn Fn(Node) -> bool>,
) -> Node {
    // getTokenAtPosition returns a token at the given position in the source file.
    // The token can be a real node in the AST, or a synthesized token constructed
    // with information from the scanner. Synthesized tokens are only created when
    // needed, and they are stored in the source file's token cache such that multiple
    // calls to getTokenAtPosition with the same position will return the same object
    // in memory. If there is no token at the given position (possible when
    // `allowPositionInLeadingTrivia` is false), the lowest node that encloses the
    // position is returned.

    // `next` tracks the node whose children will be visited on the next iteration.
    // `prevSubtree` is a node whose end position is equal to the target position,
    // only if `includePrecedingTokenAtEndPosition` is provided. Once set, the next
    // iteration of the loop will test the rightmost token of `prevSubtree` to see
    // if it should be returned.
    let next: Cell<Node> = Cell::new(Node::NIL);
    let prev_subtree: Cell<Node> = Cell::new(Node::NIL);
    let mut current = source_file;
    // `left` tracks the lower boundary of the node/token that could be returned,
    // and is eventually the scanner's start position, if the scanner is used.
    let left: Cell<i32> = Cell::new(0);
    // `nodeAfterLeft` tracks the first node we visit after visiting the node that advances `left`.
    // When scanning in between nodes for token, we should only scan up to the start of `nodeAfterLeft`.
    let node_after_left: Cell<Node> = Cell::new(Node::NIL);

    let get_included_preceding_token = |subtree: Node| -> Node {
        let child =
            find_preceding_token_ex(source_file, position, subtree, false /*excludeJSDoc*/);
        // PORT: Go calls this only when the callback is not nil.
        let include = include_preceding_token_at_end_position
            .expect("includePrecedingTokenAtEndPosition is nil");
        if child.is_some() && child.end() == position && include(child) {
            return child;
        }
        Node::NIL
    };

    let test_node = |node: Node| -> i32 {
        if node.kind() != SyntaxKind::EndOfFile
            && node.end() == position
            && include_preceding_token_at_end_position.is_some()
            && !node.flags().intersects(NodeFlags::REPARSED)
        {
            if prev_subtree.get().is_some()
                && get_included_preceding_token(prev_subtree.get()).is_some()
            {
                return 0;
            }
            prev_subtree.set(node);
        }

        // A node "contains" the position if position < end, except nodes at the file end
        // treat end as inclusive (there's nowhere else to look). This applies to the EOF
        // token itself, and to JSDoc nodes reaching EOF (e.g. unterminated JSDoc comments).
        if node.end() < position
            || (node.end() == position
                && node.kind() != SyntaxKind::EndOfFile
                && (!is_js_doc_kind(node.kind())
                    || node.end() != source_file.end_of_file_token().end()))
        {
            return -1;
        }
        let node_pos = get_position(node, source_file, allow_position_in_leading_trivia);
        if node_pos > position {
            return 1;
        }
        0
    };

    // We zero in on the node that contains the target position by visiting each
    // child and JSDoc comment of the current node. Node children are walked in
    // order, while node lists are binary searched.
    let visit_node = |node: Node| {
        // We can't abort visiting children, so once a match is found, we set `next`
        // and do nothing on subsequent visits.
        if node.flags().intersects(NodeFlags::REPARSED) {
            return;
        }
        if node_after_left.get().is_nil() {
            node_after_left.set(node);
        }
        if next.get().is_nil() {
            let result = test_node(node);
            match result {
                -1 => {
                    if !is_js_doc_kind(node.kind()) {
                        // We can't move the left boundary into or beyond JSDoc,
                        // because we may end up returning the token after this JSDoc,
                        // constructing it with the scanner, and we need to include
                        // all its leading trivia in its position.
                        left.set(node.end());
                    }
                    node_after_left.set(Node::NIL);
                }
                0 => {
                    next.set(node);
                }
                _ => {}
            }
        }
    };

    let is_visible = |node: &Node| !node.flags().intersects(NodeFlags::REPARSED);
    let visit_node_list = |node_list: NodeList| {
        let nodes = node_list.nodes();
        if nodes.is_empty() {
            return;
        }
        if node_after_left.get().is_nil() {
            node_after_left.set(nodes.iter().find(is_visible).unwrap_or(Node::NIL));
        }
        if next.get().is_nil() {
            if node_list.end() == position && include_preceding_token_at_end_position.is_some() {
                left.set(node_list.end());
                node_after_left.set(Node::NIL);
                if let Some(node) = nodes.iter().rev().find(is_visible) {
                    prev_subtree.set(node);
                }
            } else if node_list.end() <= position {
                left.set(node_list.end());
                node_after_left.set(Node::NIL);
            } else if node_list.pos() <= position {
                let (index, match_) =
                    binary_search_unique_func(&nodes, |middle: i32, node: Node| -> i32 {
                        if !is_visible(&node) {
                            return 0;
                        }
                        let cmp = test_node(node);
                        if cmp < 0 {
                            left.set(node.end());
                            let after = nodes.iter().skip(middle as usize + 1).find(is_visible);
                            node_after_left.set(after.unwrap_or(Node::NIL));
                        }
                        cmp
                    });
                if match_ && !is_visible(&nodes.get(index as usize)) {
                    // filter and search again
                    let nodes: Vec<Node> = nodes.iter().filter(is_visible).collect();
                    let (index, match_) =
                        binary_search_unique_func(&nodes, |middle: i32, node: Node| -> i32 {
                            let cmp = test_node(node);
                            if cmp < 0 {
                                left.set(node.end());
                                let after = nodes.get(middle as usize + 1).copied();
                                node_after_left.set(after.unwrap_or(Node::NIL));
                            }
                            cmp
                        });
                    if match_ {
                        next.set(nodes[index as usize]);
                    }
                } else if match_ {
                    next.set(nodes.get(index as usize));
                }
            }
        }
    };

    loop {
        visit_each_child_and_js_doc(current, source_file, visit_node, visit_node_list);
        // If prevSubtree was set on the last iteration, it ends at the target position.
        // Check if the rightmost token of prevSubtree should be returned based on the
        // `includePrecedingTokenAtEndPosition` callback.
        if prev_subtree.get().is_some() {
            let child = get_included_preceding_token(prev_subtree.get());
            if child.is_some() {
                // Optimization: includePrecedingTokenAtEndPosition only ever returns true
                // for real AST nodes, so we don't run the scanner here.
                return child;
            }
            prev_subtree.set(Node::NIL);
        }

        // No node was found that contains the target position, so we've gone as deep as
        // we can in the AST. We've either found a token, or we need to run the scanner
        // to construct one that isn't stored in the AST.
        if next.get().is_nil() {
            if is_token_kind(current.kind()) || should_skip_child(current) {
                return current;
            }
            let sf_text = source_file_text(source_file);
            let mut scanner =
                scanner_ls::get_scanner_for_source_file(source_file, &sf_text, left.get());
            let mut end = current.end();
            // We should only scan up to the start of the next node in the AST after the node ending at position `left`.
            // It is necessary to enforce this invariant in cases where `position` occurs in between two node/tokens,
            // such that we would not find a token in the loop below before we reach the next node.
            // We can fall into this case when `allowPositionInLeadingTrivia` is false and `position` is in a leading trivia,
            // or when `position` would be in the leading trivia of a node but this node is inside JSDoc:
            // ```
            // /**
            //  * @type {{
            //  */*$*/ identifier: boolean;
            //  * }}
            //  */
            // ```
            // The position of marker '$' falls in between the asterisk token and the identifier token, but is not
            // part of the leading trivia for `identifier`.
            if node_after_left.get().is_some() {
                end = node_after_left.get().pos();
            }
            while left.get() < end {
                let token = scan_navigation_token(&mut scanner, current);
                let token_full_start = scanner.token_full_start();
                let token_start = if allow_position_in_leading_trivia {
                    token_full_start
                } else {
                    scanner.token_start()
                };
                let token_end = scanner.token_end();
                let flags = scanner.token_flags();
                if token_end > end {
                    break;
                }
                if token_start <= position && (position < token_end) {
                    if token == SyntaxKind::Identifier || !is_token_kind(token) {
                        if is_js_doc_kind(current.kind()) {
                            return current;
                        }
                        panic!(
                            "did not expect Kind{:?} to have Kind{:?} in its trivia",
                            current.kind(),
                            token
                        );
                    }
                    return source_file_get_or_create_token(
                        source_file,
                        token,
                        token_full_start,
                        token_end,
                        current,
                        flags,
                    );
                }
                if let Some(include) = include_preceding_token_at_end_position {
                    if token_end == position {
                        let prev_token = source_file_get_or_create_token(
                            source_file,
                            token,
                            token_full_start,
                            token_end,
                            current,
                            flags,
                        );
                        if include(prev_token) {
                            return prev_token;
                        }
                    }
                }
                left.set(token_end);
                scanner.scan();
            }
            return current;
        }
        current = next.get();
        left.set(current.pos());
        node_after_left.set(Node::NIL);
        next.set(Node::NIL);
    }
}

// Go: astnav/tokens.go:338 getPosition
fn get_position(node: Node, source_file: Node, allow_position_in_leading_trivia: bool) -> i32 {
    if allow_position_in_leading_trivia {
        return node.pos();
    }
    get_token_pos_of_node(node, source_file, true /*includeJSDoc*/)
}

// Go: astnav/tokens.go:374 VisitEachChildAndJSDoc
/// Calls `visit_node` for each JSDoc comment and each child node of `node`,
/// and `visit_nodes` for each child list, in Go's order.
// PORT: Go's callbacks return the node for the update of `VisitEachChild`,
// which nobody reads here, and they also get nil. Go's `getNodeVisitor`
// (:691) is in it.
pub fn visit_each_child_and_js_doc(
    node: Node,
    source_file: Node,
    visit_node: impl Fn(Node),
    visit_nodes: impl Fn(NodeList),
) {
    let visit_node = |child: Node| {
        if child.is_some() && !is_js_doc_single_comment_node_comment(child) {
            visit_node(child);
        }
    };
    for jsdoc in node.js_doc(source_file) {
        visit_node(jsdoc);
    }
    for field in node.child_fields() {
        let list = match field {
            ChildField::Node(child) | ChildField::FullSignature(child) => {
                visit_node(child);
                continue;
            }
            ChildField::Slice(children) => {
                children.iter().for_each(visit_node);
                continue;
            }
            ChildField::List(list) => list,
            ChildField::Modifiers(modifiers) => modifiers.node_list(),
        };
        if list.is_some() && !is_js_doc_single_comment_node_list(list) {
            visit_nodes(list);
        }
    }
}

// Go: astnav/tokens.go:395 comparisonLessThan
const COMPARISON_LESS_THAN: i32 = -1;
// Go: astnav/tokens.go:396 comparisonEqualTo
const COMPARISON_EQUAL_TO: i32 = 0;
// Go: astnav/tokens.go:397 comparisonGreaterThan
const COMPARISON_GREATER_THAN: i32 = 1;

// Go: astnav/tokens.go:404 FindPrecedingToken
/// Finds the leftmost token satisfying `position < token.End()`.
/// If the leftmost token satisfying `position < token.End()` is invalid, or if position
/// is in the trivia of that leftmost token,
/// we will find the rightmost valid token with `token.End() <= position`.
pub fn find_preceding_token(source_file: Node, position: i32) -> Node {
    find_preceding_token_ex(source_file, position, Node::NIL, false)
}

// Go: astnav/tokens.go:408 FindPrecedingTokenEx
pub fn find_preceding_token_ex(
    source_file: Node,
    position: i32,
    start_node: Node,
    exclude_js_doc: bool,
) -> Node {
    // Go: the recursive closure `find` (tokens.go:334).
    fn find(n: Node, source_file: Node, position: i32, exclude_js_doc: bool) -> Node {
        if is_non_whitespace_token(n) && n.kind() != SyntaxKind::EndOfFile {
            return n;
        }

        // `foundChild` is the leftmost node that contains the target position.
        // `prevChild` is the last visited child of the current node.
        let found_child: Cell<Node> = Cell::new(Node::NIL);
        let prev_child: Cell<Node> = Cell::new(Node::NIL);
        let visit_node = |node: Node| {
            // skip synthesized nodes (that will exist now because of jsdoc handling)
            if node.flags().intersects(NodeFlags::REPARSED) {
                return;
            }
            if found_child.get().is_some() {
                // We cannot abort visiting children, so once the desired child is found, we do nothing.
                return;
            }
            if position < node.end()
                && (prev_child.get().is_nil() || prev_child.get().end() <= position)
            {
                found_child.set(node);
            } else {
                prev_child.set(node);
            }
        };
        let visit_nodes = |node_list: NodeList| {
            if found_child.get().is_some() {
                return;
            }
            let nodes = node_list.nodes();
            if !nodes.is_empty() {
                let index = binary_search_non_reparsed(&nodes, |middle| {
                    if position < nodes[middle].end() {
                        let previous = previous_non_reparsed(&nodes, middle);
                        if previous.is_nil() || position >= previous.end() {
                            return COMPARISON_EQUAL_TO;
                        }
                        return COMPARISON_GREATER_THAN;
                    }
                    COMPARISON_LESS_THAN
                });

                if let Some(index) = index {
                    found_child.set(nodes[index]);
                }

                if prev_child.get().is_nil() {
                    prev_child.set(previous_non_reparsed(&nodes, index.unwrap_or(nodes.len())));
                }
            }
        };
        visit_each_child_and_js_doc(n, source_file, visit_node, visit_nodes);

        let found_child = found_child.get();
        if found_child.is_some() {
            // Note that the span of a node's tokens is [getStartOfNode(node, ...), node.end).
            // Given that `position < child.end` and child has constituent tokens, we distinguish these cases:
            // 1) `position` precedes `child`'s tokens or `child` has no tokens (ie: in a comment or whitespace preceding `child`):
            // we need to find the last token in a previous child node or child tokens.
            // 2) `position` is within the same span: we recurse on `child`.
            let start = get_start_of_node(
                found_child,
                source_file,
                !exclude_js_doc, /*includeJSDoc*/
            );
            let look_in_previous_child = start >= position // cursor in the leading trivia or preceding tokens
                || !is_valid_preceding_node(found_child, source_file);
            if look_in_previous_child {
                if position >= found_child.pos() {
                    // Find jsdoc preceding the foundChild.
                    let js_doc = n
                        .js_doc(source_file)
                        .iter()
                        .rev()
                        .find(|js_doc| js_doc.pos() >= found_child.pos());
                    if let Some(js_doc) = js_doc {
                        if !exclude_js_doc && position < js_doc.end() {
                            return find(js_doc, source_file, position, exclude_js_doc);
                        } else {
                            return find_rightmost_valid_token(
                                js_doc.end(),
                                source_file,
                                n,
                                position,
                                exclude_js_doc,
                            );
                        }
                    }
                    return find_rightmost_valid_token(
                        found_child.pos(),
                        source_file,
                        n,
                        -1, /*position*/
                        exclude_js_doc,
                    );
                } else {
                    // Answer is in tokens between two visited children.
                    return find_rightmost_valid_token(
                        found_child.pos(),
                        source_file,
                        n,
                        position,
                        exclude_js_doc,
                    );
                }
            } else {
                // position is in [foundChild.getStart(), foundChild.End): recur.
                return find(found_child, source_file, position, exclude_js_doc);
            }
        }

        // We have two cases here: either the position is at the end of the file,
        // or the desired token is in the unvisited trailing tokens of the current node.
        if position >= n.end() {
            find_rightmost_valid_token(
                n.end(),
                source_file,
                n,
                -1, /*position*/
                exclude_js_doc,
            )
        } else {
            find_rightmost_valid_token(n.end(), source_file, n, position, exclude_js_doc)
        }
    }

    let node = if start_node.is_some() {
        start_node
    } else {
        source_file
    };
    let result = find(node, source_file, position, exclude_js_doc);
    if result.is_some() && is_whitespace_only_jsx_text(result) {
        panic!("Expected result to be a non-whitespace token.");
    }
    result
}

// Go: astnav/tokens.go:529 binarySearchNonReparsed
/// Searches the non-reparsed nodes of a node list. Reparsed nodes are
/// materialized from JSDoc and are not positioned in order relative to their
/// siblings.
// PORT: `None` for a miss. No caller reads the index that Go gives then.
fn binary_search_non_reparsed(nodes: &[Node], compare: impl Fn(usize) -> i32) -> Option<usize> {
    let (mut low, mut end) = (0, nodes.len());
    while low < end {
        let middle = (low + end - 1) / 2;
        let Some(index) =
            (middle..end).find(|&index| !nodes[index].flags().intersects(NodeFlags::REPARSED))
        else {
            end = middle;
            continue;
        };
        match compare(index) {
            COMPARISON_EQUAL_TO => return Some(index),
            COMPARISON_LESS_THAN => low = index + 1,
            _ => end = middle,
        }
    }
    None
}

// Go: astnav/tokens.go:553 previousNonReparsed
fn previous_non_reparsed(nodes: &[Node], index: usize) -> Node {
    nodes[..index]
        .iter()
        .rev()
        .copied()
        .find(|node| !node.flags().intersects(NodeFlags::REPARSED))
        .unwrap_or(Node::NIL)
}

// Go: astnav/tokens.go:562 isValidPrecedingNode
fn is_valid_preceding_node(node: Node, source_file: Node) -> bool {
    if node.kind() == SyntaxKind::EndOfFile {
        return node.js_doc(source_file).len() > 0;
    }
    let start = get_start_of_node(node, source_file, false /*includeJSDoc*/);
    let width = node.end() - start;
    !(is_whitespace_only_jsx_text(node) || width == 0)
}

// Go: astnav/tokens.go:571 GetStartOfNode
pub fn get_start_of_node(node: Node, file: Node, include_js_doc: bool) -> i32 {
    get_token_pos_of_node(node, file, include_js_doc)
}

// Go: astnav/tokens.go:577 findRightmostValidToken
/// Looks for rightmost valid token in the range [startPos, endPos).
/// If position is >= 0, looks for rightmost valid token that precedes or touches that position.
fn find_rightmost_valid_token(
    end_pos: i32,
    source_file: Node,
    containing_node: Node,
    position: i32,
    exclude_js_doc: bool,
) -> Node {
    let mut position = position;
    if position == -1 {
        position = containing_node.end();
    }

    // Go: the recursive closure `find` (tokens.go:474).
    fn find(
        n: Node,
        end_pos: i32,
        source_file: Node,
        containing_node: Node,
        position: i32,
        exclude_js_doc: bool,
    ) -> Node {
        if n.is_nil() {
            return Node::NIL;
        }
        if is_non_whitespace_token(n) {
            return n;
        }

        let rightmost_valid_node: Cell<Node> = Cell::new(Node::NIL);
        // Nodes after the last valid node.
        let rightmost_visited_nodes: RefCell<Vec<Node>> = RefCell::new(Vec::with_capacity(1));
        let has_children: Cell<bool> = Cell::new(false);
        let should_visit_node = |node: Node| -> bool {
            // Node is synthetic or out of the desired range: don't visit it.
            !(node.flags().intersects(NodeFlags::REPARSED)
                || node.end() > end_pos
                || get_start_of_node(node, source_file, !exclude_js_doc /*includeJSDoc*/)
                    >= position)
        };
        let visit_node = |node: Node| {
            if node.flags().intersects(NodeFlags::REPARSED) {
                return;
            }
            has_children.set(true);
            if !should_visit_node(node) {
                return;
            }
            rightmost_visited_nodes.borrow_mut().push(node);
            if is_valid_preceding_node(node, source_file) {
                rightmost_valid_node.set(node);
                rightmost_visited_nodes.borrow_mut().clear();
            }
        };
        let visit_nodes = |node_list: NodeList| {
            let nodes = node_list.nodes();
            if !nodes.is_empty() {
                has_children.set(true);
                let (index, _) =
                    binary_search_unique_func(&nodes, |_middle: i32, node: Node| -> i32 {
                        if node.end() > end_pos {
                            return COMPARISON_GREATER_THAN;
                        }
                        COMPARISON_LESS_THAN
                    });
                let mut valid_index: i32 = -1;
                for i in (0..index).rev() {
                    if !should_visit_node(nodes[i as usize]) {
                        continue;
                    }
                    if is_valid_preceding_node(nodes[i as usize], source_file) {
                        valid_index = i;
                        rightmost_valid_node.set(nodes[i as usize]);
                        break;
                    }
                }
                for i in (valid_index + 1)..index {
                    if !should_visit_node(nodes[i as usize]) {
                        continue;
                    }
                    rightmost_visited_nodes.borrow_mut().push(nodes[i as usize]);
                }
            }
        };
        visit_each_child_and_js_doc(n, source_file, visit_node, visit_nodes);
        let rightmost_valid_node = rightmost_valid_node.get();
        let rightmost_visited_nodes: Vec<Node> = rightmost_visited_nodes.take();

        // Three cases:
        // 1. The answer is a token of `rightmostValidNode`.
        // 2. The answer is one of the unvisited tokens that occur after the rightmost valid node.
        // 3. The current node is a childless, token-less node. The answer is the current node.

        // Case 2: Look at unvisited trailing tokens that occur in between the rightmost visited nodes.
        if !should_skip_child(n) {
            // JSDoc nodes don't include trivia tokens as children.
            let mut start_pos = if rightmost_valid_node.is_some() {
                rightmost_valid_node.end()
            } else {
                n.pos()
            };
            let sf_text = source_file_text(source_file);
            let mut scanner =
                scanner_ls::get_scanner_for_source_file(source_file, &sf_text, start_pos);
            let mut tokens: Vec<Node> = Vec::new();
            for visited_node in rightmost_visited_nodes {
                // Trailing tokens that occur before this node.
                while start_pos < visited_node.pos().min(position) {
                    let token = scan_navigation_token(&mut scanner, n);
                    let token_start = scanner.token_start();
                    if token_start >= visited_node.pos().min(position) {
                        break;
                    }
                    let token_full_start = scanner.token_full_start();
                    let token_end = scanner.token_end();
                    start_pos = token_end;
                    let flags = scanner.token_flags();
                    tokens.push(source_file_get_or_create_token(
                        source_file,
                        token,
                        token_full_start,
                        token_end,
                        n,
                        flags,
                    ));
                    scanner.scan();
                }
                start_pos = visited_node.end();
                scanner.reset_pos(start_pos);
                scanner.scan();
            }
            // Trailing tokens after last visited node.
            while start_pos < end_pos.min(position) {
                let token = scan_navigation_token(&mut scanner, n);
                let token_start = scanner.token_start();
                if token_start >= end_pos.min(position) {
                    break;
                }
                let token_full_start = scanner.token_full_start();
                let token_end = scanner.token_end();
                start_pos = token_end;
                let flags = scanner.token_flags();
                tokens.push(source_file_get_or_create_token(
                    source_file,
                    token,
                    token_full_start,
                    token_end,
                    n,
                    flags,
                ));
                scanner.scan();
            }

            let last_token = tokens.len() as i32 - 1;
            // Find preceding valid token.
            for i in (0..=last_token).rev() {
                if !is_whitespace_only_jsx_text(tokens[i as usize]) {
                    return tokens[i as usize];
                }
            }
        }

        // Case 3: childless node.
        if !has_children.get() {
            if n != containing_node {
                return n;
            }
            return Node::NIL;
        }
        // Case 1: recur on rightmostValidNode.
        let mut end_pos = end_pos;
        if rightmost_valid_node.is_some() {
            end_pos = rightmost_valid_node.end();
        }
        find(
            rightmost_valid_node,
            end_pos,
            source_file,
            containing_node,
            position,
            exclude_js_doc,
        )
    }

    find(
        containing_node,
        end_pos,
        source_file,
        containing_node,
        position,
        exclude_js_doc,
    )
}

// Go: astnav/tokens.go:719 FindNextToken
pub fn find_next_token(previous_token: Node, parent: Node, file: Node) -> Node {
    // Go: the recursive closure `find` (tokens.go:613).
    fn find(n: Node, previous_token: Node, file: Node) -> Node {
        if is_token_kind(n.kind()) && n.pos() == previous_token.end() {
            // this is token that starts at the end of previous token - return it
            return n;
        }
        // Node that contains `previousToken` or occurs immediately after it.
        let found_node: Cell<Node> = Cell::new(Node::NIL);
        let visit_node = |node: Node| {
            if !node.flags().intersects(NodeFlags::REPARSED)
                && node.pos() <= previous_token.end()
                && node.end() > previous_token.end()
            {
                found_node.set(node);
            }
        };
        let visit_nodes = |node_list: NodeList| {
            let nodes = node_list.nodes();
            if !nodes.is_empty() && found_node.get().is_nil() {
                let index = binary_search_non_reparsed(&nodes, |middle| {
                    let node = nodes[middle];
                    if node.pos() > previous_token.end() {
                        return COMPARISON_GREATER_THAN;
                    }
                    if node.end() <= previous_token.pos() {
                        return COMPARISON_LESS_THAN;
                    }
                    COMPARISON_EQUAL_TO
                });
                if let Some(index) = index {
                    found_node.set(nodes[index]);
                }
            }
        };
        visit_each_child_and_js_doc(n, file, visit_node, visit_nodes);
        // Cases:
        // 1. no answer exists
        // 2. answer is an unvisited token
        // 3. answer is in the visited found node

        // Case 3: look for the next token inside the found node.
        if found_node.get().is_some() {
            return find(found_node.get(), previous_token, file);
        }
        let start_pos = previous_token.end();
        // Case 2: look for the next token directly.
        if start_pos >= n.pos() && start_pos < n.end() {
            let sf_text = source_file_text(file);
            let scanner = scanner_ls::get_scanner_for_source_file(file, &sf_text, start_pos);
            let token = scanner.token();
            let token_full_start = scanner.token_full_start();
            let token_end = scanner.token_end();
            let flags = scanner.token_flags();
            // Use tokenFullStart (which includes leading trivia) to match TS's
            // findNextToken behavior where `n.pos === previousToken.end` is checked
            // (TS's pos includes trivia, same as Go's Pos()/tokenFullStart).
            if token_full_start == previous_token.end() {
                return source_file_get_or_create_token(
                    file,
                    token,
                    token_full_start,
                    token_end,
                    n,
                    flags,
                );
            }
            panic!(
                "Expected to find next token at {}, got token Kind{:?} at {}",
                previous_token.end(),
                token,
                token_full_start
            );
        }
        // Case 3: no answer.
        Node::NIL
    }
    find(parent, previous_token, file)
}

// Go: astnav/tokens.go:823 shouldSkipChild
fn should_skip_child(node: Node) -> bool {
    node.kind() == SyntaxKind::JsDoc
        || node.kind() == SyntaxKind::JsDocText
        || node.kind() == SyntaxKind::JsDocTypeLiteral
        || node.kind() == SyntaxKind::JsDocSignature
        || is_js_doc_link_like(node)
        || is_js_doc_tag(node)
}

// Go: astnav/tokens.go:834 FindChildOfKind
/// FindChildOfKind searches for a child node or token of the specified kind within a containing node.
/// This function scans through both AST nodes and intervening tokens to find the first match.
pub fn find_child_of_kind(containing_node: Node, kind: SyntaxKind, source_file: Node) -> Node {
    let mut last_node_pos = containing_node.pos();
    let sf_text = source_file_text(source_file);
    let mut scan = scanner_ls::get_scanner_for_source_file(source_file, &sf_text, last_node_pos);

    let mut found_child = Node::NIL;
    let mut visit_node = |node: Node| -> bool {
        if node.is_nil() || node.flags().intersects(NodeFlags::REPARSED) {
            return false;
        }
        // Look for child in preceding tokens.
        let mut start_pos = last_node_pos;
        while start_pos < node.pos() {
            let token_kind = scan.token();
            let token_end = scan.token_end();
            if token_kind == kind {
                let token_full_start = scan.token_full_start();
                let flags = scan.token_flags();
                found_child = source_file_get_or_create_token(
                    source_file,
                    token_kind,
                    token_full_start,
                    token_end,
                    containing_node,
                    flags,
                );
                return true;
            }
            start_pos = token_end;
            scan.scan();
        }

        if node.kind() == kind {
            found_child = node;
            return true;
        }

        last_node_pos = node.end();
        scan.reset_pos(last_node_pos);
        false
    };

    for_each_child_and_js_doc(containing_node, source_file, &mut visit_node);

    if found_child.is_some() {
        return found_child;
    }

    // Look for child in trailing tokens.
    let mut start_pos = last_node_pos;
    while start_pos < containing_node.end() {
        let token_kind = scan.token();
        let token_end = scan.token_end();
        if token_kind == kind {
            let token_full_start = scan.token_full_start();
            let flags = scan.token_flags();
            let token = source_file_get_or_create_token(
                source_file,
                token_kind,
                token_full_start,
                token_end,
                containing_node,
                flags,
            );
            return token;
        }
        start_pos = token_end;
        scan.scan();
    }
    Node::NIL
}
