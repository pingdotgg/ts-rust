//! Go package `parser`.
pub mod jsdoc;
pub mod parser_p1;
pub mod parser_p2;
pub mod parser_p3;
pub mod parser_p4;
pub mod parser_p5;
pub mod references;
pub mod reparser;
mod tokens;
pub mod utilities;
pub use jsdoc::*;
pub use parser_p1::*;
pub use parser_p2::*;
pub use parser_p3::*;
pub use parser_p4::*;
pub use parser_p5::*;
pub use references::*;
pub use utilities::*;
