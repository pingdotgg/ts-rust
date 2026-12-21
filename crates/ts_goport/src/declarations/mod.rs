//! Port of Go `internal/transformers/declarations`: the declaration emit
//! transformer and the diagnostics it reports.

pub mod diagnostics;
pub mod supplementalreferences;
pub mod tracker;
pub mod transform;
pub mod transform_p2;
pub mod transform_p3;
pub mod transform_p4;
pub mod util;

pub use diagnostics::*;
pub use supplementalreferences::*;
pub use tracker::*;
// The crate prelude also exports the checker `SymbolTrackerImpl`.
pub use tracker::SymbolTrackerImpl;
pub use transform::*;

use crate::prelude::*;

// Go: transformers/declarations/transform.go:29 OutputPaths
pub trait OutputPaths {
    fn declaration_file_path(&self) -> String;
    fn js_file_path(&self) -> String;
}

// Go: transformers/declarations/transform.go:35 DeclarationEmitHost
// Used to be passed in the TransformationContext, which is now just an EmitContext
// PORT: Go embeds `modulespecifiers.ModuleSpecifierGenerationHost`. That
// interface is not ported, so its methods are not part of this trait yet.
// PORT: ts#64159 replaces `GetCurrentDirectory` and
// `UseCaseSensitiveFileNames` with `CaseSensitivity()`. The port keeps both
// methods until the emit host lanes change this trait; the transformers read
// only the bool.
pub trait DeclarationEmitHost {
    fn get_current_directory(&self) -> String;
    /// ts#64581: the output extension rewrites of the content mappers.
    fn content_mapper_extension_rewrites(&self) -> Vec<crate::frontend::tspath::ExtensionRewrite>;
    /// ts#65047: the extension of the content mapper that takes the file, or "".
    fn content_mapper_extension_for_file_name(&self, file_name: &str) -> String;
    fn use_case_sensitive_file_names(&self) -> bool;
    /// `Node::NIL` is Go nil.
    fn get_source_file_from_reference(&self, origin: Node, r#ref: &FileReference) -> Node;

    fn get_output_paths_for(&self, file: Node, force_dts_paths: bool) -> Box<dyn OutputPaths>;
    /// #4712
    fn source_file_may_be_emitted(&self, file: Node, force_dts_emit: bool) -> bool;
    // ts#64649 removes `GetEffectiveDeclarationFlags` and `GetEmitResolver`:
    // the transformer gets its emit resolver as an argument and asks it.
}
