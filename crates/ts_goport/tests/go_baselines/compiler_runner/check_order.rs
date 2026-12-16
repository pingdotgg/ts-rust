//! Go: internal/testutil/harnessutil/checkorderfuzz.go and checkorderfuzz_ls.go: the queries that the check
//! orders `typesfirst` and `editorfirst` of the harness option `checkOrder` ask before the check and the emit.
//!
//! PORT: the fuzzer of these files (`fuzzCheckOrder`, on with the variable `TS_CHECK_ORDER_FUZZ`) is not here.
//! It compares a checker with itself for random orders. `scripts/goal/fuzz.py` compares the port with Go.

use std::rc::Rc;

use ts_goport::ast::{
    is_call_like_expression, is_call_or_new_expression, is_declaration_name, is_expression,
    is_expression_node, is_identifier, is_omitted_expression, position_is_synthesized,
};
use ts_goport::frontend::compiler::NewProgram;
use ts_goport::frontend::prelude::*;
use ts_goport::gostd::context::background;
use ts_goport::ls::{Host, LanguageService, autoimport, lsconv, lsutil, new_language_service};
use ts_goport::lsp::lsproto;
use ts_goport::sourcemap;

/// The nodes under `file` that Go `queryNodes` and `fuzzNodes` query, in source order.
fn queried_nodes(file: Node) -> Vec<Node> {
    fn visit(n: Node, nodes: &mut Vec<Node>) {
        if n.is_nil() {
            return;
        }
        if !n.flags().intersects(NodeFlags::REPARSED)
            && (is_expression_node(n)
                || n.kind() == SyntaxKind::Identifier
                || is_declaration_name(n))
        {
            nodes.push(n);
        }
        visit_children(n, nodes);
    }
    fn visit_children(n: Node, nodes: &mut Vec<Node>) {
        n.for_each_child(|child| {
            visit(child, nodes);
            false
        });
    }
    let mut nodes = Vec::new();
    visit_children(file, &mut nodes);
    nodes
}

// Go: harnessutil.go:832 queryNodes, checkorderfuzz.go:292 fuzzBasicQueryKinds, :310 fuzzQueryResult
// The type, the contextual type, the symbol and the resolved signature of every expression and name of `file`,
// the last and innermost first. Each result becomes text, which asks more of the checker.
pub fn query_nodes(c: &mut Checker, file: Node) {
    for n in queried_nodes(file).into_iter().rev() {
        if !is_omitted_expression(n) {
            let t = c.get_type_at_location(n);
            c.type_to_string(t);
            if is_expression(n) {
                let t = c.get_contextual_type_exported(n, ContextFlags::NONE);
                if t.is_some() {
                    c.type_to_string(t);
                }
            }
        }
        let symbol = c.get_symbol_at_location_exported(n);
        if symbol.is_some() {
            c.symbol_to_string(symbol);
        }
        if is_call_like_expression(n) {
            let signature = c.get_resolved_signature(n, None, CheckMode::NORMAL);
            if signature.is_some() {
                c.signature_to_string_ex(signature, Node::NIL, TypeFormatFlags::NONE, None);
            }
        }
    }
}

// Go: harnessutil.go:856 makeEditorRequests
// makeEditorRequests asks for signature help at every argument of each of
// files, its inlay hints, then hover over every name, innermost and last
// first.
pub fn make_editor_requests(program: &Rc<NewProgram>, files: &[Node]) {
    let lang = language_service(program);
    for &file in files.iter().rev() {
        let nodes: Vec<Node> = queried_nodes(file)
            .into_iter()
            .filter(|n| !position_is_synthesized(n.pos()))
            .collect();
        for &n in nodes.iter().rev() {
            let parent = n.parent();
            if parent.is_some() && is_call_or_new_expression(parent) && n != parent.expression() {
                make_request(&lang, file, Request::SignatureHelp(n));
            }
        }
        make_request(&lang, file, Request::InlayHints);
        for &n in nodes.iter().rev() {
            if is_identifier(n) {
                make_request(&lang, file, Request::Hover(n));
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Request {
    Hover(Node),
    SignatureHelp(Node),
    InlayHints,
}

// Go: checkorderfuzz_ls.go:103 fuzzLSResult (the kinds of `makeEditorRequests`)
// PORT: the results are not read, as in `makeEditorRequests`. A Go error is a result there.
fn make_request(lang: &LanguageService, file: Node, request: Request) {
    let file_name = source_file_file_name(file);
    let uri = lsconv::file_name_to_document_uri(file_name);
    if uri.file_name() != file_name {
        // The language service cannot find a file whose name a URI does not
        // preserve.
        return;
    }
    let ctx = background();
    let position = |pos: i32| lang.converters.to_lsp_position(&file, pos).0;
    let start_of = |n: Node| position(get_token_pos_of_node(n, file, false));
    let text_document = lsproto::TextDocumentIdentifier { uri: uri.clone() };
    match request {
        Request::Hover(n) => {
            let _ = lang.provide_hover(
                &ctx,
                &lsproto::HoverParams {
                    text_document,
                    position: start_of(n),
                    ..lsproto::HoverParams::default()
                },
            );
        }
        Request::SignatureHelp(n) => {
            let _ = lang.provide_signature_help(&ctx, &uri, start_of(n), None);
        }
        Request::InlayHints => {
            let _ = lang.provide_inlay_hint(
                &ctx,
                &lsproto::InlayHintParams {
                    text_document,
                    range: lsproto::Range {
                        start: position(0),
                        end: position(source_file_text(file).len() as i32),
                    },
                    ..lsproto::InlayHintParams::default()
                },
            );
        }
    }
}

// Go: checkorderfuzz_ls.go:71 fuzzLanguageService
// PORT: Go keeps the line maps in a map with a mutex. Here the language service has one thread.
fn language_service(program: &Rc<NewProgram>) -> LanguageService {
    let line_maps = RefCell::new(FxHashMap::<String, Option<Rc<lsconv::LSPLineMap>>>::default());
    let files = Rc::clone(program);
    let converters =
        lsconv::new_converters(lsproto::PositionEncodingKind::UTF16, move |file_name| {
            line_maps
                .borrow_mut()
                .entry(file_name.to_string())
                .or_insert_with(|| {
                    let file = files.get_source_file(file_name)?;
                    Some(lsconv::compute_lsp_line_starts(&source_file_text(
                        file.root,
                    )))
                })
                .clone()
        });
    let host = Rc::new(ProgramHost {
        program: Rc::clone(program),
        converters,
    });
    new_language_service(
        autoimport::ProjectID("fuzz".to_string()),
        Rc::clone(program),
        host,
        "",
    )
}

// Go: checkorderfuzz_ls.go:216 fuzzLSHost
/// The language service host of a program alone.
struct ProgramHost {
    program: Rc<NewProgram>,
    converters: Rc<lsconv::Converters>,
}

impl Host for ProgramHost {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.program.host().fs().use_case_sensitive_file_names()
    }

    fn read_file(&self, path: &str) -> (FileText, bool) {
        let (text, ok) = self.program.host().fs().read_file(path);
        (FileText::Shared(text.into()), ok)
    }

    fn converters(&self) -> Rc<lsconv::Converters> {
        Rc::clone(&self.converters)
    }

    // Go: checkorderfuzz_ls.go:233 GetPreferences
    fn get_preferences(&self, _active_file: &str) -> lsutil::UserPreferences {
        let mut preferences = lsutil::new_default_user_preferences();
        preferences.include_completions_for_module_exports = Tristate::False;
        preferences.include_completions_for_import_statements = Tristate::False;
        preferences.inlay_hints = lsutil::InlayHintsPreferences {
            include_inlay_enum_member_value_hints: Tristate::True,
            include_inlay_function_like_return_type_hints: Tristate::True,
            include_inlay_function_parameter_type_hints: Tristate::True,
            include_inlay_parameter_name_hints: lsutil::IncludeInlayParameterNameHints::ALL,
            include_inlay_property_declaration_type_hints: Tristate::True,
            include_inlay_variable_type_hints: Tristate::True,
            ..lsutil::InlayHintsPreferences::default()
        };
        preferences
    }

    fn get_ecma_line_info(&self, file_name: &str) -> Option<Rc<sourcemap::lineinfo::ECMALineInfo>> {
        let file = self.program.get_source_file(file_name)?;
        let text = source_file_text(file.root);
        Some(Rc::new(sourcemap::lineinfo::create_ecma_line_info(
            &text,
            compute_ecma_line_starts(&text),
        )))
    }

    fn auto_import_registry(&self) -> Option<Rc<autoimport::Registry>> {
        None
    }

    fn read_directory(
        &self,
        _current_dir: &str,
        _path: &str,
        _extensions: &[String],
        _excludes: &[String],
        _includes: &[String],
        _depth: i32,
    ) -> Vec<String> {
        Vec::new()
    }

    fn get_directories(&self, _path: &str) -> Vec<String> {
        Vec::new()
    }

    fn directory_exists(&self, path: &str) -> bool {
        self.program.host().fs().directory_exists(path)
    }

    fn file_exists(&self, path: &str) -> bool {
        self.program.host().fs().file_exists(path)
    }
}
