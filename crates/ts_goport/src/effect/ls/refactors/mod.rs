//! Port of Effect-TS/tsgo `internal/refactors` (effect-tsgo 0.51.1,
//! `47cb1ed7`): all refactor implementations and the registry. One Go file
//! per Rust file.
//!
//! All 21 refactors are ported, and [`ALL`] has them in Go order.

use crate::effect::ls::prelude::*;
use std::borrow::Cow;

use crate::effect::ls::prelude::*;
use crate::ls::CodeAction;
use crate::lsp::lsproto;

pub mod async_await_to_gen;
pub mod effect_gen_to_fn;
pub mod layer_magic;
pub mod make_schema_opaque;
pub mod pipeable_to_datafirst;
pub mod remove_unnecessary_effect_gen;
pub mod toggle_pipe_style;
pub mod toggles;
pub mod type_to_effect_schema;
pub mod wrap;
pub mod write_tag_class_accessors;

// Go: refactors/refactors.go:9 All
/// All is the list of all refactor providers.
/// Add new refactors here explicitly - no init() magic.
pub static ALL: &[&Refactor] = &[
    &wrap::WRAP_WITH_PIPE,
    &toggle_pipe_style::TOGGLE_PIPE_STYLE,
    &pipeable_to_datafirst::PIPEABLE_TO_DATAFIRST,
    &wrap::WRAP_WITH_EFFECT_GEN,
    &remove_unnecessary_effect_gen::REMOVE_UNNECESSARY_EFFECT_GEN,
    &async_await_to_gen::ASYNC_AWAIT_TO_GEN,
    &async_await_to_gen::ASYNC_AWAIT_TO_GEN_TRY_PROMISE,
    &async_await_to_gen::ASYNC_AWAIT_TO_FN,
    &async_await_to_gen::ASYNC_AWAIT_TO_FN_TRY_PROMISE,
    &effect_gen_to_fn::EFFECT_GEN_TO_FN,
    &toggles::TOGGLE_TYPE_ANNOTATION,
    &toggles::TOGGLE_RETURN_TYPE_ANNOTATION,
    &toggles::TOGGLE_LAZY_CONST,
    &effect_gen_to_fn::FUNCTION_TO_ARROW,
    &layer_magic::LAYER_MAGIC,
    &write_tag_class_accessors::WRITE_TAG_CLASS_ACCESSORS,
    &type_to_effect_schema::TYPE_TO_EFFECT_SCHEMA,
    &type_to_effect_schema::TYPE_TO_EFFECT_SCHEMA_CLASS,
    &make_schema_opaque::MAKE_SCHEMA_OPAQUE,
    &make_schema_opaque::MAKE_SCHEMA_OPAQUE_WITH_NS,
    &type_to_effect_schema::STRUCTURAL_TYPE_TO_SCHEMA,
];
