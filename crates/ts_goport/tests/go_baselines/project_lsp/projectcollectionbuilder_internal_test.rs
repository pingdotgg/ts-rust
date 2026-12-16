//! Port of Go `internal/project/projectcollectionbuilder_internal_test.go`.

use ts_goport::frontend::core_bfs::{
    BreadthFirstSearchLevel, BreadthFirstSearchOptions, breadth_first_search_parallel_ex,
};
use ts_goport::project::{
    ProjectLoadKind, SearchNode, SearchNodeKey, prune_after_cached_match,
    remove_redundant_find_requests,
};

fn node(config_file_name: &str, load_kind: ProjectLoadKind) -> SearchNode {
    SearchNode {
        config_file_name: config_file_name.to_string(),
        load_kind,
        logger: None,
    }
}

fn key_for(node: &SearchNode) -> SearchNodeKey {
    SearchNodeKey {
        config_file_name: node.config_file_name.clone(),
        load_kind: node.load_kind,
    }
}

/// Runs the search of both Go tests: the root has `candidates`, no node
/// matches, and `preprocess` runs before the level of the candidates. It
/// returns the keys that are left in that level.
fn remaining(
    candidates: &[SearchNode],
    preprocess: &mut dyn FnMut(&BreadthFirstSearchLevel<SearchNodeKey, SearchNode>),
) -> Vec<SearchNodeKey> {
    let root = node("/solution.json", ProjectLoadKind::CREATE);
    let root_key = key_for(&root);
    let mut remaining = Vec::new();
    breadth_first_search_parallel_ex(
        root,
        &mut |node| {
            if key_for(node) == root_key {
                candidates.to_vec()
            } else {
                Vec::new()
            }
        },
        &mut |_| (false, false),
        BreadthFirstSearchOptions {
            visited: None,
            preprocess_level: Some(&mut |level| {
                if level.has(&root_key) {
                    return;
                }
                preprocess(level);
                level.range(&mut |key, _| {
                    remaining.push(key.clone());
                    true
                });
            }),
        },
        &mut key_for,
    );
    remaining
}

// Go: projectcollectionbuilder_internal_test.go:12 TestPruneAfterCachedMatch
#[test]
fn prune_after_cached_match_test() {
    let candidates = ["/earlier.json", "/cached.json", "/later.json", "/last.json"]
        .map(|name| node(name, ProjectLoadKind::CREATE));

    let remaining = remaining(&candidates, &mut |level| {
        prune_after_cached_match(level, &mut |key| key.config_file_name == "/cached.json");
    });

    let names: Vec<&str> = remaining
        .iter()
        .map(|key| key.config_file_name.as_str())
        .collect();
    assert_eq!(names, ["/earlier.json", "/cached.json"]);
}

// Go: projectcollectionbuilder_internal_test.go:56 TestRemoveRedundantFindRequests
#[test]
fn remove_redundant_find_requests_test() {
    let find_only = node("/find-only.json", ProjectLoadKind::FIND);
    let first = node("/first.json", ProjectLoadKind::CREATE);
    let second = node("/second.json", ProjectLoadKind::CREATE);
    let candidates = [
        node("/first.json", ProjectLoadKind::FIND),
        node("/second.json", ProjectLoadKind::FIND),
        find_only.clone(),
        first.clone(),
        second.clone(),
    ];

    let remaining = remaining(&candidates, &mut |level| {
        remove_redundant_find_requests(level, &mut |_| false);
    });

    assert_eq!(
        remaining,
        [find_only, first, second].map(|node| key_for(&node))
    );
}
