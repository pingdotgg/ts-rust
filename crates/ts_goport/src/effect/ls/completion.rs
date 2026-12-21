//! Port of Effect-TS/tsgo `internal/completion` (effect-tsgo 0.51.1,
//! `47cb1ed7`): what a completion runs with, and the parsers of the place of the
//! cursor. The completions are in `effect::ls::completions`.

use crate::effect::typeparser::TypeParser;
use crate::ls::prelude::*;

/// Go `completion.Context`, with the items that the completions add.
pub struct CompletionContext<'a, 'c> {
    pub source_file: Node,
    pub position: i32,
    pub program: &'a compiler::NewProgram,
    pub tp: &'a mut TypeParser<'c>,
    pub items: Vec<lsproto::CompletionItem>,
}

impl CompletionContext<'_, '_> {
    // Go: completions/effect_schema_self_in_classes.go makeCompletionItem
    /// Adds an item that puts `snippet` in the place of `range`.
    pub fn add(
        &mut self,
        range: lsproto::Range,
        kind: lsproto::CompletionItemKind,
        label: String,
        snippet: String,
        filter_text: Option<String>,
    ) {
        self.items.push(lsproto::CompletionItem {
            label,
            kind: Some(kind),
            insert_text_format: Some(lsproto::InsertTextFormat::SNIPPET),
            sort_text: Some("11".to_string()),
            filter_text,
            text_edit: Some(lsproto::TextEditOrInsertReplaceEdit {
                text_edit: Some(lsproto::TextEdit {
                    new_text: snippet,
                    range,
                }),
                insert_replace_edit: None,
            }),
            ..Default::default()
        });
    }

    // Go: completions/effect_schema_self_in_classes.go byteSpanToRange
    pub fn range(&self, start: i32, length: i32) -> lsproto::Range {
        let position = |at| {
            let place = get_ecma_line_and_utf16_character_of_position(self.source_file, at);
            lsproto::Position {
                line: place.0 as u32,
                character: place.1 as u32,
            }
        };
        lsproto::Range {
            start: position(start),
            end: position(start + length),
        }
    }

    /// From `start` to the cursor.
    pub fn range_to_cursor(&self, start: i32) -> lsproto::Range {
        self.range(start, (self.position - start).max(0))
    }
}

/// `object.name` or `object`, with the cursor at its end.
// Go: completion/position.go AccessedExpressionResult
#[derive(Clone, Copy, Debug)]
pub struct AccessedExpressionResult {
    pub accessed_object: Node,
    /// The property access, else the object.
    pub outer_node: Node,
    pub replacement_start: i32,
    pub replacement_length: i32,
}

// Go: completion/position.go ParseAccessedExpressionForCompletion
/// `Schema.Tag|`, `Schema.|` or `Schema|`, not in an import.
pub fn parse_accessed_expression_for_completion(
    sf: Node,
    position: i32,
) -> Option<AccessedExpressionResult> {
    let token = astnav::find_preceding_token(sf, position);
    let parent = token.parent();
    let is_name = token.kind() == SyntaxKind::Identifier;
    let is_access = parent.kind() == SyntaxKind::PropertyAccessExpression;
    let (accessed_object, outer_node) =
        if is_access && (is_name || token.kind() == SyntaxKind::DotToken) {
            (parent.expression(), parent)
        } else if is_name && parent.is_some() {
            (token, token)
        } else {
            return None;
        };
    if find_ancestor_kind(accessed_object, SyntaxKind::ImportDeclaration).is_some() {
        return None;
    }
    let start = astnav::get_start_of_node(outer_node, sf, false);
    Some(AccessedExpressionResult {
        accessed_object,
        outer_node,
        replacement_start: start,
        replacement_length: token.end() - start,
    })
}

/// `class Name extends object.name`, with the cursor at its end.
// Go: completion/position.go ExtendsClassCompletionData
#[derive(Clone, Copy, Debug)]
pub struct ExtendsClassCompletionData {
    pub accessed_object: Node,
    pub class_name: Node,
    pub replacement_start: i32,
    pub replacement_length: i32,
}

// Go: completion/position.go ParseDataForExtendsClassCompletion
pub fn parse_data_for_extends_class_completion(
    sf: Node,
    position: i32,
) -> Option<ExtendsClassCompletionData> {
    let result = parse_accessed_expression_for_completion(sf, position)?;
    let mut class = result.outer_node.parent();
    while matches!(
        class.kind(),
        SyntaxKind::ExpressionWithTypeArguments | SyntaxKind::HeritageClause
    ) {
        class = class.parent();
    }
    if result.accessed_object.kind() != SyntaxKind::Identifier
        || class.kind() != SyntaxKind::ClassDeclaration
        || class.name().is_nil()
    {
        return None;
    }
    Some(ExtendsClassCompletionData {
        accessed_object: result.accessed_object,
        class_name: class.name(),
        replacement_start: result.replacement_start,
        replacement_length: result.replacement_length,
    })
}

impl ExtendsClassCompletionData {
    #[must_use]
    pub fn accessed_object_text(&self) -> String {
        get_text_of_node(self.accessed_object)
    }

    #[must_use]
    pub fn class_name_text(&self) -> String {
        get_text_of_node(self.class_name)
    }
}

// Go: completion/position_test.go
#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};

    // Go: completion/position_test.go:12 parseSource
    // PORT: the parser takes `&'static str`, so the tests pass literals.
    fn parse_source(source: &'static str) -> Node {
        parse_source_file(
            &SourceFileParseOptions {
                file_name: "/test.ts".to_string(),
                ..Default::default()
            },
            source,
            ScriptKind::TS,
        )
        .root
    }

    /// Go `len(source)` as a position.
    fn len(source: &str) -> i32 {
        i32::try_from(source.len()).expect("a short source")
    }

    // Go: completion/position_test.go:18 TestParseDataForExtendsClassCompletion_AfterDot
    #[test]
    fn test_parse_data_for_extends_class_completion_after_dot() {
        // class Foo extends Schema.| (cursor after the dot)
        let source = "class Foo extends Schema.";
        let sf = parse_source(source);
        let data = parse_data_for_extends_class_completion(sf, len(source))
            .expect("expected non-nil result for 'class Foo extends Schema.'");
        assert_eq!(data.accessed_object_text(), "Schema");
        assert_eq!(data.class_name_text(), "Foo");
    }

    // Go: completion/position_test.go:37 TestParseDataForExtendsClassCompletion_AfterPropertyName
    #[test]
    fn test_parse_data_for_extends_class_completion_after_property_name() {
        // class Foo extends Schema.Class| (cursor after Class)
        let source = "class Foo extends Schema.Class";
        let sf = parse_source(source);
        let data = parse_data_for_extends_class_completion(sf, len(source))
            .expect("expected non-nil result for 'class Foo extends Schema.Class'");
        assert_eq!(data.accessed_object_text(), "Schema");
        assert_eq!(data.class_name_text(), "Foo");
    }

    // Go: completion/position_test.go:56 TestParseDataForExtendsClassCompletion_StandaloneIdentifier
    #[test]
    fn test_parse_data_for_extends_class_completion_standalone_identifier() {
        // class Foo extends Schema| (cursor after standalone identifier)
        let source = "class Foo extends Schema";
        let sf = parse_source(source);
        let data = parse_data_for_extends_class_completion(sf, len(source))
            .expect("expected non-nil result for 'class Foo extends Schema'");
        assert_eq!(get_text_of_node(data.accessed_object), "Schema");
        assert_eq!(data.class_name_text(), "Foo");
    }

    // Go: completion/position_test.go:76 TestParseDataForExtendsClassCompletion_NonClassContext
    #[test]
    fn test_parse_data_for_extends_class_completion_non_class_context() {
        // Not in a class extends clause
        let source = "const x = Schema.Class";
        let sf = parse_source(source);
        assert!(
            parse_data_for_extends_class_completion(sf, len(source)).is_none(),
            "expected nil result for non-class context"
        );
    }

    // Go: completion/position_test.go:89 TestParseDataForExtendsClassCompletion_InsideImportDeclaration
    #[test]
    fn test_parse_data_for_extends_class_completion_inside_import_declaration() {
        let source = r#"import { Schema } from "effect""#;
        let sf = parse_source(source);
        // Position after "Schema" inside the import
        let pos = len("import { Schema");
        assert!(
            parse_data_for_extends_class_completion(sf, pos).is_none(),
            "expected nil result for position inside import declaration"
        );
    }

    // Go: completion/position_test.go:102 TestParseDataForExtendsClassCompletion_ReplacementSpan
    #[test]
    fn test_parse_data_for_extends_class_completion_replacement_span() {
        let source = "class Foo extends Schema.Class";
        let sf = parse_source(source);
        let data = parse_data_for_extends_class_completion(sf, len(source))
            .expect("expected non-nil result");
        // The replacement span should cover "Schema.Class"
        assert!(
            data.replacement_length > 0,
            "expected positive ReplacementLength, got {}",
            data.replacement_length
        );
        let start = usize::try_from(data.replacement_start).expect("a start");
        let end = start + usize::try_from(data.replacement_length).expect("a length");
        assert_eq!(&source[start..end], "Schema.Class");
    }
}
