//! The Effect rules of a request: their names, and their findings.

use crate::effect::rule::{Rule, RuleDiagnostic};
use crate::effect::rules::ALL;
use crate::lint::frames::{Finding, Label, Source};
use crate::prelude::*;
use goport_cell::once::LazyLock;

/// The name of each rule of `ALL` in a request, such as
/// `effecttsgo/floating-effect` for `floatingEffect`.
static NAMES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let name = |rule: &&Rule| format!("effecttsgo/{}", kebab_case(rule.name));
    ALL.iter().map(name).collect()
});

/// The rule with this name of a request.
#[must_use]
pub fn by_name(name: &str) -> Option<&'static Rule> {
    let at = NAMES.iter().position(|other| other == name)?;
    Some(ALL[at])
}

/// `globalJSONInEffect` is `global-json-in-effect`: a word starts at a capital
/// letter after or before a small one.
fn kebab_case(name: &str) -> String {
    let letters = name.as_bytes();
    let is_small = |at: Option<usize>| {
        let letter = at.and_then(|at| letters.get(at));
        letter.is_some_and(u8::is_ascii_lowercase)
    };
    let mut result = String::new();
    for (i, letter) in name.char_indices() {
        let is_start = is_small(i.checked_sub(1)) || is_small(Some(i + 1));
        if i > 0 && letter.is_ascii_uppercase() && is_start {
            result.push('-');
        }
        result.push(letter.to_ascii_lowercase());
    }
    result
}

/// The finding of a rule in `file`. The related information in other files is
/// left out, because a label has no path.
#[must_use]
pub fn finding(file: Node, found: &RuleDiagnostic) -> Finding {
    let RuleDiagnostic { rule, diagnostic } = found;
    let at = ALL.iter().position(|other| other.name == rule.name);
    // Each message ends with the name of its rule.
    let end = format!(" effect({})", rule.name);
    let text = |diagnostic: &Diagnostic| {
        let text = diagnostic.localize(&crate::locale::DEFAULT);
        let short = text.strip_suffix(&end).map(ToString::to_string);
        short.unwrap_or(text)
    };
    let range = |diagnostic: &Diagnostic| TextRange::new(diagnostic.pos, diagnostic.end);
    let related = diagnostic.related_information().iter();
    let related = related.filter(|related| related.file == file);
    Finding {
        source: Source::Rule(&NAMES[at.expect("a rule of ALL")]),
        id: format!("TS{}", diagnostic.code).into(),
        text: text(diagnostic).into(),
        help: "".into(),
        range: Some(range(diagnostic)),
        labels: related
            .map(|related| Label {
                text: text(related),
                range: range(related),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_the_rules() {
        for (name, kebab) in [
            ("floatingEffect", "floating-effect"),
            ("globalJSON", "global-json"),
            ("cryptoRandomUUIDInEffect", "crypto-random-uuid-in-effect"),
            ("strictBooleanExpressions", "strict-boolean-expressions"),
        ] {
            assert_eq!(kebab_case(name), kebab);
        }
        for (i, rule) in ALL.iter().enumerate() {
            let found = by_name(&NAMES[i]).unwrap();
            assert_eq!(found.name, rule.name, "two rules have one name");
        }
        assert!(by_name("floating-effect").is_none());
        assert!(by_name("effecttsgo/nope").is_none());
    }
}
