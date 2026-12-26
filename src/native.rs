//! Ownership-aware Rust wrapper around direct libdb400 FFI calls.
//!
//! This is the sole production module that performs unsafe Db2 CLI calls.
//! It converts CLI return codes and C-style buffers into Rust Results and
//! owned strings, so CLI parsing and formatting do not manipulate pointers.
//!
//! A Db context owns a hierarchy ENV -> DBC -> STMT and supports one prepared
//! statement. Open initializes the handles in that order; Drop releases them
//! in reverse order, including on a returned Rust error. Input parameter
//! storage remains stable until the statement is released.
//!
//! # Native transfer versus value size
//!
//! Each call to SQLGetData uses <= 4 KiB for character output (or <= 64 KiB
//! for binary), even when the configured cell limit is 16 MiB or larger.
//! The size distinction is important: a previous version passed 16 MiB + 1
//! to the native CLI and terminated inside the first SQLGetData call on PASE.
//! Character continuations are accepted only with a known truncation warning
//! and consistent remaining lengths. Never treat incomplete data as success.
use crate::ffi::*;
use crate::trace;
use crate::format::{hex, Column, Kind};
use std::{ffi::CString, io, marker::PhantomData, ptr, rc::Rc, str};

// Capacities are in bytes. SQLDescribeCol and SQLGetDiagRec accept signed
// 16-bit lengths, so keep their buffers within the SQLSMALLINT range.
const NAME_LEN: usize = 1024;
const ERR_LEN: usize = 4096;
// Application-enforced parameter limit; keep in sync with main.rs.
const MAX_PARAMS: usize = 32;
// Bound the PASE/ILE call's transfer size independently of the user's
// overall cell-size limit. The 0.2.2 trace terminated at 16 MiB + 1.
const TEXT_GET_DATA_BYTES: usize = 4096;
// Binary piecewise retrieval is not promised by IBM i's SQLGetCol docs.
// Permit ordinary binary/VARBINARY data in one bounded call instead.
const BINARY_GET_DATA_BYTES: usize = 64 * 1024;

/// General CLI success predicate for setup, execute and metadata counts.
/// Fetch, describe, and cell retrieval apply stricter warning policies below.
fn success(rc: SQLRETURN) -> bool {
    rc == SQL_SUCCESS || rc == SQL_SUCCESS_WITH_INFO
}

/// Locate a C-string terminator without reading beyond the Rust slice.
/// Return the slice length if no terminator exists; the caller validates it.
fn nul_end(bytes: &[u8]) -> usize {
    bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())
}

/// Owned first diagnostic record. SQLSTATE is a five-character code,
/// SQLCODE is a native signed integer, and message is decoded lossily
/// because reporting an error must not fail merely due to invalid UTF-8.
struct Diagnostic {
    state: String,
    code: SQLINTEGER,
    message: String,
}
impl Diagnostic {
    /// Prefix native error details with the application call/stage name.
    fn describe(&self, stage: &str) -> String {
        format!("{stage}: {} SQLSTATE={} SQLCODE={}", self.message, self.state, self.code)
    }
}

/// Retrieve diagnostic record 1 from a non-null handle of the given kind.
///
/// The SQLGetDiagRec output buffers and length indicators are owned by
/// this function and live through the synchronous native call. Returns None
/// if there is no usable record; does not iterate additional records.
fn diagnostic_record(kind: SQLSMALLINT, handle: SQLHANDLE) -> Option<Diagnostic> {
    let mut state = [0u8; 6];
    let mut code: SQLINTEGER = 0;
    let mut message = [0u8; ERR_LEN];
    let mut length: SQLSMALLINT = 0;
    if handle != SQL_NULL_HANDLE {
        // All output pointers target writable, appropriately sized storage.
        let drc = trace::call("SQLGetDiagRec", || unsafe { SQLGetDiagRec(kind, handle, 1, state.as_mut_ptr().cast(), &mut code,
                message.as_mut_ptr().cast(), ERR_LEN as SQLSMALLINT, &mut length) });
        if success(drc) {
            return Some(Diagnostic {
                state: String::from_utf8_lossy(&state[..nul_end(&state)]).into_owned(),
                message: String::from_utf8_lossy(&message[..nul_end(&message)]).into_owned(),
                code,
            });
        }
    }
    None
}

/// Produce a useful error even when the driver cannot supply a record.
fn diagnostic(stage: &str, kind: SQLSMALLINT, handle: SQLHANDLE, rc: SQLRETURN) -> String {
    diagnostic_record(kind, handle)
        .map(|d| d.describe(stage))
        .unwrap_or_else(|| format!("{stage} failed (CLI return {rc})"))
}

/// Turn general SQL_SUCCESS/SQL_SUCCESS_WITH_INFO into Rust Ok, otherwise
/// obtain diagnostics from the specified handle.
fn check(stage: &str, kind: SQLSMALLINT, handle: SQLHANDLE, rc: SQLRETURN) -> Result<(), String> {
    if success(rc) { Ok(()) } else { Err(diagnostic(stage, kind, handle, rc)) }
}

/// Map the SQLDescribeCol type ID to the formatter's coarse category.
/// Unrecognized types are attempted as text. Numeric types are requested
/// as character data to preserve exact Db2 decimal digits.
fn kind_of(t: SQLSMALLINT) -> Kind {
    match t {
        SQL_SMALLINT | SQL_INTEGER | SQL_BIGINT | SQL_TINYINT |
        SQL_DECIMAL | SQL_NUMERIC | SQL_REAL | SQL_FLOAT | SQL_DOUBLE |
        SQL_DECFLOAT => Kind::Numeric,
        SQL_BINARY | SQL_VARBINARY | SQL_BLOB => Kind::Binary,
        SQL_BOOLEAN => Kind::Bool,
        _ => Kind::Text,
    }
}

/// One bound input parameter. Its indicator and data allocation are kept
/// alive together for the entire native statement lifetime.
struct Param {
    // The CLI can hold these pointers until SQLFreeHandle(STMT).
    // The entire vector is allocated before binding; it is never resized.
    // NUL-terminated string bytes or one-byte placeholder for SQL NULL.
    value: Vec<u8>,
    // SQL_NTS for a string; SQL_NULL_DATA for SQL NULL (not an empty string).
    indicator: SQLINTEGER,
}

/// Single-threaded owner of native Db2 CLI resources and bound storage.
///
/// Invariants: each successfully allocated handle has one owner; a connected
/// DBC has an ENV; a statement has a DBC; bound parameter addresses are stable.
/// Rust's Drop provides best-effort cleanup for normal returns/errors, not
/// protection from a native process signal. The context must not move between
/// threads or be accessed concurrently.
pub struct Db {
    // Handle values are 32-bit integers, not PASE machine pointers.
    env: SQLHENV,
    dbc: SQLHDBC,
    stmt: SQLHSTMT,
    // Set only after successful SQLConnect; controls whether to disconnect.
    connected: bool,
    // One attempted prepare per Db. Prevents rebind from invalidating
    // pointers that a native statement may have retained.
    attempted_prepare: bool,
    // Owned contiguous parameter records, allocated before the bind loop.
    params: Vec<Param>,
    // Reusable native transfer buffer; grows only as needed for binary.
    buffer: Vec<u8>,
    // Overall raw value size, independent of the per-call transfer limit.
    max_cell_bytes: usize,
    // Rc<()> is neither Send nor Sync. PhantomData enforces that property
    // at compile time without allocating an Rc at runtime.
    _not_send_or_sync: PhantomData<Rc<()>>,
}

/// Reverse the allocation order: free STMT, disconnect DBC, free DBC, free ENV.
/// Non-null handles allocated before a failed open are cleaned up as well.
/// Return codes are traced but not returned: Drop cannot report a Result.
impl Drop for Db {
    fn drop(&mut self) {
        // Parameter buffers remain allocated until after Drop finishes.
        // No DB call uses another thread; SQLFreeHandle precedes disconnect.
        if self.stmt != SQL_NULL_HANDLE {
            trace::call("SQLFreeHandle(STMT)", || unsafe { SQLFreeHandle(SQL_HANDLE_STMT, self.stmt) });
        }
        if self.connected {
            trace::call("SQLDisconnect", || unsafe { SQLDisconnect(self.dbc) });
        }
        if self.dbc != SQL_NULL_HANDLE {
            trace::call("SQLFreeHandle(DBC)", || unsafe { SQLFreeHandle(SQL_HANDLE_DBC, self.dbc) });
        }
        if self.env != SQL_NULL_HANDLE {
            trace::call("SQLFreeHandle(ENV)", || unsafe { SQLFreeHandle(SQL_HANDLE_ENV, self.env) });
        }
    }
}

impl Db {
    /// Open native local Db2 using the calling job/profile.
    ///
    /// `system` enables IBM i system naming; false selects SQL naming.
    /// `max_cell_bytes` is the maximum accumulated raw value (2..=64 MiB).
    ///
    /// Establish CCSID 1208, allocate ENV, configure server mode and length
    /// semantics, allocate/connect DBC, set naming and no-commit isolation,
    /// then allocate STMT. Each failure returns a descriptive error, and the
    /// partially initialized owner cleans up on return.
    ///
    /// No user/password/remote DSN is supplied by this implementation.
    /// Data modifications use no-commit isolation, not an explicit transaction.
    pub fn open(system: bool, max_cell_bytes: usize) -> Result<Self, String> {
        if !(2..=64 * 1024 * 1024).contains(&max_cell_bytes) {
            return Err("Invalid result cell buffer size".into());
        }
        // Construct the owner first: any later failure drops allocated handles.
        // +1 allows room for a final character NUL, but never allocate
        // a 16 MiB native buffer just because the overall cell limit is large.
        let native_capacity = (max_cell_bytes + 1).min(TEXT_GET_DATA_BYTES);
        trace::log(format_args!("allocating native result buffer; bytes={native_capacity}; cell_limit={max_cell_bytes}"));
        let mut db = Self {
            env: SQL_NULL_HANDLE, dbc: SQL_NULL_HANDLE, stmt: SQL_NULL_HANDLE,
            connected: false, attempted_prepare: false, params: Vec::new(),
            buffer: vec![0u8; native_capacity], max_cell_bytes, _not_send_or_sync: PhantomData,
        };

        trace::log(format_args!("result buffer allocated"));
        // Request UTF-8 at the PASE CLI boundary before allocating any handle.
        // This API returns an int status, not the regular SQLRETURN convention.
        let rc = trace::call("SQLOverrideCCSID400(1208)", || unsafe { SQLOverrideCCSID400(1208) });
        if rc != 0 {
            return Err(format!("SQLOverrideCCSID400(1208) failed: {}", io::Error::last_os_error()));
        }

        // ENV is the root handle. Its input handle is SQL_NULL_HANDLE.
        let rc = trace::call("SQLAllocHandle(ENV)", || unsafe { SQLAllocHandle(SQL_HANDLE_ENV, SQL_NULL_HANDLE, &mut db.env) });
        check("SQLAllocHandle(ENV)", SQL_HANDLE_ENV, db.env, rc)?;
        if db.env == SQL_NULL_HANDLE { return Err("SQLAllocHandle(ENV) returned a null handle".into()); }
        // Environment attributes must be set for the environment before
        // the DBC is created. Length indicators exclude the terminating NUL.
        db.env_attr(SQL_ATTR_SERVER_MODE, SQL_TRUE)?;
        db.env_attr(SQL_ATTR_INCLUDE_NULL_IN_LEN, SQL_FALSE)?;

        // The DBC is a child of ENV. On failure the parent owns diagnostics.
        let rc = trace::call("SQLAllocHandle(DBC)", || unsafe { SQLAllocHandle(SQL_HANDLE_DBC, db.env, &mut db.dbc) });
        check("SQLAllocHandle(DBC)", SQL_HANDLE_ENV, db.env, rc)?;
        if db.dbc == SQL_NULL_HANDLE { return Err("SQLAllocHandle(DBC) returned a null handle".into()); }

        // NULL DSN, username and password: local Db2, calling IBM i profile.
        let rc = trace::call("SQLConnect", || unsafe { SQLConnect(db.dbc, ptr::null_mut(), 0, ptr::null_mut(), 0, ptr::null_mut(), 0) });
        check("SQLConnect", SQL_HANDLE_DBC, db.dbc, rc)?;
        // Set the ownership flag before further calls that could fail.
        db.connected = true;
        // Naming mode and transaction isolation are connection attributes,
        // separate from ENV even when a numeric attribute ID is reused.
        db.conn_attr(SQL_ATTR_DBC_SYS_NAMING, if system { SQL_TRUE } else { SQL_FALSE })?;
        db.conn_attr(SQL_ATTR_TXN_ISOLATION, SQL_TXN_NO_COMMIT)?;

        let rc = trace::call("SQLAllocHandle(STMT)", || unsafe { SQLAllocHandle(SQL_HANDLE_STMT, db.dbc, &mut db.stmt) });
        check("SQLAllocHandle(STMT)", SQL_HANDLE_DBC, db.dbc, rc)?;
        if db.stmt == SQL_NULL_HANDLE { return Err("SQLAllocHandle(STMT) returned a null handle".into()); }
        Ok(db)
    }

    /// Set a 32-bit integer environment attribute through a pointer.
    /// The local value remains valid for the synchronous call.
    fn env_attr(&self, attr: SQLINTEGER, mut value: SQLINTEGER) -> Result<(), String> {
        // IBM i uses the address of a 32-bit value, not a cast integer
        // encoded in a pointer, for these environment attributes.
        let rc = trace::call(format_args!("SQLSetEnvAttr(attr={attr})"), || unsafe { SQLSetEnvAttr(self.env, attr, (&mut value as *mut SQLINTEGER).cast(), 0) });
        check(&format!("SQLSetEnvAttr({attr})"), SQL_HANDLE_ENV, self.env, rc)
    }
    /// Set a 32-bit integer connection attribute and report DBC diagnostics.
    /// Do not cast the integer itself to a pointer as in some ODBC APIs.
    fn conn_attr(&self, attr: SQLINTEGER, mut value: SQLINTEGER) -> Result<(), String> {
        let rc = trace::call(format_args!("SQLSetConnectAttr(attr={attr})"), || unsafe { SQLSetConnectAttr(self.dbc, attr, (&mut value as *mut SQLINTEGER).cast(), 0) });
        check(&format!("SQLSetConnectAttr({attr})"), SQL_HANDLE_DBC, self.dbc, rc)
    }
    /// Validate a statement operation against this statement's diagnostics.
    fn stmt_check(&self, stage: &str, rc: SQLRETURN) -> Result<(), String> {
        check(stage, SQL_HANDLE_STMT, self.stmt, rc)
    }

    /// Prepare SQL and bind positional inputs for a single execution.
    ///
    /// Arguments are in marker order; Some supplies character bytes and
    /// None supplies SQL NULL. Db2 performs the conversion to the required
    /// SQL parameter type. SQLNumParams must agree with the supplied count.
    /// Binding uses a one-based parameter index, SQL_PARAM_INPUT and
    /// SQL_C_CHAR/SQL_CHAR. No concatenation or substitution into SQL occurs.
    ///
    /// Every parameter buffer and indicator is allocated before binding.
    /// No later prepare/rebind is permitted on this context.
    pub fn prepare(&mut self, sql: &str, args: &[Option<String>]) -> Result<(), String> {
        // This CLI executes one statement; no rebind can invalidate the
        // buffers retained by the native driver.
        if self.attempted_prepare { return Err("Only one statement per Db context is supported".into()); }
        self.attempted_prepare = true;
        if args.len() > MAX_PARAMS { return Err("Maximum of 32 parameters exceeded".into()); }
        // Create writable NUL-terminated SQL storage for SQLPrepare.
        // SQL_NTS tells the CLI to determine the string's length from the NUL.
        let mut sql = CString::new(sql).map_err(|_| "SQL contains an embedded NUL")?.into_bytes_with_nul();
        let rc = trace::call("SQLPrepare", || unsafe { SQLPrepare(self.stmt, sql.as_mut_ptr().cast(), SQL_NTS) });
        self.stmt_check("SQLPrepare", rc)?;
        // Native marker count is authoritative; do not count '?' characters
        // in SQL text (they may appear inside strings or comments).
        let mut n: SQLSMALLINT = 0;
        let rc = trace::call("SQLNumParams", || unsafe { SQLNumParams(self.stmt, &mut n) });
        self.stmt_check("SQLNumParams", rc)?;
        if n < 0 || n as usize != args.len() {
            return Err(format!("Invalid parameter count: expected {n}, received {}", args.len()));
        }

        // Allocate all parameter buffers and indicators before any bind.
        self.params = args.iter().map(|arg| -> Result<Param, String> {
            match arg {
                Some(value) => {
                    let value = CString::new(value.as_bytes()).map_err(|_| "Parameter contains an embedded NUL")?.into_bytes_with_nul();
                    // All parameter lengths must fit the native 32-bit type.
                    if value.len() > SQLINTEGER::MAX as usize { return Err("Parameter exceeds CLI length limit".into()); }
                    Ok(Param { value, indicator: SQL_NTS })
                }
                None => Ok(Param { value: vec![0], indicator: SQL_NULL_DATA }),
            }
        }).collect::<Result<Vec<_>, _>>()?;

        let stmt = self.stmt;
        // Raw pointers are valid until the statement handle is freed.
        // We do not mutate or reallocate the bound storage after this loop.
        for (i, p) in self.params.iter_mut().enumerate() {
            // Character precision excludes the terminator, with a minimum
            // of 1 for empty strings and the NULL placeholder.
            let precision = (p.value.len().saturating_sub(1).max(1)) as SQLINTEGER;
            let rc = trace::call(format_args!("SQLBindParameter(index={})", i+1), || unsafe { SQLBindParameter(stmt, (i+1) as SQLSMALLINT, SQL_PARAM_INPUT,
                    SQL_C_CHAR, SQL_CHAR, precision, 0, p.value.as_mut_ptr().cast(), 0,
                    &mut p.indicator) });
            check("SQLBindParameter", SQL_HANDLE_STMT, stmt, rc)?;
        }
        Ok(())
    }

    /// Execute the prepared statement and discover metadata for its first
    /// (or only) result set. An empty vector indicates no result columns.
    ///
    /// SQLNumResultCols returns a signed 16-bit count. SQLDescribeCol is
    /// called for every one-based column number; only the name and mapped
    /// Kind are retained. Size, scale and nullability outputs still have
    /// valid native storage because the foreign API writes through them.
    pub fn execute(&mut self) -> Result<Vec<Column>, String> {
        let rc = trace::call("SQLExecute", || unsafe { SQLExecute(self.stmt) });
        self.stmt_check("SQLExecute", rc)?;
        let mut n: SQLSMALLINT = 0;
        let rc = trace::call("SQLNumResultCols", || unsafe { SQLNumResultCols(self.stmt, &mut n) });
        self.stmt_check("SQLNumResultCols", rc)?;
        if n < 0 { return Err("Invalid column count".into()); }
        let mut cols = Vec::with_capacity(n as usize);
        for i in 1..=n {
            // These output variables exactly match the FFI widths. The CLI
            // writes into caller-owned buffers; every name is checked as UTF-8.
            let mut name = [0u8; NAME_LEN];
            let (mut length, mut t, mut scale, mut nullable): (SQLSMALLINT, SQLSMALLINT, SQLSMALLINT, SQLSMALLINT) = (0, 0, 0, 0);
            let mut size: SQLINTEGER = 0;
            let rc = trace::call(format_args!("SQLDescribeCol(index={})", i), || unsafe { SQLDescribeCol(self.stmt, i, name.as_mut_ptr().cast(), NAME_LEN as SQLSMALLINT,
                    &mut length, &mut t, &mut size, &mut scale, &mut nullable) });
            if rc != SQL_SUCCESS { return Err(diagnostic("SQLDescribeCol", SQL_HANDLE_STMT, self.stmt, rc)); }
            if length as i32 >= NAME_LEN as i32 { return Err("Column name exceeds buffer".into()); }
            let end = nul_end(&name);
            if end == NAME_LEN { return Err("Unterminated column name".into()); }
            let name = str::from_utf8(&name[..end]).map_err(|_| "Non-UTF-8 column name")?.to_owned();
            cols.push(Column { name, kind: kind_of(t) });
        }
        Ok(cols)
    }

    /// Position the cursor at the next result row.
    /// Ok(true) means a row is available; Ok(false) means end of results.
    /// Do not attempt cell retrieval before a successful fetch. Warnings are
    /// errors here to avoid accidentally returning lossy row data.
    pub fn fetch(&mut self) -> Result<bool, String> {
        match trace::call("SQLFetch", || unsafe { SQLFetch(self.stmt) }) {
            SQL_NO_DATA_FOUND => Ok(false),
            SQL_SUCCESS => Ok(true),
            // Reject fetch warnings rather than return possibly lossy data.
            rc => Err(diagnostic("SQLFetch", SQL_HANDLE_STMT, self.stmt, rc)),
        }
    }

    /// Retrieve one column from the current row.
    ///
    /// `index` is zero-based and converted to the CLI's one-based number.
    /// Returns an owned UTF-8 string, an uppercase hex string for binary,
    /// or None for SQL NULL. Raw length (before hex expansion) is bounded by
    /// max_cell_bytes. The caller must already have fetched a row.
    ///
    /// Ordinary text uses one <= 4096-byte native call. Longer character
    /// values may require several calls: only SQLSTATE 01004 plus a consistent
    /// remaining byte count permits continuation. Binary uses one <= 65536-byte
    /// native call; binary warnings fail rather than guessing chunk semantics.
    ///
    /// Fail on unsupported lengths, unexpected warnings, truncation beyond
    /// the limit, missing termination or invalid UTF-8. A larger *total* cell
    /// limit must never increase the per-call transfer limit.
    pub fn get(&mut self, index: usize, kind: Kind) -> Result<Option<String>, String> {
        let col = SQLSMALLINT::try_from(index.checked_add(1).ok_or("Invalid column index")?)
            .map_err(|_| "Invalid column index")?;
        // All nonbinary types, including numbers, use native character
        // conversion. Binary data must not go through CCSID conversion.
        let binary = kind == Kind::Binary;
        let native_limit = if binary { BINARY_GET_DATA_BYTES } else { TEXT_GET_DATA_BYTES };
        let native_capacity = (self.max_cell_bytes + 1).min(native_limit);
        // Only binary cells can grow the reusable transfer buffer beyond 4 KiB.
        if self.buffer.len() < native_capacity {
            self.buffer.resize(native_capacity, 0);
        }
        // Allocate accumulation storage only when the first call is
        // truncated. expected_remaining records bytes still unconsumed.
        let mut collected = Vec::<u8>::new();
        let mut expected_remaining: Option<usize> = None;
        loop {
            // Restrict both the per-call capacity and remaining total size;
            // reserve one extra byte for a possible final NUL. The checks
            // below maintain collected.len() <= max_cell_bytes.
            let remaining_limit = self.max_cell_bytes - collected.len();
            let capacity = native_capacity.min(remaining_limit + 1);
            if !binary {
                self.buffer[0] = 0;
                self.buffer[capacity - 1] = 0;
            }
            // An initialized 32-bit indicator distinguishes a valid length,
            // NULL, NUL-terminated text, and unsupported/unknown lengths.
            let mut length: SQLINTEGER = SQL_NO_TOTAL;
            let rc = trace::call(format_args!("SQLGetData(column={col}, capacity={capacity})"), || unsafe {
                SQLGetData(self.stmt, col, if binary { SQL_C_BINARY } else { SQL_C_CHAR },
                    self.buffer.as_mut_ptr().cast(), capacity as SQLINTEGER, &mut length)
            });
            trace::log(format_args!("SQLGetData(column={col}) indicator={length}"));

            // A generic success-with-information is not enough to append
            // data: only the specific truncation diagnostic is supported.
            if rc == SQL_SUCCESS_WITH_INFO {
                let d = diagnostic_record(SQL_HANDLE_STMT, self.stmt);
                let warn = |reason: &str| {
                    let stage = format!("SQLGetData column {col}: {reason}");
                    d.as_ref().map_or_else(|| format!("{stage} (CLI return {rc})"), |r| r.describe(&stage))
                };
                if binary {
                    return Err(warn("binary value exceeds the bounded transfer size or CLI reported a warning; use HEX() for large values"));
                }
                if !d.as_ref().is_some_and(|r| r.state == "01004") {
                    return Err(warn("unexpected CLI warning"));
                }
                // IBM i SQLGetCol/SQLGetData returns the bytes remaining before
                // this call and fills the buffer on truncation. Unlike many ODBC
                // drivers, it puts the terminator ONLY on the final piece.
                // Reject inconsistent or unknown indicators instead of guessing.
                if length < capacity as SQLINTEGER {
                    return Err(warn("truncation with an unknown or inconsistent length"));
                }
                let available = length as usize;
                if available > remaining_limit {
                    return Err(warn("cell exceeds --max-cell-bytes"));
                }
                if expected_remaining.is_some_and(|n| n != available) {
                    return Err(warn("inconsistent length between character chunks"));
                }
                // The documented nonterminal character piece fills capacity
                // bytes. Do not strip or decode individual pieces; a UTF-8
                // character may be split across two transfers.
                collected.extend_from_slice(&self.buffer[..capacity]);
                expected_remaining = Some(available - capacity);
                continue;
            }

            if rc == SQL_NO_DATA_FOUND && expected_remaining == Some(0) {
                // A full final piece may have consumed precisely the known data length.
                // In that case no additional payload is required.
                break;
            }
            if rc != SQL_SUCCESS {
                return Err(diagnostic("SQLGetData", SQL_HANDLE_STMT, self.stmt, rc));
            }
            // SQL NULL has no payload; an empty string has a zero length
            // and is represented by Some(String::new()).
            if length == SQL_NULL_DATA {
                if expected_remaining.is_some() { return Err("Unexpected NULL during character retrieval".into()); }
                return Ok(None);
            }
            // SQL_NTS is a special negative indicator, allowed only for text.
            // All other negative indicators except NULL are rejected.
            let len = if length == SQL_NTS && !binary {
                nul_end(&self.buffer[..capacity])
            } else if length >= 0 {
                length as usize
            } else {
                return Err("CLI returned an unknown or invalid cell length".into());
            };
            // Bound the slice before indexing it. Text needs room for its
            // terminator but binary may occupy the entire supplied buffer.
            if len > remaining_limit || len > capacity || (!binary && len == capacity) {
                return Err("Cell exceeds --max-cell-bytes or is unterminated".into());
            }
            if expected_remaining.is_some_and(|n| n != len) {
                return Err("Inconsistent final character-chunk length".into());
            }
            if !binary && self.buffer[len] != 0 {
                return Err("CLI returned unterminated character data".into());
            }
            // Fast path: ordinary columns require just one native call and one
            // allocation for the output, with no intermediate accumulation.
            if collected.is_empty() {
                let bytes = &self.buffer[..len];
                return if binary { Ok(Some(hex(bytes))) }
                else { Ok(Some(str::from_utf8(bytes).map_err(|_| format!("Column {col} is not UTF-8; check CCSID or use HEX()"))?.to_owned())) };
            }
            collected.extend_from_slice(&self.buffer[..len]);
            break;
        }
        // Validate UTF-8 after assembly: a multibyte character can span chunks.
        String::from_utf8(collected).map(Some)
            .map_err(|_| format!("Column {col} is not UTF-8; check CCSID or use HEX()"))
    }

    /// Request the CLI's signed 32-bit affected-row count (SQLRowCount).
    /// Used for non-result statements when --count was requested.
    pub fn row_count(&mut self) -> Result<i32, String> {
        let mut count: SQLINTEGER = 0;
        let rc = trace::call("SQLRowCount", || unsafe { SQLRowCount(self.stmt, &mut count) });
        self.stmt_check("SQLRowCount", rc)?;
        Ok(count)
    }
}
