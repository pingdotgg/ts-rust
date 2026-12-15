//! Port of Go `core/nodemodules.go`.
// PORT: Go has maps to `bool`. Here a lookup searches the short lists.

// Go: core/nodemodules.go:9 UnprefixedNodeCoreModules
// require('module').builtinModules.filter(x => !x.match(/^(?:_|node:)/))
pub static UNPREFIXED_NODE_CORE_MODULES: [&str; 54] = [
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

// Go: core/nodemodules.go:67 ExclusivelyPrefixedNodeCoreModules
// require('module').builtinModules.filter(x => x.startsWith('node:'))
pub static EXCLUSIVELY_PREFIXED_NODE_CORE_MODULES: [&str; 5] = [
    "node:quic",
    "node:sea",
    "node:sqlite",
    "node:test",
    "node:test/reporters",
];

// Go: core/nodemodules.go:75 NodeCoreModules
/// Go `NodeCoreModules()[name]`: an unprefixed name, with or without "node:",
/// or an exclusively prefixed name.
// PERF: most names are relative paths, and no module name starts with a dot.
pub fn is_node_core_module(name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    let unprefixed = name.strip_prefix("node:").unwrap_or(name);
    UNPREFIXED_NODE_CORE_MODULES.contains(&unprefixed)
        || EXCLUSIVELY_PREFIXED_NODE_CORE_MODULES.contains(&name)
}

// Go: core/nodemodules.go:85 NonRelativeModuleNameForTypingCache
pub fn non_relative_module_name_for_typing_cache(module_name: &str) -> String {
    if is_node_core_module(module_name) {
        return "node".to_string();
    }
    module_name.to_string()
}
