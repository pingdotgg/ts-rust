//! Port of Effect-TS/tsgo `internal/typeparser/api_stability.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): the stability levels, the declared
//! `@stability` tags, the result of a session and the display names.
//! `api_stability_p2.rs` has the session with the surfaces of symbols, types
//! and signatures, `api_stability_p3.rs` the surfaces of declarations and of
//! type syntax, and `api_stability_safety.rs` the safety scan.
//!
//! PORT: Go has a struct for each kind of key and result, and a map for each
//! of them. Here a [`StabilityTable`] maps every [`StabilityKey`] (what is
//! asked) to one number, a tag is a number in `ApiStabilityLinks::tags`, and a
//! surface is a range of these numbers. All of it is plain data.
//!
//! PORT: Go map iteration order is random. The port visits surfaces and tags
//! in the order in which they were found.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::atom::Atom;
use goport_cell::list::Word;

/// Go `ApiStabilityLevel`. A higher level is less stable, so a public surface
/// may only expose dependencies whose level is at most the level declared for
/// the export that owns the surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApiStabilityLevel {
    #[default]
    Stable,
    Unstable,
    Experimental,
}

/// Go `ApiStabilityDependency`: something with a declared `@stability` tag.
/// One of `symbol`, `signature` (the raw one) and `declaration` says what has
/// the tag; `declaration` is always the node with the JSDoc comment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApiStabilityDependency {
    pub symbol: SymbolId,
    pub signature: SignatureId,
    pub declaration: Node,
    pub level: ApiStabilityLevel,
}

/// Go `ApiStabilityUsed`: what a public surface exposes. `incomplete` says
/// that a part of the surface could not be looked at, so it is not known to be
/// stable.
#[derive(Clone, Debug, Default)]
pub struct ApiStabilityUsed {
    pub minimum: ApiStabilityLevel,
    pub dependencies: Vec<ApiStabilityDependency>,
    pub incomplete: bool,
}

/// What an entry of a [`StabilityTable`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topic {
    // The declared tag of a symbol, a raw signature or a declaration.
    TagOfSymbol,
    TagOfSignature,
    TagOfDeclaration,
    // A surface. A type that is only mentioned has a smaller surface than a
    // type that the export shows itself (Go `apiStabilityInspection`).
    Symbol,
    Type,
    ExpandedType,
    Members,
    ExpandedMembers,
    Signature,
    // What is looked at now, against cycles.
    Alias,
    Conditional,
    Declaration,
    Visit,
    Argument,
    ArgumentNode,
    Application,
    Structure,
    // One step of a substitution frame.
    ByOwner,
    ByMapper,
    ByArgument,
    BySignature,
    // The checker can answer this without unbounded work.
    SafeSymbolType,
    SafeSignatures,
    SafeAnnotation,
    SafeDeclaredType,
    SafeReturnType,
    SafeBaseTypes,
    SafeMembers,
    // The checker was asked for this, which can resolve more types.
    ReadDeclaredType,
    ReadSignatures,
    ReadMembers,
    ReadAnnotation,
    // Facts of a session.
    SymbolOfName,
    OptionalTagged,
    Arguments,
    HasBoundTypes,
    BoundType,
    // The name of a source file as a module of its package.
    ModuleName,
}

/// A symbol, type, signature or node, and the substitution frame (or the
/// signature) in which it is looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StabilityKey {
    pub topic: Topic,
    pub id: u32,
    pub within: u32,
}

pub type StabilityTable = FxHashMap<StabilityKey, u32>;

impl StabilityKey {
    pub fn new(topic: Topic, id: impl Word, within: impl Word) -> Self {
        StabilityKey {
            topic,
            id: id.to_bits(),
            within: within.to_bits(),
        }
    }
}

/// What the checker keeps: the declared tags, and the surface of each type and
/// signature that a session finished without a substitution. A later export or
/// file uses it. The tags have the numbers from 1; 0 is no tag.
#[derive(Default)]
pub struct ApiStabilityLinks {
    pub table: StabilityTable,
    pub tags: Vec<ApiStabilityDependency>,
}

/// Go `node.Flags&ast.NodeFlagsPossiblyContainsStabilityTag != 0`.
///
/// PORT: Effect patch 031 (`_patches/typescript/031-stability-tag-fast-path`)
/// adds a scanner token flag (`@stability` in a JSDoc comment of the leading
/// trivia) that the parser copies to a node flag in `withJSDoc`. The port does
/// not change the parser: the API encoder writes raw node flags, so a new flag
/// would change plain API output, and a parser change makes the lib blobs
/// stale. This gives the same answer from the text: Go sets the flag on a node
/// with `HasJSDoc` whose first token's leading trivia (from `node.Pos()`) has a
/// JSDoc comment (`/**`, not `/**/`) that passes `scanJSDocCommentForTags` for
/// `stability` (an `@` followed by `hasJSDocTag(rest, "stability")`). The
/// trivia comments are the trailing and the leading comment ranges at
/// `node.Pos()`. The flag is only read together with the JSDoc tag parse of
/// the same node, so a scan hit without a parsed tag gives no tag in both.
fn possibly_contains_stability_tag(node: Node) -> bool {
    use crate::frontend::scanner;
    let file = get_source_file_of_node(node);
    if file.is_nil() {
        return false;
    }
    let text = source_file_text(file);
    let text: &str = &text;
    let f = NodeFactory::default();
    let mut ranges = scanner::get_trailing_comment_ranges(&f, text, node.pos());
    ranges.extend(scanner::get_leading_comment_ranges(&f, text, node.pos()));
    ranges.iter().any(|range| {
        let comment = &text[range.pos() as usize..range.end() as usize];
        comment.starts_with("/**")
            && comment != "/**/"
            && comment.match_indices('@').any(|(at, _)| {
                scanner::scanner_p1::has_js_doc_tag(&comment[at + 1..], &["stability"])
            })
    })
}

/// Calls `test` with each JSDoc tag `name` of a declaration, and of the
/// statement of a variable, until one passes.
fn any_js_doc_tag(declaration: Node, name: &str, test: &mut dyn FnMut(Node) -> bool) -> bool {
    let list = declaration.parent();
    let is_variable = list.kind() == SyntaxKind::VariableDeclarationList
        && list.parent().kind() == SyntaxKind::VariableStatement;
    let statement = if is_variable { list.parent() } else { Node::NIL };
    [declaration, statement].into_iter().any(|node| {
        node.flags().intersects(NodeFlags::HAS_JS_DOC)
            && (name != "stability" || possibly_contains_stability_tag(node))
            && node.js_doc(Node::NIL).iter().any(|doc| {
                doc.tags().nodes().iter().any(|tag| {
                    tag.kind() == SyntaxKind::JsDocUnknownTag
                        && tag.tag_name().text() == name
                        && test(tag)
                })
            })
    })
}

// Go: typeparser/api_stability.go stabilityOfDeclarationTag
/// The level of the first valid `@stability` tag of a declaration. An explicit
/// `stable` is a tag too: its declaration is where a surface ends.
pub fn stability_of_declaration_tag(declaration: Node) -> Option<ApiStabilityLevel> {
    let mut level = None;
    any_js_doc_tag(declaration, "stability", &mut |tag| {
        let comment = tag.comment().nodes().at(0);
        if comment.kind() == SyntaxKind::JsDocText {
            level = match comment.text().trim() {
                "stable" => Some(ApiStabilityLevel::Stable),
                "unstable" => Some(ApiStabilityLevel::Unstable),
                "experimental" => Some(ApiStabilityLevel::Experimental),
                _ => None,
            };
        }
        level.is_some()
    });
    level
}

// Go: typeparser/api_stability.go InternalTagOfDeclaration
/// Has the declaration an `@internal` tag?
pub fn internal_tag_of_declaration(declaration: Node) -> bool {
    any_js_doc_tag(declaration, "internal", &mut |_| true)
}

impl TypeParser<'_> {
    /// The tag with the number `tag`; the default for 0.
    pub(super) fn tag(&mut self, tag: u32) -> ApiStabilityDependency {
        let tags = &self.links().api_stability.tags;
        tags.get(tag.wrapping_sub(1) as usize)
            .copied()
            .unwrap_or_default()
    }

    /// The number of the declared tag of `key`.
    // Go: typeparser/api_stability.go TypeParser.DeclaredApiStabilityOfSymbol, DeclaredApiStabilityOfSignature, DeclaredApiStabilityOfDeclaration
    pub(super) fn declared_tag(&mut self, key: StabilityKey) -> u32 {
        if key.id == 0 {
            return 0;
        }
        if let Some(&tag) = self.links().api_stability.table.get(&key) {
            return tag;
        }
        let mut found = ApiStabilityDependency::default();
        match key.topic {
            Topic::TagOfSymbol => {
                found = tag_of_symbol_chain(self.checker, SymbolId::from_bits(key.id));
                found.symbol = SymbolId::from_bits(key.id);
            }
            Topic::TagOfSignature => {
                let signature = SignatureId::from_bits(key.id);
                let declaration =
                    StabilityKey::new(Topic::TagOfDeclaration, signature.declaration(), 0);
                let tag = self.declared_tag(declaration);
                found = self.tag(tag);
                found.signature = signature;
            }
            _ => {
                let declaration = Node::from_bits(key.id);
                if let Some(level) = stability_of_declaration_tag(declaration) {
                    found.level = level;
                    found.declaration = declaration;
                }
            }
        }
        let links = &mut self.links().api_stability;
        let mut tag = 0;
        if found.declaration.is_some() {
            links.tags.push(found);
            tag = links.tags.len() as u32;
        }
        links.table.insert(key, tag);
        tag
    }

    pub fn declared_api_stability_of_symbol(&mut self, symbol: SymbolId) -> ApiStabilityDependency {
        let tag = self.declared_tag(StabilityKey::new(Topic::TagOfSymbol, symbol, 0));
        self.tag(tag)
    }

    pub fn declared_api_stability_of_signature(
        &mut self,
        signature: SignatureId,
    ) -> ApiStabilityDependency {
        let raw = raw_signature(signature);
        let tag = self.declared_tag(StabilityKey::new(Topic::TagOfSignature, raw, 0));
        self.tag(tag)
    }
}

// Go: typeparser/api_stability.go declaredStabilityOfSymbolChain
/// The first tag of the declarations of a symbol, or of the symbols that it is
/// an alias of.
fn tag_of_symbol_chain(c: &mut Checker, mut symbol: SymbolId) -> ApiStabilityDependency {
    let mut seen = Vec::new();
    while symbol.is_some() && !seen.contains(&symbol) {
        seen.push(symbol);
        for declaration in symbol.declarations() {
            if let Some(level) = stability_of_declaration_tag(declaration) {
                return ApiStabilityDependency {
                    level,
                    declaration,
                    ..Default::default()
                };
            }
        }
        symbol = api_stability_immediate_aliased_symbol(c, symbol);
    }
    ApiStabilityDependency::default()
}

// Go: typeparser/api_stability.go apiStabilityImmediateAliasedSymbol
/// The symbol that an alias names. Nil for another symbol and for an alias
/// that the checker could not resolve.
pub fn api_stability_immediate_aliased_symbol(c: &mut Checker, symbol: SymbolId) -> SymbolId {
    let is_alias = symbol.flags().intersects(SymbolFlags::ALIAS)
        && symbol
            .declarations()
            .iter()
            .any(|&declaration| is_alias_symbol_declaration(declaration));
    if !is_alias || checker_integration::is_alias_resolution_failed(c, symbol) {
        return SymbolId::NIL;
    }
    c.get_immediate_aliased_symbol_exported(symbol)
}

// Go: typeparser/api_stability.go sortApiStabilityDependencies
/// Sorts by name; the least stable first when names are the same.
pub(super) fn sort_api_stability_dependencies(
    c: &Checker,
    dependencies: &mut [ApiStabilityDependency],
) {
    let mut named: Vec<(&str, ApiStabilityDependency)> = dependencies
        .iter()
        .map(|&dependency| (dependency_name(c, &dependency, true), dependency))
        .collect();
    crate::gostd::slices::stable_sort_by(&mut named, |(left_name, left), (right_name, right)| {
        crate::scanner_util::compare_go_strings(left_name, right_name)
            .then(right.level.cmp(&left.level))
            .then(left.symbol.is_nil().cmp(&right.symbol.is_nil()))
    });
    for (dependency, (_, sorted)) in dependencies.iter_mut().zip(named) {
        *dependency = sorted;
    }
}

// Go: typeparser/api_stability.go ApiStabilityDependencyName
pub fn api_stability_dependency_name(
    c: &Checker,
    dependency: &ApiStabilityDependency,
) -> &'static str {
    dependency_name(c, dependency, false)
}

// Go: typeparser/api_stability.go ApiStabilityDependencyName, apiStabilityDependencySortName
fn dependency_name(c: &Checker, dependency: &ApiStabilityDependency, to_sort: bool) -> &'static str {
    let name = dependency.symbol.name().as_str();
    let is_plain = !name.starts_with(INTERNAL_SYMBOL_NAME_PREFIX) && !name.starts_with("__@");
    if !name.is_empty() && is_plain {
        return name;
    }
    if let Some(name) = declaration_name(dependency.declaration) {
        return name;
    }
    if dependency.symbol.is_some() && c.is_known_symbol(dependency.symbol) {
        // The name of a late bound member is the prefix and `@name@id`.
        let name = name
            .strip_prefix(INTERNAL_SYMBOL_NAME_PREFIX)
            .and_then(|name| name.strip_prefix('@'))
            .unwrap_or(name);
        let name = &name[..name.rfind('@').unwrap_or(name.len())];
        if !name.is_empty() {
            return Atom::new(&["[", name, "]"].concat()).as_str();
        }
    }
    if !name.is_empty() {
        return name;
    }
    let declaration = dependency.declaration;
    let is_constructor = dependency
        .signature
        .flags()
        .intersects(SignatureFlags::CONSTRUCT);
    let is_signature = dependency.signature.is_some();
    match declaration.kind() {
        _ if to_sort && is_signature => "signature",
        _ if to_sort => "<anonymous>",
        SyntaxKind::CallSignature => "call signature",
        SyntaxKind::ConstructSignature => "constructor",
        SyntaxKind::IndexSignature => "index signature",
        _ if get_name_of_declaration(declaration).kind() == SyntaxKind::ComputedPropertyName => {
            "[computed]"
        }
        _ if is_constructor => "constructor",
        _ if is_signature => "call signature",
        _ => "<anonymous>",
    }
}

// Go: typeparser/api_stability.go apiStabilityDeclarationDisplayName
fn declaration_name(declaration: Node) -> Option<&'static str> {
    let name = get_name_of_declaration(declaration);
    if name.kind() != SyntaxKind::ComputedPropertyName {
        return simple_name_text(name);
    }
    let expression = name.expression();
    let well_known = well_known_symbol(expression);
    if well_known.is_some() {
        return well_known;
    }
    if matches!(
        expression.kind(),
        SyntaxKind::StringLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::BigIntLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral
    ) {
        return Some(expression.text());
    }
    let name = declaration.symbol().name().as_str();
    (!name.is_empty() && !name.starts_with(INTERNAL_SYMBOL_NAME_PREFIX)).then_some(name)
}

// Go: typeparser/api_stability.go apiStabilitySimpleNameText
pub(super) fn simple_name_text(name: Node) -> Option<&'static str> {
    matches!(
        name.kind(),
        SyntaxKind::Identifier
            | SyntaxKind::StringLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::BigIntLiteral
            | SyntaxKind::PrivateIdentifier
    )
    .then(|| name.text())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};

    fn stability_tag_of_declaration(declaration: Node) -> &'static str {
        match stability_of_declaration_tag(declaration) {
            Some(ApiStabilityLevel::Stable) => "stable",
            Some(ApiStabilityLevel::Unstable) => "unstable",
            Some(ApiStabilityLevel::Experimental) => "experimental",
            None => "",
        }
    }

    fn parse_root(file_name: &str, source: &'static str, kind: ScriptKind) -> Node {
        let opts = SourceFileParseOptions {
            file_name: file_name.to_string(),
            ..Default::default()
        };
        parse_source_file(&opts, source, kind).root
    }

    fn first_declaration(source: &'static str) -> Node {
        let root = parse_root("/test.ts", source, ScriptKind::TS);
        let statement = root.statements().at(0);
        statement.declaration_list().declarations().nodes().at(0)
    }

    /// Go: rules/stability_api_usage_test.go TestStabilityOfDeclaration.
    #[test]
    fn stability_of_declaration() {
        let tests: &[(&str, &'static str, &str)] = &[
            (
                "unstable variable",
                "/** @stability unstable */\nexport const api = 1",
                "unstable",
            ),
            (
                "experimental variable",
                "/** @stability experimental */\nexport const api = 1",
                "experimental",
            ),
            (
                "stable variable",
                "/** @stability stable */\nexport const api = 1",
                "stable",
            ),
            ("other tag", "/** @deprecated */\nexport const api = 1", ""),
            ("plain variable", "export const api = 1", ""),
        ];
        for (name, source, want) in tests {
            let declaration = first_declaration(source);
            assert_eq!(
                stability_tag_of_declaration(declaration),
                *want,
                "StabilityTagOfDeclaration ({name})"
            );
        }
    }

    /// Edge cases of the patch 031 text scan (`possibly_contains_stability_tag`)
    /// together with the JSDoc tag parse.
    #[test]
    fn stability_of_declaration_scan_edges() {
        let tests: &[(&str, &'static str, &str)] = &[
            (
                "no space after the comment start",
                "/**@stability unstable*/\nexport const api = 1",
                "unstable",
            ),
            (
                "tab after the tag",
                "/** @stability\tunstable */\nexport const api = 1",
                "unstable",
            ),
            (
                "colon after the tag",
                "/** @stability:unstable */\nexport const api = 1",
                "",
            ),
            (
                "not a JSDoc comment",
                "/* @stability unstable */\nexport const api = 1",
                "",
            ),
            (
                "tag on the declaration",
                "export const /** @stability experimental */ api = 1",
                "experimental",
            ),
            (
                "two comments in the trivia",
                "/** @stability unstable */\n/** other */\nexport const api = 1",
                "unstable",
            ),
            (
                "two comments, tag in the last",
                "/** other */\n/** @stability unstable */\nexport const api = 1",
                "unstable",
            ),
            // The JSDoc parser takes these as whitespace and parses the tag,
            // but the scan's `hasJSDocTag` does not, so the tag is not read
            // (effect-tsgo 0.51.1 gives no usage warning).
            (
                "no-break space after the tag",
                "/** @stability\u{a0}unstable */\nexport const api = 1",
                "",
            ),
            (
                "vertical tab after the tag",
                "/** @stability\u{b}unstable */\nexport const api = 1",
                "",
            ),
            (
                "form feed after the tag",
                "/** @stability\u{c}unstable */\nexport const api = 1",
                "",
            ),
            (
                "line separator after the tag",
                "/** @stability\u{2028}unstable */\nexport const api = 1",
                "",
            ),
            (
                "line feed after the tag",
                "/** @stability\n * unstable */\nexport const api = 1",
                "unstable",
            ),
            (
                "CRLF after the tag",
                "/** @stability\r\n * unstable */\nexport const api = 1",
                "unstable",
            ),
        ];
        for (name, source, want) in tests {
            let declaration = first_declaration(source);
            assert_eq!(
                stability_tag_of_declaration(declaration),
                *want,
                "StabilityTagOfDeclaration ({name})"
            );
        }
    }

    /// A JSDoc comment on the same line as the `{` of a type literal is a
    /// trailing comment of `{`: the scanner sees it, but it is not the JSDoc
    /// of the property signature.
    #[test]
    fn stability_of_same_line_property_signature() {
        let root = parse_root(
            "/test.ts",
            "export interface I { /** @stability unstable */ a: string\n /** @stability experimental */\n b: string }",
            ScriptKind::TS,
        );
        let members = root.statements().at(0).members();
        assert_eq!(stability_tag_of_declaration(members.at(0)), "");
        assert_eq!(stability_tag_of_declaration(members.at(1)), "experimental");
    }

    /// A JS `@typedef` or `@callback` is reparsed into a type alias that
    /// shares the comment's JSDoc, but the scan starts at the alias, inside
    /// the comment, so its `@stability` tag is not read. `ident` reads every
    /// JSDoc comment before it in order, so the first tag (`unstable`) wins.
    /// The answers are effect-tsgo 0.51.1's usage warnings for this file.
    #[test]
    fn stability_of_js_typedef() {
        let root = parse_root(
            "/index.js",
            "/**\n * @typedef {{ a: number }} Foo\n * @stability unstable\n */\n\
             /**\n * @stability unstable\n * @callback Cb\n * @param {number} x\n * @returns {void}\n */\n\
             /**\n * @stability experimental\n * @template T\n * @param {T} x\n * @returns {T}\n */\n\
             export function ident(x) { return x }\n\
             /** @stability unstable */\nexport class K {\n  /** @stability experimental */\n  m() {}\n}\n",
            ScriptKind::JS,
        );
        let mut got = Vec::new();
        for statement in root.statements() {
            got.push((
                statement.name().text().to_string(),
                stability_tag_of_declaration(statement),
            ));
            if statement.kind() == SyntaxKind::ClassDeclaration {
                let member = statement.members().at(0);
                got.push((
                    member.name().text().to_string(),
                    stability_tag_of_declaration(member),
                ));
            }
        }
        let want = [
            ("Foo", ""),
            ("Cb", ""),
            ("ident", "unstable"),
            ("K", "unstable"),
            ("m", "experimental"),
        ];
        let want: Vec<(String, &str)> = want
            .into_iter()
            .map(|(name, tag)| (name.to_string(), tag))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn internal_tag() {
        assert!(internal_tag_of_declaration(first_declaration(
            "/** @internal */\nexport const api = 1"
        )));
        assert!(!internal_tag_of_declaration(first_declaration(
            "/** internal */\nexport const api = 1"
        )));
    }
}
