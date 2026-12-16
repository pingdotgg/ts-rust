//! Go package `transformers/tstransforms`: the TypeScript-only script
//! transforms (type erasure, import elision, runtime syntax, legacy
//! decorators and decorator metadata).

pub mod import_elision;
pub mod legacy_decorators;
pub mod metadata;
pub mod runtime_syntax;
pub mod type_eraser;
pub mod type_serializer;
pub mod utilities;

pub use import_elision::{ImportElisionTransformer, new_import_elision_transformer};
pub use legacy_decorators::{LegacyDecoratorsTransformer, new_legacy_decorators_transformer};
pub use metadata::{MetadataTransformer, new_metadata_transformer};
pub use runtime_syntax::{RuntimeSyntaxTransformer, new_runtime_syntax_transformer};
pub use type_eraser::{TypeEraserTransformer, new_type_eraser_transformer};
pub use type_serializer::get_set_accessor_value_parameter;
