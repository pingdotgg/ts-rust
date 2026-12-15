//! Go package `ast`.
//!
//! - `node`: the node and list objects in the compiler heap, and their fields;
//! - `ast_generated`: the layout of each kind, the field accessors and the
//!   `new_*` and `update_*` functions (`tools/ts_ast_codegen`);
//! - `factory`, `visitor`, `clone`: make, update, visit and copy nodes;
//! - `heaps`: the memory of synthetic nodes;
//! - `source_file`, `file_version`: the data of a file, and the registry of
//!   the files.

mod access;
mod ast_generated;
pub mod clone;
pub mod factory;
mod facts;
pub mod file_version;
mod flow;
mod heaps;
mod kinds;
pub mod misc;
pub mod node;
pub mod source_file;
pub mod source_file_ls;
mod text_range;
pub mod utilities_p1;
pub mod utilities_p2;
pub mod utilities_p3;
pub mod utilities_p4;
pub mod utilities_p5;
pub mod visitor;

pub use access::*;
pub use ast_generated::*;
pub use factory::*;
pub use file_version::*;
pub use flow::*;
pub use heaps::*;
pub use kinds::*;
pub use misc::*;
pub use node::*;
pub use source_file::*;
pub use source_file_ls::*;
pub use text_range::*;
pub use utilities_p1::*;
pub use utilities_p2::*;
pub use utilities_p3::*;
pub use utilities_p4::*;
pub use utilities_p5::*;
pub use visitor::*;
