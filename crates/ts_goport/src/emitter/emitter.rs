//! Port of Go `compiler/emitter.go`: the per-file emitter, the script
//! transformer pipeline and the source map path helpers.
//!
//! `sourceFileMayBeEmitted`, `getSourceFilesToEmit`, `isSourceFileNotJson`
//! and `getDeclarationDiagnostics` are ported in `program.rs`.

use crate::prelude::*;

use std::panic::resume_unwind;

use super::program_emit::{
    EmitResult, EmitterOptions, SourceMapEmitResult, SpareMemory, WriteFile, WriteFileData,
};
use crate::declarations::{
    DeclarationTransformer, SupplementalReferencesTransformer,
    new_supplemental_references_transformer,
};
use crate::frontend::outputpaths::OutputPaths;
use crate::frontend::outputpaths::get_source_file_path_in_new_dir;
use crate::frontend::tspath::{
    ComparePathsOptions, combine_paths, ensure_trailing_directory_separator, file_extension_is,
    get_base_file_name, get_directory_path, get_relative_path_to_directory_or_url, get_root_length,
    normalize_path, normalize_slashes,
};
use crate::printer::EmitResolver;
use crate::program::EmitHost;
use crate::sourcemap::generator::{Generator, new_generator};
use crate::transformers::reference_resolver::BinderReferenceResolver;
use crate::transformers::transformer::{
    EmitResolverReferenceResolver, TransformOptions, TransformReferenceResolver, TransformerBox,
};

// Go: compiler/emitter.go:24 EmitOnly
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmitOnly {
    #[default]
    All,
    Js,
    Dts,
    // #4849: renamed from Go `EmitOnlyForcedDts`.
    BuilderSignature,
}

// Go: compiler/emitter.go:33 emitter
/// One file's emit. Its transforms run on the thread of the file's checker.
/// It can then move to another thread for the prints (`program_emit`).
// PORT: Go `host` is an argument of the transforms (the rest reads the
// program), each print makes its own `writer`, and `tr *tracing.Tracing` is
// the process session (`crate::tracing::get`).
pub struct Emitter {
    pub emit_only: EmitOnly,
    pub emitter_diagnostics: DiagnosticsCollection,
    pub paths: OutputPaths,
    pub source_file: Node,
    pub emit_result: EmitResult,
    // #4699
    pub force_emit: bool,
    pub write_file: Option<WriteFile>,
    pub(super) spare_memory: SpareMemory,
    /// PORT: not in Go. The JS part of the file when a job of the emit pool
    /// runs it (`program_emit`). Go runs it before the d.ts part, in the same
    /// emitter (`add_js_part`).
    pub js_part: Option<EmitPoolJob<EmitResult>>,
    /// PORT: not in Go. The outputs that wait for `write_kept`
    /// (`keep_outputs`).
    kept: Option<Vec<Output>>,
}

/// One printed output of a file.
struct Output {
    file_name: String,
    text: String,
    /// The place of its source map comment. None for a source map.
    source_map_url_pos: Option<i32>,
    /// The name in the error of a failed write. For a source map it is the
    /// file of which this is the map.
    error_name: String,
}

// Go: compiler/emitter.go:57 declarationTransformer (#4712)
// PORT: renamed, because `DeclarationTransformer` is the declarations
// transformer struct.
trait DeclarationTransformerLike {
    fn transform_source_file(&mut self, source_file: Node) -> Node;
    fn get_diagnostics(&self) -> Vec<Diagnostic>;
}

impl DeclarationTransformerLike for DeclarationTransformer {
    fn transform_source_file(&mut self, source_file: Node) -> Node {
        self.transform_source_file_root(source_file)
    }

    fn get_diagnostics(&self) -> Vec<Diagnostic> {
        DeclarationTransformer::get_diagnostics(self)
    }
}

impl DeclarationTransformerLike for SupplementalReferencesTransformer {
    fn transform_source_file(&mut self, source_file: Node) -> Node {
        SupplementalReferencesTransformer::transform_source_file(self, source_file)
    }

    fn get_diagnostics(&self) -> Vec<Diagnostic> {
        SupplementalReferencesTransformer::get_diagnostics(self)
    }
}

impl Emitter {
    /// The emitter of `source_file` that Go `Program.Emit` makes.
    #[must_use]
    pub fn new(source_file: Node, target: &EmitterOptions) -> Self {
        Self {
            emit_only: target.emit_only,
            emitter_diagnostics: DiagnosticsCollection::default(),
            paths: get_output_paths_for_source_file(
                source_file,
                new_emit_host_without_checker().as_ref(),
                target.force_emit_paths(),
            ),
            source_file,
            emit_result: EmitResult::default(),
            force_emit: target.force_emit,
            write_file: target.write_file.clone(),
            spare_memory: target.spare_memory.clone(),
            js_part: None,
            kept: None,
        }
    }

    /// PORT: not in Go. The outputs stay here until `write_kept`.
    pub(super) fn keep_outputs(&mut self) {
        self.kept = Some(Vec::new());
    }

    /// Writes the outputs that `keep_outputs` has kept, in Go's order, and ends
    /// the emit of the file.
    pub(super) fn write_kept(mut self, write_file: Option<WriteFile>) -> EmitResult {
        self.write_file = write_file;
        for output in self.kept.take().unwrap_or_default() {
            self.write_output(output);
        }
        self.finish()
    }

    // Go: compiler/emitter.go:46 emitter.emit
    /// `on_js_transformed` runs between the transforms and the print of the
    /// JS output.
    // PORT: Go `emitJSFile` (emitter.go:187) and `emitDeclarationFile`
    // (emitter.go:225) are in three parts here: `emits_js`, the transforms and
    // `print_js_file` (the same for the declarations). `program_emit` runs the
    // prints on another thread.
    #[must_use]
    pub fn emit(
        mut self,
        host: &Rc<EmitHost>,
        on_js_transformed: impl FnOnce(&EmitContext),
    ) -> EmitResult {
        let _trace = trace("emit", "path", true, || {
            source_file_info(self.source_file).path().to_string()
        });
        // ts#64649 (emitter.go:50-53): one emit context and one emit resolver
        // for both outputs, so the d.ts part sees what the JS transforms
        // wrote in the context.
        let emit_context = self.spare_memory.new_emit_context();
        let emit_resolver = host.new_emit_resolver(emit_context.clone());
        if self.emits_js() {
            let _trace = trace("emitJsFileOrBundle", "jsFilePath", true, || {
                self.paths.js_file_path().to_string()
            });
            let source_file = self.run_script_transformers(host, &emit_resolver);
            on_js_transformed(&emit_context);
            self.print_js_file(source_file, &emit_context);
        }
        if self.emits_declarations() {
            let _trace = trace(
                "emitDeclarationFileOrBundle",
                "declarationFilePath",
                true,
                || self.paths.declaration_file_path().to_string(),
            );
            let (source_file, diags) = self.run_declaration_transformers(host, emit_resolver);
            self.print_declaration_file(source_file, diags, &emit_context);
        }
        let spare_memory = self.spare_memory.clone();
        let result = self.finish();
        spare_memory.end_emit_context(&emit_context);
        result
    }

    /// The end of Go `emitter.emit`.
    #[must_use]
    pub fn finish(mut self) -> EmitResult {
        self.add_js_part();
        self.emit_result.diagnostics = self.emitter_diagnostics.get_diagnostics();
        self.emit_result
    }

    // Go: compiler/emitter.go:62 emitter.getDeclarationTransformers
    // #4712: takes the source file, and adds the supplemental references
    // transformer.
    // ts#64649: takes the emit resolver of this emit.
    fn get_declaration_transformers(
        &self,
        host: &Rc<EmitHost>,
        emit_resolver: Rc<dyn EmitResolver>,
    ) -> [Box<dyn DeclarationTransformerLike>; 2] {
        let force_dts_emit = self.emit_only == EmitOnly::BuilderSignature
            || self.force_emit && self.emit_only == EmitOnly::Dts;
        let declaration_file_path = self.paths.declaration_file_path();
        [
            Box::new(crate::declarations::new_declaration_transformer(
                host.clone(),
                emit_resolver,
                options(),
                declaration_file_path,
            )),
            Box::new(new_supplemental_references_transformer(
                host.clone(),
                self.source_file,
                declaration_file_path,
                force_dts_emit,
            )),
        ]
    }

    /// Go `tr.Push(tracing.PhaseEmit, "transformNodes", ..)`.
    fn trace_transform(&self) -> Option<crate::tracing::Pop> {
        trace("transformNodes", "path", false, || {
            source_file_info(self.source_file).path().to_string()
        })
    }

    // Go: compiler/emitter.go:70 emitter.runScriptTransformers
    // ts#64649: takes the emit resolver of this emit.
    /// The transformed SourceFile of the JS output.
    pub fn run_script_transformers(
        &self,
        host: &Rc<EmitHost>,
        emit_resolver: &Rc<dyn EmitResolver>,
    ) -> Node {
        let _trace = self.trace_transform();
        let mut source_file = self.source_file;
        for mut transformer in
            get_script_transformers(emit_resolver.clone(), host.as_ref(), source_file)
        {
            source_file = transformer.transform_source_file(source_file);
        }
        source_file
    }

    // Go: compiler/emitter.go:80 emitter.runDeclarationTransformers
    // ts#64649: takes the emit resolver of this emit.
    /// The transformed SourceFile of the declaration output, and the
    /// diagnostics of its transforms.
    pub fn run_declaration_transformers(
        &self,
        host: &Rc<EmitHost>,
        emit_resolver: Rc<dyn EmitResolver>,
    ) -> (Node, Vec<Diagnostic>) {
        let _trace = self.trace_transform();
        let mut source_file = self.source_file;
        let mut diags = Vec::new();
        for mut transformer in self.get_declaration_transformers(host, emit_resolver) {
            source_file = transformer.transform_source_file(source_file);
            diags.extend(transformer.get_diagnostics());
        }
        emit_test_panic(EmitTestPanic::DeclarationTransforms, self.source_file);
        (source_file, diags)
    }

    /// The tests of Go `emitJSFile` before its transforms. False when it
    /// makes no JS output.
    // Go: compiler/emitter.go:187 emitter.emitJSFile
    #[must_use]
    pub fn emits_js(&mut self) -> bool {
        let js_file_path = self.paths.js_file_path();
        if self.source_file.is_nil()
            || self.emit_only != EmitOnly::All && self.emit_only != EmitOnly::Js
            || js_file_path.is_empty()
        {
            return false;
        }

        if !self.force_emit
            && (options().no_emit == Tristate::True || is_emit_blocked(js_file_path))
        {
            self.emit_result.emit_skipped = true;
            return false;
        }
        true
    }

    /// The rest of Go `emitJSFile` after its transforms gave `source_file`.
    pub fn print_js_file(&mut self, source_file: Node, emit_context: &Rc<EmitContext>) {
        emit_test_panic(EmitTestPanic::JsPrint, self.source_file);
        let options = options();

        let printer_options = PrinterOptions {
            remove_comments: options.remove_comments.is_true(),
            new_line: options.new_line,
            no_emit_helpers: options.no_emit_helpers.is_true(),
            source_map: options.source_map.is_true(),
            inline_source_map: options.inline_source_map.is_true(),
            inline_sources: options.inline_sources.is_true(),
            target: options.target,
            // !!!
            ..PrinterOptions::default()
        };

        // create a printer to print the nodes
        let mut printer = new_printer(
            printer_options,
            PrintHandlers {
                // !!!
                ..PrintHandlers::default()
            },
            Some(emit_context.clone()),
        );

        // PORT: not in Go. Size the output buffer once. JS output is close to
        // the source length (measured 0.7 to 1.1 times on hono, zod and
        // effect), so most files need no regrowth copy.
        let source_len = source_file_text(self.source_file).len() as i32;
        let size_hint = source_len.saturating_add(source_len / 8);

        let should_emit_source_maps = should_emit_source_maps(options, source_file);
        self.print_source_file(
            &self.paths.js_file_path().to_string(),
            &self.paths.source_map_file_path().to_string(),
            source_file,
            &mut printer,
            options,
            should_emit_source_maps,
            size_hint,
        );
    }

    /// The test of Go `emitDeclarationFile` before its transforms. False when
    /// it makes no declaration output.
    // Go: compiler/emitter.go:225 emitter.emitDeclarationFile
    #[must_use]
    pub fn emits_declarations(&self) -> bool {
        self.source_file.is_some()
            && self.emit_only != EmitOnly::Js
            && !self.paths.declaration_file_path().is_empty()
    }

    /// The rest of Go `emitDeclarationFile` after its transforms gave
    /// `source_file` and `diags`.
    pub fn print_declaration_file(
        &mut self,
        source_file: Node,
        diags: Vec<Diagnostic>,
        emit_context: &Rc<EmitContext>,
    ) {
        let options = options();
        let declaration_file_path = self.paths.declaration_file_path().to_string();
        let declaration_map_path = self.paths.declaration_map_path().to_string();
        let emit_declaration_map =
            self.emit_only != EmitOnly::BuilderSignature && options.declaration_map.is_true();
        let content_mapped_source = self.source_file;

        let decl_blocked =
            !diags.is_empty() && !self.force_emit && self.emit_only != EmitOnly::BuilderSignature;
        for elem in diags {
            // Add declaration transform diagnostics to emit diagnostics
            self.emitter_diagnostics.add(elem);
        }

        if !self.force_emit
            && self.emit_only != EmitOnly::BuilderSignature
            && (options.no_emit == Tristate::True || is_emit_blocked(&declaration_file_path))
        {
            self.emit_result.emit_skipped = true;
            return;
        }

        if decl_blocked {
            self.emit_result.emit_skipped = true;
            return;
        }

        let printer_options = PrinterOptions {
            remove_comments: options.remove_comments.is_true(),
            new_line: options.new_line,
            no_emit_helpers: true,
            // Module: 			   options.Module, // NYI
            // ModuleResolution:   options.ModuleResolution, // NYI
            target: options.get_emit_script_target(),
            source_map: emit_declaration_map,
            inline_source_map: options.inline_source_map.is_true(),
            // InlineSources:       options.InlineSources.IsTrue(), // ignored, per strada
            // ExtendedDiagnostics: options.ExtendedDiagnostics.IsTrue(), // NYI
            only_print_js_doc_style: true,
            omit_brace_source_map_positions: true,
            ..PrinterOptions::default()
        };

        // create a printer to print the nodes
        let mut print_handlers = PrintHandlers::default();
        if let Some(span_map) = source_file_span_map(content_mapped_source)
            && emit_declaration_map
        {
            let original_source: Rc<dyn crate::sourcemap::source::Source> =
                Rc::new(new_declaration_map_source(content_mapped_source));
            let content_mapped_file_name = source_file_file_name(content_mapped_source);
            // PORT: Go takes and returns a `sourcemap.Source`. The printer's
            // source is a source file node; `None` in the result is the
            // source that Go returns unchanged, and a `None` result is Go
            // `ok == false`.
            print_handlers.map_source_position = Some(Rc::new(move |source: Node, pos: i32| {
                if source_file_file_name(source) != content_mapped_file_name {
                    return Some((None, pos));
                }
                let (mapped, ok) = crate::spanmap::SpanMap::virtual_to_original_position_exact(
                    Some(span_map),
                    pos,
                );
                if !ok {
                    return None;
                }
                Some((Some(original_source.clone()), mapped))
            }));
        }
        let mut printer = new_printer(printer_options, print_handlers, Some(emit_context.clone()));

        let declaration_map_options = CompilerOptions {
            source_map: if emit_declaration_map {
                Tristate::True
            } else {
                Tristate::False
            },
            source_root: options.source_root.clone(),
            map_root: options.map_root.clone(),
            // Explicitly do not pass through either inline option.
            ..CompilerOptions::default()
        };
        // PORT: not in Go. Size the output buffer once. A d.ts file is
        // usually smaller than its source (measured median 0.5 times on
        // hono, 0.7 times on effect).
        let size_hint = source_file_text(self.source_file).len() as i32 / 2;

        let should_emit_source_maps =
            should_emit_source_maps(&declaration_map_options, source_file);
        self.print_source_file(
            &declaration_file_path,
            &declaration_map_path,
            source_file,
            &mut printer,
            &declaration_map_options,
            should_emit_source_maps,
            size_hint,
        );
    }

    // Go: compiler/emitter.go:317 emitter.printSourceFile
    fn print_source_file(
        &mut self,
        js_file_path: &str,
        source_map_file_path: &str,
        source_file: Node,
        printer: &mut Printer,
        map_options: &CompilerOptions,
        should_emit_source_maps: bool,
        size_hint: i32,
    ) {
        // !!! sourceMapGenerator
        let options = options();
        let mut source_map_generator: Option<Rc<RefCell<Generator>>> = None;
        if should_emit_source_maps {
            source_map_generator = Some(Rc::new(RefCell::new(new_generator(
                &get_base_file_name(&normalize_slashes(js_file_path)),
                &get_source_root(map_options),
                &self.get_source_map_directory(map_options, js_file_path, source_file),
                ComparePathsOptions {
                    use_case_sensitive_file_names: use_case_sensitive_file_names(),
                    current_directory: get_current_directory().to_string(),
                },
            ))));
        }

        let writer = Rc::new(RefCell::new(new_text_writer(
            options.new_line.get_new_line_character(),
            0,
        )));
        writer.borrow_mut().grow(size_hint);
        printer.write_exported(
            source_file,
            source_file,
            writer.clone(),
            source_map_generator.clone(),
        );
        self.add_js_part();
        let mut writer = writer.borrow_mut();

        let mut source_map_url_pos = -1;
        if let Some(generator) = &source_map_generator {
            if map_options.source_map.is_true() || map_options.inline_source_map.is_true() {
                let mut generator = generator.borrow_mut();
                let input_source_file_names = generator.sources();
                let source_map = generator.raw_source_map();
                self.emit_result.source_maps.push(SourceMapEmitResult {
                    input_source_file_names,
                    source_map,
                    generated_file: js_file_path.to_string(),
                });
            }

            let source_mapping_url = self.get_source_mapping_url(
                map_options,
                &mut generator.borrow_mut(),
                js_file_path,
                source_map_file_path,
                source_file,
            );

            if !source_mapping_url.is_empty() {
                if !writer.is_at_start_of_line() {
                    writer.raw_write(if options.new_line == NewLineKind::CRLF {
                        "\r\n"
                    } else {
                        "\n"
                    });
                }
                source_map_url_pos = writer.get_text_pos();
                writer.write_comment("//# sourceMappingURL=");
                writer.write_comment(&source_mapping_url);
            }

            // Write the source map
            if !source_map_file_path.is_empty() {
                let text = generator.borrow_mut().string();
                self.add_output(Output {
                    file_name: source_map_file_path.to_string(),
                    text,
                    source_map_url_pos: None,
                    error_name: js_file_path.to_string(),
                });
            }
        } else {
            writer.write_line();
        }

        // Write the output file
        let mut text = writer.take_string();
        if options.emit_bom.is_true() {
            text = add_utf8_byte_order_mark(text);
        }
        self.add_output(Output {
            file_name: js_file_path.to_string(),
            text,
            source_map_url_pos: Some(source_map_url_pos),
            error_name: js_file_path.to_string(),
        });
    }

    fn add_output(&mut self, mut output: Output) {
        match &mut self.kept {
            Some(kept) => {
                output.text.shrink_to_fit();
                kept.push(output);
            }
            None => self.write_output(output),
        }
    }

    /// The writes of Go `printSourceFile`.
    fn write_output(&mut self, output: Output) {
        let mut data = WriteFileData {
            // #4699: the source map write gets the source file too.
            source_file: self.source_file,
            ..WriteFileData::default()
        };
        if let Some(source_map_url_pos) = output.source_map_url_pos {
            data.source_map_url_pos = source_map_url_pos;
            data.diagnostics = self.emitter_diagnostics.get_diagnostics();
        }
        match self.write_text(&output.file_name, &output.text, &mut data) {
            Err(err) => {
                self.emitter_diagnostics.add(new_compiler_diagnostic(
                    diag::Could_not_write_file_0_Colon_1,
                    args![output.error_name, err],
                ));
            }
            // Go does not read the flag of a source map.
            Ok(()) if data.skipped_dts_write && output.source_map_url_pos.is_some() => {}
            Ok(()) => self.emit_result.emitted_files.push(output.file_name),
        }
    }

    /// Waits for `js_part` and adds its result, as if it ran in this emitter
    /// before the d.ts part. Its panic goes on here.
    fn add_js_part(&mut self) {
        let Some(js_part) = self.js_part.take() else {
            return;
        };
        let js = js_part
            .join()
            .unwrap_or_else(|payload| resume_unwind(payload));
        for diagnostic in js.diagnostics {
            self.emitter_diagnostics.add(diagnostic);
        }
        self.emit_result.emit_skipped |= js.emit_skipped;
        self.emit_result.emitted_files = js.emitted_files;
        self.emit_result.source_maps = js.source_maps;
    }

    // Go: compiler/emitter.go:396 emitter.writeText
    fn write_text(
        &self,
        file_name: &str,
        text: &str,
        data: &mut WriteFileData,
    ) -> Result<(), String> {
        match &self.write_file {
            Some(write_file) => write_file(file_name, text, data),
            None => crate::printer::EmitHost::write_file(
                new_emit_host_without_checker().as_ref(),
                file_name,
                text,
            ),
        }
    }

    // Go: compiler/emitter.go:434 emitter.getSourceMapDirectory
    fn get_source_map_directory(
        &self,
        map_options: &CompilerOptions,
        file_path: &str,
        source_file: Node,
    ) -> String {
        if !map_options.source_root.is_empty() {
            return common_source_directory().to_string();
        }
        if !map_options.map_root.is_empty() {
            let mut source_map_dir = normalize_slashes(&map_options.map_root);
            if source_file.is_some() {
                // For modules or multiple emit files the mapRoot will have directory structure like the sources
                // So if src\a.ts and src\lib\b.ts are compiled together user would be moving the maps into mapRoot\a.js.map and mapRoot\lib\b.js.map
                source_map_dir = get_directory_path(&get_source_file_path_in_new_dir(
                    source_file_file_name(source_file),
                    &source_map_dir,
                    get_current_directory(),
                    common_source_directory(),
                    use_case_sensitive_file_names(),
                ));
            }
            if get_root_length(&source_map_dir) == 0 {
                // The relative paths are relative to the common directory
                source_map_dir = combine_paths(common_source_directory(), &[&source_map_dir]);
            }
            return source_map_dir;
        }
        get_directory_path(&normalize_path(file_path))
    }

    // Go: compiler/emitter.go:444 emitter.getSourceMappingURL
    fn get_source_mapping_url(
        &self,
        map_options: &CompilerOptions,
        source_map_generator: &mut Generator,
        file_path: &str,
        source_map_file_path: &str,
        source_file: Node,
    ) -> String {
        if map_options.inline_source_map.is_true() {
            // Encode the sourceMap into the sourceMap url
            return source_map_generator.base64_data_url();
        }

        let source_map_file = get_base_file_name(&normalize_slashes(source_map_file_path));
        if !map_options.map_root.is_empty() {
            let mut source_map_dir = normalize_slashes(&map_options.map_root);
            if source_file.is_some() {
                // For modules or multiple emit files the mapRoot will have directory structure like the sources
                // So if src\a.ts and src\lib\b.ts are compiled together user would be moving the maps into mapRoot\a.js.map and mapRoot\lib\b.js.map
                source_map_dir = get_directory_path(&get_source_file_path_in_new_dir(
                    source_file_file_name(source_file),
                    &source_map_dir,
                    get_current_directory(),
                    common_source_directory(),
                    use_case_sensitive_file_names(),
                ));
            }
            if get_root_length(&source_map_dir) == 0 {
                // The relative paths are relative to the common directory
                source_map_dir = combine_paths(common_source_directory(), &[&source_map_dir]);
                return encode_uri(&get_relative_path_to_directory_or_url(
                    &get_directory_path(&normalize_path(file_path)), // get the relative sourceMapDir path based on jsFilePath
                    &combine_paths(&source_map_dir, &[&source_map_file]), // this is where user expects to see sourceMap
                    /*isAbsolutePathAnUrl*/ true,
                    &ComparePathsOptions {
                        use_case_sensitive_file_names: use_case_sensitive_file_names(),
                        current_directory: get_current_directory().to_string(),
                    },
                ));
            } else {
                return encode_uri(&combine_paths(&source_map_dir, &[&source_map_file]));
            }
        }
        encode_uri(&source_map_file)
    }
}

// Go: compiler/emitter.go:298 declarationMapSource
struct DeclarationMapSource {
    file_name: &'static str,
    text: FileText,
    line_map: Vec<i32>,
}

// Go: compiler/emitter.go:304 newDeclarationMapSource
fn new_declaration_map_source(source_file: Node) -> DeclarationMapSource {
    let text = source_file_original_text(source_file);
    DeclarationMapSource {
        file_name: source_file_original_file_name(source_file),
        line_map: compute_ecma_line_starts(&text),
        text,
    }
}

// Go: compiler/emitter.go:313 declarationMapSource.FileName, Text, ECMALineMap
impl crate::sourcemap::source::Source for DeclarationMapSource {
    fn text(&self) -> &str {
        &self.text
    }

    fn file_name(&self) -> &str {
        self.file_name
    }

    fn ecma_line_map(&self) -> &[i32] {
        &self.line_map
    }
}

// Go: compiler/emitter.go:92 getModuleTransformer
fn get_module_transformer(opts: &TransformOptions) -> Option<TransformerBox> {
    use crate::transformers::moduletransforms;
    match opts.compiler_options.get_emit_module_kind() {
        ModuleKind::PRESERVE => {
            // `ESModuleTransformer` contains logic for preserving CJS input syntax in `--module preserve`
            into_transformer(moduletransforms::new_es_module_transformer(opts))
        }

        ModuleKind::ES_NEXT
        | ModuleKind::ES2022
        | ModuleKind::ES2020
        | ModuleKind::ES2015
        | ModuleKind::NODE20
        | ModuleKind::NODE18
        | ModuleKind::NODE16
        | ModuleKind::NODE_NEXT
        | ModuleKind::COMMON_JS => {
            into_transformer(moduletransforms::new_implied_module_transformer(opts))
        }

        _ => into_transformer(moduletransforms::new_commonjs_module_transformer(opts)),
    }
}

/// Go appends each constructor result to `tx`. Constructors that never
/// return nil return a plain `TransformerBox`; the others return an
/// `Option`. This takes either.
// PORT: Go would panic later on a nil transformer; a `None` is skipped.
trait IntoTransformer {
    fn into_transformer(self) -> Option<TransformerBox>;
}

impl IntoTransformer for TransformerBox {
    fn into_transformer(self) -> Option<TransformerBox> {
        Some(self)
    }
}

impl IntoTransformer for Option<TransformerBox> {
    fn into_transformer(self) -> Option<TransformerBox> {
        self
    }
}

fn into_transformer(t: impl IntoTransformer) -> Option<TransformerBox> {
    t.into_transformer()
}

/// The choices Go `getScriptTransformers` makes from the options and the
/// file before it builds the transformers.
struct ScriptTransformChoice {
    import_elision_enabled: bool,
    jsx_transform_enabled: bool,
    /// The emit resolver (the checker) is the reference resolver. Else the
    /// binder reference resolver is.
    emit_resolver_references: bool,
}

// Go: compiler/emitter.go:114 getScriptTransformers (its first lines)
fn script_transform_choice(options: &CompilerOptions, source_file: Node) -> ScriptTransformChoice {
    // JS files don't use reference calculations as they don't do import elision, no need to calculate it
    let import_elision_enabled =
        !options.verbatim_module_syntax.is_true() && !is_in_js_file(source_file);
    let jsx_transform_enabled = options.get_jsx_transform_enabled()
        && source_file_info(source_file).language_variant == LanguageVariant::JSX;
    ScriptTransformChoice {
        import_elision_enabled,
        jsx_transform_enabled,
        emit_resolver_references: import_elision_enabled
            || jsx_transform_enabled
            || !options.get_isolated_modules()
            || options.emit_decorator_metadata.is_true(),
    }
}

/// PORT: not in Go. True when the script transforms of `source_file` (its JS
/// part) can call the emit resolver, which needs the file's checker. When
/// false, the JS part runs on the program's emit pool (`program_emit`).
///
/// The script transforms reach the checker in these places only:
/// - the emit resolver as the reference resolver, the import elision
///   transform (with `MarkLinkedReferencesRecursively`), the JSX transform,
///   decorator metadata and const enum inlining (all of them only when
///   `script_transform_choice` picks the emit resolver);
/// - `GetEnumMemberValue` for each member of an enum declaration (the
///   runtime syntax transform).
///
/// The module transforms pass a nil resolver to
/// `getExternalModuleNameLiteral`. The emit host of the pool has an emit
/// resolver that panics on every call, so a use this rule misses crashes the
/// run and cannot change an output.
pub fn js_emit_needs_checker(source_file: Node) -> bool {
    script_transform_choice(options(), source_file).emit_resolver_references
        || source_file_info(source_file).has_enum_declaration
}

// Go: compiler/emitter.go:114 getScriptTransformers
// ts#64649: takes the emit resolver, and reads the emit context from it. Go
// panics when the resolver or its context is nil; neither is nil here.
// PORT: the options and the emit module format come from the program, as
// Go's emit host returns the program's (emitHost.go:104, :59).
pub fn get_script_transformers(
    emit_resolver: Rc<dyn EmitResolver>,
    host: &dyn crate::printer::EmitHost,
    source_file: Node,
) -> Vec<TransformerBox> {
    use crate::transformers::{estransforms, inliners, jsxtransforms, tstransforms};

    let emit_context = emit_resolver.emit_context().clone();

    let mut tx: Vec<TransformerBox> = Vec::new();
    let options = options();

    let ScriptTransformChoice {
        import_elision_enabled,
        jsx_transform_enabled,
        emit_resolver_references,
    } = script_transform_choice(options, source_file);

    let reference_resolver: Rc<dyn TransformReferenceResolver> = if emit_resolver_references {
        Rc::new(EmitResolverReferenceResolver(emit_resolver.clone()))
    } else {
        Rc::new(BinderReferenceResolver::new(options))
    };

    let opts = TransformOptions {
        context: emit_context,
        compiler_options: options,
        resolver: reference_resolver,
        emit_resolver,
        get_emit_module_format_of_file: Rc::new(|file| {
            get_emit_module_format_of_file(parsed_source_file(file))
        }),
        // ts#64581
        content_mapper_extension_rewrites: host.content_mapper_extension_rewrites(),
        use_case_sensitive_file_names: host.use_case_sensitive_file_names(),
    };

    let mut push = |t: Option<TransformerBox>| {
        if let Some(t) = t {
            tx.push(t);
        }
    };

    // transform TypeScript syntax
    {
        // use type nodes to add metadata decorators
        if options.emit_decorator_metadata.is_true() {
            push(into_transformer(tstransforms::new_metadata_transformer(
                &opts,
            )));
        }

        // erase types
        push(into_transformer(tstransforms::new_type_eraser_transformer(
            &opts,
        )));

        // elide imports
        if import_elision_enabled {
            push(into_transformer(
                tstransforms::new_import_elision_transformer(&opts),
            ));
        }

        // transform `enum`, `namespace`, and parameter properties
        push(into_transformer(
            tstransforms::new_runtime_syntax_transformer(&opts),
        ));

        if options.experimental_decorators.is_true() {
            push(into_transformer(
                tstransforms::new_legacy_decorators_transformer(&opts),
            ));
        }
    }

    if jsx_transform_enabled {
        push(into_transformer(jsxtransforms::new_jsx_transformer(&opts)));
    }

    let downleveler = into_transformer(estransforms::get_es_transformer(&opts));
    if downleveler.is_some() {
        push(downleveler);
    }

    push(into_transformer(estransforms::new_use_strict_transformer(
        &opts,
    )));

    // transform module syntax
    push(get_module_transformer(&opts));

    // inlining (formerly done via substitutions)
    if !options.get_isolated_modules() {
        push(into_transformer(
            inliners::new_const_enum_inlining_transformer(&opts),
        ));
    }
    tx
}

/// The parsed SourceFile for Go `ast.HasFileName` callbacks.
// PORT: Go `GetEmitModuleFormatOfFile(file ast.HasFileName)` reads only the
// file name and path, which a transformed SourceFile copies from its
// original. The program functions read parsed files only.
pub fn parsed_source_file(file: Node) -> Node {
    if is_synthetic_node(file) {
        return get_source_file_by_path(source_file_info(file).path());
    }
    file
}

/// Go `tr.Push(tracing.PhaseEmit, name, {arg: value()}, separateBeginAndEnd)`,
/// when the process writes a trace. The event ends with the result.
fn trace(
    name: &'static str,
    arg: &'static str,
    separate_begin_and_end: bool,
    value: impl FnOnce() -> String,
) -> Option<crate::tracing::Pop> {
    crate::tracing::get().map(|tr| {
        tr.push(
            crate::tracing::Phase::Emit,
            name,
            vec![(arg, value().into())],
            separate_begin_and_end,
        )
    })
}

// Go: compiler/emitter.go:403 shouldEmitSourceMaps
fn should_emit_source_maps(map_options: &CompilerOptions, source_file: Node) -> bool {
    (map_options.source_map.is_true() || map_options.inline_source_map.is_true())
        && !file_extension_is(source_file_file_name(source_file), ".json")
}

// Go: compiler/emitter.go:408 getSourceRoot
fn get_source_root(map_options: &CompilerOptions) -> String {
    // Normalize source root and make sure it has trailing "/" so that it can be used to combine paths with the
    // relative paths of the sources list in the sourcemap
    let mut source_root = normalize_slashes(&map_options.source_root);
    if !source_root.is_empty() {
        source_root = ensure_trailing_directory_separator(&source_root);
    }
    source_root
}

// Go: stringutil/util.go:144 EncodeURI
// PORT: Go escapes the bytes of the Go string. `s` is a port form (see
// `scanner_util::GO_STRING_MARKER`), so this escapes its Go bytes.
pub fn encode_uri(s: &str) -> String {
    const UPPERHEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut builder = String::with_capacity(s.len());
    for &b in go_string_bytes(s).iter() {
        if !should_escape_for_encode_uri(b) {
            builder.push(b as char);
            continue;
        }
        builder.push('%');
        builder.push(UPPERHEX[(b >> 4) as usize] as char);
        builder.push(UPPERHEX[(b & 0x0f) as usize] as char);
    }
    builder
}

// Go: stringutil/util.go:164 shouldEscapeForEncodeURI
fn should_escape_for_encode_uri(b: u8) -> bool {
    if b.is_ascii_alphanumeric() {
        return false;
    }
    !matches!(
        b,
        b';' | b'/'
            | b'?'
            | b':'
            | b'@'
            | b'&'
            | b'='
            | b'+'
            | b'$'
            | b','
            | b'#'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')'
    )
}

// Go: stringutil/util.go:215 AddUTF8ByteOrderMark
// PORT: a Rust `String` is UTF-8, so only the UTF-8 mark can be present.
pub fn add_utf8_byte_order_mark(text: String) -> String {
    if text.starts_with('\u{FEFF}') {
        return text;
    }
    format!("\u{FEFF}{text}")
}

/// A step of a file's emit where `set_emit_test_panic` makes it panic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmitTestPanic {
    /// After the declaration transforms of the file, on the thread that runs
    /// them (its checker thread).
    DeclarationTransforms,
    /// At the start of the JS print of the file, on the thread that prints
    /// it (its checker thread or the emit pool).
    JsPrint,
}

/// The panic that `set_emit_test_panic` set: the step and the end of the
/// file name.
static EMIT_TEST_PANIC: std::sync::Mutex<Option<(EmitTestPanic, String)>> =
    std::sync::Mutex::new(None);

/// True while `EMIT_TEST_PANIC` holds a panic, so the emit reads only this
/// flag when no test set one.
static EMIT_TEST_PANIC_ON: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// PORT: not in Go. Tests: makes the emit panic at `step` in each file whose
/// name ends with the given text, or with `None` stops it. The panic tests
/// of the emit pool use it (`tests/emit_pool.rs`).
pub fn set_emit_test_panic(panic: Option<(EmitTestPanic, &str)>) {
    let mut set = EMIT_TEST_PANIC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *set = panic.map(|(step, file_name_end)| (step, file_name_end.to_string()));
    EMIT_TEST_PANIC_ON.store(set.is_some(), std::sync::atomic::Ordering::Relaxed);
}

/// Panics when `set_emit_test_panic` set `step` for `source_file`.
fn emit_test_panic(step: EmitTestPanic, source_file: Node) {
    if !EMIT_TEST_PANIC_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let file_name = source_file_file_name(source_file);
    let hit = EMIT_TEST_PANIC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(at, end)| *at == step && file_name.ends_with(end.as_str()));
    if hit {
        panic!("emit test panic: {step:?} in {file_name}");
    }
}
