//! Port of Go `transformers/moduletransforms/impliedmodule.go`.

use super::commonjs_module::new_commonjs_module_transformer;
use super::es_module::new_es_module_transformer;
use crate::prelude::*;
use crate::transformers::transformer::{TransformOptions, TransformerBox, impl_transformer};

// Go: transformers/moduletransforms/impliedmodule.go:10 ImpliedModuleTransformer
pub struct ImpliedModuleTransformer<'a> {
    emit_context: &'a EmitContext,
    opts: TransformOptions<'a>,
    get_emit_module_format_of_file: Rc<dyn Fn(Node) -> ModuleKind>,
    cjs_transformer: Option<TransformerBox<'a>>,
    esm_transformer: Option<TransformerBox<'a>>,
}

// Go: transformers/moduletransforms/impliedmodule.go:19 NewImpliedModuleTransformer
pub fn new_implied_module_transformer<'a>(opts: &TransformOptions<'a>) -> TransformerBox<'a> {
    Box::new(ImpliedModuleTransformer {
        emit_context: opts.context,
        opts: opts.clone(),
        get_emit_module_format_of_file: opts.get_emit_module_format_of_file.clone(),
        cjs_transformer: None,
        esm_transformer: None,
    })
}

impl_transformer!(ImpliedModuleTransformer);

impl ImpliedModuleTransformer<'_> {
    // Go: transformers/moduletransforms/impliedmodule.go:24 ImpliedModuleTransformer.visit
    fn visit(&mut self, node: Node) -> Node {
        match node.kind() {
            SyntaxKind::SourceFile => self.visit_source_file(node),
            _ => node,
        }
    }

    // Go: transformers/moduletransforms/impliedmodule.go:32 ImpliedModuleTransformer.visitSourceFile
    fn visit_source_file(&mut self, node: Node) -> Node {
        if source_file_info(node).is_declaration_file {
            return node;
        }

        let format = (self.get_emit_module_format_of_file)(node);

        let transformer = if format >= ModuleKind::ES2015 {
            if self.esm_transformer.is_none() {
                self.esm_transformer = Some(new_es_module_transformer(&self.opts));
            }
            self.esm_transformer.as_mut()
        } else {
            if self.cjs_transformer.is_none() {
                self.cjs_transformer = Some(new_commonjs_module_transformer(&self.opts));
            }
            self.cjs_transformer.as_mut()
        };

        let transformer = transformer.expect("module transformer was just created");
        visit_source_file(&mut **transformer, node)
    }
}
