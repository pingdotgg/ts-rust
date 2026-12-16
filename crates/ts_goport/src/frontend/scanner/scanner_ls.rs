//! Go `scanner` entry points for the language service
//! (`scanner/scanner.go:2519-2527` `GetScannerForSourceFile`,
//! `scanner/scanner.go:2738-2740` `GetECMAPositionOfLineAndByteOffset`).
//!
//! The compiler's `scanner_util` wrappers (`ScanTokenAtPosition`,
//! `GetRangeOfTokenAtPosition`, `GetErrorRangeForNode`) also use this
//! function.

use crate::frontend::prelude::*;
use crate::frontend::scanner::{Scanner, new_scanner};

// Go: scanner/scanner.go:2560 GetStringLiteralSourceOffset
/// The offset in `contents`, the source text between the delimiters of a
/// string or no-substitution template literal, at which the first
/// `value_offset` bytes of the literal's value end. It is -1 if that point is
/// inside an escape sequence or past the end of the value.
// PORT: the source text and the value are both in the port form (see
// `scanner_util::GO_STRING_MARKER`), and the offsets count its bytes.
pub fn get_string_literal_source_offset(
    contents: &str,
    value_offset: i32,
    is_template: bool,
) -> i32 {
    let mut s = new_scanner();
    s.set_text(contents);
    let mut escape = String::new();
    let mut value = 0;
    while value < value_offset && s.scanner_state.pos < s.end {
        let ch = contents.as_bytes()[s.scanner_state.pos as usize];
        if ch == b'\\' {
            escape.clear();
            s.scan_escape_sequence_into(
                EscapeSequenceScanningFlags::STRING | EscapeSequenceScanningFlags::REPORT_ERRORS,
                &mut escape,
            );
            value += escape.len() as i32;
        } else {
            s.scanner_state.pos += 1;
            // Template values normalize CR and CRLF to LF.
            if is_template && ch == b'\r' && s.char() == '\n' as i32 {
                s.scanner_state.pos += 1;
            }
            value += 1;
        }
    }
    if value == value_offset {
        s.scanner_state.pos
    } else {
        -1
    }
}

// Go: scanner/scanner.go:2585 GetScannerForSourceFile
// PORT: the scanner borrows the text of `source_file`, so the caller holds
// it (`let text = source_file_text(source_file);`) while it scans.
pub fn get_scanner_for_source_file(source_file: Node, text: &str, pos: i32) -> Scanner<'_> {
    let mut s = new_scanner();
    s.text = text;
    s.scanner_state.pos = pos;
    s.end = s.text.len() as i32;
    s.language_variant = source_file_language_variant(source_file);
    s.scan();
    s
}

// Go: scanner/scanner.go:2724 GetECMAPositionOfLineAndByteOffset
/// GetECMAPositionOfLineAndByteOffset converts a 0-based line number and byte offset
/// from line start back to an absolute byte position in the source text.
/// Uses ECMAScript line separators.
// PORT: Go `ast.SourceFileLike` is the source file `Node`.
pub fn get_ecma_position_of_line_and_byte_offset(
    source_file: Node,
    line: i32,
    byte_offset: i32,
) -> i32 {
    compute_position_of_line_and_byte_offset(&get_ecma_line_starts(source_file), line, byte_offset)
}
