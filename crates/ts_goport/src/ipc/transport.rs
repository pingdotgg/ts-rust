//! Port of internal/ipc/transport.go, with internal/ipc/transport_windows.go
//! as its `cfg(windows)` part at the end (internal/api before tsgo#4712).
//!
//! PORT: Go `io.ReadWriteCloser` (what `Transport.Accept` returns) is the
//! trait `ReadWriteCloser`. Go hands the same value to the protocol reader,
//! the protocol writer and the caller that may close it, so the connection
//! is an `Arc<dyn ReadWriteCloser>` and its methods take `&self`.
//! `ConnReader` and `ConnWriter` are the `std::io` views that the protocols
//! read and write through. Go `net.Listener` is the trait `NetListener`.

use crate::ipc::prelude::*;

use crate::gostd::{GoError, errors};
use goport_cell::once::LazyLock;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

/// Go `io.ReadWriteCloser` for an API connection.
pub trait ReadWriteCloser: Send + Sync {
    fn read(&self, buf: &mut [u8]) -> std::io::Result<usize>;
    fn write(&self, buf: &[u8]) -> std::io::Result<usize>;
    fn flush(&self) -> std::io::Result<()>;
    fn close(&self) -> Result<(), GoError>;
}

/// `std::io::Read` over a shared connection (Go passes the connection itself
/// as the `io.Reader`).
pub struct ConnReader(pub Arc<dyn ReadWriteCloser>);

impl Read for ConnReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

/// `std::io::Write` over a shared connection (Go passes the connection
/// itself as the `io.Writer`).
pub struct ConnWriter(pub Arc<dyn ReadWriteCloser>);

impl Write for ConnWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Go `net.ErrClosed` (`internal/poll.ErrNetClosing`): what an `Accept` or
/// `Close` of a closed listener wraps.
pub static ERR_NET_CLOSED: LazyLock<GoError> =
    LazyLock::new(|| errors::new("use of closed network connection"));

/// PORT: no Go counterpart. Tests in this binary that spawn a process hold
/// this lock until the child exits, and a test that needs the last copy of a
/// pipe end to close holds it for its whole body. A spawned child has a copy
/// of every descriptor of this process until its exec closes the
/// close-on-exec ones, and the spawn can return before that (Linux wakes the
/// parent of a vfork-style spawn before the exec closes them), so a pipe
/// would still have a reader.
#[cfg(test)]
pub(crate) static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// Go `func() error`, the `cleanup` of a `PipeTransport` (ts#64818).
pub type PipeCleanup = Box<dyn Fn() -> Result<(), GoError> + Send + Sync>;

/// Go `(net.Listener, func() error)`, what `newPipeListener` and
/// `newPrivatePipeListener` return with a nil error (ts#64818).
pub type PipeListener = (Box<dyn NetListener>, Option<PipeCleanup>);

/// Go `net.Listener`, the part `PipeTransport` uses.
pub trait NetListener: Send + Sync {
    fn accept(&self) -> Result<Arc<dyn ReadWriteCloser>, GoError>;
    fn close(&self) -> Result<(), GoError>;
    /// Go `Addr().String()`.
    fn addr(&self) -> String;
}

// Go: ipc/transport.go:10 Transport
// Transport is an interface for accepting connections from API clients.
pub trait Transport {
    // Accept waits for and returns the next connection.
    fn accept(&mut self) -> Result<Arc<dyn ReadWriteCloser>, GoError>;
    // Close stops the transport from accepting new connections.
    fn close(&mut self) -> Result<(), GoError>;
}

// Go: ipc/transport.go:18 PipeTransport
// PipeTransport accepts connections on a Unix domain socket or Windows named pipe.
pub struct PipeTransport {
    listener: Box<dyn NetListener>,
    // ts#64818
    cleanup: Option<PipeCleanup>,
    /// PORT: not in Go. A second `close` waits for the first one, so the
    /// directory of the socket is gone when the API server ends at a signal
    /// (`api/server.rs` `close_at_end`).
    closing: Mutex<()>,
}

// Go: ipc/transport.go:26 NewPipeTransport (ts#64818)
// NewPipeTransport creates a new pipe transport.
// On Unix, path must not exist and is created as a private directory containing "socket".
// On Windows, path is the named pipe path.
pub fn new_pipe_transport(path: &str) -> Result<PipeTransport, GoError> {
    let (listener, cleanup) = new_pipe_listener(path)?;
    Ok(PipeTransport {
        listener,
        cleanup,
        closing: Mutex::new(()),
    })
}

// Go: ipc/transport.go:38 NewPrivatePipeTransport (ts#64818)
// NewPrivatePipeTransport creates a transport at a private, generated path.
pub fn new_private_pipe_transport(name: &str) -> Result<PipeTransport, GoError> {
    let (listener, cleanup) = new_private_pipe_listener(name)?;
    Ok(PipeTransport {
        listener,
        cleanup,
        closing: Mutex::new(()),
    })
}

// PORT: the Go methods are also inherent methods, so callers need not
// import `Transport`.
impl PipeTransport {
    // Go: ipc/transport.go:50 Accept
    // Accept implements Transport.
    pub fn accept(&self) -> Result<Arc<dyn ReadWriteCloser>, GoError> {
        self.listener.accept()
    }

    // Go: ipc/transport.go:55 Close (ts#64818)
    // Close implements Transport.
    // The cleanup runs only on the first close: a later close fails with
    // `net.ErrClosed` and leaves what another transport made at the path.
    pub fn close(&self) -> Result<(), GoError> {
        let _closing = lock(&self.closing);
        let close_err = self.listener.close().err();
        let Some(cleanup) = &self.cleanup else {
            return close_err.map_or(Ok(()), Err);
        };
        if let Some(close_err) = close_err.as_ref()
            && errors::is(close_err, &ERR_NET_CLOSED)
        {
            return Err(close_err.clone());
        }
        errors::join([close_err, cleanup().err()]).map_or(Ok(()), Err)
    }

    // Go: ipc/transport.go:64 Path
    // Path returns the path of the pipe/socket.
    pub fn path(&self) -> String {
        self.listener.addr()
    }
}

impl Transport for PipeTransport {
    fn accept(&mut self) -> Result<Arc<dyn ReadWriteCloser>, GoError> {
        PipeTransport::accept(self)
    }

    fn close(&mut self) -> Result<(), GoError> {
        PipeTransport::close(self)
    }
}

// Go: ipc/transport.go:70 StdioTransport
// StdioTransport wraps stdin/stdout as a single connection transport.
// It only accepts one connection.
// PORT: Go `io.ReadCloser` / `io.WriteCloser` are boxed `Read` / `Write`
// values; a nil one is `None`. Accept moves them into the connection
// (`used` already stops a second Accept).
pub struct StdioTransport {
    stdin: Option<Box<dyn Read + Send>>,
    stdout: Option<Box<dyn Write + Send>>,
    used: bool,
}

// Go: ipc/transport.go:77 NewStdioTransport
// NewStdioTransport creates a transport using the given stdin/stdout.
pub fn new_stdio_transport(
    stdin: Option<Box<dyn Read + Send>>,
    stdout: Option<Box<dyn Write + Send>>,
) -> StdioTransport {
    StdioTransport {
        stdin,
        stdout,
        used: false,
    }
}

impl StdioTransport {
    // Go: ipc/transport.go:85 Accept
    // Accept implements Transport.
    pub fn accept(&mut self) -> Result<Arc<dyn ReadWriteCloser>, GoError> {
        if self.used {
            return Err(errors::EOF.clone());
        }
        self.used = true;
        Ok(Arc::new(StdioConn {
            stdin: StdioIn::new(self.stdin.take()),
            stdout: Mutex::new(StdioFile::new(self.stdout.take())),
        }))
    }

    // Go: ipc/transport.go:99 Close
    // Close implements Transport.
    pub fn close(&mut self) -> Result<(), GoError> {
        Ok(())
    }
}

impl Transport for StdioTransport {
    fn accept(&mut self) -> Result<Arc<dyn ReadWriteCloser>, GoError> {
        StdioTransport::accept(self)
    }

    fn close(&mut self) -> Result<(), GoError> {
        StdioTransport::close(self)
    }
}

// Go: ipc/transport.go:103 stdioConn
// PORT: Go embeds the reader and writer; here each sits behind a mutex so
// the connection can be shared (`ReadWriteCloser` takes `&self`).
struct StdioConn {
    stdin: StdioIn,
    stdout: Mutex<StdioFile<Box<dyn Write + Send>>>,
}

/// The stdin of a `StdioConn`. Go's `os.Stdin` is a blocking file (Go
/// polls only a file that is already non-blocking: os/file_unix.go
/// newFile). Its `Close` does not wait for a `Read` on another goroutine
/// (internal/poll/fd_unix.go `FD.Close`: no wait when `isBlocking`): it
/// marks the file closed at once, the pending read still returns what it
/// reads, a later read fails, and the descriptor closes when that read
/// ends. `AsyncConn::read_on_thread` reads on a thread that holds `file`
/// while it reads, so `close` sets `closed` and does not wait for `file`:
/// a request error (Go conn_async.go:102) closes the connection on the
/// dispatch thread while the reader thread waits for stdin.
struct StdioIn {
    file: Mutex<StdioFile<Box<dyn Read + Send>>>,
    closed: AtomicBool,
}

impl StdioIn {
    fn new(file: Option<Box<dyn Read + Send>>) -> StdioIn {
        StdioIn {
            file: Mutex::new(StdioFile::new(file)),
            closed: AtomicBool::new(false),
        }
    }

    fn read(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut file = lock(&self.file);
        let result = if self.closed.load(Ordering::SeqCst) {
            // Nil is never closed: its `close` panics.
            Err(already_closed("read", STDIN_NAME))
        } else {
            file.file("read", STDIN_NAME)
                .and_then(|file| file.read(buf))
        };
        // Go: the last reference closes the descriptor. A `close` while
        // this read held `file` left that to this read.
        if self.closed.load(Ordering::SeqCst) {
            *file = StdioFile::Closed;
        }
        result
    }

    fn close(&self) -> Result<(), GoError> {
        let file = match self.file.try_lock() {
            Ok(file) => Some(file),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        match file {
            // Go `f.Close()`: a nil file panics, and an open file closes.
            Some(mut file) if !self.closed.load(Ordering::SeqCst) => {
                let result = file.close(STDIN_NAME);
                self.closed.store(true, Ordering::SeqCst);
                result
            }
            // A read holds the file. It is not nil (a read of a nil file
            // panics at once), and the read drops it when it ends.
            None if !self.closed.swap(true, Ordering::SeqCst) => Ok(()),
            _ => Err(errors::new(format!(
                "close {STDIN_NAME}: file already closed"
            ))),
        }
    }
}

/// One file of a `StdioConn`: Go's nil interface, an open file, or a file
/// after `Close`. Go reads, writes or closes a nil one and panics with a nil
/// dereference; a closed `*os.File` gives an error.
/// PORT: the error texts name the files that cmd/tsc passes (`os.Stdin`
/// and `os.Stdout`); the port's handles carry no name.
enum StdioFile<T> {
    Nil,
    Open(T),
    Closed,
}

impl<T> StdioFile<T> {
    fn new(file: Option<T>) -> StdioFile<T> {
        file.map_or(StdioFile::Nil, StdioFile::Open)
    }

    // The file for Go `f.Read` / `f.Write`: `op` is "read" or "write"
    // (the text of os.File `wrapErr(op, ErrClosed)`).
    fn file(&mut self, op: &str, name: &str) -> std::io::Result<&mut T> {
        match self {
            // Go loads `Read` or `Write` from the method table of the nil `io.Reader` or
            // `io.Writer`: addr=0x18.
            StdioFile::Nil => crate::core::go_nil_dereference_at(0x18),
            StdioFile::Open(file) => Ok(file),
            StdioFile::Closed => Err(already_closed(op, name)),
        }
    }

    // Go `f.Close()`. The port drops the handle; dropping `std::io::Stdin`
    // or `Stdout` leaves the process stream open and reports no error.
    fn close(&mut self, name: &str) -> Result<(), GoError> {
        match self {
            // Go loads `Close` from the method table of the nil `io.ReadCloser` or
            // `io.WriteCloser`: addr=0x18 (transport.go:111, :112 at 3e9236361fa9).
            StdioFile::Nil => crate::core::go_nil_dereference_at(0x18),
            StdioFile::Open(_) => {
                *self = StdioFile::Closed;
                Ok(())
            }
            StdioFile::Closed => Err(errors::new(format!("close {name}: file already closed"))),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// The text of os.File `wrapErr(op, ErrClosed)`.
fn already_closed(op: &str, name: &str) -> std::io::Error {
    std::io::Error::other(format!("{op} {name}: file already closed"))
}

const STDIN_NAME: &str = "/dev/stdin";
const STDOUT_NAME: &str = "/dev/stdout";

impl ReadWriteCloser for StdioConn {
    fn read(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stdin.read(buf)
    }

    fn write(&self, buf: &[u8]) -> std::io::Result<usize> {
        lock(&self.stdout).file("write", STDOUT_NAME)?.write(buf)
    }

    // PORT: Go's `stdioConn` has no flush; its files have no buffer. The
    // port's protocol writer flushes after each message, so a nil or closed
    // stdout flushes nothing (the write before it reports the error).
    fn flush(&self) -> std::io::Result<()> {
        match &mut *lock(&self.stdout) {
            StdioFile::Open(stdout) => stdout.flush(),
            StdioFile::Nil | StdioFile::Closed => Ok(()),
        }
    }

    // Go: ipc/transport.go:110 Close
    fn close(&self) -> Result<(), GoError> {
        let err1 = self.stdin.close();
        let err2 = lock(&self.stdout).close(STDOUT_NAME);
        err1?;
        err2
    }
}

#[cfg(unix)]
use crate::ipc::transport_unix::{new_pipe_listener, new_private_pipe_listener};

// PORT: not in Go. wasm has no sockets or named pipes, so `--pipe` fails
// with this error (see crates/ts_wasm).
#[cfg(target_family = "wasm")]
pub fn new_pipe_listener(path: &str) -> Result<PipeListener, GoError> {
    Err(errors::new(format!(
        "listen {path}: pipes are not supported on wasm"
    )))
}

// PORT: not in Go (ts#64818). As `new_pipe_listener` on wasm.
#[cfg(target_family = "wasm")]
pub fn new_private_pipe_listener(name: &str) -> Result<PipeListener, GoError> {
    new_pipe_listener(&generate_pipe_path(name))
}

// PORT: not in Go. A wasm build has no pipe paths; the listener above
// rejects any path.
#[cfg(target_family = "wasm")]
pub fn generate_pipe_path(name: &str) -> String {
    name.to_string()
}

// ---------------------------------------------------------------------------
// transport_windows.go (//go:build windows)
// ---------------------------------------------------------------------------

// Go: ipc/transport_windows.go:14 newPipeListener (ts#64818)
// newPipeListener creates a Windows named pipe listener.
// PORT divergence (ts#64818): Go gives the pipe the security descriptor
// `D:P(A;;GA;;;<SID of the process user>)` (only that user has access) and
// fails with "get pipe owner SID: ..." when it cannot read the user. miow's
// builder has no security attributes, and the Win32 calls need `unsafe`
// (D-W1), so the pipe keeps the default descriptor. The cleanup is nil, as
// in Go.
// PORT: Go `winio.ListenPipe` makes a first pipe handle that
// reserves the name and a new pipe instance for each `Accept`. The port uses
// miow's safe `NamedPipe` (no `unsafe`, D-W1): the listener keeps the pipe
// instance that the next `Accept` connects, and makes the next one after a
// client connects. Both reject remote clients and allow any number of
// instances. The failure text is winio's `open <path>: <system message>`.
// PORT divergence: winio's buffer sizes are 0; these are miow's 64 KiB,
// because `--api` reads and writes its connection on one thread (Go uses
// overlapped I/O on goroutines). An API session of the LSP server reads on
// its `api-reader` thread and writes on the dispatch thread
// (`lsp/server.rs` `start_api_reader`). miow opens the pipe with
// `FILE_FLAG_OVERLAPPED` and each read and write waits on its own thread's
// event, so a read that waits does not hold a write on another thread.
// PORT divergence: `Close` does not end an `Accept` that waits on another
// thread (winio's does). The LSP server's `stop` closes the transport and
// does not wait for its `api-accept` thread: a client that connects later
// is closed, and without one the process exit ends the wait.
#[cfg(windows)]
pub fn new_pipe_listener(path: &str) -> Result<PipeListener, GoError> {
    let first = new_pipe_instance(path, true)
        .map_err(|err| errors::new(format!("open {path}: {}", windows_error_text(&err))))?;
    let listener: Box<dyn NetListener> = Box::new(WindowsPipeListener {
        state: Mutex::new(WindowsPipeListenerState {
            closed: false,
            waiting: Some(first),
        }),
        path: path.to_string(),
    });
    Ok((listener, None))
}

// Go: ipc/transport_windows.go:25 newPrivatePipeListener (ts#64818)
#[cfg(windows)]
pub fn new_private_pipe_listener(name: &str) -> Result<PipeListener, GoError> {
    new_pipe_listener(&generate_pipe_path(name))
}

/// One server instance of the named pipe `path`: duplex, byte mode, local
/// clients only. `first` fails when the name exists.
#[cfg(windows)]
fn new_pipe_instance(path: &str, first: bool) -> std::io::Result<miow::pipe::NamedPipe> {
    miow::pipe::NamedPipeBuilder::new(path)
        .first(first)
        .inbound(true)
        .outbound(true)
        .accept_remote(false)
        .max_instances(255)
        .create()
}

/// Go `windows.Errno.Error()`: the system message, which is Rust's text
/// without its " (os error N)".
#[cfg(windows)]
fn windows_error_text(err: &std::io::Error) -> String {
    let text = err.to_string();
    match err.raw_os_error() {
        Some(code) => text
            .strip_suffix(&format!(" (os error {code})"))
            .unwrap_or(&text)
            .to_string(),
        None => text,
    }
}

/// Go winio `*win32PipeListener`.
#[cfg(windows)]
struct WindowsPipeListener {
    state: Mutex<WindowsPipeListenerState>,
    path: String,
}

#[cfg(windows)]
struct WindowsPipeListenerState {
    closed: bool,
    /// The instance that the next `Accept` connects.
    waiting: Option<miow::pipe::NamedPipe>,
}

#[cfg(windows)]
impl NetListener for WindowsPipeListener {
    // Go winio win32PipeListener.Accept
    // PORT: winio makes the instance and waits for a client on its listener
    // goroutine; a client that connected and closed at once
    // (`ERROR_NO_DATA`) is skipped. Here the waiting instance is taken, so
    // the lock is not held while it waits.
    fn accept(&self) -> Result<Arc<dyn ReadWriteCloser>, GoError> {
        const ERROR_NO_DATA: i32 = 232;
        let pipe = {
            let mut state = lock(&self.state);
            if state.closed {
                // Go winio `ErrPipeListenerClosed` is `net.ErrClosed`.
                return Err(ERR_NET_CLOSED.clone());
            }
            match state.waiting.take() {
                Some(pipe) => pipe,
                None => new_pipe_instance(&self.path, false)
                    .map_err(|err| errors::new(windows_error_text(&err)))?,
            }
        };
        loop {
            match pipe.connect() {
                Ok(()) => break,
                Err(err) if err.raw_os_error() == Some(ERROR_NO_DATA) => {
                    let _ = pipe.disconnect();
                }
                Err(err) => return Err(errors::new(windows_error_text(&err))),
            }
        }
        let mut state = lock(&self.state);
        if !state.closed {
            state.waiting = new_pipe_instance(&self.path, false).ok();
        }
        Ok(Arc::new(WindowsPipeConn {
            pipe: Mutex::new(Some(Arc::new(pipe))),
        }))
    }

    // Go winio win32PipeListener.Close: never fails, also when called again.
    fn close(&self) -> Result<(), GoError> {
        let mut state = lock(&self.state);
        state.closed = true;
        state.waiting = None;
        Ok(())
    }

    // Go `l.Addr().String()`: the pipe path.
    fn addr(&self) -> String {
        self.path.clone()
    }
}

/// Go winio `*win32Pipe`, a connected server instance.
/// PORT: `pipe` is `None` after `Close`, which closes the handle once a read
/// or write that runs on another thread ends (that call keeps its own
/// reference). As on Unix (`transport_unix.rs`), a read after `Close` is the
/// end of the stream and a write fails.
#[cfg(windows)]
struct WindowsPipeConn {
    pipe: Mutex<Option<Arc<miow::pipe::NamedPipe>>>,
}

#[cfg(windows)]
impl ReadWriteCloser for WindowsPipeConn {
    fn read(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        let Some(pipe) = lock(&self.pipe).clone() else {
            return Ok(0);
        };
        match (&*pipe).read(buf) {
            // The client closed its end: Go's winio reads `io.EOF`.
            Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(0),
            result => result,
        }
    }

    fn write(&self, buf: &[u8]) -> std::io::Result<usize> {
        let Some(pipe) = lock(&self.pipe).clone() else {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        };
        (&*pipe).write(buf)
    }

    // PORT: Go's pipe has no buffer to flush. miow's `flush`
    // (FlushFileBuffers) would wait until the client reads everything.
    fn flush(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn close(&self) -> Result<(), GoError> {
        drop(lock(&self.pipe).take());
        Ok(())
    }
}

// Go: ipc/transport_windows.go:30 GeneratePipePath
// GeneratePipePath returns a platform-appropriate pipe path for the given name.
#[cfg(windows)]
pub fn generate_pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    // PORT: no Go test. It checks what Go-B's `stdioConn` does (a Go test
    // run against pin 16c25522e123): a nil file panics with a nil
    // dereference, and after Close, `os.Stdin` and `os.Stdout` give "file
    // already closed".
    #[test]
    fn stdio_conn_nil_and_closed_files() {
        let nil_text = |f: &dyn Fn()| {
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .expect_err("a nil file panics");
            payload
                .downcast_ref::<crate::core::GoPanic>()
                .map(|panic| panic.message.clone())
        };
        let nil_deref =
            Some("runtime error: invalid memory address or nil pointer dereference".to_string());
        let conn = new_stdio_transport(None, None).accept().expect("accept");
        assert_eq!(nil_text(&|| drop(conn.read(&mut [0; 8]))), nil_deref);
        assert_eq!(nil_text(&|| drop(conn.write(b"x"))), nil_deref);
        assert_eq!(nil_text(&|| drop(conn.close())), nil_deref);

        let conn = new_stdio_transport(
            Some(Box::new(std::io::empty())),
            Some(Box::new(std::io::sink())),
        )
        .accept()
        .expect("accept");
        assert!(conn.close().is_ok());
        let err = conn.read(&mut [0; 8]).expect_err("read after close");
        assert_eq!(err.to_string(), "read /dev/stdin: file already closed");
        let err = conn.write(b"x").expect_err("write after close");
        assert_eq!(err.to_string(), "write /dev/stdout: file already closed");
        let err = conn.close().expect_err("close again");
        assert_eq!(err.error(), "close /dev/stdin: file already closed");
    }

    // PORT: no Go test. Go's `Close` of a blocking `os.Stdin` does not wait
    // for a read on another goroutine (internal/poll/fd_unix.go FD.Close).
    // The read returns what it reads, a later read fails, and the
    // descriptor closes when the read ends (the writer then gets EPIPE).
    #[test]
    fn stdio_close_does_not_wait_for_a_read() {
        use goport_cell::channel as mpsc;
        use std::time::Duration;

        // A child that another test spawns would keep the read end open.
        let _spawn = SPAWN_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Tells the test when the read of the pipe starts.
        struct Entered(std::io::PipeReader, mpsc::Sender<()>);
        impl Read for Entered {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let _ = self.1.send(());
                self.0.read(buf)
            }
        }

        let (reader, mut writer) = std::io::pipe().expect("pipe");
        let (entered_tx, entered) = mpsc::channel();
        let conn = new_stdio_transport(
            Some(Box::new(Entered(reader, entered_tx))),
            Some(Box::new(std::io::sink())),
        )
        .accept()
        .expect("accept");
        let read_conn = conn.clone();
        let read = std::thread::spawn(move || {
            let mut buf = [0; 8];
            let n = read_conn.read(&mut buf).expect("the pending read");
            (
                buf[..n].to_vec(),
                read_conn.read(&mut buf).map_err(|e| e.to_string()),
            )
        });
        entered.recv().expect("the read starts");

        let (closed_tx, closed) = mpsc::channel();
        let close_conn = conn.clone();
        std::thread::spawn(move || closed_tx.send(close_conn.close().is_ok()));
        let close_result = closed.recv_timeout(Duration::from_secs(10));
        writer.write_all(b"abc").expect("write to the reader");
        assert_eq!(close_result, Ok(true), "close waited for the read");

        let (data, next) = read.join().expect("the read thread");
        assert_eq!(data, b"abc");
        assert_eq!(
            next,
            Err("read /dev/stdin: file already closed".to_string())
        );
        let err = writer.write_all(b"x").expect_err("the read end is closed");
        assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
    }
}
