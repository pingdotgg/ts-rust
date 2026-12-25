//! The answer: frames. A frame is the length of its JSON (u32, little endian),
//! a byte for its type, and the JSON.

use crate::execute::tsc::write_flattened_diagnostic_message;
use crate::frontend::json::append_json_quote;
use crate::prelude::*;
use std::borrow::Cow;

const ERROR: u8 = 0;
const DIAGNOSTIC: u8 = 1;

/// What a finding comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// The rule with this name of the request.
    Rule(&'static str),
    /// The type check. The category: `error`, `warning` or `message`.
    TypeCheck(&'static str),
    /// The tsconfig.
    Config,
}

/// One finding. An empty text says that there is none.
#[derive(Clone, PartialEq, Debug)]
pub struct Finding {
    pub source: Source,
    pub id: Cow<'static, str>,
    pub text: Cow<'static, str>,
    pub help: Cow<'static, str>,
    pub range: Option<TextRange>,
    pub labels: Vec<Label>,
}

/// A text at another place of the same file.
#[derive(Clone, PartialEq, Debug)]
pub struct Label {
    pub text: String,
    pub range: TextRange,
}

impl Finding {
    /// An error of the type check. Without a file it has no range.
    #[must_use]
    pub fn of_type_check(diagnostic: &Diagnostic) -> Self {
        let range = TextRange::new(diagnostic.pos, diagnostic.end);
        Finding {
            source: Source::TypeCheck(diagnostic.category.name()),
            id: format!("TS{}", diagnostic.code).into(),
            text: text_with_chain(diagnostic).into(),
            help: "".into(),
            range: diagnostic.file.is_some().then_some(range),
            labels: Vec::new(),
        }
    }

    /// An error of a tsconfig.
    #[must_use]
    pub fn of_config(diagnostic: &Diagnostic) -> Self {
        let range = TextRange::new(diagnostic.pos, diagnostic.end);
        Finding {
            source: Source::Config,
            id: "tsconfig-error".into(),
            text: "Invalid tsconfig".into(),
            help: text_with_chain(diagnostic).into(),
            range: diagnostic.file.is_some().then_some(range),
            labels: Vec::new(),
        }
    }
}

/// The message of `diagnostic` and the ones below it, each on its own line.
fn text_with_chain(diagnostic: &Diagnostic) -> String {
    let text = Rc::new(RefCell::new(Vec::new()));
    let writer: crate::execute::tsc::Writer = text.clone();
    write_flattened_diagnostic_message(&writer, diagnostic, "\n", &crate::locale::DEFAULT);
    let text = text.take();
    String::from_utf8(text).expect("a message is UTF-8")
}

/// Writes the frame of an error that ends the run.
pub fn write_error(out: &mut Vec<u8>, message: &str) {
    let mut json = "{\"error\":".to_string();
    append_json_quote(&mut json, message);
    json.push('}');
    write_frame(out, ERROR, &json);
}

/// Writes the frame of a finding in `path`, which must be the text of the
/// request: Oxlint finds the settings with it, and drops a finding of another
/// path without a word.
pub fn write_finding(out: &mut Vec<u8>, path: Option<&str>, finding: &Finding) {
    let mut json = String::new();
    let is_rule = matches!(finding.source, Source::Rule(_));
    json.push_str(if is_rule {
        "{\"kind\":0"
    } else {
        "{\"kind\":1"
    });
    json.push_str(",\"message\":{\"id\":");
    append_json_quote(&mut json, &finding.id);
    json.push_str(",\"description\":");
    append_json_quote(&mut json, &finding.text);
    if !finding.help.is_empty() {
        json.push_str(",\"help\":");
        append_json_quote(&mut json, &finding.help);
    }
    json.push_str("},\"file_path\":");
    match path {
        Some(path) => append_json_quote(&mut json, path),
        None => json.push_str("null"),
    }
    if let Source::TypeCheck(category) = finding.source {
        json.push_str(",\"category\":");
        append_json_quote(&mut json, category);
    }
    if let Some(range) = finding.range {
        write_range(&mut json, range);
    }
    if let Source::Rule(rule) = finding.source {
        json.push_str(",\"rule\":");
        append_json_quote(&mut json, rule);
    }
    for (i, label) in finding.labels.iter().enumerate() {
        let start = if i == 0 { ",\"labeled_ranges\":[" } else { "," };
        json.push_str(start);
        json.push_str("{\"label\":");
        append_json_quote(&mut json, &label.text);
        write_range(&mut json, label.range);
        json.push('}');
    }
    if !finding.labels.is_empty() {
        json.push(']');
    }
    json.push('}');
    write_frame(out, DIAGNOSTIC, &json);
}

fn write_range(json: &mut String, range: TextRange) {
    let (pos, end) = (range.pos(), range.end());
    json.push_str(&format!(",\"range\":{{\"pos\":{pos},\"end\":{end}}}"));
}

fn write_frame(out: &mut Vec<u8>, kind: u8, json: &str) {
    let length = u32::try_from(json.len()).expect("a frame of less than 4 GB");
    out.extend_from_slice(&length.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(json.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(path: Option<&str>, finding: &Finding) -> String {
        let mut out = Vec::new();
        write_finding(&mut out, path, finding);
        let json = out.split_off(5);
        assert_eq!(out[..4], u32::try_from(json.len()).unwrap().to_le_bytes());
        assert_eq!(out[4], DIAGNOSTIC);
        String::from_utf8(json).unwrap()
    }

    #[test]
    fn writes_the_fields_in_the_order_of_tsgolint() {
        let mut finding = Finding {
            source: Source::Rule("no-x"),
            id: "x".into(),
            text: "A \"text\"\n".into(),
            help: "Do it.".into(),
            range: Some(TextRange::new(1, 4)),
            labels: vec![
                Label {
                    text: "one".to_string(),
                    range: TextRange::new(2, 3),
                },
                Label {
                    text: "two".to_string(),
                    range: TextRange::new(3, 4),
                },
            ],
        };
        assert_eq!(
            frame(Some("/a.ts"), &finding),
            r#"{"kind":0,"message":{"id":"x","description":"A \"text\"\n","help":"Do it."},"file_path":"/a.ts","range":{"pos":1,"end":4},"rule":"no-x","labeled_ranges":[{"label":"one","range":{"pos":2,"end":3}},{"label":"two","range":{"pos":3,"end":4}}]}"#
        );
        finding.source = Source::TypeCheck("error");
        finding.help = "".into();
        finding.range = None;
        finding.labels.clear();
        assert_eq!(
            frame(None, &finding),
            r#"{"kind":1,"message":{"id":"x","description":"A \"text\"\n"},"file_path":null,"category":"error"}"#
        );
    }

    #[test]
    fn writes_an_error() {
        let mut out = Vec::new();
        write_error(&mut out, "bad");
        assert_eq!(out, b"\x0f\0\0\0\0{\"error\":\"bad\"}");
    }
}
