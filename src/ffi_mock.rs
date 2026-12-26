//! Test-only Rust simulation of the subset of IBM i CLI used by this program.
//! It validates wrapper behavior and deferred-pointer lifetimes, not the
//! actual IBM i linker, platform calling convention or database semantics.
//!
//! Compiled only under cfg(all(test, not(feature = "native"))). Every
//! no_mangle extern "C" definition supplies exactly the linker symbol named
//! by ffi.rs. This lets tests exercise real pointer passing and wrapper
//! cleanup without IBM i native libraries; it is NOT a SQL engine.
//! The mock models the behavior expected by the wrapper and must not be
//! used as evidence that a new ABI signature works on actual PASE.
use super::*;
use std::{cell::RefCell, ffi::CStr, ptr};

#[derive(Clone, Copy)]
/// Retained native-style parameter data/indicator addresses for deferred use.
struct Bound {
    data: *const SQLCHAR,
    indicator: *const SQLINTEGER,
}

/// Per-test simulated handle state, attribute flags, bound parameter pointers,
/// cursor state, and switches for success/failure/character continuation.
struct State {
    handles: [bool; 4],
    connected: bool,
    fail_connect: bool,
    fail_bind: bool,
    ccsid: bool,
    got_server_mode: bool,
    got_null_len: bool,
    naming: Option<i32>,
    no_commit: bool,
    nparams: SQLSMALLINT,
    bound: [Option<Bound>; 32],
    fetched: bool,
    execute_seen: bool,
    cell_warning: bool,
    long_text: Option<Vec<u8>>,
    text_offset: usize,
    non_truncation_warning: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            handles: [false; 4], connected: false, fail_connect: false, fail_bind: false,
            ccsid: false, got_server_mode: false, got_null_len: false,
            naming: None, no_commit: false, nparams: 2, bound: [None; 32],
            fetched: false, execute_seen: false, cell_warning: false,
            long_text: None, text_offset: 0, non_truncation_warning: false,
        }
    }
}
// Rust's test runner can use multiple threads; independent state avoids
// cross-test handle collisions while exercising the same exported symbols.
thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }
/// Reset the current test thread to a new simulated database session.
pub fn reset() { STATE.with(|s| *s.borrow_mut() = State::default()); }
/// Force the next connection attempt to report SQL_ERROR.
pub fn fail_connect() { STATE.with(|s| s.borrow_mut().fail_connect = true); }
/// Inject a binding error to exercise partial-prepare cleanup.
pub fn fail_bind() { STATE.with(|s| s.borrow_mut().fail_bind = true); }
/// Inject a warning with an oversize claimed length and no valid payload.
pub fn cell_warning() { STATE.with(|s| s.borrow_mut().cell_warning = true); }
/// Replace the first test column with an arbitrary UTF-8 character value.
fn long_text(text: &str) { STATE.with(|s| s.borrow_mut().long_text = Some(text.as_bytes().to_vec())); }
/// Select a non-01004 diagnostic to test rejection of unrelated warnings.
fn non_truncation_warning() { STATE.with(|s| s.borrow_mut().non_truncation_warning = true); }
/// Check that no handles or connections remain in the simulated session.
pub fn all_closed() -> bool {
    STATE.with(|s| { let s = s.borrow(); !s.connected && !s.handles.iter().any(|b| *b) })
}
/// Return the naming attribute that the wrapper passed in.
pub fn naming() -> Option<i32> { STATE.with(|s| s.borrow().naming) }

/// Require the encoding override expected by the application (1208).
#[no_mangle]
pub unsafe extern "C" fn SQLOverrideCCSID400(ccsid: std::ffi::c_int) -> std::ffi::c_int {
    STATE.with(|s| { s.borrow_mut().ccsid = ccsid == 1208; });
    if ccsid == 1208 { 0 } else { -1 }
}
/// Model parent/child allocation and write an integer handle to the FFI output.
#[no_mangle]
pub unsafe extern "C" fn SQLAllocHandle(t: SQLSMALLINT, parent: SQLHANDLE, out: *mut SQLHANDLE) -> SQLRETURN {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !s.ccsid || !(1..=3).contains(&t) || parent != t as i32 - 1 || s.handles[t as usize] {
            return SQL_ERROR;
        }
        s.handles[t as usize] = true;
        *out = t as i32;
        SQL_SUCCESS
    })
}
/// Mark a handle released and clear retained addresses when STMT is freed.
#[no_mangle]
pub unsafe extern "C" fn SQLFreeHandle(t: SQLSMALLINT, h: SQLHANDLE) -> SQLRETURN {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if t as i32 != h || !(1..=3).contains(&h) { return SQL_ERROR; }
        s.handles[h as usize] = false;
        if t == SQL_HANDLE_STMT { s.bound = [None; 32]; }
        SQL_SUCCESS
    })
}
/// Verify by-reference integer environment attributes and expected values.
#[no_mangle]
pub unsafe extern "C" fn SQLSetEnvAttr(h: SQLHENV, attr: SQLINTEGER, p: SQLPOINTER, len: SQLINTEGER) -> SQLRETURN {
    if h != SQL_HANDLE_ENV as i32 || p.is_null() || len != 0 { return SQL_ERROR; }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match (attr, *p.cast::<SQLINTEGER>()) {
            (SQL_ATTR_SERVER_MODE, SQL_TRUE) => s.got_server_mode = true,
            (SQL_ATTR_INCLUDE_NULL_IN_LEN, SQL_FALSE) => s.got_null_len = true,
            _ => return SQL_ERROR,
        }
        SQL_SUCCESS
    })
}
/// Track naming and no-commit isolation settings.
#[no_mangle]
pub unsafe extern "C" fn SQLSetConnectAttr(h: SQLHDBC, attr: SQLINTEGER, p: SQLPOINTER, len: SQLINTEGER) -> SQLRETURN {
    if h != SQL_HANDLE_DBC as i32 || p.is_null() || len != 0 { return SQL_ERROR; }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match (attr, *p.cast::<SQLINTEGER>()) {
            (SQL_ATTR_DBC_SYS_NAMING, v @ (SQL_TRUE | SQL_FALSE)) => s.naming = Some(v),
            (SQL_ATTR_TXN_ISOLATION, SQL_TXN_NO_COMMIT) => s.no_commit = true,
            _ => return SQL_ERROR,
        }
        SQL_SUCCESS
    })
}
/// Require environment setup and the application's null local-login args.
#[no_mangle]
pub unsafe extern "C" fn SQLConnect(h: SQLHDBC, dsn: *mut SQLCHAR, dl: SQLSMALLINT,
    user: *mut SQLCHAR, ul: SQLSMALLINT, pass: *mut SQLCHAR, pl: SQLSMALLINT) -> SQLRETURN {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.fail_connect || !s.got_server_mode || !s.got_null_len ||
            h != SQL_HANDLE_DBC as i32 || !dsn.is_null() || !user.is_null() || !pass.is_null()
            || dl != 0 || ul != 0 || pl != 0 { return SQL_ERROR; }
        s.connected = true;
        SQL_SUCCESS
    })
}
/// Clear the simulated connected flag for the DBC.
#[no_mangle]
pub unsafe extern "C" fn SQLDisconnect(h: SQLHDBC) -> SQLRETURN {
    if h != SQL_HANDLE_DBC as i32 { return SQL_ERROR; }
    STATE.with(|s| s.borrow_mut().connected = false);
    SQL_SUCCESS
}
/// Validate nonempty NUL-terminated SQL input, without parsing SQL.
#[no_mangle]
pub unsafe extern "C" fn SQLPrepare(_: SQLHSTMT, sql: *mut SQLCHAR, len: SQLINTEGER) -> SQLRETURN {
    if sql.is_null() || len != SQL_NTS || CStr::from_ptr(sql).to_bytes().is_empty() { return SQL_ERROR; }
    SQL_SUCCESS
}
/// Return the fixed test scenario's parameter-marker count.
#[no_mangle]
pub unsafe extern "C" fn SQLNumParams(_: SQLHSTMT, count: *mut SQLSMALLINT) -> SQLRETURN {
    *count = STATE.with(|s| s.borrow().nparams);
    SQL_SUCCESS
}
/// Record native input pointers without reading deferred values yet.
#[no_mangle]
pub unsafe extern "C" fn SQLBindParameter(_: SQLHSTMT, index: SQLSMALLINT, io: SQLSMALLINT,
    c: SQLSMALLINT, t: SQLSMALLINT, precision: SQLINTEGER, _: SQLSMALLINT, data: SQLPOINTER,
    _: SQLINTEGER, ind: *mut SQLINTEGER) -> SQLRETURN {
    if !(1..=32).contains(&index) || io != SQL_PARAM_INPUT || c != SQL_C_CHAR || t != SQL_CHAR ||
        precision < 1 || data.is_null() || ind.is_null() { return SQL_ERROR; }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.fail_bind { return SQL_ERROR; }
        s.bound[index as usize - 1] = Some(Bound { data: data.cast(), indicator: ind });
        SQL_SUCCESS
    })
}
/// Dereference retained inputs at execution, validating string, NULL and
/// stable addresses rather than immediately copying during bind.
#[no_mangle]
pub unsafe extern "C" fn SQLExecute(_: SQLHSTMT) -> SQLRETURN {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let (Some(a), Some(b)) = (s.bound[0], s.bound[1]) else { return SQL_ERROR; };
        // Deferred input buffers must still be valid at execution time.
        if !s.no_commit || a.indicator == b.indicator || *a.indicator != SQL_NTS ||
            *b.indicator != SQL_NULL_DATA || CStr::from_ptr(a.data).to_bytes() != b"Jones" {
            return SQL_ERROR;
        }
        s.execute_seen = true;
        SQL_SUCCESS
    })
}
/// Model six result columns only after a successful execution.
#[no_mangle]
pub unsafe extern "C" fn SQLNumResultCols(_: SQLHSTMT, count: *mut SQLSMALLINT) -> SQLRETURN {
    if !STATE.with(|s| s.borrow().execute_seen) { return SQL_ERROR; }
    *count = 6;
    SQL_SUCCESS
}
// Fixed metadata covers character, decimal, binary, Boolean, NULL and UTF-8.
const COLS: [(&[u8], SQLSMALLINT); 6] = [
    (b"NAME", SQL_CHAR), (b"AMOUNT", SQL_DECIMAL), (b"BIN", SQL_VARBINARY),
    (b"FLAG", SQL_BOOLEAN), (b"NULLVAL", SQL_INTEGER), (b"UTF8", SQL_CHAR),
];
/// Write fixed column metadata through caller-provided output pointers.
#[no_mangle]
pub unsafe extern "C" fn SQLDescribeCol(_: SQLHSTMT, i: SQLSMALLINT, out: *mut SQLCHAR,
    cap: SQLSMALLINT, len: *mut SQLSMALLINT, t: *mut SQLSMALLINT, size: *mut SQLINTEGER,
    scale: *mut SQLSMALLINT, nullable: *mut SQLSMALLINT) -> SQLRETURN {
    let Some((name, kind)) = COLS.get((i as usize).wrapping_sub(1)) else { return SQL_ERROR; };
    if cap <= name.len() as i16 { return SQL_ERROR; }
    ptr::copy_nonoverlapping(name.as_ptr(), out.cast(), name.len());
    *out.add(name.len()) = 0;
    *len = name.len() as i16;
    *t = *kind;
    *size = 20;
    *scale = 2;
    *nullable = 1;
    SQL_SUCCESS
}
/// Provide one simulated result row, then signal no further rows.
#[no_mangle]
pub unsafe extern "C" fn SQLFetch(_: SQLHSTMT) -> SQLRETURN {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.fetched { SQL_NO_DATA_FOUND } else { s.fetched = true; SQL_SUCCESS }
    })
}
/// Enforce bounded transfer sizes and simulate native cell outcomes:
/// text/number/Boolean values, binary, SQL NULL, SQL_NTS and long text.
/// A long-text fixture models remaining lengths, full intermediate pieces
/// and the final NUL; deliberate warnings drive negative test cases.
#[no_mangle]
pub unsafe extern "C" fn SQLGetData(_: SQLHSTMT, i: SQLSMALLINT, t: SQLSMALLINT,
    buf: SQLPOINTER, cap: SQLINTEGER, ind: *mut SQLINTEGER) -> SQLRETURN {
    if cap <= 0 || (t == SQL_C_CHAR && cap > 4096) ||
        (t == SQL_C_BINARY && cap > 65536) { return SQL_ERROR; }
    if i == 5 { *ind = SQL_NULL_DATA; return SQL_SUCCESS; }
    // Mimic IBM i's documented piecewise character retrieval: full
    // nonterminal chunks, remaining bytes indicator, final NUL only.
    if i == 1 && STATE.with(|s| s.borrow().long_text.is_some()) {
        if t != SQL_C_CHAR { return SQL_ERROR; }
        return STATE.with(|s| {
            let mut s = s.borrow_mut();
            let offset = s.text_offset;
            let value = s.long_text.as_ref().unwrap();
            let remaining = &value[offset..];
            let n = remaining.len().min(cap as usize);
            let left = remaining.len();
            *ind = left as SQLINTEGER;
            ptr::copy_nonoverlapping(remaining.as_ptr(), buf.cast(), n);
            s.text_offset += n;
            if left >= cap as usize {
                SQL_SUCCESS_WITH_INFO
            } else {
                *buf.cast::<u8>().add(n) = 0;
                SQL_SUCCESS
            }
        });
    }
    if STATE.with(|s| s.borrow().cell_warning) {
        *ind = cap + 1;
        return SQL_SUCCESS_WITH_INFO;
    }
    let bytes: &[u8] = match i {
        1 => b"Jones   ", 2 => b"-.25", 3 => &[0, 255, 16],
        4 => b"1", 6 => "Café".as_bytes(), _ => return SQL_ERROR,
    };
    let is_binary = i == 3;
    if (is_binary && t != SQL_C_BINARY) || (!is_binary && t != SQL_C_CHAR) { return SQL_ERROR; }
    *ind = bytes.len() as i32;
    if bytes.len() >= cap as usize { return SQL_SUCCESS_WITH_INFO; }
    ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast(), bytes.len());
    if !is_binary { *buf.cast::<u8>().add(bytes.len()) = 0; }
    // Exercise both length indicators and SQL_NTS.
    if i == 6 { *ind = SQL_NTS; }
    SQL_SUCCESS
}
/// Return a fixed affected-row count for the wrapper test.
#[no_mangle]
pub unsafe extern "C" fn SQLRowCount(_: SQLHSTMT, count: *mut SQLINTEGER) -> SQLRETURN {
    *count = 42;
    SQL_SUCCESS
}
/// Return a synthetic diagnostic with either 01004 or the injected warning.
#[no_mangle]
pub unsafe extern "C" fn SQLGetDiagRec(_: SQLSMALLINT, _: SQLHANDLE, _: SQLSMALLINT,
    state: *mut SQLCHAR, code: *mut SQLINTEGER, msg: *mut SQLCHAR, cap: SQLSMALLINT,
    len: *mut SQLSMALLINT) -> SQLRETURN {
    let message = b"simulated CLI diagnostic";
    if cap <= message.len() as i16 { return SQL_ERROR; }
    let sqlstate = if STATE.with(|s| s.borrow().non_truncation_warning) { b"01000\0" } else { b"01004\0" };
    ptr::copy_nonoverlapping(sqlstate.as_ptr(), state.cast(), 6);
    *code = -999;
    ptr::copy_nonoverlapping(message.as_ptr(), msg.cast(), message.len());
    *msg.add(message.len()) = 0;
    *len = message.len() as i16;
    SQL_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{native::Db, format::Kind};

    /// Inputs expected by the fixed deferred-bind scenario.
    fn args() -> [Option<String>; 2] { [Some("Jones".into()), None] }
    /// Open a context with a small limit and prepare the two-parameter fixture.
    fn prepared() -> Db {
        let mut db = Db::open(true, 128).expect("open");
        db.prepare("values (?,?)", &args()).expect("prepare");
        db
    }

    #[test]
    /// Move the owner after bind, execute, read every category and clean up.
    fn native_calls_and_deferred_bind_buffers() {
        reset();
        let mut db = prepared(); // moves Db after bind; heap buffers remain stable
        assert_eq!(naming(), Some(SQL_TRUE));
        let cols = db.execute().unwrap();
        assert_eq!(cols.len(), 6);
        assert_eq!(cols[1].kind, Kind::Numeric);
        assert_eq!(cols[2].kind, Kind::Binary);
        assert_eq!(cols[3].kind, Kind::Bool);
        assert!(db.fetch().unwrap());
        let expected = [Some("Jones   "), Some("-.25"), Some("00FF10"), Some("1"), None, Some("Café")];
        for (i, col) in cols.iter().enumerate() {
            assert_eq!(db.get(i, col.kind).unwrap().as_deref(), expected[i]);
        }
        assert!(!db.fetch().unwrap());
        assert_eq!(db.row_count().unwrap(), 42);
        assert!(db.prepare("values (?,?)", &args()).is_err());
        drop(db);
        assert!(all_closed());
    }

    #[test]
    /// Failed open must include diagnostics and free previously allocated handles.
    fn connect_failure_diagnostics_and_cleanup() {
        reset();
        fail_connect();
        let err = Db::open(true, 128).err().unwrap();
        assert!(err.contains("SQLSTATE=01004"));
        assert!(err.contains("SQLCODE=-999"));
        assert!(all_closed());
    }

    #[test]
    /// Fail preparation safely for missing parameters or native bind errors.
    fn bind_failure_and_count_mismatch() {
        reset();
        {
            let mut db = Db::open(false, 128).unwrap();
            assert_eq!(naming(), Some(SQL_FALSE));
            assert!(db.prepare("values (?,?)", &[]).unwrap_err().contains("parameter count"));
        }
        assert!(all_closed());
        reset();
        {
            fail_bind();
            let mut db = Db::open(true, 128).unwrap();
            assert!(db.prepare("values (?,?)", &args()).unwrap_err().contains("SQLSTATE=01004"));
        }
        assert!(all_closed());
    }

    #[test]
    /// Oversize or otherwise invalid data may not be returned as success.
    fn truncation_is_error() {
        reset();
        let mut db = prepared();
        let cols = db.execute().unwrap();
        assert!(db.fetch().unwrap());
        cell_warning();
        assert!(db.get(0, cols[0].kind).unwrap_err().contains("SQLSTATE=01004"));
        drop(db);
        assert!(all_closed());
    }

    /// Prepare and position at the fixture's first row with a custom cell cap.
    fn prepared_with_limit(limit: usize) -> Db {
        let mut db = Db::open(true, limit).expect("open");
        db.prepare("values (?,?)", &args()).expect("prepare");
        db.execute().unwrap();
        assert!(db.fetch().unwrap());
        db
    }

    #[test]
    /// Regression for the PASE failure: large total limit must not produce
    /// a large text transfer, including after binary retrieval.
    fn default_large_cell_limit_uses_bounded_native_buffer() {
        reset();
        let mut db = prepared_with_limit(16 * 1024 * 1024);
        assert_eq!(db.get(0, Kind::Text).unwrap().as_deref(), Some("Jones   "));
        assert_eq!(db.get(2, Kind::Binary).unwrap().as_deref(), Some("00FF10"));
        // Text calls remain bounded even after the larger binary buffer is used.
        assert_eq!(db.get(5, Kind::Text).unwrap().as_deref(), Some("Café"));
        drop(db);
        assert!(all_closed());
    }

    #[test]
    /// Assemble multiple pieces before decoding a split UTF-8 character.
    fn long_character_value_spans_utf8_boundary() {
        reset();
        let text = "a".repeat(4095) + "é" + &"z".repeat(5000);
        long_text(&text);
        let mut db = prepared_with_limit(16000);
        assert_eq!(db.get(0, Kind::Text).unwrap().as_deref(), Some(text.as_str()));
        assert_eq!(db.get(1, Kind::Numeric).unwrap().as_deref(), Some("-.25"));
        drop(db);
        assert!(all_closed());
    }

    #[test]
    /// Check exact-limit text when data occupies a whole intermediate chunk.
    fn exact_chunk_boundary_at_cell_limit() {
        reset();
        let text = "x".repeat(4096);
        long_text(&text);
        let mut db = prepared_with_limit(4096);
        assert_eq!(db.get(0, Kind::Text).unwrap().as_deref(), Some(text.as_str()));
    }

    #[test]
    /// Reject data exceeding the logical cell limit with a useful diagnostic.
    fn long_character_value_exceeding_cell_limit_fails() {
        reset();
        long_text(&"x".repeat(8193));
        let mut db = prepared_with_limit(8192);
        let err = db.get(0, Kind::Text).unwrap_err();
        assert!(err.contains("--max-cell-bytes"));
        assert!(err.contains("SQLSTATE=01004"));
    }

    #[test]
    /// Only SQLSTATE 01004 with valid remaining lengths permits continuation.
    fn unexpected_cli_warning_is_not_treated_as_continuation() {
        reset();
        long_text(&"x".repeat(5000));
        non_truncation_warning();
        let mut db = prepared_with_limit(8192);
        let err = db.get(0, Kind::Text).unwrap_err();
        assert!(err.contains("SQLSTATE=01000"));
    }

    #[test]
    /// Guard Rust aliases and selected constants against accidental ODBC-style
    /// substitution. This cannot certify the ABI of the external library.
    fn documented_abi_widths_and_type_codes() {
        assert_eq!(std::mem::size_of::<SQLSMALLINT>(), 2);
        assert_eq!(std::mem::size_of::<SQLINTEGER>(), 4);
        assert_eq!(std::mem::size_of::<SQLHANDLE>(), 4);
        assert_eq!(std::mem::size_of::<SQLRETURN>(), 4);
        assert_eq!(std::mem::size_of::<SQLPOINTER>(), std::mem::size_of::<usize>());
        assert_eq!(SQL_BIGINT, 19);
        assert_eq!(SQL_DECFLOAT, -360);
        assert_eq!(SQL_BOOLEAN, 16);
    }
}
