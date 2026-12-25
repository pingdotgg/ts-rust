// Go: internal/rules/deterministic_keys.go

use super::prelude::*;
use crate::effect::keybuilder;
use crate::modulespecifiers::host::ProgramHost;
use crate::modulespecifiers::types::ModuleSpecifierGenerationHost;

/// DeterministicKeys checks the keys of services, tags and errors against the
/// key patterns of the plugin options.
pub static DETERMINISTIC_KEYS: Rule = Rule {
    name: "deterministicKeys",
    default_severity: Severity::Off,
    codes: &[377049],
    only: None,
    check: Check::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let m = deterministic_key(ctx.tp, ctx.options, ctx.source_file, class);
        if let Some((literal, expected)) = m {
            ctx.report_node(literal, diag::This_key_does_not_match_the_deterministic_key_for_this_declaration_The_expected_key_is_0_effect_deterministicKeys, &[&expected]);
        }
    }),
};

/// The key of the class, and the key that it must have, when they differ.
pub fn deterministic_key(
    tp: &mut TypeParser<'_>,
    options: &ResolvedEffectPluginOptions<'_>,
    sf: Node,
    class: Node,
) -> Option<(Node, String)> {
    if class.name().is_nil() {
        return None;
    }
    let (literal, target) = key_of_class(tp, class, options.extended_key_detection())?;
    if literal.is_nil() {
        return None;
    }
    let name = get_text_of_node(class.name());
    let expected = key_for(tp, options, sf, &name, target);
    (!expected.is_empty() && expected != literal.text()).then_some((literal, expected))
}

/// The key that a class of the file must have. "" when no pattern is for `target`.
// Go: keybuilder/keybuilder.go CreateStringForSourceFile
pub fn key_for(
    tp: &mut TypeParser<'_>,
    options: &ResolvedEffectPluginOptions<'_>,
    sf: Node,
    class: &str,
    target: &str,
) -> String {
    let directory = root_directory(tp.program, sf);
    if directory.is_empty() {
        return String::new();
    }
    let (file, package) = (source_file_file_name(sf), tp.package_name_of(sf));
    let patterns = options.key_patterns();
    keybuilder::create_string(file, package, &directory, class, target, &patterns)
}

/// The directory that the keys of a file start from.
// Go: keybuilder/keybuilder.go keyRootDirectory
fn root_directory(program: &GoProgram, sf: Node) -> Arc<str> {
    let package = get_package_json_directory(sf);
    if !package.is_empty() {
        return package;
    }
    // It does not change with a new file, as the common directory can.
    let config = &program.options.config_file_path;
    if config.is_empty() {
        return ProgramHost.common_source_directory().into();
    }
    crate::frontend::tspath::get_directory_path(config).into()
}

/// The key of the class, and the kind of its pattern.
fn key_of_class(
    tp: &mut TypeParser<'_>,
    class: Node,
    extended: bool,
) -> Option<(Node, &'static str)> {
    let services = [&EFFECT_SERVICE, &CONTEXT_TAG, &EFFECT_TAG, &CONTEXT_SERVICE];
    let errors = [&DATA_TAGGED_ERROR, &SCHEMA_TAGGED_ERROR];
    let classes = [
        &SCHEMA_TAGGED_CLASS,
        &DATA_TAGGED_CLASS,
        &SCHEMA_TAGGED_REQUEST,
    ];
    for maker in services {
        if let Some(parent) = tp.class_parent(class, maker) {
            return Some((parent.key, "service"));
        }
    }
    for maker in errors {
        if let Some(parent) = tp.class_parent(class, maker) {
            return Some((parent.key, "error"));
        }
    }
    // The key of these is the tag, not the text that the identifier can have.
    for maker in classes {
        if let Some(parent) = tp.class_parent(class, maker) {
            return Some((parent.tag, "taggedClass"));
        }
    }
    let key = extended.then(|| marked_key(tp.checker, class))?;
    key.map(|key| (key, "custom"))
}

/// A text argument in the heritage of the class whose parameter has the comment
/// `@effect-identifier`.
fn marked_key(c: &mut Checker, class: Node) -> Option<Node> {
    // The nodes in the order of a walk by levels.
    let mut nodes = class.heritage_clauses().nodes().to_vec();
    let mut next = 0;
    while let Some(&node) = nodes.get(next) {
        next += 1;
        if is_call_expression(node) {
            for (i, argument) in node.arguments().iter().enumerate() {
                if !is_string_literal(argument) {
                    continue;
                }
                let signature = c.get_resolved_signature_exported(node);
                if signature.is_nil() {
                    continue;
                }
                let parameter = signature.parameters().get(i).copied();
                if parameter
                    .is_some_and(|parameter| declaration_mentions(parameter, "@effect-identifier"))
                {
                    return Some(argument);
                }
            }
        }
        node.for_each_child(|child| {
            nodes.push(child);
            false
        });
    }
    None
}

/// The text of a declaration of `symbol`, with its comments, has `mark` in it.
/// `mark` has no capital letter.
pub fn declaration_mentions(symbol: SymbolId, mark: &str) -> bool {
    symbol.declarations().iter().any(|&declaration| {
        let sf = get_source_file_of_node(declaration);
        if sf.is_nil() {
            return false;
        }
        let (start, end) = (declaration.pos() as usize, declaration.end() as usize);
        let text = source_file_text(sf);
        let text = text.get(start..end);
        text.is_some_and(|text| crate::gostd::strings::to_lower(text).contains(mark))
    })
}

pub fn get_package_json_directory(sf: Node) -> Arc<str> {
    get_source_file_meta_data(&source_file_info(sf).path()).package_json_directory
}
