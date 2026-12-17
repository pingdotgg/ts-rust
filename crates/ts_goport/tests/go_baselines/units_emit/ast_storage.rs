//! The syntax tree in the object heap. PORT: no Go counterpart. In Go each
//! node, list and text is an object of its own, and the garbage collector
//! frees it. Here they are in the memory of their file or of the thread that
//! made them (`ast::heaps`). These tests check that the tree reads as in Go,
//! and that its memory goes with its owner.

use std::sync::Arc;

use ts_goport::ast::{
    FlowNodeId, FlowSwitchClauseData, enter_freeable_parse, enter_print_scope, exit_print_scope,
    file_version_probe, free_synthetic_nodes, release_file_version_pins, set_parent_in_children,
    synthetic_live_bytes,
};
use ts_goport::core::live_bytes;
use ts_goport::frontend::parser::{SourceFileParseOptions, parse_source_file};
use ts_goport::frontend::tspath::Path;
use ts_goport::prelude::*;
use ts_goport::program::bind_file_outside_program;

use super::childprog::in_child;

/// Classes, JSX, types, JSDoc and names of each kind.
const TEXT: &str = "/** @param {number} a The \u{e9}t\u{e9}. */\n\
    export async function f(a, b = 1) { return a + b; }\n\
    @dec class C extends f(1) { static #p = /re/g; get [`k${f}`]() { return this?.#p!; } }\n\
    /** @type {string[]} */\nlet x = [1, 0x10, 10n, 's', ...f].map(y => <div a={y}>t{y}</div>);\n\
    for (const [k, , v = 2] of x) { if (k) continue; else break; }\n";

fn parse(name: &str, text: impl Into<FileText>) -> Arc<SourceFile> {
    let opts = SourceFileParseOptions {
        file_name: name.to_string(),
        path: Path::from(name),
        ..Default::default()
    };
    parse_source_file(&opts, text, ScriptKind::JSX)
}

/// A file that its last `Arc` frees.
fn parse_freeable(name: &str, text: impl Into<FileText>) -> Arc<SourceFile> {
    let _freeable = enter_freeable_parse();
    parse(name, text)
}

/// `node` and the nodes below it, with their JSDoc.
fn nodes(node: Node) -> Vec<Node> {
    let mut all = vec![node];
    let mut at = 0;
    while at < all.len() {
        let n = all[at];
        all.extend(n.iter_children());
        all.extend(n.js_doc(get_source_file_of_node(n)).iter());
        at += 1;
    }
    all
}

/// What the reads of one node give.
type Facts = (SyntaxKind, TextRange, NodeFlags, SyntaxKind, String);

fn facts(root: Node) -> Vec<Facts> {
    nodes(root)
        .into_iter()
        .map(|n| {
            (
                n.kind(),
                n.loc(),
                n.flags(),
                n.parent().kind(),
                n.text().to_string(),
            )
        })
        .collect()
}

/// Runs `f` on a thread of its own, so the synthetic nodes of the thread are
/// those of `f`.
fn on_thread<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    std::thread::scope(|s| s.spawn(f).join().expect("the test thread"))
}

#[test]
fn a_node_and_a_list_are_handles_of_4_bytes() {
    assert_eq!((size_of::<Node>(), size_of::<NodeList>()), (4, 4));
}

// ── The fields of a node ──────────────────────────────────────────────

#[test]
fn identifier_texts_read_back() {
    let f = NodeFactory::new();
    for (text, keyword) in [
        ("abc", false),
        ("", false),
        ("await", true),
        ("\u{e9}t\u{e9}", false),
    ] {
        let id = f.new_identifier(text);
        assert_eq!((id.text(), id.text_is_keyword()), (text, keyword));
        assert_eq!(id.text_name(), Name::from(text));
    }
    let private = f.new_private_identifier("#await");
    assert_eq!(
        (private.text(), private.text_is_keyword()),
        ("#await", false)
    );
}

#[test]
fn parsed_names_and_modifier_flags_read_back() {
    let file = parse(
        "/names.js",
        "export async function type() {} class C { static #c; }",
    );
    let [function, class] = [0, 1].map(|i| file.statements().nodes().get(i));
    let member = class.members().get(0);
    assert!(function.name().text() == "type" && function.name().text_is_keyword());
    assert!(member.name().text() == "#c" && !member.name().text_is_keyword());
    let flags = [function, class, member].map(Node::modifier_flags);
    let export_async = ModifierFlags::EXPORT | ModifierFlags::ASYNC;
    assert_eq!(
        flags,
        [export_async, ModifierFlags::NONE, ModifierFlags::STATIC]
    );
}

/// The parser reads short, long and many names.
#[test]
fn identifiers_of_every_length_read_back() {
    let names: Vec<String> = (1..=40)
        .map(|n| "m".repeat(n))
        .chain((0..5000).map(|i| format!("name_{i}")))
        .collect();
    let file = parse("/idents.js", FileText::Shared(names.join(";\n").into()));
    let statements = file.statements().nodes();
    assert_eq!(statements.len(), names.len());
    for (statement, name) in statements.iter().zip(&names) {
        assert_eq!(statement.expression().text(), name);
    }
}

#[test]
fn child_fields_read_what_the_factory_wrote() {
    let f = NodeFactory::new();
    let [a, b, p] = ["a", "b", "p"].map(|name| f.new_identifier(name));
    let access = f.new_property_access_expression(a, Node::NIL, b, NodeFlags::NONE);
    assert_eq!((access.expression(), access.name()), (a, b));
    assert!(access.question_dot_token().is_nil() && access.type_().is_nil());
    let statement = f.new_expression_statement(access);
    assert_eq!(statement.expression(), access);
    assert!(statement.name().is_nil());
    let question = f.new_token(SyntaxKind::QuestionToken);
    let signature =
        f.new_property_signature_declaration(ModifierList::NIL, p, question, Node::NIL, Node::NIL);
    assert_eq!((signature.name(), signature.postfix_token()), (p, question));
    assert_eq!(signature.question_token(), question);
    let name = f.new_qualified_name(a, b);
    assert_eq!((name.left(), name.right()), (a, b));
}

#[test]
fn type_and_initializer_fields_read_what_the_factory_wrote() {
    let f = NodeFactory::new();
    let x = f.new_identifier("x");
    let number = f.new_keyword_type_node(SyntaxKind::NumberKeyword);
    let one = f.new_numeric_literal("1", TokenFlags::NONE);
    for type_node in [number, Node::NIL] {
        for initializer in [one, Node::NIL] {
            let n = f.new_variable_declaration(x, Node::NIL, type_node, initializer);
            assert_eq!((n.type_(), n.initializer()), (type_node, initializer));
        }
    }
    let plain = f.new_type_reference_node(x, NodeList::NIL);
    assert!(plain.type_name() == x && plain.type_argument_list().is_nil());
    let arguments = f.new_node_list(&[number]);
    let generic = f.new_type_reference_node(x, arguments);
    assert_eq!(generic.type_argument_list(), arguments);
}

#[test]
fn synthetic_expression_keeps_its_type() {
    let f = NodeFactory::new();
    let e = f.new_synthetic_expression(TypeId::of(42), true, Node::NIL);
    assert_eq!(e.synthetic_type(), TypeId::of(42));
    assert!(e.is_spread() && e.tuple_name_source().is_nil());
}

/// A node has the list that the factory got, as a Go `*NodeList`.
#[test]
fn a_node_keeps_the_list_that_it_was_made_with() {
    let f = NodeFactory::new();
    let a = f.new_identifier("a");
    let list = f.new_node_list_with_loc(&[a], TextRange::new(1, 4));
    let block = f.new_block(list, false);
    assert_eq!(block.statement_list(), list);
    assert_ne!(f.new_node_list_with_loc(&[a], TextRange::new(1, 4)), list);
    let missing = f.new_missing_node_list(TextRange::new(2, 2));
    assert!(f.new_block(missing, false).statement_list().is_missing());
    let nil = f.new_variable_declaration_list(NodeList::NIL, NodeFlags::NONE);
    assert!(nil.declarations().is_nil());
}

/// Go `SetModifiers` (ast_generated.go:11904) has a case for 31 kinds. An
/// enum member and a function type have a modifiers field, but Go has no
/// case for them, so the call leaves them as they were.
#[test]
fn set_node_modifiers_skips_the_kinds_that_go_skips() {
    let f = NodeFactory::new();
    let [a, t] = ["a", "T"].map(|name| f.new_identifier(name));
    let any = f.new_keyword_type_node(SyntaxKind::AnyKeyword);
    let nil = Node::NIL;
    let member = f.new_enum_member(a, nil);
    let function = f.new_function_type_node(NodeList::NIL, f.new_node_list(&[]), any);
    let parameter = f.new_type_parameter_declaration(ModifierList::NIL, t, nil, nil, nil);
    let export = f.new_modifier_list(&[f.new_modifier(SyntaxKind::ExportKeyword)]);
    for n in [member, function, parameter] {
        n.set_modifiers(export);
    }
    assert!(member.modifiers().is_nil() && function.modifiers().is_nil());
    assert_eq!(parameter.modifiers(), export);
}

#[test]
fn a_modifier_write_changes_the_modifier_flags() {
    let f = NodeFactory::new();
    let list = |kind| f.new_modifier_list(&[f.new_modifier(kind)]);
    let export = list(SyntaxKind::ExportKeyword);
    let declarations = f.new_variable_declaration_list(NodeList::NIL, NodeFlags::NONE);
    let statement = f.new_variable_statement(export, declarations);
    assert_eq!(statement.modifier_flags(), ModifierFlags::EXPORT);
    statement.set_modifiers(list(SyntaxKind::DeclareKeyword));
    assert_eq!(statement.modifier_flags(), ModifierFlags::AMBIENT);
    statement.set_modifiers(ModifierList::NIL);
    assert_eq!(statement.modifier_flags(), ModifierFlags::NONE);
    assert_eq!(export.nodes().get(0).kind(), SyntaxKind::ExportKeyword);
}

#[test]
fn a_write_keeps_the_old_list() {
    let f = NodeFactory::new();
    let export = f.new_modifier(SyntaxKind::ExportKeyword);
    let declarations = f.new_variable_declaration_list(NodeList::NIL, NodeFlags::NONE);
    let statement = f.new_variable_statement(f.new_modifier_list(&[export]), declarations);
    let old = statement.modifiers();
    statement.set_modifiers(ModifierList::NIL);
    assert!(statement.modifiers().is_nil());
    assert_eq!(old.nodes().to_vec(), [export]);
    assert_eq!(old.modifier_flags(), ModifierFlags::EXPORT);
}

// ── Children and parents ──────────────────────────────────────────────

/// Children in the order of Go `ForEachChild`.
#[test]
fn direct_children_preserve_upstream_field_and_list_order() {
    let f = NodeFactory::new();
    let [a, b, c] = ["a", "b", "c"].map(|name| f.new_identifier(name));
    let [question, colon] =
        [SyntaxKind::QuestionToken, SyntaxKind::ColonToken].map(|k| f.new_token(k));
    let export = f.new_modifier(SyntaxKind::ExportKeyword);
    let modifiers = f.new_modifier_list(&[export]);
    let do_statement = f.new_do_statement(a, b);
    let conditional = f.new_conditional_expression(a, question, b, colon, c);
    let import = f.new_import_declaration(modifiers, a, b, c);
    let list = f.new_syntax_list(&[c, a, b]);
    for (n, children) in [
        (do_statement, vec![a, b]),
        (conditional, vec![a, question, b, colon, c]),
        (import, vec![export, a, b, c]),
        (list, vec![c, a, b]),
    ] {
        assert_eq!(
            n.iter_children().collect::<Vec<_>>(),
            children,
            "{:?}",
            n.kind()
        );
    }
}

#[test]
fn jsdoc_parameter_child_order_uses_runtime_name_position() {
    let f = NodeFactory::new();
    let [tag, name, comment] = ["param", "a", "c"].map(|name| f.new_identifier(name));
    let ty = f.new_js_doc_type_expression(f.new_keyword_type_node(SyntaxKind::AnyKeyword));
    let comments = f.new_node_list(&[comment]);
    for (is_name_first, order) in [
        (true, [tag, name, ty, comment]),
        (false, [tag, ty, name, comment]),
    ] {
        let n = f.new_js_doc_parameter_or_property_tag(
            SyntaxKind::JsDocParameterTag,
            tag,
            name,
            false,
            ty,
            is_name_first,
            comments,
        );
        assert_eq!(n.iter_children().collect::<Vec<_>>(), order);
    }
}

#[test]
fn try_for_each_child_stops_at_the_first_break() {
    let f = NodeFactory::new();
    let [a, b, c] = ["a", "b", "c"].map(|name| f.new_identifier(name));
    let list = f.new_syntax_list(&[a, b, c]);
    let mut visited = Vec::new();
    assert!(list.for_each_child(|n| {
        visited.push(n);
        n == b
    }));
    assert_eq!(visited, [a, b]);
}

/// A node can be a child of two nodes. It has the last parent that was set,
/// and the first node keeps its children, as in Go.
#[test]
fn child_links_follow_the_parent_writes() {
    let f = NodeFactory::new();
    let [a, b] = ["a", "b"].map(|name| f.new_identifier(name));
    let (first, second) = (f.new_qualified_name(a, b), f.new_qualified_name(b, a));
    for parent in [first, second, first] {
        set_parent_in_children(parent);
        assert!(a.parent() == parent && b.parent() == parent);
        assert_eq!(first.iter_children().collect::<Vec<_>>(), [a, b]);
        assert_eq!(second.iter_children().collect::<Vec<_>>(), [b, a]);
    }
    let twice = f.new_qualified_name(first, first);
    set_parent_in_children(twice);
    assert_eq!(twice.iter_children().collect::<Vec<_>>(), [first, first]);
    assert_eq!(first.parent(), twice);
}

#[test]
fn every_node_finds_its_source_file() {
    let (a, b) = (parse("/find/a.jsx", TEXT), parse("/find/b.jsx", TEXT));
    for file in [&a, &b] {
        for n in nodes(file.root) {
            assert_eq!(get_source_file_of_node(n), file.root, "{:?}", n.kind());
            assert_eq!(n.file_index(), file.id());
        }
    }
    let f = NodeFactory::new();
    let name = f.new_identifier("s");
    assert!(get_source_file_of_node(name).is_nil());
    set_node_parent(name, a.statements().nodes().get(0));
    assert_eq!(get_source_file_of_node(name), a.root);
}

/// A parent can be a node of another file, as a Go pointer can. It reads
/// back also when the file of the child is dead and its memory waits.
#[test]
fn a_parent_in_another_file_reads_back() {
    let a = parse("/foreign/a.js", "x;");
    let b = parse_freeable("/foreign/b.js", "y;");
    let (x, y) = (a.statements().nodes().get(0), b.statements().nodes().get(0));
    set_node_parent(y, x);
    assert_eq!((y.parent(), y.parent().parent()), (x, a.root));
    assert_eq!(get_source_file_of_node(y), a.root);
    assert_eq!(y.file_index(), b.id());
    drop(b);
    assert_eq!(y.parent(), x);
}

// ── Files and threads ─────────────────────────────────────────────────

/// The nodes of the parser belong to its file. A synthetic node stays one
/// when it is a child of them.
#[test]
fn parser_factory_writes_into_the_file_store() {
    let file = new_file_id();
    let f = NodeFactory::for_file(file, FileLife::Static);
    let [a, b] = ["a", "b"].map(|name| f.new_identifier(name));
    let name = f.new_qualified_name(a, b);
    set_node_parent(a, name);
    set_node_loc(a, TextRange::new(0, 1));
    set_node_flags(name, NodeFlags::AMBIENT);
    assert!(
        [a, b, name]
            .iter()
            .all(|n| n.file_index() == file && !is_synthetic_node(*n))
    );
    assert_eq!((a.parent(), a.loc()), (name, TextRange::new(0, 1)));
    assert_eq!(
        (name.flags(), name.loc()),
        (NodeFlags::AMBIENT, TextRange::undefined())
    );
    let synthetic = NodeFactory::new().new_identifier("s");
    assert_eq!(f.new_qualified_name(name, synthetic).right(), synthetic);
    assert!(is_synthetic_node(synthetic));
}

#[test]
fn a_parse_on_another_thread_equals_a_serial_parse() {
    let serial = parse("/serial.jsx", TEXT);
    let other = on_thread(|| parse("/other.jsx", TEXT));
    let expected = facts(serial.root);
    assert!(
        expected
            .iter()
            .any(|n| n.0 == SyntaxKind::JsDocParameterTag)
    );
    assert_eq!(facts(other.root), expected);
    assert_eq!(other.node_count, serial.node_count);
}

#[test]
fn owned_parse_reads_like_a_static_parse() {
    let fixed = parse("/static.jsx", TEXT);
    let owned = parse_freeable("/owned.jsx", TEXT);
    assert!(owned.is_freeable() && !fixed.is_freeable());
    assert_eq!(facts(owned.root), facts(fixed.root));
}

/// A parse worker can make a freeable file. A file that nobody takes is
/// freed with its text.
#[test]
fn owned_detached_parse_reads_like_a_static_parse() {
    let worker = |name: &str| on_thread(|| parse_freeable(name, FileText::Shared(Arc::from(TEXT))));
    let (taken, fixed) = (worker("/taken.jsx"), parse("/fixed.jsx", TEXT));
    assert_eq!(facts(taken.root), facts(fixed.root));
    let untaken = worker("/untaken.jsx");
    let text = untaken.text.weak().expect("a shared text");
    drop(untaken);
    assert!(text.upgrade().is_none());
}

#[test]
fn parallel_parses_keep_every_node() {
    let expected = facts(parse("/parallel.jsx", TEXT).root);
    std::thread::scope(|s| {
        for thread in 0..8 {
            let expected = &expected;
            s.spawn(move || {
                let files: Vec<_> = (0..50)
                    .map(|i| parse(&format!("/parallel/{thread}/{i}.jsx"), TEXT))
                    .collect();
                for file in files {
                    assert_eq!(facts(file.root), *expected);
                }
            });
        }
    });
}

/// The first read of the facts keeps them in the node. Threads can make it
/// at the same time.
#[test]
fn all_threads_compute_the_same_subtree_facts() {
    let all = nodes(parse("/facts.jsx", TEXT).root);
    let read = || all.iter().map(|n| n.subtree_facts()).collect::<Vec<_>>();
    let threads: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..8).map(|_| s.spawn(read)).collect();
        threads
            .into_iter()
            .map(|t| t.join().expect("a reader"))
            .collect()
    });
    assert!(threads.iter().all(|facts| *facts == read()));
}

/// The memory of a dead file waits for two calls of
/// `release_file_version_pins`, and then other nodes use it.
#[test]
fn a_dead_file_gives_its_memory_back_after_two_releases() {
    let name = "a_dead_file_gives_its_memory_back_after_two_releases";
    in_child(module_path!(), name, || {
        let file = parse_freeable("/dead.jsx", TEXT);
        let (root, probe) = (file.root, file_version_probe(file.root).expect("freeable"));
        // `facts` pins the file, so it dies in the release.
        let (id, expected) = (file.id(), facts(root));
        drop(file);
        release_file_version_pins();
        assert!(probe.is_freed());
        let live = live_bytes();
        release_file_version_pins();
        assert_eq!(live_bytes(), live);
        assert_eq!(
            (root.file_index(), root.kind()),
            (id, SyntaxKind::SourceFile)
        );
        release_file_version_pins();
        assert!(live_bytes() < live);
        // A debug build finds a read of freed memory.
        let kind = std::panic::catch_unwind(|| root.kind()).ok();
        assert_eq!(kind.is_none(), cfg!(debug_assertions));
        assert_eq!(kind.unwrap_or(SyntaxKind::Unknown), SyntaxKind::Unknown);
        assert_eq!(facts(parse("/next.jsx", TEXT).root), expected);
    });
}

/// A read of the data of a freeable file pins the file for the thread. The
/// release of the pins frees a file that has no other holder.
#[test]
fn a_pin_release_takes_a_dead_file_out_of_the_registry() {
    let file = parse_freeable("/pins/a.js", "a;");
    let (id, root) = (file.id(), file.root);
    let probe = file_version_probe(root).expect("freeable");
    assert_eq!(source_file(root).id(), id);
    drop(file);
    assert!(!probe.is_freed());
    release_file_version_pins();
    assert!(probe.is_freed() && file_version_probe(root).is_none());
    let read = std::panic::catch_unwind(|| source_file(root).id());
    let message = read.expect_err("a read of a dead file panics");
    let expected = format!("file version {id} is released");
    assert_eq!(message.downcast_ref::<String>(), Some(&expected));
}

#[test]
fn the_pins_of_a_thread_go_with_the_thread() {
    let probe = on_thread(|| {
        let file = parse_freeable("/pins/b.js", "b;");
        let root = file.root;
        assert_eq!(source_file(root).id(), file.id());
        drop(file);
        let probe = file_version_probe(root).expect("freeable");
        assert!(!probe.is_freed());
        probe
    });
    assert!(probe.is_freed());
}

#[test]
fn node_ids_are_never_given_twice() {
    let mut seen = FxHashSet::default();
    on_thread(|| {
        for _ in 0..100 {
            let node = NodeFactory::new().new_identifier("a");
            assert!(seen.insert(get_node_id(node)));
            assert!(!seen.insert(get_node_id(node)));
            free_synthetic_nodes();
        }
    });
}

// ── Synthetic nodes ───────────────────────────────────────────────────

/// The parser makes the JSDoc types that it puts in a JS declaration as nodes
/// of the file, not of the thread.
fn check_reparsed_nodes(file: &SourceFile) {
    assert!(!file.reparsed_clones.is_empty());
    let all = nodes(file.root);
    assert!(
        all.iter()
            .any(|n| n.flags().intersects(NodeFlags::REPARSED))
    );
    assert!(all.iter().all(|n| n.file_index() == file.id()));
    assert_eq!(synthetic_live_bytes(), 0);
}

#[test]
fn reparsed_jsdoc_lists_stay_in_the_file() {
    on_thread(|| check_reparsed_nodes(&parse("/reparsed.jsx", TEXT)));
}

#[test]
fn reparsed_jsdoc_lists_stay_in_the_file_version() {
    on_thread(|| check_reparsed_nodes(&parse_freeable("/reparsed.v2.jsx", TEXT)));
}

#[test]
fn synthetic_lists_keep_go_pointer_identity_until_freed() {
    on_thread(|| {
        let f = NodeFactory::new();
        let a = f.new_identifier("a");
        let block = f.new_block(f.new_node_list(&[a]), false);
        let read = block.statement_list();
        assert_eq!(read, block.statement_list());
        assert_eq!(read.nodes().to_vec(), [a]);
        assert!(synthetic_live_bytes() > 0);
        free_synthetic_nodes();
        assert_eq!(synthetic_live_bytes(), 0);
    });
}

/// New nodes do not move the old ones, and another thread reads them.
#[test]
fn synthetic_entries_stay_in_place_across_chunks() {
    on_thread(|| {
        let f = NodeFactory::new();
        let ids: Vec<Node> = (0..50_000)
            .map(|i| f.new_identifier(format!("n{i}")))
            .collect();
        let list = f.new_node_list(&ids);
        let check = || {
            assert_eq!(list.nodes().len(), ids.len());
            for (i, n) in list.nodes().iter().enumerate() {
                assert_eq!(n.text(), format!("n{i}"));
            }
        };
        check();
        on_thread(check);
    });
}

/// The checker makes a tree and another thread prints it. The nodes that the
/// other thread makes are others.
#[test]
fn another_thread_reads_a_synthetic_tree() {
    let f = NodeFactory::new();
    let [a, b] = ["a", "b"].map(|name| f.new_identifier(name));
    let block = f.new_block(f.new_node_list(&[a, b]), false);
    set_parent_in_children(block);
    on_thread(|| {
        assert_eq!(block.statement_list().nodes().to_vec(), [a, b]);
        assert_eq!(
            (a.text(), a.parent(), a.parent().kind()),
            ("a", block, SyntaxKind::Block)
        );
        let own = NodeFactory::new().new_identifier("own");
        assert!(own != a && own != b && own != block);
    });
    assert_eq!(b.text(), "b");
}

/// Many to-string calls use one piece of memory.
#[test]
fn print_scopes_free_full_chunks() {
    on_thread(|| {
        let printer = NodeFactory::new();
        printer.set_print_owned();
        let mut first = None;
        for _ in 0..1000 {
            enter_print_scope();
            let ids: Vec<Node> = (0..100)
                .map(|i| printer.new_identifier(format!("n{i}")))
                .collect();
            assert!(
                ids.iter()
                    .enumerate()
                    .all(|(i, n)| n.text() == format!("n{i}"))
            );
            exit_print_scope(|_| ());
            assert_eq!(
                *first.get_or_insert(synthetic_live_bytes()),
                synthetic_live_bytes()
            );
        }
    });
}

// ── Flags and flow nodes ──────────────────────────────────────────────

#[test]
fn reparsed_node_flag_matches_upstream_bit() {
    assert_eq!(NodeFlags::REPARSED, NodeFlags(1 << 3));
    assert_eq!(NodeFlags::CONTAINS_THIS, NodeFlags(1 << 7));
    assert_eq!(ModifierFlags::EXPORT, ModifierFlags(1 << 5));
}

/// Go ast/flow.go:9.
#[test]
fn flags_match_typescript_go_bit_layout() {
    let flags = [
        FlowFlags::UNREACHABLE,
        FlowFlags::START,
        FlowFlags::BRANCH_LABEL,
        FlowFlags::LOOP_LABEL,
        FlowFlags::ASSIGNMENT,
        FlowFlags::TRUE_CONDITION,
        FlowFlags::FALSE_CONDITION,
        FlowFlags::SWITCH_CLAUSE,
        FlowFlags::ARRAY_MUTATION,
        FlowFlags::CALL,
        FlowFlags::REDUCE_LABEL,
        FlowFlags::REFERENCED,
        FlowFlags::SHARED,
    ];
    for (bit, flag) in flags.into_iter().enumerate() {
        assert_eq!(flag, FlowFlags(1 << bit));
    }
    assert_eq!(
        FlowFlags::LABEL,
        FlowFlags::BRANCH_LABEL | FlowFlags::LOOP_LABEL
    );
    assert_eq!(
        FlowFlags::CONDITION,
        FlowFlags::TRUE_CONDITION | FlowFlags::FALSE_CONDITION
    );
}

/// Binds `text` and gives the flow node of the expression statement `name;`.
fn flow_nodes<const N: usize>(text: &'static str, names: [&str; N]) -> [FlowNodeId; N] {
    let file = parse("/flow.js", text);
    bind_file_outside_program(file.root);
    let all = nodes(file.root);
    names.map(|name| {
        let is_it = |n: &&Node| {
            n.kind() == SyntaxKind::ExpressionStatement && n.expression().text() == name
        };
        all.iter().find(is_it).expect(name).expression().flow_node()
    })
}

/// The first reference sets `Referenced`, the next ones `Shared`. The flow
/// node of a branch is in the label of the branch and in the label after the
/// `if`. A label has its antecedents in the order of the source.
#[test]
fn reference_and_label_transitions_match_upstream() {
    let [start, assigned] = flow_nodes("a; x = 1; b;", ["a", "b"]);
    assert_eq!(start.flags(), FlowFlags::START | FlowFlags::REFERENCED);
    assert_eq!(assigned.flags(), FlowFlags::ASSIGNMENT);

    let [start, b, c, end] = flow_nodes("a; if (x) { b; } else { c; } d;", ["a", "b", "c", "d"]);
    let shared = FlowFlags::REFERENCED | FlowFlags::SHARED;
    assert_eq!(start.flags(), FlowFlags::START | shared);
    assert_eq!(b.flags(), FlowFlags::TRUE_CONDITION | shared);
    assert_eq!(c.flags(), FlowFlags::FALSE_CONDITION | shared);
    assert!(b.antecedent() == start && c.antecedent() == start);
    assert_eq!(end.flags(), FlowFlags::BRANCH_LABEL);
    assert_eq!(end.antecedents().into_iter().collect::<Vec<_>>(), [b, c]);
    // As in Go, a field that the kind does not use is nil.
    assert!(start.antecedent().is_nil() && start.antecedents().is_nil());
    assert!(end.antecedent().is_nil() && end.node().is_nil());
}

/// Go `combineFlowLists` (binder.go) for a `finally` block: the end of the
/// `try` block, then its start, also when they are one flow node.
#[test]
fn combined_lists_preserve_duplicates_order_and_reference_flags() {
    let [start, end] = flow_nodes("try { a; } finally { b; }", ["a", "b"]);
    assert_eq!(
        start.flags(),
        FlowFlags::START | FlowFlags::REFERENCED | FlowFlags::SHARED
    );
    assert_eq!(
        end.antecedents().into_iter().collect::<Vec<_>>(),
        [start, start]
    );
}

#[test]
fn switch_payload_retains_exact_clause_range() {
    let clauses = flow_nodes(
        "switch (x) { case 1: a; break; case 2: case 3: b; break; default: c; }",
        ["a", "b", "c"],
    );
    let ranges = clauses.map(|clause| {
        assert!(clause.flags().intersects(FlowFlags::SWITCH_CLAUSE));
        let data = clause.as_flow_switch_clause_data();
        assert_eq!(data.switch_statement.kind(), SyntaxKind::SwitchStatement);
        assert!(!data.is_empty());
        (data.clause_start, data.clause_end)
    });
    assert_eq!(ranges, [(0, 1), (1, 3), (3, 4)]);
    let empty = FlowSwitchClauseData {
        switch_statement: Node::NIL,
        clause_start: 4,
        clause_end: 4,
    };
    assert!(empty.is_empty());
}
