//! PORT: no Go counterpart. Go's GC frees a `*ast.SourceFile` when no
//! program and no parse cache entry holds it. Here each new version of a
//! path that the language server published before is a freeable file
//! (`ast::freeable_path`): the parse cache entry and the tables of each
//! program version that has the file hold it. It dies with its last holder,
//! and a later read of its file data panics. The memory of its nodes,
//! symbols and flow nodes waits for two more program releases
//! (`ast::release_file_version_pins`) and is then used again. The first
//! version of a file that the server parsed before its first program release
//! and every file of the CLI are static.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::mpsc;

use ts_goport::ast::{
    FileVersionProbe, dead_file_versions, file_bind_data, file_version_probe, file_versions_made,
    free_file_versions, source_file, source_file_ecma_line_map, source_file_get_declaration_map,
    source_file_get_name_table, source_file_imports, source_file_info, source_file_text,
};
use ts_goport::astdata::SyntaxKind;
use ts_goport::core::{Node, live_bytes};
use ts_goport::frontend::compiler::NewProgram;
use ts_goport::lsp::lsproto;
use ts_goport::program::{self, ls_program};
use ts_goport::project::Session;

use super::projecttestutil::{self, FileMap, files, wrapped_map_fs};
use super::util::*;

const CONFIG: &str = "/home/projects/TS/p1/tsconfig.json";
const INDEX_URI: &str = "file:///home/projects/TS/p1/index.ts";
const INDEX_FILE: &str = "/home/projects/TS/p1/index.ts";
const INDEX_TEXT: &str = "import { a } from './a';\nexport const x = a + 1;";
const A_FILE: &str = "/home/projects/TS/p1/a.ts";
const A_URI: &str = "file:///home/projects/TS/p1/a.ts";
const A_TEXT: &str = "export const a = 1;";

fn p1_files() -> FileMap {
    files(&[
        (CONFIG, "{}"),
        (INDEX_FILE, INDEX_TEXT),
        (A_FILE, A_TEXT),
        ("/home/projects/TS/p1/b.ts", "export const b = 1;"),
    ])
}

/// A session with index.ts open and its program loaded.
fn open_p1() -> Rc<Session> {
    let session = bare_session(p1_files());
    open(&session, INDEX_URI, INDEX_TEXT);
    let _ = language_service(&session, INDEX_URI);
    session
}

/// Replaces the `1` of `INDEX_TEXT` (a body edit, which clones the
/// program) and loads the program. The snapshot change releases the old
/// program, and its files leave the parse cache.
fn body_edit(session: &Rc<Session>, version: i32, digit: &str) {
    edit(session, INDEX_URI, version, (1, 21), (1, 22), digit);
    let _ = language_service(session, INDEX_URI);
    session.wait_for_background_tasks();
}

/// Adds an import to index.ts (a new program load) and loads the program.
fn import_edit(session: &Rc<Session>, version: i32) {
    edit(
        session,
        INDEX_URI,
        version,
        (0, 0),
        (0, 0),
        "import { b } from './b';\n",
    );
    let _ = language_service(session, INDEX_URI);
    session.wait_for_background_tasks();
}

/// The root of `name` in `p`.
fn root(p: &NewProgram, name: &str) -> Node {
    p.get_source_file(name)
        .unwrap_or_else(|| panic!("{name} is in the program"))
        .root
}

child_test! {
    // Each edit of index.ts makes a freeable version. A version dies when
    // the programs that have it are released and its parse leaves the
    // parse cache, so N edits leave one live version. The first version of
    // index.ts and the unchanged a.ts stay static and readable.
    fn edited_file_versions_die_with_their_last_holder() {
        let session = open_p1();
        let first = root(&program(&session, INDEX_URI), INDEX_FILE);
        assert!(free_file_versions(), "a session process frees file versions");
        assert!(file_version_probe(first).is_none(), "the first version is static");

        body_edit(&session, 2, "2");
        let p2 = program(&session, INDEX_URI);
        let second = file_version_probe(root(&p2, INDEX_FILE))
            .expect("the edited version of a published path is freeable");
        assert!(file_version_probe(root(&p2, A_FILE)).is_none(), "a.ts is static");
        drop(p2);

        body_edit(&session, 3, "3");
        let third = file_version_probe(root(&program(&session, INDEX_URI), INDEX_FILE))
            .expect("the edited version is freeable");
        assert!(second.is_freed(), "the version of a released program is not freed");
        assert!(!third.is_freed());

        import_edit(&session, 4);
        let p4 = program(&session, INDEX_URI);
        let fourth = file_version_probe(root(&p4, INDEX_FILE)).expect("the edited version is freeable");
        assert!(third.is_freed(), "the version of a released clone is not freed");
        assert!(!fourth.is_freed());
        assert_eq!((file_versions_made(), dead_file_versions()), (3, 2));

        assert_eq!(sem_diag_count(&p4, INDEX_FILE), 0);
        assert_eq!(source_file_info(first).file_name(), INDEX_FILE);
    }
}

child_test! {
    // textleak1: the text of an edited version is shared
    // (`FileText::Shared`), and it goes with the version. The file keeps the
    // Go `Hash` that the parse cache set. The first version of index.ts
    // keeps its static text.
    fn edited_file_texts_die_with_their_version() {
        let session = open_p1();
        let first = root(&program(&session, INDEX_URI), INDEX_FILE);
        assert!(source_file_text(first).weak().is_none(), "the first version is static");

        body_edit(&session, 2, "2");
        let (second_text, second) = {
            let p2 = program(&session, INDEX_URI);
            let parsed = p2
                .get_source_file(INDEX_FILE)
                .expect("index.ts is in the program");
            assert_eq!(&*parsed.text, "import { a } from './a';\nexport const x = a + 2;");
            assert_eq!(
                parsed.hash.get(),
                Some(&xxhash_rust::xxh3::xxh3_128(parsed.text.as_bytes())),
                "the parse cache sets Go Hash"
            );
            let weak = parsed.text.weak().expect("the edited version's text is shared");
            assert!(
                source_file_text(parsed.root)
                    .weak()
                    .is_some_and(|text| text.ptr_eq(&weak)),
                "a reader of the text shares it"
            );
            let probe = file_version_probe(parsed.root).expect("the edited version is freeable");
            (weak, probe)
        };
        body_edit(&session, 3, "3");
        assert!(second.is_freed(), "the version of a released program is not freed");
        assert!(
            second_text.upgrade().is_none(),
            "the text of the dead version is not freed"
        );
        assert_eq!(&*source_file_text(first), INDEX_TEXT);
    }
}

/// The probes of the edited versions of `names` in `p`.
fn probes(p: &NewProgram, names: &[&str]) -> Vec<FileVersionProbe> {
    names
        .iter()
        .map(|name| {
            file_version_probe(root(p, name))
                .unwrap_or_else(|| panic!("the edited version of {name} is freeable"))
        })
        .collect()
}

/// The live bytes of the object heap after each of the edits 2 to 9. `edit`
/// does one with a version and a digit, and gives the probes of its file
/// versions. Each edit frees the versions of the edit before it.
fn live_bytes_after_edits(edit: impl Fn(i32, &str) -> Vec<FileVersionProbe>) -> Vec<usize> {
    let mut before = Vec::new();
    (2..=9)
        .map(|version| {
            let made = edit(version, &version.to_string());
            assert!(
                before.iter().all(FileVersionProbe::is_freed),
                "edit {version}: the version of the released program is not freed"
            );
            before = made;
            live_bytes()
        })
        .collect()
}

/// Checks that the last edits of `live_bytes_after_edits` add no memory. The
/// memory of two dead versions waits, so the first edits add some.
fn assert_no_growth(live: &[usize]) {
    assert!(live[4..].iter().all(|&bytes| bytes == live[4]), "{live:?}");
}

child_test! {
    // In a session process, an edited version has memory of its own by
    // default, and gives it back.
    fn owned_nodes_are_on_by_default_in_a_session() {
        let session = open_p1();
        let first_versions = live_bytes();
        let live = live_bytes_after_edits(|version, digit| {
            body_edit(&session, version, digit);
            probes(&program(&session, INDEX_URI), &[INDEX_FILE])
        });
        assert!(live[0] > first_versions, "the edited version takes memory");
        assert_no_growth(&live);
    }
}

child_test! {
    // The nodes of an edited version are the nodes of its text only, and they
    // die with it. The first version of each file is static.
    fn edited_file_nodes_die_with_their_version() {
        let session = open_p1();
        let first = root(&program(&session, INDEX_URI), INDEX_FILE);
        assert!(file_version_probe(first).is_none(), "a first version is static");
        let first_tree = tree(first);
        let node_count = source_file(first).node_count;
        let live = live_bytes_after_edits(|version, digit| {
            body_edit(&session, version, digit);
            let p = program(&session, INDEX_URI);
            assert_eq!(source_file(root(&p, INDEX_FILE)).node_count, node_count);
            probes(&p, &[INDEX_FILE])
        });
        assert_no_growth(&live);
        import_edit(&session, 10);
        let p10 = program(&session, INDEX_URI);
        let edited = root(&p10, INDEX_FILE);
        assert!(file_version_probe(edited).is_some());
        assert!(source_file(edited).node_count > node_count, "the added import has nodes");
        assert_eq!(edited.statements().len(), 3);
        assert_eq!(sem_diag_count(&p10, INDEX_FILE), 0);
        assert_eq!(tree(first), first_tree);
    }
}

/// The nodes of the tree of `root`, after a check that all walks give the
/// same children and that each child has its parent.
fn checked_tree(root: Node) -> Vec<Node> {
    let nodes = tree(root);
    for &n in &nodes {
        let mut children = Vec::new();
        n.for_each_child_and_lists(
            &mut |child| {
                children.push(child);
                false
            },
            &mut |_, _| {},
        );
        assert_eq!(
            n.iter_children().collect::<Vec<_>>(),
            children,
            "the children of {:?}",
            n.kind()
        );
        for child in children {
            assert_eq!(child.parent(), n, "{:?} in {:?}", child.kind(), n.kind());
        }
    }
    nodes
}

child_test! {
    // A bind of an edited version walks its tree, and gives the declarations
    // of the tree their symbols.
    fn edited_file_binds_through_its_child_links() {
        let session = open_p1();
        body_edit(&session, 2, "2");
        let p2 = program(&session, INDEX_URI);
        ls_program::bind_source_files(&p2);
        let edited = root(&p2, INDEX_FILE);
        assert!(file_version_probe(edited).is_some(), "the edited version is freeable");
        let nodes = checked_tree(edited);
        assert!(nodes.len() > 10);
        let x = edited.symbol().exports().get("x");
        assert!(nodes.contains(&x.value_declaration()), "x is declared in the edited version");
        assert_eq!(sem_diag_count(&p2, INDEX_FILE), 0);
    }
}

child_test! {
    // Each edited version binds into a heap of its own, which dies with the
    // version, so the live heap does not grow with body edits. The symbols of
    // a.ts, a static file, stay the same objects.
    fn edited_file_symbols_die_with_their_version() {
        let session = open_p1();
        let a_symbol = |p: &NewProgram| root(p, A_FILE).symbol();
        let p1 = program(&session, INDEX_URI);
        ls_program::bind_source_files(&p1);
        let first = a_symbol(&p1);
        assert!(first.is_some(), "a.ts is a module");
        drop(p1);
        let live = live_bytes_after_edits(|version, digit| {
            body_edit(&session, version, digit);
            let p = program(&session, INDEX_URI);
            ls_program::bind_source_files(&p);
            assert!(root(&p, INDEX_FILE).symbol().is_some(), "index.ts is a module");
            probes(&p, &[INDEX_FILE])
        });
        assert_no_growth(&live);

        let last = program(&session, INDEX_URI);
        assert_eq!(a_symbol(&last), first, "a.ts keeps its symbol");
        assert_eq!(first.declarations().first().copied(), Some(root(&last, A_FILE)));
        assert_eq!(sem_diag_count(&last, INDEX_FILE), 0);
    }
}

child_test! {
    // Two freeable versions that one bind binds (on bind threads, when
    // there are two) each have a heap of their own: their answers are
    // right, and when both die both heaps are freed.
    fn freeable_versions_bound_together_get_chunks_of_their_own() {
        let session = open_p1();
        open(&session, A_URI, A_TEXT);
        let _ = language_service(&session, A_URI);
        // Each round edits both files, then binds the program that has both.
        let live = live_bytes_after_edits(|version, digit| {
            edit(&session, INDEX_URI, version, (1, 21), (1, 22), digit);
            edit(&session, A_URI, version, (0, 17), (0, 18), digit);
            let p = program(&session, INDEX_URI);
            ls_program::bind_source_files(&p);
            session.wait_for_background_tasks();
            probes(&p, &[INDEX_FILE, A_FILE])
        });
        assert_no_growth(&live);
        let p = program(&session, INDEX_URI);
        let a_const = root(&p, A_FILE).symbol().exports().get("a");
        assert!(a_const.is_some(), "a.ts exports a");
        assert_eq!(a_const.name().as_str(), "a");
        assert_eq!(sem_diag_count(&p, INDEX_FILE), 0);
        assert_eq!(sem_diag_count(&p, A_FILE), 0);
    }
}

child_test! {
    // A holder of the frontend program keeps its file versions through the
    // parse. A thread seeded from a program version keeps them through the
    // version's tables after the release and after the frontend program
    // goes. Each version dies when its last holder lets go.
    fn program_and_seeded_thread_keep_file_versions() {
        let session = open_p1();
        body_edit(&session, 2, "2");
        let p2 = program(&session, INDEX_URI);
        let second = file_version_probe(root(&p2, INDEX_FILE)).expect("freeable");

        body_edit(&session, 3, "3");
        assert!(!second.is_freed(), "the held program keeps its file version");
        drop(p2);
        assert!(second.is_freed(), "the program's file version is not freed");

        let p3 = program(&session, INDEX_URI);
        let third = file_version_probe(root(&p3, INDEX_FILE)).expect("freeable");
        let (start, started) = mpsc::channel::<()>();
        let reader = {
            let _program = ls_program::enter(&p3);
            program::spawn_seeded_thread(move || {
                started.recv().expect("the test thread sends start");
                program::get_source_file(INDEX_FILE).is_some()
            })
        };
        drop(p3);

        body_edit(&session, 4, "4");
        assert!(!third.is_freed(), "the seeded thread keeps the file version");
        start.send(()).expect("the seeded thread waits");
        assert!(reader.join().expect("the seeded thread reads the released version"));
        assert!(third.is_freed(), "the file version outlives the seeded thread");
    }
}

const JS_URI: &str = "file:///home/projects/TS/p2/index.js";
const JS_FILE: &str = "/home/projects/TS/p2/index.js";
const JS_TEXT: &str = "/** @type {number} */\nexport const x = 1;\nconst y = ;\n";

/// The panic message of `read`, or `None` when it does not panic.
fn panic_message(read: impl FnOnce()) -> Option<String> {
    let payload = catch_unwind(AssertUnwindSafe(read)).err()?;
    Some(
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default(),
    )
}

child_test! {
    // A freeable version owns its file data: the parse diagnostics, the JSDoc
    // cache and the data of its bind. They go with it, and a read of them
    // panics after its death. A node read does not ask for the file. The
    // memory of the nodes waits for 2 more program releases, so here, 1
    // release later, such a read gives the old data
    // (`edited_file_blocks_wait_two_releases_then_get_reused`).
    fn freeable_version_owns_its_lists_and_a_stale_read_panics() {
        let session = bare_session(files(&[
            (
                "/home/projects/TS/p2/tsconfig.json",
                r#"{"compilerOptions": {"allowJs": true, "checkJs": true}}"#,
            ),
            (JS_FILE, JS_TEXT),
        ]));
        open_kind(&session, JS_URI, JS_TEXT, lsproto::LanguageKind::JAVA_SCRIPT);
        let first = root(&program(&session, JS_URI), JS_FILE);
        let diagnostics = |root: Node| -> Vec<(i32, i32, i32)> {
            source_file_info(root)
                .diagnostics
                .iter()
                .map(|d| (d.code, d.pos, d.end))
                .collect()
        };
        let static_diagnostics = diagnostics(first);
        assert!(!static_diagnostics.is_empty(), "index.js has a parse error");

        edit(&session, JS_URI, 2, (1, 17), (1, 18), "2");
        let (probe, edited, statement) = {
            let p = program(&session, JS_URI);
            let root = root(&p, JS_FILE);
            let probe = file_version_probe(root).expect("the edited version is freeable");
            (probe, root, root.statements().get(0))
        };
        // The edit keeps every length, so the positions do not change.
        assert_eq!(diagnostics(edited), static_diagnostics);
        let jsdoc = statement.js_doc(edited);
        assert_eq!(jsdoc.len(), 1);
        assert_eq!(jsdoc.get(0).kind(), SyntaxKind::JsDoc);
        let statement_kind = statement.kind();
        let statement_flags = statement.flags();
        assert!(edited.locals().is_some(), "index.js declares x and y");

        edit(&session, JS_URI, 3, (1, 17), (1, 18), "3");
        let live = program(&session, JS_URI);
        session.wait_for_background_tasks();
        assert!(probe.is_freed(), "the version of the released program is not freed");

        let _program = ls_program::enter(&live);
        let stale = format!("file version {} is released", edited.file_index());
        for (data, message) in [
            ("parser data", panic_message(|| drop(source_file_info(edited)))),
            ("bind data", panic_message(|| drop(file_bind_data(edited)))),
            ("JSDoc", panic_message(|| assert!(statement.js_doc(edited).is_empty()))),
        ] {
            assert_eq!(message.as_deref(), Some(stale.as_str()), "a read of the {data}");
        }
        assert_eq!(statement.kind(), statement_kind);
        assert_eq!(statement.flags(), statement_flags);
        assert_eq!(edited.statements().len(), 2);
        assert_eq!(statement.declaration_list().parent(), statement);
        assert!(edited.locals().is_some());
        assert_eq!(diagnostics(root(&live, JS_FILE)), static_diagnostics);
        assert_eq!(diagnostics(first), static_diagnostics, "the first version is static");
    }
}

child_test! {
    // The memory of a dead version waits for two more program releases (one
    // per edit here): until then a read of its nodes gives the old data. Then
    // it is freed for other nodes, so an edit takes no more memory.
    fn edited_file_blocks_wait_two_releases_then_get_reused() {
        let session = open_p1();
        let edit = |version: i32, digit: &str| {
            body_edit(&session, version, digit);
            root(&program(&session, INDEX_URI), INDEX_FILE)
        };
        let facts = |root: Node| tree(root).into_iter().map(node_facts).collect::<Vec<_>>();
        let second = edit(2, "2");
        let file = second.file_index();
        let probe = file_version_probe(second).expect("the edited version is freeable");
        let before = facts(second);
        for (version, digit) in [(3, "3"), (4, "4")] {
            edit(version, digit);
            assert!(probe.is_freed(), "the version of the released program is not freed");
            assert_eq!(second.file_index(), file, "edit {version}: the memory waits");
            assert_eq!(facts(second), before);
        }
        let live = live_bytes();
        for (version, digit) in [(5, "5"), (6, "6"), (7, "7")] {
            edit(version, digit);
            assert_ne!(second.file_index(), file, "edit {version}: the memory is freed");
            assert_eq!(live_bytes(), live, "edit {version}");
        }
        let p7 = program(&session, INDEX_URI);
        assert_eq!(text(&p7, INDEX_FILE), "import { a } from './a';\nexport const x = a + 7;");
        assert_eq!(sem_diag_count(&p7, INDEX_FILE), 0);
    }
}

/// The nodes of the tree of `root` in `for_each_child` order.
fn tree(root: Node) -> Vec<Node> {
    fn walk(n: Node, out: &mut Vec<Node>) {
        out.push(n);
        n.for_each_child(|child| {
            walk(child, out);
            false
        });
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// What the accessors give for one node.
#[derive(Clone, Debug, PartialEq)]
struct NodeFacts {
    kind: SyntaxKind,
    pos: i32,
    end: i32,
    flags: u32,
    parent_kind: SyntaxKind,
    /// Go `node.Text()`: empty for a kind without a text.
    text: String,
    modifier_flags: u32,
    /// Each non-nil list of the node: its length and `Loc`, and whether it
    /// is a modifier list.
    lists: Vec<(usize, i32, i32, bool)>,
    js_doc: usize,
    has_symbol: bool,
    has_flow_node: bool,
}

/// The `NodeFacts` of `n`.
fn node_facts(n: Node) -> NodeFacts {
    let parent = n.parent();
    NodeFacts {
        kind: n.kind(),
        pos: n.pos(),
        end: n.end(),
        flags: n.flags().0,
        parent_kind: if parent.is_nil() {
            SyntaxKind::Unknown
        } else {
            parent.kind()
        },
        text: n.text().to_string(),
        modifier_flags: n.modifier_flags().0,
        lists: {
            let mut lists = Vec::new();
            n.for_each_child_and_lists(&mut |_| false, &mut |l, is_mod| {
                lists.push((l.nodes().len(), l.pos(), l.end(), is_mod));
            });
            lists
        },
        js_doc: n.js_doc(Node::NIL).len(),
        has_symbol: n.symbol().is_some(),
        has_flow_node: n.flow_node().is_some(),
    }
}

const TWIN_FILE: &str = "/home/projects/TS/p1/twin.ts";
/// `INDEX_TEXT` after `body_edit(.., "2")`.
const EDITED_TEXT: &str = "import { a } from './a';\nexport const x = a + 2;";

child_test! {
    // Twin files: twin.ts has the text of index.ts after an edit, so its
    // static first version and the freeable edited version of index.ts are
    // twin parses. Every accessor gives the same answer on both: nodes,
    // binder data, file info, line map, name table, declaration map, imports
    // and diagnostics.
    fn twin_parses_answer_the_same() {
        let mut map = p1_files();
        map.extend(files(&[(TWIN_FILE, EDITED_TEXT)]));
        let session = bare_session(map);
        open(&session, INDEX_URI, INDEX_TEXT);
        let _ = language_service(&session, INDEX_URI);
        body_edit(&session, 2, "2");
        let p2 = program(&session, INDEX_URI);
        assert_eq!(text(&p2, INDEX_FILE), EDITED_TEXT);
        let (edited, twin) = (root(&p2, INDEX_FILE), root(&p2, TWIN_FILE));
        assert!(file_version_probe(edited).is_some(), "the edited version is freeable");
        assert!(file_version_probe(twin).is_none(), "twin.ts is static");

        let (a, b) = (tree(edited), tree(twin));
        assert_eq!(a.len(), b.len());
        for (&a, &b) in a.iter().zip(&b) {
            assert_eq!(node_facts(a), node_facts(b), "node {a:?} and its twin {b:?}");
        }
        let info = |root: Node| {
            let info = source_file_info(root);
            (
                info.is_declaration_file,
                info.diagnostics.len(),
                info.external_module_indicator.is_some(),
            )
        };
        assert_eq!(info(edited), info(twin));
        let imports = |root: Node| -> Vec<String> {
            source_file_imports(root)
                .iter()
                .map(|n| n.text().to_string())
                .collect()
        };
        assert_eq!(imports(edited), imports(twin));
        assert_eq!(*source_file_ecma_line_map(edited), *source_file_ecma_line_map(twin));
        assert_eq!(*source_file_get_name_table(edited), *source_file_get_name_table(twin));
        let declarations = |root: Node| -> Vec<&str> {
            let mut names: Vec<&str> =
                source_file_get_declaration_map(root).keys().copied().collect();
            names.sort();
            names
        };
        assert_eq!(declarations(edited), declarations(twin));
        assert_eq!(sem_diag_count(&p2, INDEX_FILE), sem_diag_count(&p2, TWIN_FILE));
    }
}

child_test! {
    // A thread seeded before the release reads its freeable version (its
    // nodes and its file data) until it ends; the version dies after that.
    fn seeded_thread_reads_a_released_version_until_it_ends() {
        let session = open_p1();
        body_edit(&session, 2, "2");
        let p2 = program(&session, INDEX_URI);
        let second = root(&p2, INDEX_FILE);
        let probe = file_version_probe(second).expect("freeable");
        let expected = tree(second).into_iter().map(node_facts).collect::<Vec<_>>();
        let (start, started) = mpsc::channel::<()>();
        let reader = {
            let _program = ls_program::enter(&p2);
            program::spawn_seeded_thread(move || {
                started.recv().expect("the test thread sends start");
                let facts: Vec<_> = tree(second).into_iter().map(node_facts).collect();
                (facts, source_file_info(second).file_name().to_string())
            })
        };
        drop(p2);

        body_edit(&session, 3, "3");
        assert!(!probe.is_freed(), "the seeded thread keeps the file version");
        start.send(()).expect("the seeded thread waits");
        let (facts, file_name) = reader.join().expect("the seeded thread reads the released version");
        assert_eq!(facts, expected);
        assert_eq!(file_name, INDEX_FILE);
        assert!(probe.is_freed(), "the file version outlives the seeded thread");
    }
}

child_test! {
    // After the first program release of a session also the first parse of a
    // path is freeable, so a session that opens and closes new projects does
    // not grow. The files of p2 die with its project: index.ts, and dep, which
    // only the auto-import registry read.
    fn new_projects_die_after_the_first_release() {
        let mut map = p1_files();
        let index = |project: &str| format!("/home/projects/TS/{project}/index.ts");
        for project in ["p2", "p3"] {
            let dir = format!("/home/projects/TS/{project}");
            map.insert(format!("{dir}/tsconfig.json"), "{}".into());
            map.insert(index(project), "export const x = 1;".into());
            map.insert(format!("{dir}/package.json"), r#"{"dependencies":{"dep":"*"}}"#.into());
            let dep = format!("{dir}/node_modules/dep");
            map.insert(format!("{dep}/package.json"), r#"{"name":"dep","types":"index.d.ts"}"#.into());
            map.insert(format!("{dep}/index.d.ts"), "export declare const dep: number;".into());
        }
        let session = bare_session(map);
        open(&session, INDEX_URI, INDEX_TEXT);
        let _ = language_service(&session, INDEX_URI);
        body_edit(&session, 2, "2");
        assert_eq!((file_versions_made(), dead_file_versions()), (1, 0));

        for (project, counts) in [("p2", (3, 0)), ("p3", (5, 2))] {
            let uri = format!("file://{}", index(project));
            open(&session, &uri, "export const x = 1;");
            let _ = session
                .get_current_language_service_with_auto_imports(&bg(), &super::util::uri(&uri))
                .unwrap_or_else(|err| panic!("auto imports of {project}: {}", err.error()));
            close(&session, &uri);
            session.wait_for_background_tasks();
            assert_eq!((file_versions_made(), dead_file_versions()), counts, "after {project}");
        }
    }
}

child_test! {
    // The auto-import registry keeps the parses of a node_modules directory
    // for its next build. The files of a package that is gone must not stay:
    // each round here puts a new package in the place of the last one.
    fn auto_imports_free_the_files_of_a_package_that_is_gone() {
        let dir = "/home/projects/TS/p1";
        let (session, utils) = projecttestutil::setup(p1_files());
        open(&session, INDEX_URI, INDEX_TEXT);
        let _ = language_service(&session, INDEX_URI);
        body_edit(&session, 2, "2");
        let live_after = |round: i32| {
            let dep = format!("{dir}/node_modules/dep{round}");
            let gone = format!("{dir}/node_modules/dep{}", round - 1);
            for (path, text) in [
                (format!("{dep}/package.json"), r#"{"types":"index.d.ts"}"#.into()),
                (format!("{dep}/index.d.ts"), "export declare const dep: number;".into()),
                (
                    format!("{dir}/package.json"),
                    format!(r#"{{"dependencies":{{"dep{round}":"*"}}}}"#),
                ),
            ] {
                utils.fs().write_file(&path, &text).expect("the file is written");
            }
            if round > 1 {
                utils.fs().remove(&gone).expect("the package goes");
            }
            watch(
                &session,
                &[
                    (CREATED, &format!("file://{dep}/index.d.ts")),
                    (DELETED, &format!("file://{gone}/index.d.ts")),
                    (CHANGED, &format!("file://{dir}/package.json")),
                ],
            );
            let _ = session
                .get_current_language_service_with_auto_imports(&bg(), &uri(INDEX_URI))
                .unwrap_or_else(|err| panic!("auto imports of round {round}: {}", err.error()));
            session.wait_for_background_tasks();
            file_versions_made() - dead_file_versions()
        };
        let live: Vec<usize> = (1..=6).map(live_after).collect();
        assert!(file_versions_made() >= 7, "each round parses its package");
        assert_eq!(live[1..], [live[1]; 5], "the live file versions of each round");
    }
}

child_test! {
    // A CLI process (no session) frees no file version: its files are all
    // static.
    fn cli_process_makes_no_file_versions() {
        let _fs = wrapped_map_fs(p1_files(), false);
        let program = program::try_load(CONFIG)
            .unwrap_or_else(|error| panic!("cannot load {CONFIG}: {error}"));
        assert!(!free_file_versions());
        assert_eq!((file_versions_made(), dead_file_versions()), (0, 0));
        assert!(
            program
                .source_files()
                .all(|file| file_version_probe(file.root).is_none())
        );
    }
}

/// `GOPORT_FREE_FILE_VERSIONS=0` in a session: every file version is
/// static, so a version of a released program still reads.
#[test]
fn flag_off_keeps_every_file_version_static() {
    let path = concat!(module_path!(), "::flag_off_keeps_every_file_version_static");
    let test = path.split_once("::").map_or(path, |(_, rest)| rest);
    crate::support::child::run_test_in_child_with_env(
        test,
        &[("GOPORT_FREE_FILE_VERSIONS", "0")],
        || {
            crate::project_lsp::projecttestutil::install_fs_override();
            let session = open_p1();
            assert!(!free_file_versions(), "the flag turns freeing off");
            body_edit(&session, 2, "2");
            let second = root(&program(&session, INDEX_URI), INDEX_FILE);
            assert!(
                file_version_probe(second).is_none(),
                "the edited version is static"
            );
            body_edit(&session, 3, "3");
            import_edit(&session, 4);
            assert_eq!((file_versions_made(), dead_file_versions()), (0, 0));
            assert_eq!(source_file_info(second).file_name(), INDEX_FILE);
            assert!(!tree(second).is_empty());
        },
    );
}

/// bindkinds (followups22, R169 reviewer on bindfast1): the project of
/// `edited_versions_of_every_node_kind_bind_through_their_child_links`. The
/// files have each node kind that a bind walks, with JSDoc that the JS file
/// reparses into its tree (types, typedefs, callbacks, imports, templates).
const KINDS_DIR: &str = "/home/projects/TS/kinds";
const KINDS_CONFIG: &str = r#"{"compilerOptions":{"allowJs":true,"checkJs":true,"jsx":"preserve","target":"esnext","module":"esnext","moduleResolution":"bundler","noLib":true,"types":[]}}"#;

/// TS syntax: declarations, types, statements and expressions.
const KINDS_TS: &str = r#"import def, { a as alias, type T0 } from "./kinds-lib";
import * as ns from "./kinds-lib";
import json from "./data.json" with { type: "json" };
import eq = ns.inner;
import req = require("./kinds-lib");
export * as reexported from "./kinds-lib";
export { alias as renamed };
/** A documented enum. @deprecated */
export enum E { A = 1, B = A << 1, C = "c".length }
declare module "ambient" { export const v: number; }
namespace N.M { export type Q = string; }
type Primitive = string | number & {} | boolean;
type Tuple = [first: string, second?: number, ...rest: boolean[]];
type Tuple2 = [string, number?, ...boolean[]];
type Cond<T> = T extends (infer U extends string)[] ? U : never;
type Mapped<T> = { readonly [K in keyof T as `get${string & K}`]-?: T[K] };
type Fn = (this: void, a?: number, ...b: string[]) => asserts a is number;
type Ctor = abstract new <T>(x: T) => T;
type Lit = "x" | 1 | -1 | true | null | undefined | 10n;
type Q1 = N.M.Q;
type Imp = typeof import("./kinds-lib", { with: { "resolution-mode": "import" } });
type Paren = (string)[];
type Thisy = { self(): this; [key: string]: unknown; new (): Thisy; (): void; method?<T>(): T; readonly prop: unique symbol };
type Query = typeof ns.a;
type Tmpl = `a${number}b${string}`;
interface I<T = unknown> extends Omit0<T> { x: T; }
interface Omit0<T> { y?: T }
function isString(x: unknown): x is string { return typeof x === "string"; }
function* gen(): Generator<number> { yield 1; yield* [2]; }
async function asy() { for await (const x of [Promise.resolve(1)]) { await x; } }
function dec(_t: unknown, _c: unknown) {}
@dec
abstract class Base<T> implements I<T> {
  static #count = 0;
  declare x: T;
  protected abstract m(): void;
  static { Base.#count++; }
  constructor(public readonly p: number, private q?: string) { super0(); }
  get v() { return this.p; }
  set v(value) { void value; }
  [Symbol.iterator]?(): void;
  ;
  override toString() { return ""; }
}
class Derived extends Base<string> { m() {} }
declare function super0(): void;
label: for (let i = 0, j = 1; i < j; i++, --j) {
  if (i) continue label; else if (j) break label; else { debugger; }
}
for (const k in { a: 1 }) { k; }
for (const [x, , ...ys] of [[1, 2, 3]]) { x; ys; }
do { } while (false);
while (true) { break; }
switch (Math.random()) { case 1: break; default: }
try { throw new Error("e"); } catch ({ message }) { message; } finally { }
const { p1, p2: { p3 = 1 } = {}, ...others } = { p1: 1, p2: { p3: 2 }, p4: 3 };
const arr = [1, ...[2], , 3];
const obj = { arr, ["computed"]: 1, method() {}, get g() { return 1; }, set s(v: number) {}, ...{ z: 1 } };
const cls = class Named { };
const arrow = async <T,>(x: T): Promise<T> => x;
const fe = function named(this: unknown) { return new.target; };
const ops = !true ? -1 : +2, post = obj.arr.length++, del = delete (obj as any).z;
const assert0 = <string>(<unknown>"s");
const sat = { a: 1 } satisfies Record<string, number>;
const nn = obj!.arr![0];
const tagged = String.raw`a${1}b${2}c`;
const tpl = `x${ops}y`;
const inst = Array<string>;
const meta = import.meta;
const opt = obj?.arr?.[0] ?? obj.method?.();
const vt = void 0, to = typeof ops, bin = (1 + 2) * 3 ** 2 >>> 1 in obj;
let assign: number; assign = 1; assign += 2; assign ||= 3;
;
export default Derived;
export type { Primitive, Tuple, Tuple2, Cond, Mapped, Fn, Ctor, Lit, Q1, Imp, Paren, Thisy, Query, Tmpl };
export { def, alias, json, eq, req, isString, gen, asy, Base, arr, cls, arrow, fe, assert0, sat, nn, tagged, tpl, inst, meta, opt, vt, to, bin, post, del, others, p1, p3 };
export type { T0 };
"#;

/// The module that `KINDS_TS` and `KINDS_JS` import.
const KINDS_LIB: &str = r#"export const a = 1;
export type T0 = number;
export namespace inner { export const z = 1; }
export default a;
"#;

/// A declaration file: `export as namespace` and an `export =`.
const KINDS_DTS: &str = r#"export as namespace KindsGlobal;
declare const value: { x: number };
export = value;
"#;

/// JSX.
const KINDS_TSX: &str = r#"declare namespace JSX { interface IntrinsicElements { [name: string]: any } }
const props = { a: 1 };
export const el = <div id="x" {...props} a:b="ns" flag>
  text {props.a} <span /> {/* comment */}
  <>fragment</>
</div>;
"#;

/// JSDoc that the JS file reparses into its tree.
const KINDS_JS: &str = r#"// @ts-check
/** @import { T0 } from "./kinds-lib" */
/** @import * as lib from "./kinds-lib" */
/**
 * @typedef {Object} Shape
 * @property {string} name
 * @property {number} [size]
 * @property {{ deep: boolean }} nested
 */
/** @typedef {{ x: number, y?: string }} Point */
/** @typedef {string | number} Id */
/**
 * @callback Handler
 * @param {Event} e
 * @param {...number} rest
 * @returns {void}
 */
/**
 * @template T, U
 * @template {string} [K="k"]
 * @param {T} a
 * @param {?U} b
 * @param {!Array<*>} c
 * @param {number=} d
 * @param {...string} e
 * @returns {T | U}
 */
export function pick(a, b, c, d, e) { return a ?? b; }
/** @type {Handler} */
export const handler = (e, ...rest) => {};
/** @type {(a: T0) => lib.T0} */
export const conv = (a) => a;
/** @enum {number} */
export const Colors = { Red: 1, Green: 2 };
/**
 * @class
 * @implements {Iface}
 */
export class Klass {
  /** @param {number} n */
  constructor(n) {
    /** @type {number} @readonly */
    this.n = n;
    /** @private */
    this.secret = 1;
  }
  /**
   * @overload
   * @param {string} x
   * @returns {string}
   */
  /**
   * @overload
   * @param {number} x
   * @returns {number}
   */
  /**
   * @param {string | number} x
   * @this {Klass}
   * @throws {Error}
   * @see {@link Klass} and {@linkcode pick} and {@linkplain conv}
   */
  run(x) { return x; }
}
/** @extends {Klass} */
export class Sub extends Klass {}
/** @typedef {{ m(): void }} Iface */
/** @satisfies {Point} */
export const pt = { x: 1 };
/** @type {Shape} */
export const shape = /** @type {Shape} */ ({ name: "s", nested: { deep: true } });
/** @param {Id} id @returns {Point} */
export function at(id) { return { x: Number(id) }; }
/** @param {Point} p @param {(x: number) => string} f */
export function visit({ x }, f) { return f(x); }
export function scoped(o) { with (o) { visit; } }
"#;

child_test! {
    // followups22 (R169 reviewer on bindfast1): an edited (freeable) version
    // has the tree of the first (static) version, with the same bind, and all
    // walks of both give the same children. The files have each node kind of
    // the syntax kind table from QualifiedName to SourceFile (less the kinds
    // in `NOT_MADE`), and the JSDoc nodes and JS nodes that the JS file's
    // reparse puts in the tree.
    fn edited_versions_of_every_node_kind_bind_through_their_child_links() {
        // Kinds that no parse of these files makes: a checker kind, and
        // the parse error recovery of modifiers with no declaration.
        const NOT_MADE: &[SyntaxKind] = &[
            SyntaxKind::SyntheticExpression,
            SyntaxKind::MissingDeclaration,
        ];
        let name = |file: &str| format!("{KINDS_DIR}/{file}");
        let file_uri = |file: &str| format!("file://{KINDS_DIR}/{file}");
        let sources = [
            ("kinds.ts", KINDS_TS),
            ("kinds-decl.d.ts", KINDS_DTS),
            ("kinds-jsx.tsx", KINDS_TSX),
            ("kinds-doc.js", KINDS_JS),
        ];
        let mut entries: Vec<(String, String)> = sources
            .iter()
            .map(|(file, text)| (name(file), text.to_string()))
            .collect();
        entries.push((name("tsconfig.json"), KINDS_CONFIG.to_string()));
        entries.push((name("kinds-lib.ts"), KINDS_LIB.to_string()));
        entries.push((name("data.json"), "{\"a\": 1}".to_string()));
        let entry_refs: Vec<(&str, &str)> = entries
            .iter()
            .map(|(file, text)| (file.as_str(), text.as_str()))
            .collect();
        let session = bare_session(files(&entry_refs));
        for (file, text) in sources {
            let kind = if file.ends_with(".js") {
                lsproto::LanguageKind::JAVA_SCRIPT
            } else if file.ends_with(".tsx") {
                lsproto::LanguageKind::TYPE_SCRIPT_REACT
            } else {
                lsproto::LanguageKind::TYPE_SCRIPT
            };
            open_kind(&session, &file_uri(file), text, kind);
        }
        let bound_facts = |p: &NewProgram, freeable: bool| {
            ls_program::bind_source_files(p);
            sources.map(|(file, _)| {
                let root = root(p, &name(file));
                assert_eq!(file_version_probe(root).is_some(), freeable, "{file}");
                checked_tree(root).into_iter().map(node_facts).collect::<Vec<_>>()
            })
        };
        let first = bound_facts(&program(&session, &file_uri("kinds.ts")), false);
        // An edit of each file: each new version is freeable. The line break
        // at the start moves each position by one, but not a start at 0.
        for (file, _) in sources {
            edit(&session, &file_uri(file), 2, (0, 0), (0, 0), "\n");
        }
        let edited = bound_facts(&program(&session, &file_uri("kinds.ts")), true);
        let moved = |pos: i32| if pos > 0 { pos + 1 } else { pos };
        for ((file, _), (first, edited)) in sources.iter().zip(first.iter().zip(edited)) {
            assert_eq!(first.len(), edited.len(), "{file}");
            for (first, edited) in first.iter().zip(edited) {
                let expected = NodeFacts {
                    pos: moved(first.pos),
                    end: moved(first.end),
                    lists: first
                        .lists
                        .iter()
                        .map(|&(len, pos, end, is_mod)| (len, moved(pos), moved(end), is_mod))
                        .collect(),
                    ..first.clone()
                };
                assert_eq!(edited, expected, "{file}");
            }
        }

        let seen: BTreeSet<SyntaxKind> = first.iter().flatten().map(|facts| facts.kind).collect();
        let missing: Vec<SyntaxKind> = (SyntaxKind::FIRST_NODE.0..=SyntaxKind::SourceFile.0)
            .map(SyntaxKind)
            .filter(|kind| !seen.contains(kind) && !NOT_MADE.contains(kind))
            .collect();
        assert_eq!(missing, [], "node kinds that the files do not have");
        let reparsed = [
            SyntaxKind::JsDocAllType,
            SyntaxKind::JsDocNullableType,
            SyntaxKind::JsDocNonNullableType,
            SyntaxKind::JsDocOptionalType,
            SyntaxKind::JsDocVariadicType,
            SyntaxKind::JsTypeAliasDeclaration,
            SyntaxKind::JsImportDeclaration,
        ];
        let missing_reparsed: Vec<_> = reparsed.iter().filter(|kind| !seen.contains(kind)).collect();
        assert_eq!(missing_reparsed, [&SyntaxKind::Unknown; 0], "reparsed kinds that the JS file does not have");
        let nodes: usize = first.iter().map(Vec::len).sum();
        assert!(nodes > 1000, "{nodes} nodes compared");
    }
}
