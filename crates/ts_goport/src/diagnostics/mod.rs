//! TypeScript diagnostic messages and rendered diagnostic instances. This
//! was the `ts_diagnostics` crate; `catalog.rs` comes from
//! `tools/ts_diagnostics_codegen`.

mod catalog;
mod effect_catalog;

use crate::packed::{PackedMessages, Reader, unpack_messages};
use goport_cell::once::OnceLock;
use std::{
    error::Error,
    fmt,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
};

pub use catalog::CATALOG;
pub use effect_catalog::EFFECT_CATALOG;

/// Go `diagnostics.Category`, an `int32`. The four named values are
/// TypeScript's diagnostic severity categories. A bad `.tsbuildinfo` can
/// give any other value. Go keeps it: it sorts as an int and is written to
/// the build info again as it was read. Go panics only when the diagnostic
/// is printed ("Unhandled diagnostic category").
// PORT: a newtype with associated consts, so `Category::Error` reads as the
// Go `diagnostics.CategoryError`.
#[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Category(pub i32);

goport_cell::shape_newtype!(
    crate::frontend::json_shape::Json,
    Category,
    "diagnostics.Category"
);

#[allow(non_upper_case_globals)]
impl Category {
    pub const Warning: Self = Self(0);
    pub const Error: Self = Self(1);
    pub const Suggestion: Self = Self(2);
    pub const Message: Self = Self(3);

    // Go: diagnostics/diagnostics.go:26 (Category).Name
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Suggestion => "suggestion",
            Self::Message => "message",
            _ => crate::core::go_panic("Unhandled diagnostic category".to_string()),
        }
    }
}

/// Prints a named value as the old enum did (`Error`), and any other value
/// as `Category(999)`.
impl fmt::Debug for Category {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Warning => formatter.write_str("Warning"),
            Self::Error => formatter.write_str("Error"),
            Self::Suggestion => formatter.write_str("Suggestion"),
            Self::Message => formatter.write_str("Message"),
            Self(raw) => write!(formatter, "Category({raw})"),
        }
    }
}

impl fmt::Display for Category {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// A diagnostic message: an entry of `CATALOG` (TypeScript's
/// diagnosticMessages.json) or of `EFFECT_CATALOG`, or a message made at
/// run time (`Message::new`).
///
/// An entry is 4 bytes: the code (19 bits), the category (2 bits) and the
/// three flags. In the binary they are 0: the first read of an entry fills all
/// of them (`fill_catalogs`). Its text is packed (`Catalog`), and its key is
/// made from the text. A message made at run time is its index in
/// `OWN_MESSAGES` with the bit `OWN`.
// PORT: Go has a struct with the text and the key for each message. That was
// 40 bytes for each entry and 171 KB of texts in the binary.
pub struct Message(AtomicU32);

/// A message made at run time: its code, category and flags as an entry has
/// them, its key and its text.
struct OwnMessage {
    data: u32,
    key: &'static str,
    text: &'static str,
}

static OWN_MESSAGES: Mutex<Vec<OwnMessage>> = Mutex::new(Vec::new());

/// The error with code 0, the key "" and the text "" (`ast::NIL_MESSAGE`).
pub static NIL: Message = Message(AtomicU32::new(1 << Message::CATEGORY_SHIFT));

impl Message {
    const CODE: u32 = (1 << Self::CATEGORY_SHIFT) - 1;
    const CATEGORY_SHIFT: u32 = 19;
    const REPORTS_UNNECESSARY: u32 = 1 << 21;
    const ELIDED_IN_COMPATIBILITY_PYRAMID: u32 = 1 << 22;
    const REPORTS_DEPRECATED: u32 = 1 << 23;
    const OWN: u32 = 1 << 31;

    /// A message outside the catalogs, made at run time: the ad hoc messages
    /// and the unknown keys (code 0), and the messages that Go removed
    /// (`diag.rs`). It keeps its key and text to the end of the process, so
    /// make one message for each distinct text.
    #[must_use]
    pub fn new(
        code: u32,
        category: Category,
        key: &'static str,
        text: &'static str,
        reports_unnecessary: bool,
        elided_in_compatibility_pyramid: bool,
        reports_deprecated: bool,
    ) -> Self {
        assert!(code <= Self::CODE, "a message code has 19 bits");
        // `message_by_key` finds a message by the code that ends its key.
        assert!(
            code == 0 || !key.is_empty(),
            "a message with a code has a key"
        );
        let mut data = code | (category_bits(category) << Self::CATEGORY_SHIFT);
        if reports_unnecessary {
            data |= Self::REPORTS_UNNECESSARY;
        }
        if elided_in_compatibility_pyramid {
            data |= Self::ELIDED_IN_COMPATIBILITY_PYRAMID;
        }
        if reports_deprecated {
            data |= Self::REPORTS_DEPRECATED;
        }
        let mut messages = OWN_MESSAGES.lock().unwrap_or_else(PoisonError::into_inner);
        let index = u32::try_from(messages.len()).expect("a message index");
        messages.push(OwnMessage { data, key, text });
        Self(AtomicU32::new(index | Self::OWN))
    }

    /// An entry of a generated catalog. It is empty: the generated source has
    /// the arguments as Go has them, and `parts/goport_util/build.rs` reads
    /// that source for `fill_catalogs` and for the packs of the texts.
    #[doc(hidden)]
    #[must_use]
    pub const fn catalog(
        _code: u32,
        _category: Category,
        _key: &'static str,
        _text: &'static str,
        _reports_unnecessary: bool,
        _elided_in_compatibility_pyramid: bool,
        _reports_deprecated: bool,
    ) -> Self {
        Self(AtomicU32::new(0))
    }

    /// The number of the message, which is 0 before `fill_catalogs`.
    fn number(&self) -> u32 {
        if self.0.load(Relaxed) == 0 {
            fill_catalogs();
        }
        self.0.load(Relaxed)
    }

    /// `read` of the message in `OWN_MESSAGES`, or `None` for an entry of a
    /// catalog and for `NIL`.
    fn own<T>(&self, read: impl FnOnce(&OwnMessage) -> T) -> Option<T> {
        let number = self.number();
        if number & Self::OWN == 0 {
            return None;
        }
        let messages = OWN_MESSAGES.lock().unwrap_or_else(PoisonError::into_inner);
        Some(read(&messages[(number & !Self::OWN) as usize]))
    }

    /// The code, the category and the flags.
    fn data(&self) -> u32 {
        self.own(|own| own.data).unwrap_or_else(|| self.number())
    }

    #[must_use]
    pub fn code(&self) -> u32 {
        self.data() & Self::CODE
    }

    #[must_use]
    pub fn category(&self) -> Category {
        Category((self.data() >> Self::CATEGORY_SHIFT & 3) as i32)
    }

    /// The localization key. An entry makes it from its text as Go's
    /// generator does (`message_key`), on its first read.
    // PORT: Go stores the key in each message. Most runs read no catalog
    // key: `--locale`, build info, key lookups and the compare of two
    // diagnostics at one place with one code read them.
    #[must_use]
    pub fn key(&self) -> &'static str {
        if let Some(key) = self.own(|own| own.key) {
            return key;
        }
        let catalog = Catalog::of(self.code());
        // `NIL` is in no catalog.
        catalog
            .index(self.code())
            .map_or("", |index| catalog.key(index))
    }

    /// The English text. The first read of an entry's text unpacks the pack
    /// that has it.
    #[must_use]
    pub fn text(&self) -> &'static str {
        if let Some(text) = self.own(|own| own.text) {
            return text;
        }
        let catalog = Catalog::of(self.code());
        catalog
            .index(self.code())
            .map_or("", |index| catalog.text(index))
    }

    #[must_use]
    pub fn reports_unnecessary(&self) -> bool {
        self.data() & Self::REPORTS_UNNECESSARY != 0
    }

    #[must_use]
    pub fn elided_in_compatibility_pyramid(&self) -> bool {
        self.data() & Self::ELIDED_IN_COMPATIBILITY_PYRAMID != 0
    }

    #[must_use]
    pub fn reports_deprecated(&self) -> bool {
        self.data() & Self::REPORTS_DEPRECATED != 0
    }

    /// Formats numbered placeholders such as {0} and {1}.
    ///
    /// # Errors
    ///
    /// Returns an error if the message references an argument that was not supplied.
    pub fn format(&self, arguments: &[String]) -> Result<String, FormatError> {
        let text = self.text();
        if arguments.is_empty() {
            return Ok(text.to_owned());
        }

        let mut output = String::with_capacity(text.len());
        let mut remaining = text;
        while let Some(open) = remaining.find('{') {
            output.push_str(&remaining[..open]);
            remaining = &remaining[open + 1..];
            let digits = remaining.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 || remaining.as_bytes().get(digits) != Some(&b'}') {
                output.push('{');
                continue;
            }

            let index_text = &remaining[..digits];
            let Ok(index) = index_text.parse::<usize>() else {
                output.push('{');
                continue;
            };
            let Some(argument) = arguments.get(index) else {
                return Err(FormatError {
                    code: self.code(),
                    argument_index: index,
                });
            };
            output.push_str(argument);
            remaining = &remaining[digits + 1..];
        }
        output.push_str(remaining);
        Ok(output)
    }
}

/// Fills the entries of the catalogs. Each has one number in the list of
/// build.rs: how much its code is above the one before, and then the 5 bits of
/// its category and its flags.
#[cold]
fn fill_catalogs() {
    let mut numbers = Reader(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/message_codes.bin"
    )));
    let mut code = 0;
    for message in CATALOG.iter().chain(&EFFECT_CATALOG) {
        let number = numbers.int();
        code += number >> 5;
        let kind = (number & 31) << Message::CATEGORY_SHIFT;
        message.0.store(code | kind, Relaxed);
    }
}

impl PartialEq for Message {
    fn eq(&self, other: &Self) -> bool {
        self.number() == other.number()
    }
}

impl Eq for Message {}

impl fmt::Debug for Message {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Message({} {:?})", self.code(), self.text())
    }
}

/// One diagnostic occurrence with formatting arguments.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub message: &'static Message,
    pub arguments: Vec<String>,
    pub details: Vec<String>,
}

impl Diagnostic {
    #[must_use]
    pub const fn new(message: &'static Message) -> Self {
        Self {
            message,
            arguments: Vec::new(),
            details: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_arguments(
        message: &'static Message,
        arguments: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            message,
            arguments: arguments.into_iter().map(Into::into).collect(),
            details: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_details(mut self, details: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.details = details.into_iter().map(Into::into).collect();
        self
    }

    #[must_use]
    pub fn code(&self) -> u32 {
        self.message.code()
    }

    #[must_use]
    pub fn category(&self) -> Category {
        self.message.category()
    }

    /// Renders the diagnostic's English text.
    ///
    /// # Errors
    ///
    /// Returns an error when a required formatting argument is absent.
    pub fn render(&self) -> Result<String, FormatError> {
        let mut rendered = self.message.format(&self.arguments)?;
        for detail in &self.details {
            rendered.push('\n');
            rendered.push_str(detail);
        }
        Ok(rendered)
    }
}

/// A missing numbered diagnostic formatting argument.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FormatError {
    pub code: u32,
    pub argument_index: usize,
}

impl fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "diagnostic TS{} requires formatting argument {}",
            self.code, self.argument_index
        )
    }
}

impl Error for FormatError {}

/// A generated catalog and its texts.
struct Catalog {
    /// Sorted by code.
    messages: &'static [Message],
    /// The texts in the order of `messages`, `TEXTS_PER_PACK` in each pack.
    packs: &'static [TextPack],
    /// The keys, each made on its first read.
    keys: OnceLock<Vec<OnceLock<String>>>,
}

/// The texts of some messages, each ended by U+001F, as
/// `parts/goport_util/build.rs` packed them.
struct TextPack {
    packed: PackedMessages,
    texts: OnceLock<Vec<&'static str>>,
}

// `TYPESCRIPT_TEXTS` and `EFFECT_TEXTS`, the packs of the two catalogs, and
// `TEXTS_PER_PACK`.
include!(concat!(env!("OUT_DIR"), "/diagnostic_texts.rs"));

static TYPESCRIPT: Catalog = Catalog::new(&CATALOG, &TYPESCRIPT_TEXTS);
static EFFECT: Catalog = Catalog::new(&EFFECT_CATALOG, &EFFECT_TEXTS);

impl TextPack {
    const fn new(packed: PackedMessages) -> Self {
        Self {
            packed,
            texts: OnceLock::new(),
        }
    }

    fn text(&self, index: usize) -> &'static str {
        self.texts.get_or_init(|| {
            let texts = unpack_messages(self.packed);
            texts.split_terminator('\u{1f}').collect()
        })[index]
    }
}

impl Catalog {
    const fn new(messages: &'static [Message], packs: &'static [TextPack]) -> Self {
        Self {
            messages,
            packs,
            keys: OnceLock::new(),
        }
    }

    /// The catalog that a message with `code` is in.
    fn of(code: u32) -> &'static Self {
        if code >= EFFECT_CODE_START {
            &EFFECT
        } else {
            &TYPESCRIPT
        }
    }

    fn index(&self, code: u32) -> Option<usize> {
        self.messages
            .binary_search_by_key(&code, |message| message.code())
            .ok()
    }

    fn text(&self, index: usize) -> &'static str {
        self.packs[index / TEXTS_PER_PACK].text(index % TEXTS_PER_PACK)
    }

    fn key(&'static self, index: usize) -> &'static str {
        let keys = self
            .keys
            .get_or_init(|| self.messages.iter().map(|_| OnceLock::new()).collect());
        keys[index].get_or_init(|| message_key(self.text(index), self.messages[index].code()))
    }
}

/// Looks up a diagnostic message by its stable TypeScript code.
#[must_use]
pub fn message_by_code(code: u32) -> Option<&'static Message> {
    let catalog = Catalog::of(code);
    catalog.index(code).map(|index| &catalog.messages[index])
}

/// The first Effect diagnostic code. Effect messages (377000 to 377999) are
/// in `EFFECT_CATALOG`, not in the generated TypeScript catalog.
pub const EFFECT_CODE_START: u32 = 377_000;

// Go: diagnostics/diagnostics.go keyToMessage
/// Looks up a diagnostic message by its generated localization key.
// PORT: Go builds a map of every key (`messagesByKey`) on the first lookup;
// a later entry replaces an earlier one. Every key ends with `_<code>` and
// the keys are unique (tests `catalog_keys_are_unique` and
// `lookup_by_key_finds_every_message`), so the message of that code, if its
// key is `key`, is the one the map gives. A lookup makes only that key.
#[must_use]
pub fn message_by_key(key: &str) -> Option<&'static Message> {
    let (_, code) = key.rsplit_once('_')?;
    message_by_code(code.parse().ok()?).filter(|message| message.key() == key)
}

/// `category` as the two bits that a `Message` keeps. Every message has one
/// of the four named categories.
const fn category_bits(category: Category) -> u32 {
    match category {
        Category::Warning => 0,
        Category::Error => 1,
        Category::Suggestion => 2,
        Category::Message => 3,
        _ => panic!("a message has a named category"),
    }
}

/// The key of a message with `text` and `code`: Go's
/// `internal/diagnostics/generate.go` `convertPropertyName`. Each `*`,
/// `/` and `:` becomes a word, each other character that is not a letter
/// or digit becomes `_`; runs of `_` become one; leading `_` before a
/// non-digit and one trailing `_` go; the result is cut to 100 bytes and
/// gets `_<code>`.
// PORT: Go runs it in its generator and stores each key. `Message::key`
// runs it for a catalog entry, in one pass into one string. Go tests
// `unicode.IsLetter` and `unicode.IsDigit`; on the ASCII catalog texts
// (test `message_key_makes_every_generated_key` makes every key) that is
// `is_ascii_alphanumeric`, which needs no Unicode tables in the binary. A
// byte of a non-ASCII character becomes `_`, and the run joins into one.
fn message_key(text: &str, code: u32) -> String {
    use std::fmt::Write as _;
    let mut key = String::with_capacity(text.len() + 16);
    for &byte in text.as_bytes() {
        let word = match byte {
            b'*' => "_Asterisk",
            b'/' => "_Slash",
            b':' => "_Colon",
            byte if byte.is_ascii_alphanumeric() => {
                key.push(char::from(byte));
                continue;
            }
            _ => "_",
        };
        // `_+` -> `_`: each word starts with the `_` that joins a `_` before it.
        key.push_str(if key.ends_with('_') { &word[1..] } else { word });
    }
    // `^_+(\D)` -> `$1` (after the join there is at most one `_`)
    if key.starts_with('_') && key[1..].starts_with(|c: char| !c.is_ascii_digit()) {
        key.remove(0);
    }
    // `_$` -> ``
    if key.ends_with('_') {
        key.pop();
    }
    // The key is ASCII, so 100 bytes end on a char boundary.
    key.truncate(100);
    write!(key, "_{code}").expect("write to a String");
    key
}

/// The generated catalogs as rustc reads them, for the tests: `Message` drops
/// all of it.
#[cfg(test)]
#[path = "."]
mod generated {
    use super::Category;

    pub struct Message {
        pub code: u32,
        pub category: Category,
        pub key: &'static str,
        pub text: &'static str,
        pub flags: [bool; 3],
    }

    impl Message {
        const fn catalog(
            code: u32,
            category: Category,
            key: &'static str,
            text: &'static str,
            reports_unnecessary: bool,
            elided_in_compatibility_pyramid: bool,
            reports_deprecated: bool,
        ) -> Self {
            let flags = [
                reports_unnecessary,
                elided_in_compatibility_pyramid,
                reports_deprecated,
            ];
            Self {
                code,
                category,
                key,
                text,
                flags,
            }
        }
    }

    mod catalog;
    mod effect_catalog;
    pub use catalog::CATALOG;
    pub use effect_catalog::EFFECT_CATALOG;
}

#[cfg(test)]
mod tests {
    use super::{
        CATALOG, Category, Diagnostic, EFFECT_CATALOG, Message, generated, message_by_code,
        message_by_key,
    };

    /// Each message with its form in the generated source.
    fn entries() -> impl Iterator<Item = (&'static Message, &'static generated::Message)> {
        assert_eq!(CATALOG.len(), generated::CATALOG.len());
        assert_eq!(EFFECT_CATALOG.len(), generated::EFFECT_CATALOG.len());
        let source = generated::CATALOG.iter().chain(&generated::EFFECT_CATALOG);
        CATALOG.iter().chain(&EFFECT_CATALOG).zip(source)
    }

    /// build.rs reads the catalog sources (`catalog_source.rs`); it must find
    /// what rustc reads there.
    #[test]
    fn build_script_reads_every_message() {
        for (message, source) in entries() {
            assert_eq!(message.code(), source.code);
            assert_eq!(message.category(), source.category, "{}", source.code);
            assert_eq!(message.text(), source.text, "{}", source.code);
            let flags = [
                message.reports_unnecessary(),
                message.elided_in_compatibility_pyramid(),
                message.reports_deprecated(),
            ];
            assert_eq!(flags, source.flags, "{}", source.code);
        }
    }

    /// An entry makes its key from its text (`message_key`); it must be the
    /// key that Go's generator made.
    #[test]
    fn message_key_makes_every_generated_key() {
        for (message, source) in entries() {
            assert_eq!(message.key(), source.key, "{}", message.code());
        }
    }

    #[test]
    fn generated_catalog_is_complete_and_sorted() {
        assert_eq!(CATALOG.len(), 2_229);
        assert!(
            CATALOG
                .windows(2)
                .all(|pair| pair[0].code() < pair[1].code())
        );
    }

    #[test]
    fn representative_catalog_entries_match_typescript() {
        let unterminated = message_by_code(1002).unwrap();
        assert_eq!(unterminated.category(), Category::Error);
        assert_eq!(unterminated.text(), "Unterminated string literal.");
        assert_eq!(unterminated.key(), "Unterminated_string_literal_1002");

        let unused = message_by_code(6133).unwrap();
        assert_eq!(
            unused.text(),
            "'{0}' is declared but its value is never read."
        );
        assert!(unused.reports_unnecessary());

        let deprecated = message_by_code(6385).unwrap();
        assert_eq!(deprecated.category(), Category::Suggestion);
        assert!(deprecated.reports_deprecated());

        // Go #63987 moved the native-only messages from 100000 to TS codes.
        let native = message_by_code(6933).unwrap();
        assert_eq!(native.category(), Category::Message);
        assert_eq!(native.text(), "Do not print diagnostics.");
        assert!(message_by_code(100_000).is_none());
    }

    #[test]
    fn newly_exposed_checker_and_option_diagnostics_match_typescript() {
        let cases: &[(u32, &[&str], &str)] = &[
            (2349, &[], "This expression is not callable."),
            (
                5052,
                &["checkJs", "allowJs"],
                "Option 'checkJs' cannot be specified without specifying option 'allowJs'.",
            ),
            (
                6504,
                &["src/caf\u{00e9}.js"],
                "File 'src/caf\u{00e9}.js' is a JavaScript file. Did you mean to enable the 'allowJs' option?",
            ),
            (
                2874,
                &["React"],
                "This JSX tag requires 'React' to be in scope, but it could not be found.",
            ),
            (
                2875,
                &["react/jsx-runtime"],
                "This JSX tag requires the module path 'react/jsx-runtime' to exist, but none could be found. Make sure you have types for the appropriate package installed.",
            ),
        ];

        for &(code, arguments, expected) in cases {
            let message = message_by_code(code).expect("diagnostic exists in the pinned catalog");
            assert_eq!(message.category(), Category::Error);
            let diagnostic = Diagnostic::with_arguments(message, arguments.iter().copied());
            assert_eq!(diagnostic.render().unwrap(), expected, "TS{code}");
        }
    }

    #[test]
    fn ambient_declaration_diagnostics_match_pinned_typescript_records() {
        let cases: &[(u32, &str, &[&str], &str)] = &[
            (
                1039,
                "Initializers_are_not_allowed_in_ambient_contexts_1039",
                &[],
                "Initializers are not allowed in ambient contexts.",
            ),
            (
                1046,
                "Top_level_declarations_in_d_ts_files_must_start_with_either_a_declare_or_export_modifier_1046",
                &[],
                "Top-level declarations in .d.ts files must start with either a 'declare' or 'export' modifier.",
            ),
            (
                7010,
                "_0_which_lacks_return_type_annotation_implicitly_has_an_1_return_type_7010",
                &["foo", "any"],
                "'foo', which lacks return-type annotation, implicitly has an 'any' return type.",
            ),
        ];

        for &(code, key, arguments, expected) in cases {
            let message = message_by_code(code).expect("ambient diagnostic is in the catalog");
            assert_eq!(message.key(), key, "TS{code}");
            assert_eq!(message.category(), Category::Error, "TS{code}");
            assert_eq!(
                Diagnostic::with_arguments(message, arguments.iter().copied())
                    .render()
                    .unwrap(),
                expected,
                "TS{code}"
            );
        }
    }

    #[test]
    fn directive_and_related_diagnostics_keep_upstream_categories_and_flags() {
        let unused_directive = message_by_code(2578).unwrap();
        assert_eq!(unused_directive.category(), Category::Error);
        assert_eq!(
            unused_directive.text(),
            "Unused '@ts-expect-error' directive."
        );
        assert!(!unused_directive.reports_unnecessary());
        assert!(!unused_directive.reports_deprecated());

        let missing_argument = message_by_code(6210).unwrap();
        assert_eq!(missing_argument.category(), Category::Message);
        assert_eq!(
            Diagnostic::with_arguments(missing_argument, ["right"])
                .render()
                .unwrap(),
            "An argument for 'right' was not provided."
        );

        let property_origin = message_by_code(6500).unwrap();
        assert_eq!(property_origin.category(), Category::Message);
        assert_eq!(
            Diagnostic::with_arguments(property_origin, ["value", "Target"])
                .render()
                .unwrap(),
            "The expected type comes from property 'value' which is declared here on type 'Target'"
        );

        let elided = message_by_code(2202).unwrap();
        assert!(elided.elided_in_compatibility_pyramid());
        assert!(!missing_argument.elided_in_compatibility_pyramid());
    }

    #[test]
    fn diagnostics_render_numbered_arguments() {
        let message = message_by_code(1007).unwrap();
        let diagnostic = Diagnostic::with_arguments(message, ["{", "}"]);
        assert_eq!(
            diagnostic.render().unwrap(),
            "The parser expected to find a '}' to match the '{' token here."
        );
        assert_eq!(diagnostic.code(), 1007);
    }

    #[test]
    fn diagnostics_render_placeholders_inside_literal_braces() {
        let diagnostic =
            Diagnostic::with_arguments(message_by_code(2613).unwrap(), ["./module", "namedExport"]);
        assert_eq!(
            diagnostic.render().unwrap(),
            "Module './module' has no default export. Did you mean to use 'import { namedExport } from ./module' instead?"
        );
    }

    #[test]
    fn diagnostics_report_missing_numbered_arguments() {
        let diagnostic = Diagnostic::with_arguments(message_by_code(1007).unwrap(), ["{"]);
        let error = diagnostic.render().unwrap_err();
        assert_eq!(error.code, 1007);
        assert_eq!(error.argument_index, 1);
    }

    #[test]
    fn diagnostics_render_indented_message_details() {
        let message = message_by_code(2322).unwrap();
        let diagnostic = Diagnostic::with_arguments(message, ["source", "target"])
            .with_details(["  Types of parameters are incompatible."]);
        assert_eq!(
            diagnostic.render().unwrap(),
            concat!(
                "Type 'source' is not assignable to type 'target'.\n",
                "  Types of parameters are incompatible.",
            )
        );
    }

    #[test]
    fn lookup_by_key_uses_generated_key() {
        assert_eq!(
            message_by_key("Identifier_expected_1003").unwrap().code(),
            1003
        );
        assert!(message_by_code(u32::MAX).is_none());
    }

    /// `message_by_key` keeps the first message of a key; with unique keys
    /// that is the message Go's `messagesByKey` gives.
    #[test]
    fn catalog_keys_are_unique() {
        let mut seen = rustc_hash::FxHashSet::default();
        for message in CATALOG.iter().chain(&EFFECT_CATALOG) {
            assert!(
                seen.insert(message.key()),
                "duplicate key {}",
                message.key()
            );
        }
    }

    #[test]
    fn lookup_by_key_finds_every_message() {
        for message in CATALOG.iter().chain(&EFFECT_CATALOG) {
            assert!(std::ptr::eq(
                message_by_key(message.key()).unwrap(),
                message
            ));
        }
        assert!(message_by_key("").is_none());
        assert!(message_by_key("Not_a_message_0").is_none());
    }
}
