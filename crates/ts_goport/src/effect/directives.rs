//! Port of Effect-TS/tsgo `internal/directives/parser.go`: the
//! `@effect-diagnostics` and `@effect-diagnostics-next-line` comments.

use crate::diagnostics::Category;
use crate::effect::etscore::Severity;
use crate::gostd::strings::memmem;
use goport_cell::atom::Atom;

// Go: directives/parser.go ToCategory
#[must_use]
pub fn to_category(s: Severity) -> Category {
    match s {
        Severity::Error => Category::Error,
        Severity::Warning => Category::Warning,
        Severity::Suggestion => Category::Suggestion,
        Severity::Message => Category::Message,
        _ => Category::Warning,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleSeverity {
    pub rule: &'static str,
    pub severity: Severity,
}

impl RuleSeverity {
    fn is_for(self, rule: &str) -> bool {
        self.rule == "*" || self.rule.eq_ignore_ascii_case(rule)
    }
}

/// One directive comment. `line` is 0-based; `pos` and `end` are the byte
/// offsets of the matched text in the source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Directive {
    pub line: i32,
    pub pos: i32,
    pub end: i32,
    pub is_next_line: bool,
    pub rules: Vec<RuleSeverity>,
}

impl Directive {
    /// The severity that the directive gives the rule.
    fn severity_of(&self, rule: &str) -> Option<Severity> {
        let first = self.rules.iter().find(|rs| rs.is_for(rule));
        first.map(|rs| rs.severity)
    }

    /// Whether it sets severities from its line on. One with `skip-file`
    /// does not.
    fn is_section(&self) -> bool {
        !self.is_next_line
            && !self
                .rules
                .iter()
                .any(|rs| rs.severity == Severity::SkipFile)
    }
}

/// Go RE2 `\w`.
fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Go RE2 `\s`: `[\t\n\f\r ]`.
fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// `[\w:\-*]`
fn is_rule_char(b: u8) -> bool {
    is_word(b) || matches!(b, b':' | b'-' | b'*')
}

fn span_while(s: &[u8], mut i: usize, f: impl Fn(u8) -> bool) -> usize {
    while i < s.len() && f(s[i]) {
        i += 1;
    }
    i
}

const DIRECTIVE: &[u8] = b"@effect-diagnostics";
const NEXT_LINE: &[u8] = b"-next-line";

/// Go `directivePattern.FindStringSubmatchIndex` for
/// `@effect-diagnostics(-next-line)?\s+([\w:\-*]+(?:\s+[\w:\-*]+)*)`:
/// (match start, match end, is next line, rules start, rules end).
fn find_directive(line: &[u8]) -> Option<(usize, usize, bool, usize, usize)> {
    let mut from = 0;
    while let Some(off) = line[from..]
        .windows(DIRECTIVE.len())
        .position(|w| w == DIRECTIVE)
    {
        let start = from + off;
        let after = start + DIRECTIVE.len();
        // Leftmost-first: the optional group is tried before its absence.
        for (word, next_line) in [(NEXT_LINE, true), (&b""[..], false)] {
            if !line[after..].starts_with(word) {
                continue;
            }
            let at = after + word.len();
            let rules = span_while(line, at, is_space);
            // `[\w:\-*]+(?:\s+[\w:\-*]+)*`, greedy: up to the last rule.
            let mut end = span_while(line, rules, |b| is_rule_char(b) || is_space(b));
            while end > rules && is_space(line[end - 1]) {
                end -= 1;
            }
            if rules > at && end > rules {
                return Some((start, end, next_line, rules, end));
            }
        }
        from = start + 1;
    }
    None
}

/// Go `ruleSeverityPattern.FindAllStringSubmatch` for
/// `(\w+|\*):(\w+(?:-\w+)?)`.
fn find_rule_severities(s: &[u8]) -> Vec<RuleSeverity> {
    let mut result = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let name_end = match s[i] {
            b'*' => i + 1,
            _ => span_while(s, i, is_word),
        };
        let start = name_end + 1;
        let mut end = start;
        if name_end > i && s.get(name_end) == Some(&b':') {
            end = span_while(s, start, is_word);
        }
        if end == start {
            i += 1;
            continue;
        }
        if s.get(end) == Some(&b'-') {
            let tail_end = span_while(s, end + 1, is_word);
            if tail_end > end + 1 {
                end = tail_end;
            }
        }
        result.push(RuleSeverity {
            rule: Atom::new(&String::from_utf8_lossy(&s[i..name_end])).as_str(),
            severity: Severity::parse(&String::from_utf8_lossy(&s[start..end])),
        });
        i = end;
    }
    result
}

// Go: directives/parser.go CollectEffectDirectives
// PERF: Go matches its pattern on every line. The port finds the directive
// text in the whole file first and parses only the lines that hold it: most
// files have none. A line without the text cannot match, so the same lines
// give the same directives (effperf3 item 7).
#[must_use]
pub fn collect_effect_directives(source_text: &str) -> Vec<Directive> {
    let text = source_text.as_bytes();
    let mut directives = Vec::new();
    // `line_num` is the 0-based line of the byte at `counted`.
    let mut line_num: usize = 0;
    let mut counted: usize = 0;
    let mut from: usize = 0;
    let finder = memmem::Finder::new(DIRECTIVE);
    while let Some(offset) = finder.find(&text[from..]) {
        let hit = from + offset;
        let line_start_pos = memchr::memrchr(b'\n', &text[..hit]).map_or(0, |i| i + 1);
        let line_end = memchr::memchr(b'\n', &text[hit..]).map_or(text.len(), |i| hit + i);
        line_num += memchr::memchr_iter(b'\n', &text[counted..line_start_pos]).count();
        counted = line_start_pos;
        let bytes = &text[line_start_pos..line_end];
        if let Some((match_start, match_end, is_next_line, rules_start, rules_end)) =
            find_directive(bytes)
        {
            let rules = find_rule_severities(&bytes[rules_start..rules_end]);
            if !rules.is_empty() {
                directives.push(Directive {
                    line: i32::try_from(line_num).unwrap_or(i32::MAX),
                    pos: i32::try_from(line_start_pos + match_start).unwrap_or(i32::MAX),
                    end: i32::try_from(line_start_pos + match_end).unwrap_or(i32::MAX),
                    is_next_line,
                    rules,
                });
            }
        }
        from = line_end;
    }
    directives
}

/// Go `DirectiveSet`: the directives of a file.
#[derive(Debug, Default)]
pub struct DirectiveSet {
    /// In the order of their lines. A line has one at most.
    all: Vec<Directive>,
    /// Which ones are `-next-line` directives that gave a severity.
    used: Vec<bool>,
    /// The rules that the file skips.
    skipped: Vec<RuleSeverity>,
}

// Go: directives/parser.go BuildDirectiveSet
#[must_use]
pub fn build_directive_set(all: Vec<Directive>) -> DirectiveSet {
    let severities = all.iter().flat_map(|d| &d.rules).copied();
    DirectiveSet {
        used: vec![false; all.len()],
        skipped: severities
            .filter(|rs| rs.severity == Severity::SkipFile)
            .collect(),
        all,
    }
}

impl DirectiveSet {
    // Go: IsSkipFile
    #[must_use]
    pub fn is_skip_file(&self, rule: &str) -> bool {
        self.skipped.iter().any(|rs| rs.is_for(rule))
    }

    // Go: HasEnablingDirective
    #[must_use]
    pub fn has_enabling_directive(&self, rule: &str) -> bool {
        self.has_any(rule, |d, rs| {
            !rs.severity.is_off() && (d.is_next_line || d.is_section())
        })
    }

    // Go: HasAnyDirectiveForRule
    #[must_use]
    pub fn has_any_directive_for_rule(&self, rule: &str) -> bool {
        self.has_any(rule, |d, rs| {
            rs.severity == Severity::SkipFile || d.is_next_line || d.is_section()
        })
    }

    /// Whether `test` holds for a directive and its severity of the rule.
    fn has_any(&self, rule: &str, test: fn(&Directive, RuleSeverity) -> bool) -> bool {
        let any = |d: &Directive| d.rules.iter().any(|rs| rs.is_for(rule) && test(d, *rs));
        self.all.iter().any(any)
    }

    // Go: GetEffectiveSeverityAndMarkUsed
    pub fn get_effective_severity_and_mark_used(
        &mut self,
        rule: &str,
        line: i32,
        default_severity: Severity,
    ) -> Severity {
        if self.is_skip_file(rule) {
            return Severity::SkipFile;
        }
        let before = self.all.partition_point(|d| d.line < line);
        if let Some(d) = self.all[..before].last()
            && d.is_next_line
            && d.line + 1 == line
            && let Some(severity) = d.severity_of(rule)
        {
            self.used[before - 1] = true;
            return severity;
        }
        let until = self.all.partition_point(|d| d.line <= line);
        let mut sections = self.all[..until].iter().rev().filter(|d| d.is_section());
        let severity = sections.find_map(|d| d.severity_of(rule));
        severity.unwrap_or(default_severity)
    }

    // Go: GetUnusedNextLineDirectives
    pub fn get_unused_next_line_directives(&self) -> impl Iterator<Item = &Directive> {
        let unused = self.all.iter().zip(&self.used).filter(|(d, used)| {
            d.is_next_line && !**used && !d.rules.iter().any(|rs| rs.rule == "*")
        });
        unused.map(|(d, _)| d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(d: &Directive) -> Vec<(&str, Severity)> {
        d.rules.iter().map(|r| (r.rule, r.severity)).collect()
    }

    #[test]
    fn collects_directives_like_go() {
        let ds = collect_effect_directives(
            "// @effect-diagnostics floatingEffect:off pocRule:warning\nconst x = 1;\n// @effect-diagnostics-next-line *:off because reasons\n// @effect-diagnostics *:skip-file",
        );
        assert_eq!(ds.len(), 3);
        assert_eq!(
            rules(&ds[0]),
            [
                ("floatingEffect", Severity::Off),
                ("pocRule", Severity::Warning)
            ]
        );
        assert!(!ds[0].is_next_line);
        assert_eq!((ds[0].pos, ds[0].end), (3, 57));
        assert_eq!(ds[1].line, 2);
        assert!(ds[1].is_next_line);
        assert_eq!(rules(&ds[1]), [("*", Severity::Off)]);
        assert_eq!(rules(&ds[2]), [("*", Severity::SkipFile)]);
    }

    /// Go's scan: the pattern on every line.
    fn collect_per_line(source_text: &str) -> Vec<Directive> {
        let mut directives = Vec::new();
        let mut line_start_pos = 0;
        for (line_num, line) in source_text.split('\n').enumerate() {
            let bytes = line.as_bytes();
            if let Some((match_start, match_end, is_next_line, rules_start, rules_end)) =
                find_directive(bytes)
            {
                let rules = find_rule_severities(&bytes[rules_start..rules_end]);
                if !rules.is_empty() {
                    directives.push(Directive {
                        line: line_num as i32,
                        pos: (line_start_pos + match_start) as i32,
                        end: (line_start_pos + match_end) as i32,
                        is_next_line,
                        rules,
                    });
                }
            }
            line_start_pos += line.len() + 1;
        }
        directives
    }

    #[test]
    fn whole_text_search_finds_the_per_line_directives() {
        for src in [
            "",
            "@effect-diagnostics",
            "x\r\n// @effect-diagnostics a:off\r\n\r\n//@effect-diagnostics-next-line b:warning",
            "// @effect-diagnostics @effect-diagnostics a:off b:error\n\n",
            "// @effect-diagnosticsX a:off\n// @effect-diagnostics\n// @effect-diagnostics c:off",
            "\n\n\n// @effect-diagnostics-next-line\tq:off @effect-diagnostics r:off",
        ] {
            assert_eq!(
                collect_effect_directives(src),
                collect_per_line(src),
                "{src:?}"
            );
        }
    }

    #[test]
    fn reason_text_does_not_add_rules() {
        let ds = collect_effect_directives(
            "// @effect-diagnostics-next-line globalDate:off date is fine here",
        );
        assert_eq!(rules(&ds[0]), [("globalDate", Severity::Off)]);
    }

    #[test]
    fn next_line_and_section_severity() {
        let src = "// @effect-diagnostics-next-line floatingEffect:off\nx\n// @effect-diagnostics FloatingEffect:warning\ny";
        let mut set = build_directive_set(collect_effect_directives(src));
        // PORT: Go asks with `GetEffectiveSeverity`, which marks nothing. No
        // code of the port uses it.
        for (line, want) in [(0, Severity::Error), (3, Severity::Warning)] {
            assert_eq!(
                set.get_effective_severity_and_mark_used("floatingEffect", line, Severity::Error),
                want
            );
        }
        assert_eq!(set.get_unused_next_line_directives().count(), 1);
        assert_eq!(
            set.get_effective_severity_and_mark_used("floatingEffect", 1, Severity::Error),
            Severity::Off
        );
        assert_eq!(set.get_unused_next_line_directives().count(), 0);
    }
}
