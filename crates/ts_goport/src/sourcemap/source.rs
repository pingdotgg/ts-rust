//! Port of Go `sourcemap/source.go`.

use crate::prelude::*;

// Go: sourcemap/source.go:5 Source
pub trait Source {
    fn text(&self) -> &str;
    fn file_name(&self) -> &str;
    fn ecma_line_map(&self) -> &[i32];
}

impl Source for SourceFile {
    fn text(&self) -> &str {
        &self.info.text
    }

    fn file_name(&self) -> &str {
        self.info.file_name()
    }

    fn ecma_line_map(&self) -> &[i32] {
        SourceFile::ecma_line_map(self)
    }
}
