//! Go `cmd/tsc/isprocessalive_windows.go` (`//go:build windows`; the module
//! is declared under `#[cfg(windows)]`).

// Go: cmd/tsc/isprocessalive_windows.go:7 processAliveSupported
pub const PROCESS_ALIVE_SUPPORTED: bool = true;

// Go: cmd/tsc/isprocessalive_windows.go:13 isProcessAlive
// isProcessAlive checks if a process with the given PID is still running.
// PORT: the system calls are in goport_cell.
pub fn is_process_alive(pid: i32) -> bool {
    goport_cell::windows::is_process_alive(pid.cast_unsigned())
}
