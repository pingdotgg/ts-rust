//! Go package `internal/lsp/lsproto`. The protocol types in `lsp_generated`
//! come from `_generate/generate.mts`; never edit them by hand.

pub mod baseproto;
pub mod jsonrpc;
pub mod lsp;
pub mod lsp_generated;
pub mod util;

#[cfg(test)]
mod baseproto_test;
#[cfg(test)]
mod jsonrpc_test;
#[cfg(test)]
mod lsp_json_test;
#[cfg(test)]
mod lsp_test;

pub use baseproto::*;
pub use jsonrpc::*;
pub use lsp::*;
pub use lsp_generated::*;
pub use util::*;

/// Glob import for lsproto files: `use crate::lsp::lsproto::prelude::*;`.
/// It does not include the crate prelude: that one exports `Diagnostic`,
/// `FormattingOptions` and `Message`, and lsproto defines the same names.
pub mod prelude {
    pub(super) use super::lsp::json_type;
    pub use super::{baseproto::*, jsonrpc::*, lsp::*, lsp_generated::*, util::*};
    pub use crate::frontend::json::{
        JsonDecoder, JsonError, JsonOption, JsonToken, MarshalerTo, UnmarshalerFrom,
        has_replaced_text, json_marshal, json_marshal_dyn, json_new_decoder, json_unmarshal,
        json_unmarshal_decode, json_unmarshal_dyn,
    };
    pub use crate::frontend::json_ext::{self, *};
    pub use crate::frontend::json_shape::{self, Custom, Json, OMIT_ZERO, SKIP};
    pub use crate::frontend::json_union::{
        Case, Keys, NO_NULL, REQUIRED, Tag, Union, err_missing, err_not_object, go_map,
    };
    pub use crate::frontend::tspath;
    pub use crate::gostd::{self, Context, GoError};
    pub use crate::unported;
    pub use goport_cell::index_map::IndexMap;
    pub use goport_cell::shape::{Mut, Ref, View, ViewMut};
    pub use goport_util::json_struct;
    pub use rustc_hash::FxHashMap;
    pub use std::borrow::Cow;
    pub use std::sync::Arc;
}
