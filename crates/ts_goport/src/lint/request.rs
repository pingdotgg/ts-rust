//! The request of Oxlint, in version 2 of the format of `tsgolint`:
//!
//! ```json
//! {"version":2,"configs":[{"file_paths":["/a.ts"],"rules":[{"name":"no-for-in-array"}]}],
//!  "source_overrides":null,"report_syntactic":true,"report_semantic":true}
//! ```
//!
//! A null and a missing field are an empty value, and an unknown field says
//! nothing. What the port cannot do is an error: an older version, the options
//! of a rule, and the text of an open file.

use crate::frontend::json::{JsonDecoder, JsonError, JsonToken, json_new_decoder};
use crate::prelude::*;

#[derive(Default, Debug)]
pub struct Request {
    pub configs: Vec<Config>,
    pub report_syntactic: bool,
    pub report_semantic: bool,
}

/// The files that have the same rules.
#[derive(Default, Debug)]
pub struct Config {
    /// As Oxlint wrote them: it finds the settings of a finding with this text.
    pub file_paths: Vec<String>,
    pub rules: Vec<String>,
}

/// Reads the request. The error is the text for Oxlint.
pub fn parse(input: &[u8]) -> Result<Request, String> {
    let mut version = String::new();
    let mut has_overrides = false;
    let mut request = Request::default();
    let mut dec = json_new_decoder(input);
    let mut read = || {
        read_object(&mut dec, &mut |dec, name| {
            match name {
                "version" => match dec.read_token()? {
                    JsonToken::Number(number) => version = number,
                    _ => return Err(JsonError::new("expected a number")),
                },
                "configs" => read_list(dec, &mut |dec| {
                    request.configs.push(read_config(dec)?);
                    Ok(())
                })?,
                "source_overrides" => read_object(dec, &mut |dec, _| {
                    has_overrides = true;
                    dec.skip_value()
                })?,
                "report_syntactic" => request.report_syntactic = read_bool(dec)?,
                "report_semantic" => request.report_semantic = read_bool(dec)?,
                _ => dec.skip_value()?,
            }
            Ok(())
        })?;
        dec.check_eof()
    };
    read().map_err(|error| format!("error parsing config: {error}"))?;
    if version != "2" {
        return Err(format!(
            "error parsing config: unsupported version `{version}`: expected `2`"
        ));
    }
    if has_overrides {
        return Err("error parsing config: `source_overrides` is not supported".to_string());
    }
    Ok(request)
}

fn read_config(dec: &mut JsonDecoder<'_>) -> Result<Config, JsonError> {
    let mut config = Config::default();
    read_object(dec, &mut |dec, name| match name {
        "file_paths" => read_list(dec, &mut |dec| {
            config.file_paths.push(read_string(dec)?);
            Ok(())
        }),
        "rules" => read_list(dec, &mut |dec| {
            config.rules.push(read_rule(dec)?);
            Ok(())
        }),
        _ => dec.skip_value(),
    })?;
    Ok(config)
}

fn read_rule(dec: &mut JsonDecoder<'_>) -> Result<String, JsonError> {
    let mut rule = String::new();
    let mut has_options = false;
    read_object(dec, &mut |dec, name| {
        match name {
            "name" => rule = read_string(dec)?,
            "options" => {
                has_options = dec.peek_kind() != b'n';
                dec.skip_value()?;
            }
            _ => dec.skip_value()?,
        }
        Ok(())
    })?;
    if has_options {
        let text = format!("options of the rule `{rule}` are not supported");
        return Err(JsonError::new(text));
    }
    Ok(rule)
}

/// Calls `field` with the name of each field, to read its value.
fn read_object(
    dec: &mut JsonDecoder<'_>,
    field: &mut dyn FnMut(&mut JsonDecoder<'_>, &str) -> Result<(), JsonError>,
) -> Result<(), JsonError> {
    match dec.read_token()? {
        JsonToken::Null => return Ok(()),
        JsonToken::BeginObject => {}
        _ => return Err(JsonError::new("expected an object")),
    }
    loop {
        match dec.read_token()? {
            JsonToken::String(name) => field(dec, &name)?,
            _ => return Ok(()),
        }
    }
}

/// Calls `item` to read each value of a list.
fn read_list(
    dec: &mut JsonDecoder<'_>,
    item: &mut dyn FnMut(&mut JsonDecoder<'_>) -> Result<(), JsonError>,
) -> Result<(), JsonError> {
    match dec.read_token()? {
        JsonToken::Null => return Ok(()),
        JsonToken::BeginArray => {}
        _ => return Err(JsonError::new("expected array")),
    }
    // 0 is an error, which `item` then gives.
    while dec.peek_kind() != b']' {
        item(dec)?;
    }
    dec.read_token().map(drop)
}

fn read_string(dec: &mut JsonDecoder<'_>) -> Result<String, JsonError> {
    match dec.read_token()? {
        JsonToken::String(text) => Ok(text),
        JsonToken::Null => Ok(String::new()),
        _ => Err(JsonError::new("expected string")),
    }
}

fn read_bool(dec: &mut JsonDecoder<'_>) -> Result<bool, JsonError> {
    match dec.read_token()? {
        JsonToken::True => Ok(true),
        JsonToken::False | JsonToken::Null => Ok(false),
        _ => Err(JsonError::new("expected bool")),
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn reads_the_fields() {
        let text = r#"{"version":2,"new":[{}],"configs":[{"file_paths":["/a.ts","/b.ts"],
            "rules":[{"name":"x"},{"name":"y","options":null}]},{"file_paths":null}],
            "source_overrides":null,"report_syntactic":true}"#;
        let request = parse(text.as_bytes()).unwrap();
        assert!(request.report_syntactic && !request.report_semantic);
        assert_eq!(request.configs.len(), 2);
        assert_eq!(request.configs[0].file_paths, ["/a.ts", "/b.ts"]);
        assert_eq!(request.configs[0].rules, ["x", "y"]);
        assert!(request.configs[1].file_paths.is_empty());
    }

    /// Nothing that the port leaves out passes without an error.
    #[test]
    fn refuses_what_it_cannot_do() {
        let error = |text: &str| parse(text.as_bytes()).unwrap_err();
        assert!(error("").contains("unexpected EOF"));
        assert!(error("{").contains("unexpected EOF"));
        assert!(error(r#"{"version":2} x"#).contains("after top-level value"));
        assert!(error(r#"{"version":3}"#).contains("unsupported version `3`"));
        assert!(error(r#"{"configs":[]}"#).contains("unsupported version"));
        let config = |config: &str| error(&format!(r#"{{"version":2,"configs":[{config}]}}"#));
        assert!(config(r#"{"file_paths":"/a.ts"}"#).contains("expected array"));
        assert!(config(r#"{"file_paths":["/a.ts""#).contains("error parsing config"));
        assert!(config(r#"{"rules":[{"name":"x","options":{}}]}"#).contains("options"));
        assert!(error(r#"{"version":2,"source_overrides":{"/a.ts":""}}"#).contains("overrides"));
    }
}
