//! The caches of a file that its readers fill: Go `ast.SourceFile`
//! `jsdocCache` (`resolveJSDoc`), `tokenCache` (`GetOrCreateToken`) and
//! `data` (`GetOrComputeData`).
//!
//! PORT: Go has a lock for each. One lock guards all of them here.

use super::heaps::{NodeMemory, with_node_memory};
use crate::prelude::*;
use goport_cell::once::OnceLock;
use std::any::Any;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The caches of one file. They go with the file.
#[derive(Debug, Default)]
pub(super) struct FileCaches {
    /// Go `jsdocCache`: the comments that the parser left for later
    /// (`has_lazy_js_doc`) and that `Node::js_doc` parsed.
    js_docs: FxHashMap<Node, NodeSlice>,
    /// Go `tokenCache`.
    tokens: FxHashMap<TokenCacheKey, Node>,
    /// The memory of the nodes of `js_docs` and `tokens`.
    nodes: NodeMemory,
    /// Go `data`.
    data: FxHashMap<u64, Arc<dyn Any + Send + Sync>>,
    /// The value of `content_hash`.
    content_hash: Option<u128>,
}

impl SourceFile {
    fn caches(&self) -> MutexGuard<'_, FileCaches> {
        self.caches
            .get_or_init(Box::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    // Go: ast.go:2672 (*SourceFile).resolveJSDoc
    pub(super) fn resolve_js_doc(&self, node: Node) -> NodeSlice {
        let caches = &mut *self.caches();
        if let Some(&jsdocs) = caches.js_docs.get(&node) {
            return jsdocs;
        }
        let jsdocs = with_node_memory(&mut caches.nodes, || {
            crate::frontend::parser::parse_js_doc_for_node(self, node)
        });
        caches.js_docs.insert(node, jsdocs);
        jsdocs
    }

    /// The comments of `node` that `resolve_js_doc` parsed, or nil.
    // PERF: a file with no such comment takes no lock.
    pub(super) fn cached_js_doc(&self, node: Node) -> NodeSlice {
        if self.caches.get().is_none() {
            return NodeSlice::NIL;
        }
        let jsdocs = self.caches().js_docs.get(&node).copied();
        jsdocs.unwrap_or(NodeSlice::NIL)
    }

    /// The hash of the file that the API shows. `find` runs once for a file.
    pub fn content_hash(&self, find: impl FnOnce() -> u128) -> u128 {
        *self.caches().content_hash.get_or_insert_with(find)
    }
}

// Go: ast/ast.go:2311 SourceFileDataKey
/// SourceFileDataKey identifies lazily-computed data attached to a SourceFile by
/// another package. Prefer regular SourceFile fields for ast-owned data.
// PORT: Go `key sourceFileDataKey` is `u64` (Go `type sourceFileDataKey
// uint64`; its Rust type name would be the same as this struct's). Go
// `_ [0]T` is `PhantomData<fn() -> T>`, so a key can live in a `static` for
// any `T`. Go returns a pointer from `NewSourceFileDataKey`; here the key is
// a `Copy` value, and its `key` number is its identity.
pub struct SourceFileDataKey<T> {
    key: u64,
    _t: PhantomData<fn() -> T>,
}

impl<T> Clone for SourceFileDataKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for SourceFileDataKey<T> {}

impl<T> std::fmt::Debug for SourceFileDataKey<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceFileDataKey")
            .field("key", &self.key)
            .finish()
    }
}

// Go: ast/ast.go:2318 sourceFileDataKeyCounter
static SOURCE_FILE_DATA_KEY_COUNTER: AtomicU64 = AtomicU64::new(0);

// Go: ast/ast.go:2325 NewSourceFileDataKey
pub fn new_source_file_data_key<T>() -> SourceFileDataKey<T> {
    SourceFileDataKey {
        // Go `atomic.Uint64.Add(1)` returns the new value.
        key: SOURCE_FILE_DATA_KEY_COUNTER.fetch_add(1, Ordering::SeqCst) + 1,
        _t: PhantomData,
    }
}

// Go: ast/ast.go:2329 (*SourceFile).GetOrComputeData (ts#63902)
// PORT: Go `compute func(*SourceFile) T` is `FnOnce(Node) -> T`; the value
// is returned by clone (Go copies `T`; callers use `Arc` or `Copy` values).
// `compute` runs without the lock, so it can read other data keys of the
// same file.
pub fn source_file_get_or_compute_data<T: Clone + Send + Sync + 'static>(
    file: Node,
    key: &SourceFileDataKey<T>,
    compute: impl FnOnce(Node) -> T,
) -> T {
    let cell = with_source_file(file, |file| file.data_cell(key));
    cell.get_or_init(|| compute(file)).clone()
}

impl SourceFile {
    // Go: ast/ast.go:2337 (*SourceFile).getDataCell (ts#63902)
    // PORT: a Rust reference cannot be nil, so only `key.key == 0` is
    // checked. Go `sourceFileDataCell[T]` (`once` and `value`) is `OnceLock<T>`.
    fn data_cell<T: Send + Sync + 'static>(&self, key: &SourceFileDataKey<T>) -> Arc<OnceLock<T>> {
        if key.key == 0 {
            crate::go_panic!("invalid SourceFileDataKey; use NewSourceFileDataKey");
        }
        let cell = Arc::clone(
            self.caches()
                .data
                .entry(key.key)
                .or_insert_with(|| Arc::new(OnceLock::<T>::new())),
        );
        // PORT: Go type assertion `cell.(*sourceFileDataCell[T])`.
        cell.downcast().unwrap_or_else(|_| {
            panic!("interface conversion: source file data cell has another type")
        })
    }
}

// Go: ast/ast.go:2366 TokenCacheKey
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TokenCacheKey {
    parent: Node,
    loc: TextRange,
}

// Go: ast/ast.go:2831 (*SourceFile).GetOrCreateToken
/// Gets a token from the file's token cache, or creates it if it does not already exist.
/// This function should NOT be used for creating synthetic tokens that are not in the file in the first place.
// PORT: Go `%v` of `Kind` prints the Go kind name ("KindIdentifier"); this
// prints the Rust `Debug` name ("Identifier"). Panic text only.
pub fn source_file_get_or_create_token(
    file: Node,
    kind: SyntaxKind,
    pos: i32,
    end: i32,
    parent: Node,
    flags: TokenFlags,
) -> Node {
    with_source_file(file, |file| {
        let caches = &mut *file.caches();
        let loc = TextRange::new(pos, end);
        let key = TokenCacheKey { parent, loc };
        if let Some(&token) = caches.tokens.get(&key) {
            if token.kind() != kind {
                crate::go_panic!(
                    "Token cache mismatch: Kind{:?} != Kind{:?}",
                    token.kind(),
                    kind
                );
            }
            return token;
        }
        if parent.flags().intersects(NodeFlags::REPARSED) {
            crate::go_panic!(
                "Cannot create token from reparsed node of kind Kind{:?}",
                parent.kind()
            );
        }
        let token = with_node_memory(&mut caches.nodes, || {
            create_token(kind, file, pos, end, flags)
        });
        set_node_loc(token, loc);
        set_node_parent(token, parent);
        caches.tokens.insert(key, token);
        token
    })
}

// Go: ast/ast.go:2862 createToken
/// `kind` should be a token kind.
fn create_token(
    kind: SyntaxKind,
    file: &SourceFile,
    pos: i32,
    end: i32,
    flags: TokenFlags,
) -> Node {
    let token_factory = NodeFactory::new();
    // PORT: scanner token boundaries are rune boundaries, so this byte slice
    // is a valid `&str` slice.
    let text = &file.text[pos as usize..end as usize];
    match kind {
        SyntaxKind::NumericLiteral => token_factory.new_numeric_literal(text, flags),
        SyntaxKind::BigIntLiteral => token_factory.new_big_int_literal(text, flags),
        SyntaxKind::StringLiteral => token_factory.new_string_literal(text, flags),
        SyntaxKind::JsxText | SyntaxKind::JsxTextAllWhiteSpaces => {
            token_factory.new_jsx_text(text, kind == SyntaxKind::JsxTextAllWhiteSpaces)
        }
        SyntaxKind::RegularExpressionLiteral => {
            token_factory.new_regular_expression_literal(text, flags)
        }
        SyntaxKind::NoSubstitutionTemplateLiteral => {
            token_factory.new_no_substitution_template_literal(text, flags)
        }
        SyntaxKind::TemplateHead => {
            token_factory.new_template_head(text, "" /*rawText*/, flags)
        }
        SyntaxKind::TemplateMiddle => {
            token_factory.new_template_middle(text, "" /*rawText*/, flags)
        }
        SyntaxKind::TemplateTail => {
            token_factory.new_template_tail(text, "" /*rawText*/, flags)
        }
        SyntaxKind::Identifier => token_factory.new_identifier(text),
        SyntaxKind::PrivateIdentifier => token_factory.new_private_identifier(text),
        // Punctuation and keywords
        _ => token_factory.new_token(kind),
    }
}
