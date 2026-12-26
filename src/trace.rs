//! Opt-in native boundary diagnostics, with no SQL statements or data values.
//! Each native invocation has an entry marker and a return marker. The last
//! unmatched entry identifies the call in progress if PASE terminates the
//! process before it returns a SQLRETURN. This does not catch native signals
//! or guarantee recovery; it only makes the failing stage observable.
use std::{fmt, io::{self, Write}, sync::OnceLock};

/// Cache whether DB2UTIL_TRACE is exactly "1" on first use.
/// The process does not re-read the environment on every fetched column.
fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("DB2UTIL_TRACE")
        .map_or(false, |value| value == "1"))
}

/// Write and immediately flush a trace line to stderr when enabled.
/// Tracing is best-effort: a trace I/O failure must not replace a SQL result.
pub(crate) fn log(message: fmt::Arguments<'_>) {
    if enabled() {
        let mut err = io::stderr().lock();
        let _ = writeln!(err, "[db2util-rs trace] {message}");
        // Ensure the entry marker is emitted even when a native call never returns.
        let _ = err.flush();
    }
}

/// Invoke a closure exactly once and return its original result unchanged.
///
/// The name must describe the call without including SQL, credentials,
/// parameter values or result data. Both markers are flushed; if the closure
/// never returns, the entry marker remains available for troubleshooting.
#[cfg(any(feature = "native", test))]
pub(crate) fn call<T: fmt::Debug>(name: impl fmt::Display, invoke: impl FnOnce() -> T) -> T {
    log(format_args!("-> {name}"));
    let rc = invoke();
    log(format_args!("<- {name}: rc={rc:?}"));
    rc
}

#[cfg(test)]
mod tests {
    #[test]
    /// Tracing must not repeat, suppress or modify the wrapped invocation.
    fn invokes_exactly_once_and_preserves_return() {
        let mut invocations = 0;
        let rc = super::call("test", || { invocations += 1; -7 });
        assert_eq!(rc, -7);
        assert_eq!(invocations, 1);
    }
}
