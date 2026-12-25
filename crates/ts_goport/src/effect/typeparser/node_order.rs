//! PORT: not in Effect-TS/tsgo. Each Go rule walks the whole source file
//! with `ForEachChild`, so a file is walked about 20 to 50 times (one walk
//! per enabled rule, plus the type parser's per-file walks). `NodeOrder`
//! keeps the nodes of one file in that walk's order, built with one walk,
//! and the rules read it in their own turn (`TypeParser::node_order`).
//!
//! A rule that reads it still runs alone, in `rules::ALL` order, and visits
//! the same nodes in the same order as its Go walk. So its checker and type
//! parser queries keep effect-tsgo's order (effperf2 item 1; effperf0 F4
//! interleaved the rules and was not taken).

use crate::effect::typeparser::TypeParser;
use crate::prelude::*;
use std::cell::Cell;

/// The nodes of one subtree in Go `ForEachChild` pre-order (no JSDoc): the
/// root at index 0, then each child's subtree in child order. `end[i]` is
/// the index after the subtree of node `i`.
pub struct NodeOrder {
    nodes: Vec<Node>,
    end: Vec<u32>,
    /// The indexes of all nodes, one kind after the other, and in their order for
    /// each kind. The ones of kind `k` begin at `starts[k]` and end at `starts[k + 1]`.
    by_kind: Vec<u32>,
    starts: Vec<u32>,
    /// What `TypeParser::nodes_of` gave for this file.
    lists: RefCell<Vec<(&'static [SyntaxKind], bool, List<Node>)>>,
    /// What `TypeParser::calls_of_packages` gave, in the two orders.
    calls_of_packages: [Cell<Option<(List<Node>, List<Node>)>>; 2],
}

/// What `NodeOrder::walk_preorder` does after a node. No Go walk that
/// uses it ends early (each Go visitor returns false), so there is no stop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Walk {
    /// Visit the node's children next (Go: the walk calls `ForEachChild`).
    Descend,
    /// Do not visit the node's children (Go: the walk returns first).
    SkipChildren,
}

impl NodeOrder {
    /// The order of `root` and its subtree, from one `for_each_child` walk.
    /// A nil child is not in the order.
    #[must_use]
    pub fn build(root: Node) -> Self {
        fn visit(n: Node, nodes: &mut Vec<Node>, end: &mut Vec<u32>) {
            let i = nodes.len();
            nodes.push(n);
            end.push(0);
            n.for_each_child(|child| {
                // Go `visit` (ast.go:31) skips a nil child field, but
                // `visitNodes` (ast.go:38) passes a nil list entry. Some Go
                // rule walks skip it (`if node == nil`, for example
                // schema_number.go:46 and promise_in_effect_success.go:39).
                // Others read it and would panic (`ast.IsTypeNode(node)` at
                // any_unknown_in_error_context.go:48, `node.Kind` at
                // generic_effect_services.go:41). A parsed file has no nil
                // list entry, so neither case occurs and this skip changes
                // no output.
                if child.is_some() {
                    visit(child, nodes, end);
                }
                false
            });
            end[i] = u32::try_from(nodes.len()).expect("node count fits u32");
        }
        let mut order = NodeOrder {
            nodes: Vec::new(),
            end: Vec::new(),
            by_kind: Vec::new(),
            starts: vec![0; SyntaxKind::COUNT + 2],
            lists: RefCell::default(),
            calls_of_packages: Default::default(),
        };
        if root.is_some() {
            visit(root, &mut order.nodes, &mut order.end);
        }
        order.sort_by_kind();
        order
    }

    fn sort_by_kind(&mut self) {
        // The count of kind `k` goes to `k + 2`. After the sum, `starts[k + 1]` is
        // the start of `k`, and each node moves it, up to the end of `k`.
        let starts = &mut self.starts;
        for node in &self.nodes {
            if let Some(count) = starts.get_mut(usize::from(node.kind().0) + 2) {
                *count += 1;
            }
        }
        let mut sum = 0;
        for start in &mut *starts {
            sum += *start;
            *start = sum;
        }
        self.by_kind = vec![0; self.nodes.len()];
        for (i, node) in self.nodes.iter().enumerate() {
            let next = &mut starts[usize::from(node.kind().0) + 1];
            self.by_kind[*next as usize] = i as u32;
            *next += 1;
        }
    }

    /// The indexes of the nodes of these kinds, in the order of the file.
    fn indexes_of(&self, kinds: &[SyntaxKind]) -> Vec<u32> {
        let mut found = Vec::new();
        for &kind in kinds {
            let kind = usize::from(kind.0);
            let range = self.starts[kind] as usize..self.starts[kind + 1] as usize;
            found.extend_from_slice(&self.by_kind[range]);
        }
        if kinds.len() > 1 {
            found.sort_unstable();
        }
        found
    }

    /// Brings `indexes` from the order of the file into the order of a walk that
    /// keeps the nodes to visit on a stack: a node comes before the nodes in it, and
    /// of two others the last one comes first. That is the way back through the order
    /// in which each node comes after the nodes in it.
    fn popped(&self, indexes: &[u32]) -> Vec<u32> {
        let mut done = Vec::with_capacity(indexes.len());
        let mut open: Vec<u32> = Vec::new();
        for &i in indexes {
            while let Some(around) = open.pop_if(|around| self.end[*around as usize] <= i) {
                done.push(around);
            }
            open.push(i);
        }
        done.extend(open.into_iter().rev());
        done.reverse();
        done
    }

    /// The root node (Node::NIL for an empty order).
    #[must_use]
    pub fn root(&self) -> Node {
        self.nodes.first().copied().unwrap_or(Node::NIL)
    }

    /// Every node in pre-order, the root first.
    #[must_use]
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// The node at index `i`.
    #[must_use]
    pub fn node(&self, i: u32) -> Node {
        self.nodes[i as usize]
    }

    /// The index after the subtree of node `i`.
    #[must_use]
    pub fn end(&self, i: u32) -> u32 {
        self.end[i as usize]
    }

    /// For each index the next one, from itself on, of a node of this kind. The number
    /// of all nodes when there is none.
    #[must_use]
    pub fn next_of_kind(&self, kind: SyntaxKind) -> Vec<u32> {
        let count = self.nodes.len();
        let mut found = vec![count as u32; count];
        let mut from = 0;
        for i in self.indexes_of(&[kind]) {
            found[from..=i as usize].fill(i);
            from = i as usize + 1;
        }
        found
    }

    /// The index of `node`, which is in the subtree of node `i`.
    ///
    /// # Panics
    ///
    /// When it is not there.
    #[must_use]
    pub fn index_in(&self, i: u32, node: Node) -> u32 {
        let has = |i: u32| {
            let other = self.node(i);
            other == node || other.pos() <= node.pos() && node.end() <= other.end()
        };
        let mut at = Some(i);
        while let Some(i) = at {
            if self.node(i) == node {
                return i;
            }
            at = self.children(i).find(|&child| has(child));
        }
        // A node without text can also seem to be in the one before it.
        let mut all = i..self.end(i);
        all.find(|&i| self.node(i) == node)
            .expect("a node of the subtree")
    }

    /// The indexes of the children of node `i`, in `for_each_child` order.
    pub fn children(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        let end = self.end[i as usize];
        let mut next = i + 1;
        std::iter::from_fn(move || {
            (next < end).then(|| {
                let child = next;
                next = self.end[child as usize];
                child
            })
        })
    }

    /// Go's recursive rule walk from the root: `f` sees each node in
    /// pre-order and says whether to visit its children.
    pub fn walk_preorder(&self, f: &mut dyn FnMut(Node) -> Walk) {
        let mut i = 0;
        while i < self.nodes.len() {
            match f(self.nodes[i]) {
                Walk::Descend => i += 1,
                Walk::SkipChildren => i = self.end[i] as usize,
            }
        }
    }
}

impl TypeParser<'_> {
    /// The nodes of `sf` with one of these kinds, in the order in which the Go
    /// walk of a rule visits them with `ForEachChild`.
    // PERF: a rule reads only its nodes, and rules with the same kinds share a list.
    pub fn nodes_of(&mut self, sf: Node, kinds: &'static [SyntaxKind]) -> List<Node> {
        self.node_list(sf, kinds, false)
    }

    /// `nodes_of` for a Go walk that keeps the nodes to visit on a stack: the
    /// last child comes first.
    pub fn nodes_popped(&mut self, sf: Node, kinds: &'static [SyntaxKind]) -> List<Node> {
        self.node_list(sf, kinds, true)
    }

    fn node_list(&mut self, sf: Node, kinds: &'static [SyntaxKind], popped: bool) -> List<Node> {
        let order = self.node_order(sf);
        let mut lists = order.lists.borrow_mut();
        if let Some(found) = lists.iter().find(|l| l.0 == kinds && l.1 == popped) {
            return found.2;
        }
        let mut found = order.indexes_of(kinds);
        if popped {
            found = order.popped(&found);
        }
        let list = List::build(&self.checker.heap, found.len(), |i| order.node(found[i]));
        lists.push((kinds, popped, list));
        list
    }

    /// The calls of `sf` whose function comes from a package with a `Module`. In a
    /// debug build also the other calls.
    pub fn calls_of_packages(&mut self, sf: Node, popped: bool) -> (List<Node>, List<Node>) {
        let order = self.node_order(sf);
        let known = order.calls_of_packages[usize::from(popped)].get();
        known.unwrap_or_else(|| {
            let mut calls = self
                .node_list(sf, &[SyntaxKind::CallExpression], popped)
                .to_vec();
            let mut others = calls.clone();
            calls.retain(|call| self.is_of_packages(call.expression()));
            others.retain(|call| cfg!(debug_assertions) && !self.is_of_packages(call.expression()));
            let heap = &self.checker.heap;
            let found = (List::new(heap, &calls), List::new(heap, &others));
            order.calls_of_packages[usize::from(popped)].set(Some(found));
            found
        })
    }

    /// The node order of `sf`, built at the first call for that file. The
    /// rule runner makes one type parser for each file and drops it at the
    /// end of the file, so the order lives for one file's rules.
    pub fn node_order(&mut self, sf: Node) -> Rc<NodeOrder> {
        match &self.node_order {
            Some(order) if order.root() == sf => order.clone(),
            _ => {
                let order = Rc::new(NodeOrder::build(sf));
                self.node_order = Some(order.clone());
                order
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};

    fn parse(source: &'static str) -> Node {
        let opts = SourceFileParseOptions {
            file_name: "/test.ts".to_string(),
            ..Default::default()
        };
        parse_source_file(&opts, source, ScriptKind::TS).root
    }

    fn walk_nodes(n: Node, out: &mut Vec<Node>) {
        out.push(n);
        n.for_each_child(|c| {
            walk_nodes(c, out);
            false
        });
    }

    #[test]
    fn order_matches_the_recursive_walk() {
        let sf = parse(
            "const a = f(1, [2, 3]);\nclass C<T> extends B { m(x: T) { return x ? g() : h; } }\n",
        );
        let order = NodeOrder::build(sf);
        let mut expect = Vec::new();
        walk_nodes(sf, &mut expect);
        assert_eq!(order.nodes(), &expect[..]);
        for (i, &n) in order.nodes().iter().enumerate() {
            let kids: Vec<Node> = order.children(i as u32).map(|c| order.node(c)).collect();
            let want: Vec<Node> = n.iter_children().collect();
            assert_eq!(kids, want);
        }
    }

    // PORT: no Go test; Go `visitNodes` (ast.go:38) and the rule walks
    // (schema_number.go:46). A nil list entry (a factory list) is not in
    // the order, as the Go walks skip it.
    #[test]
    fn order_skips_a_nil_list_entry() {
        let f = NodeFactory::new();
        let a = f.new_identifier("a");
        let b = f.new_identifier("b");
        let array = f.new_array_literal_expression(f.new_node_list(&[a, Node::NIL, b]), false);
        let order = NodeOrder::build(array);
        assert_eq!(order.nodes(), &[array, a, b]);
        let kids: Vec<Node> = order.children(0).map(|c| order.node(c)).collect();
        assert_eq!(kids, [a, b]);
    }

    /// `indexes_of` and `popped` give what a walk of the whole file finds.
    #[test]
    fn lists_of_kinds_are_the_ones_of_a_walk() {
        use SyntaxKind::{
            ArrowFunction, CallExpression, Identifier, NumericLiteral, SwitchStatement,
        };
        let sf = parse(
            "f(a, g(b, () => h(1)(c)), (d) => i(d))(j(2));\nlet x = [k(e), () => l(m(n()))];\no();\n",
        );
        let order = NodeOrder::build(sf);
        let lists: [&[SyntaxKind]; 5] = [
            &[CallExpression],
            &[Identifier, CallExpression],
            &[ArrowFunction, NumericLiteral, CallExpression],
            &[SwitchStatement],
            &[SyntaxKind::SourceFile, SyntaxKind::EndOfFile],
        ];
        for kinds in lists {
            let nodes = |indexes: &[u32]| -> Vec<Node> {
                let nodes = indexes.iter().map(|&i| order.node(i));
                nodes.collect()
            };
            let mut expect = order.nodes().to_vec();
            expect.retain(|node| kinds.contains(&node.kind()));
            let found = order.indexes_of(kinds);
            assert_eq!(nodes(&found), expect, "{kinds:?}");
            let mut expect = Vec::new();
            let mut stack = vec![sf];
            while let Some(node) = stack.pop() {
                if kinds.contains(&node.kind()) {
                    expect.push(node);
                }
                stack.extend(node.iter_children());
            }
            assert_eq!(nodes(&order.popped(&found)), expect, "{kinds:?}");
        }
    }

    #[test]
    fn a_node_is_found_by_its_index() {
        let sf = parse("f(a, (g)(b), (() => h(1)(c)))(j(,2), );\nlet x = [k(e), , o];\n");
        let order = NodeOrder::build(sf);
        let next = order.next_of_kind(SyntaxKind::CallExpression);
        for (i, &node) in order.nodes().iter().enumerate() {
            let mut around = node;
            while around.is_some() {
                let place = order.nodes().iter().position(|&other| other == around);
                assert_eq!(order.index_in(place.unwrap() as u32, node), i as u32);
                around = around.parent();
            }
            let mut rest = order.nodes()[i..].iter();
            let call = rest.position(|node| node.kind() == SyntaxKind::CallExpression);
            assert_eq!(
                next[i] as usize,
                call.map_or(order.nodes().len(), |call| i + call)
            );
        }
    }

    #[test]
    fn walks_keep_the_go_orders() {
        let sf = parse("f(a, g(b));\nlet x = [c, d];\n");
        let order = NodeOrder::build(sf);
        // Pre-order with a skip: the subtree of each call is skipped.
        let mut seen = Vec::new();
        order.walk_preorder(&mut |n| {
            seen.push(n);
            if n.kind() == SyntaxKind::CallExpression {
                Walk::SkipChildren
            } else {
                Walk::Descend
            }
        });
        let mut expect = Vec::new();
        fn rec(n: Node, out: &mut Vec<Node>) {
            out.push(n);
            if n.kind() != SyntaxKind::CallExpression {
                n.for_each_child(|c| {
                    rec(c, out);
                    false
                });
            }
        }
        rec(sf, &mut expect);
        assert_eq!(seen, expect);
        // The stack walk of the rules (`nodeToVisit`), on indexes.
        let mut seen = Vec::new();
        let mut stack: Vec<u32> = order.children(0).collect();
        while let Some(i) = stack.pop() {
            seen.push(order.node(i));
            stack.extend(order.children(i));
        }
        let mut expect = Vec::new();
        let mut stack: Vec<Node> = sf.iter_children().collect();
        while let Some(n) = stack.pop() {
            expect.push(n);
            stack.extend(n.iter_children());
        }
        assert_eq!(seen, expect);
    }
}
