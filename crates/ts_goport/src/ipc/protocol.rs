//! Port of internal/ipc/protocol.go (internal/api/protocol.go before tsgo#4712).

use crate::ipc::prelude::*;

use crate::frontend::json_ext::AnyValue;
use crate::gostd::GoError;
use crate::jsonrpc;

// Go: ipc/protocol.go:8 Message
// Message is an alias for jsonrpc.Message for convenience.
pub type Message = jsonrpc::Message;

// Go: ipc/protocol.go:11 Protocol
// Protocol defines the interface for reading and writing API messages.
// PORT: Go `*jsonrpc.ID` parameters are `Option<&jsonrpc::ID>` (nil is
// `None`); Go `any` params and results are `Option<AnyValue>`
// (nil is `None`). The methods take `&mut self` because the reader and
// writer buffers change; the connections keep the protocol in a `RefCell`.
pub trait Protocol {
    // ReadMessage reads the next message from the connection.
    fn read_message(&mut self) -> Result<Message, GoError>;
    // WriteRequest writes a request message.
    fn write_request(
        &mut self,
        id: Option<&jsonrpc::ID>,
        method: &str,
        params: Option<AnyValue>,
    ) -> Result<(), GoError>;
    // WriteNotification writes a notification message (no ID).
    fn write_notification(&mut self, method: &str, params: Option<AnyValue>)
    -> Result<(), GoError>;
    // WriteResponse writes a successful response.
    fn write_response(
        &mut self,
        id: Option<&jsonrpc::ID>,
        result: Option<AnyValue>,
    ) -> Result<(), GoError>;
    // WriteError writes an error response.
    fn write_error(
        &mut self,
        id: Option<&jsonrpc::ID>,
        err: &jsonrpc::ResponseError,
    ) -> Result<(), GoError>;
}
