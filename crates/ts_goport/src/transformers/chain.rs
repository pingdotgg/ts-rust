//! Port of Go `transformers/chain.go`.

use crate::prelude::*;

use super::transformer::{TransformOptions, TransformerBox, TransformerFactory, impl_transformer};

// Go: transformers/chain.go:11 chainedTransformer
pub struct ChainedTransformer<'a> {
    emit_context: &'a EmitContext,
    components: Vec<TransformerBox<'a>>,
}

impl_transformer!(ChainedTransformer);

impl ChainedTransformer<'_> {
    // Go: transformers/chain.go:16 chainedTransformer.visit
    fn visit(&mut self, node: Node) -> Node {
        if node.kind() != SyntaxKind::SourceFile {
            crate::go_panic!("Chained transform passed non-sourcefile initial node");
        }
        let mut result = node;
        for t in &mut self.components {
            result = visit_source_file(&mut **t, result);
        }
        result
    }
}

// Go: transformers/chain.go:41 Chain
// Chains transforms in left-to-right order, running them one at a time in order (as opposed to interleaved at each node)
// - the resulting combined transform only operates on SourceFile nodes
// PORT: Go returns a new factory. Rust closures cannot be named in a
// `const`, so this applies the chained factories to `opt` directly. A caller
// writes the Go factory as a named fn:
// `fn new_es2021_transformer(o: &TransformOptions) -> Option<TransformerBox> { chain(o, &[..]) }`.
pub fn chain<'a>(
    opt: &TransformOptions<'a>,
    transforms: &[TransformerFactory],
) -> Option<TransformerBox<'a>> {
    if transforms.len() < 2 {
        if transforms.is_empty() {
            crate::go_panic!("Expected some number of transforms to chain, but got none");
        }
        return transforms[0](opt);
    }
    let mut constructed = Vec::with_capacity(transforms.len());
    for t in transforms {
        // TODO: flatten nested chains?
        if let Some(result) = t(opt) {
            constructed.push(result);
        }
    }
    match constructed.len() {
        0 => return None,
        1 => return constructed.pop(),
        _ => {}
    }
    Some(Box::new(ChainedTransformer {
        emit_context: opt.context,
        components: constructed,
    }))
}
