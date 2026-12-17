//! Go `internal/project/client.go`.
//!
//! PORT: Go `Client` is an interface; here it is a trait used as
//! `Rc<dyn Client>` (a Go nil client is `None` where Go checks for nil).
//! The LSP server (w6) implements it on the dispatch thread.

use crate::project::prelude::*;

// Go: project/client.go:13 Client
// PORT: `watchers []*lsproto.FileSystemWatcher` is `&[..]` (PORTING
// "Types"). `params *lsproto.PublishDiagnosticsParams` is passed by value,
// because the server moves it into the outgoing notification. `args ...any`
// is `Vec<String>` (built with `args![..]`).
pub trait Client {
    fn watch_files(
        &self,
        ctx: &Context,
        id: WatcherID,
        watchers: &[lsproto::FileSystemWatcher],
    ) -> Result<(), GoError>;
    fn unwatch_files(&self, ctx: &Context, id: WatcherID) -> Result<(), GoError>;
    // tsgo#4712, ts#65047
    fn register_content_mapper_selectors(
        &self,
        ctx: &Context,
        selectors: &[ContentMapperSelector],
    ) -> Result<(), GoError>;
    fn refresh_diagnostics(&self, ctx: &Context) -> Result<(), GoError>;
    fn publish_diagnostics(
        &self,
        ctx: &Context,
        params: lsproto::PublishDiagnosticsParams,
    ) -> Result<(), GoError>;
    fn refresh_inlay_hints(&self, ctx: &Context) -> Result<(), GoError>;
    fn refresh_code_lens(&self, ctx: &Context) -> Result<(), GoError>;
    fn progress_start(&self, message: &'static crate::diagnostics::Message, args: Vec<String>);
    fn progress_finish(&self, message: &'static crate::diagnostics::Message, args: Vec<String>);
    fn send_telemetry(
        &self,
        ctx: &Context,
        telemetry: lsproto::TelemetryEvent,
    ) -> Result<(), GoError>;
    fn is_active(&self) -> bool;
    // SetLocale updates the locale used for diagnostic messages.
    fn set_locale(&self, locale: &str);
    // GetLocale returns the current display locale for diagnostic messages.
    fn get_locale(&self) -> locale::Locale;
}

// Go: project/client.go:31 ContentMapperSelector (ts#65047)
// PORT: the order of the fields is the order of Go
// `compareContentMapperSelectors` (client.go:41), so the derived `Ord` is it.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ContentMapperSelector {
    pub base: String, // Empty for workspace-independent patterns.
    pub pattern: String,
    pub extension: String, // Used for conservative file-operation filters.
}

// Go: project/client.go:37 ContentMapperExtensionPattern (ts#65047)
pub fn content_mapper_extension_pattern(extension: &str) -> String {
    format!("**/*{extension}")
}
