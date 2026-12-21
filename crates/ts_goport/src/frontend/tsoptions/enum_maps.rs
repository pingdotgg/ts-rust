use crate::frontend::prelude::*;

// Since ts#64457 Go generates the option maps into
// tsoptions/declarations_generated.go (from tools/scripts/tsc/options.ts);
// the rest of enummaps.go stays. The watch option maps and core/watchoptions.go
// are gone.

// Go: tsoptions/declarations_generated.go:1179 LibMap
pub const LIB_MAP: CommandLineOptionEnumMap = {
    use OptionValue::String as V;
    CommandLineOptionEnumMap(&[
        // JavaScript only
        ("es5", V("lib.es5.d.ts")),
        ("es6", V("lib.es2015.d.ts")),
        ("es2015", V("lib.es2015.d.ts")),
        ("es7", V("lib.es2016.d.ts")),
        ("es2016", V("lib.es2016.d.ts")),
        ("es2017", V("lib.es2017.d.ts")),
        ("es2018", V("lib.es2018.d.ts")),
        ("es2019", V("lib.es2019.d.ts")),
        ("es2020", V("lib.es2020.d.ts")),
        ("es2021", V("lib.es2021.d.ts")),
        ("es2022", V("lib.es2022.d.ts")),
        ("es2023", V("lib.es2023.d.ts")),
        ("es2024", V("lib.es2024.d.ts")),
        ("es2025", V("lib.es2025.d.ts")),
        ("es2026", V("lib.es2026.d.ts")),
        ("esnext", V("lib.esnext.d.ts")),
        // Host only
        ("dom", V("lib.dom.d.ts")),
        ("dom.iterable", V("lib.dom.iterable.d.ts")),
        ("dom.asynciterable", V("lib.dom.asynciterable.d.ts")),
        ("webworker", V("lib.webworker.d.ts")),
        (
            "webworker.importscripts",
            V("lib.webworker.importscripts.d.ts"),
        ),
        ("webworker.iterable", V("lib.webworker.iterable.d.ts")),
        (
            "webworker.asynciterable",
            V("lib.webworker.asynciterable.d.ts"),
        ),
        ("scripthost", V("lib.scripthost.d.ts")),
        // ES2015 and later By-feature options
        ("es2015.core", V("lib.es2015.core.d.ts")),
        ("es2015.collection", V("lib.es2015.collection.d.ts")),
        ("es2015.generator", V("lib.es2015.generator.d.ts")),
        ("es2015.iterable", V("lib.es2015.iterable.d.ts")),
        ("es2015.promise", V("lib.es2015.promise.d.ts")),
        ("es2015.proxy", V("lib.es2015.proxy.d.ts")),
        ("es2015.reflect", V("lib.es2015.reflect.d.ts")),
        ("es2015.symbol", V("lib.es2015.symbol.d.ts")),
        (
            "es2015.symbol.wellknown",
            V("lib.es2015.symbol.wellknown.d.ts"),
        ),
        ("es2016.array.include", V("lib.es2016.array.include.d.ts")),
        ("es2016.intl", V("lib.es2016.intl.d.ts")),
        ("es2017.arraybuffer", V("lib.es2017.arraybuffer.d.ts")),
        ("es2017.date", V("lib.es2017.date.d.ts")),
        ("es2017.object", V("lib.es2017.object.d.ts")),
        ("es2017.sharedmemory", V("lib.es2017.sharedmemory.d.ts")),
        ("es2017.string", V("lib.es2017.string.d.ts")),
        ("es2017.intl", V("lib.es2017.intl.d.ts")),
        ("es2017.typedarrays", V("lib.es2017.typedarrays.d.ts")),
        ("es2018.asyncgenerator", V("lib.es2018.asyncgenerator.d.ts")),
        ("es2018.asynciterable", V("lib.es2018.asynciterable.d.ts")),
        ("es2018.intl", V("lib.es2018.intl.d.ts")),
        ("es2018.promise", V("lib.es2018.promise.d.ts")),
        ("es2018.regexp", V("lib.es2018.regexp.d.ts")),
        ("es2019.array", V("lib.es2019.array.d.ts")),
        ("es2019.object", V("lib.es2019.object.d.ts")),
        ("es2019.string", V("lib.es2019.string.d.ts")),
        ("es2019.symbol", V("lib.es2019.symbol.d.ts")),
        ("es2019.intl", V("lib.es2019.intl.d.ts")),
        ("es2020.bigint", V("lib.es2020.bigint.d.ts")),
        ("es2020.date", V("lib.es2020.date.d.ts")),
        ("es2020.promise", V("lib.es2020.promise.d.ts")),
        ("es2020.sharedmemory", V("lib.es2020.sharedmemory.d.ts")),
        ("es2020.string", V("lib.es2020.string.d.ts")),
        (
            "es2020.symbol.wellknown",
            V("lib.es2020.symbol.wellknown.d.ts"),
        ),
        ("es2020.intl", V("lib.es2020.intl.d.ts")),
        ("es2020.number", V("lib.es2020.number.d.ts")),
        ("es2021.promise", V("lib.es2021.promise.d.ts")),
        ("es2021.string", V("lib.es2021.string.d.ts")),
        ("es2021.weakref", V("lib.es2021.weakref.d.ts")),
        ("es2021.intl", V("lib.es2021.intl.d.ts")),
        ("es2022.array", V("lib.es2022.array.d.ts")),
        ("es2022.error", V("lib.es2022.error.d.ts")),
        ("es2022.intl", V("lib.es2022.intl.d.ts")),
        ("es2022.object", V("lib.es2022.object.d.ts")),
        ("es2022.string", V("lib.es2022.string.d.ts")),
        ("es2022.regexp", V("lib.es2022.regexp.d.ts")),
        ("es2023.array", V("lib.es2023.array.d.ts")),
        ("es2023.collection", V("lib.es2023.collection.d.ts")),
        ("es2023.intl", V("lib.es2023.intl.d.ts")),
        ("es2024.arraybuffer", V("lib.es2024.arraybuffer.d.ts")),
        ("es2024.collection", V("lib.es2024.collection.d.ts")),
        ("es2024.object", V("lib.es2024.object.d.ts")),
        ("es2024.promise", V("lib.es2024.promise.d.ts")),
        ("es2024.regexp", V("lib.es2024.regexp.d.ts")),
        ("es2024.sharedmemory", V("lib.es2024.sharedmemory.d.ts")),
        ("es2024.string", V("lib.es2024.string.d.ts")),
        ("es2025.collection", V("lib.es2025.collection.d.ts")),
        ("es2025.float16", V("lib.es2025.float16.d.ts")),
        ("es2025.intl", V("lib.es2025.intl.d.ts")),
        ("es2025.iterator", V("lib.es2025.iterator.d.ts")),
        ("es2025.promise", V("lib.es2025.promise.d.ts")),
        ("es2025.regexp", V("lib.es2025.regexp.d.ts")),
        ("es2026.array", V("lib.es2026.array.d.ts")),
        ("es2026.collection", V("lib.es2026.collection.d.ts")),
        ("es2026.error", V("lib.es2026.error.d.ts")),
        ("es2026.iterator", V("lib.es2026.iterator.d.ts")),
        ("es2026.json", V("lib.es2026.json.d.ts")),
        ("es2026.math", V("lib.es2026.math.d.ts")),
        ("es2026.typedarrays", V("lib.es2026.typedarrays.d.ts")),
        // Fallback for backward compatibility
        ("esnext.asynciterable", V("lib.es2018.asynciterable.d.ts")),
        ("esnext.symbol", V("lib.es2019.symbol.d.ts")),
        ("esnext.bigint", V("lib.es2020.bigint.d.ts")),
        ("esnext.weakref", V("lib.es2021.weakref.d.ts")),
        ("esnext.object", V("lib.es2024.object.d.ts")),
        ("esnext.regexp", V("lib.es2024.regexp.d.ts")),
        ("esnext.string", V("lib.es2024.string.d.ts")),
        ("esnext.float16", V("lib.es2025.float16.d.ts")),
        ("esnext.array", V("lib.es2026.array.d.ts")),
        ("esnext.collection", V("lib.es2026.collection.d.ts")),
        ("esnext.error", V("lib.es2026.error.d.ts")),
        ("esnext.typedarrays", V("lib.es2026.typedarrays.d.ts")),
        // ts#64095
        ("esnext.iterator", V("lib.esnext.iterator.d.ts")),
        // ts#64093
        ("esnext.promise", V("lib.esnext.promise.d.ts")),
        // ESNext By-feature options
        ("esnext.date", V("lib.esnext.date.d.ts")),
        ("esnext.decorators", V("lib.esnext.decorators.d.ts")),
        ("esnext.disposable", V("lib.esnext.disposable.d.ts")),
        ("esnext.intl", V("lib.esnext.intl.d.ts")),
        // ts#63915
        ("esnext.modulesource", V("lib.esnext.modulesource.d.ts")),
        ("esnext.sharedmemory", V("lib.esnext.sharedmemory.d.ts")),
        ("esnext.temporal", V("lib.esnext.temporal.d.ts")),
        // Decorators
        ("decorators", V("lib.decorators.d.ts")),
        ("decorators.legacy", V("lib.decorators.legacy.d.ts")),
    ])
};

// Go: tsoptions/enummaps.go:12 Libs
pub fn libs() -> impl ExactSizeIterator<Item = &'static str> {
    LIB_MAP.keys()
}

// Go: tsoptions/enummaps.go:13 LibFilesSet
/// The files of the libs. Two libs can have one file.
pub fn lib_files() -> impl Iterator<Item = &'static str> {
    LIB_MAP.0.iter().map(|(_, file)| match file {
        OptionValue::String(file) => *file,
        _ => panic!("LibMap value is not a string"),
    })
}

// Go: tsoptions/enummaps.go:16 GetLibFileName
#[must_use]
pub fn get_lib_file_name(lib_name: &str) -> (String, bool) {
    // checks if the libName is a valid lib name or file name and converts the lib name to the filename if needed
    let lib_name = to_file_name_lower_case(lib_name);
    if lib_files().any(|file| file == lib_name) {
        return (lib_name, true);
    }
    match LIB_MAP.get(&lib_name) {
        Some(CompilerOptionsValue::String(file)) => (file, true),
        _ => (String::new(), false),
    }
}

// Go: tsoptions/declarations_generated.go:1298 moduleResolutionOptionMap
pub const MODULE_RESOLUTION_OPTION_MAP: CommandLineOptionEnumMap = {
    use OptionValue::ModuleResolutionKind as V;
    CommandLineOptionEnumMap(&[
        ("node16", V(ModuleResolutionKind::NODE16)),
        ("nodenext", V(ModuleResolutionKind::NODE_NEXT)),
        ("bundler", V(ModuleResolutionKind::BUNDLER)),
        ("classic", V(ModuleResolutionKind::CLASSIC)),
        ("node", V(ModuleResolutionKind::NODE10)),
        ("node10", V(ModuleResolutionKind::NODE10)),
    ])
};

// Go: tsoptions/declarations_generated.go:1324 targetOptionMap
pub const TARGET_OPTION_MAP: CommandLineOptionEnumMap = {
    use OptionValue::ScriptTarget as V;
    CommandLineOptionEnumMap(&[
        ("es5", V(ScriptTarget::ES5)),
        ("es6", V(ScriptTarget::ES2015)),
        ("es2015", V(ScriptTarget::ES2015)),
        ("es2016", V(ScriptTarget::ES2016)),
        ("es2017", V(ScriptTarget::ES2017)),
        ("es2018", V(ScriptTarget::ES2018)),
        ("es2019", V(ScriptTarget::ES2019)),
        ("es2020", V(ScriptTarget::ES2020)),
        ("es2021", V(ScriptTarget::ES2021)),
        ("es2022", V(ScriptTarget::ES2022)),
        ("es2023", V(ScriptTarget::ES2023)),
        ("es2024", V(ScriptTarget::ES2024)),
        ("es2025", V(ScriptTarget::ES2025)),
        ("es2026", V(ScriptTarget::ES2026)),
        ("esnext", V(ScriptTarget::ES_NEXT)),
    ])
};

// Go: tsoptions/declarations_generated.go:1307 moduleOptionMap
pub const MODULE_OPTION_MAP: CommandLineOptionEnumMap = {
    use OptionValue::ModuleKind as V;
    CommandLineOptionEnumMap(&[
        ("commonjs", V(ModuleKind::COMMON_JS)),
        ("amd", V(ModuleKind::AMD)),
        ("system", V(ModuleKind::SYSTEM)),
        ("umd", V(ModuleKind::UMD)),
        ("es6", V(ModuleKind::ES2015)),
        ("es2015", V(ModuleKind::ES2015)),
        ("es2020", V(ModuleKind::ES2020)),
        ("es2022", V(ModuleKind::ES2022)),
        ("esnext", V(ModuleKind::ES_NEXT)),
        ("node16", V(ModuleKind::NODE16)),
        ("node18", V(ModuleKind::NODE18)),
        ("node20", V(ModuleKind::NODE20)),
        ("nodenext", V(ModuleKind::NODE_NEXT)),
        ("preserve", V(ModuleKind::PRESERVE)),
    ])
};

// Go: tsoptions/declarations_generated.go:1342 moduleDetectionOptionMap
pub const MODULE_DETECTION_OPTION_MAP: CommandLineOptionEnumMap = {
    use OptionValue::ModuleDetectionKind as V;
    CommandLineOptionEnumMap(&[
        ("auto", V(ModuleDetectionKind::AUTO)),
        ("legacy", V(ModuleDetectionKind::LEGACY)),
        ("force", V(ModuleDetectionKind::FORCE)),
    ])
};

// Go: tsoptions/declarations_generated.go:1348 jsxOptionMap
pub const JSX_OPTION_MAP: CommandLineOptionEnumMap = {
    use OptionValue::JsxEmit as V;
    CommandLineOptionEnumMap(&[
        ("preserve", V(JsxEmit::PRESERVE)),
        ("react-native", V(JsxEmit::REACT_NATIVE)),
        ("react-jsx", V(JsxEmit::REACT_JSX)),
        ("react-jsxdev", V(JsxEmit::REACT_JSX_DEV)),
        ("react", V(JsxEmit::REACT)),
    ])
};

// Go: tsoptions/declarations_generated.go:1356 newLineOptionMap
pub const NEW_LINE_OPTION_MAP: CommandLineOptionEnumMap = {
    use OptionValue::NewLineKind as V;
    CommandLineOptionEnumMap(&[("crlf", V(NewLineKind::CRLF)), ("lf", V(NewLineKind::LF))])
};

// Go: tsoptions/declarations_generated.go:1377 targetToLibMap
static TARGET_TO_LIB_MAP: &[(ScriptTarget, &str)] = &[
    (ScriptTarget::ES_NEXT, "lib.esnext.full.d.ts"),
    (ScriptTarget::ES2026, "lib.es2026.full.d.ts"),
    (ScriptTarget::ES2025, "lib.es2025.full.d.ts"),
    (ScriptTarget::ES2024, "lib.es2024.full.d.ts"),
    (ScriptTarget::ES2023, "lib.es2023.full.d.ts"),
    (ScriptTarget::ES2022, "lib.es2022.full.d.ts"),
    (ScriptTarget::ES2021, "lib.es2021.full.d.ts"),
    (ScriptTarget::ES2020, "lib.es2020.full.d.ts"),
    (ScriptTarget::ES2019, "lib.es2019.full.d.ts"),
    (ScriptTarget::ES2018, "lib.es2018.full.d.ts"),
    (ScriptTarget::ES2017, "lib.es2017.full.d.ts"),
    (ScriptTarget::ES2016, "lib.es2016.full.d.ts"),
    (ScriptTarget::ES2015, "lib.es6.d.ts"), // We don't use lib.es2015.full.d.ts due to breaking change.
];

// Go: tsoptions/enummaps.go:29 TargetToLibMap
#[must_use]
pub fn target_to_lib_map() -> &'static [(ScriptTarget, &'static str)] {
    TARGET_TO_LIB_MAP
}

// Go: tsoptions/enummaps.go:33 GetDefaultLibFileName
#[must_use]
pub fn get_default_lib_file_name(options: &CompilerOptions) -> String {
    let target = options.get_emit_script_target();
    let entry = TARGET_TO_LIB_MAP.iter().find(|(t, _)| *t == target);
    entry.map_or("lib.d.ts", |(_, name)| name).to_string()
}
