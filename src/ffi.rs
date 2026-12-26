//! Minimal direct bindings for IBM i PASE libdb400.a, not unixODBC or Db2 LUW.
//!
//! IBM i's documented 64-bit SQLCLI type definitions use 32-bit int handles,
//! lengths, indicators and SQLRETURN; SQLSMALLINT is a signed 16-bit short.
//! SQLPOINTER is a machine pointer. These are not ODBC SQLLEN/SQLULEN types.
//! References: IBM i 7.5 CLI include file and per-function CLI API documentation,
//! plus the PASE SQLOverrideCCSID400 API in as400_protos.h. See README.
//!
//! All calls are synchronous and confined to the owning thread.

//!
//! # Unsafe boundary
//!
//! A declaration here only describes the binary interface; it does not
//! validate the handles or pointers. Callers must use the correct IBM i
//! API sequence, pointer widths, buffer sizes and pointer lifetimes.
//! The native.rs wrapper owns those resources. Do not replace these types
//! with similarly named types from unixODBC, Db2 LUW, or a Windows driver.
//! ABI.md records the reference material and target-side header checks.
#![allow(non_camel_case_types, non_snake_case)]

/// ABI-compatible C character type. Strings are addressed as native pointers.
pub type SQLCHAR = std::ffi::c_char;
/// Signed 16-bit count, type code, index or length depending on the API.
pub type SQLSMALLINT = i16;
/// Signed 32-bit integer for IBM i CLI lengths, indicators and numeric attrs.
pub type SQLINTEGER = i32;
/// Native CLI status code (not a Rust boolean or an errno value).
pub type SQLRETURN = SQLINTEGER;
/// Integer handle shared by environment, connection and statement objects.
pub type SQLHANDLE = SQLINTEGER;
/// CLI environment handle, parent of connections.
pub type SQLHENV = SQLHANDLE;
/// CLI database connection handle, parent of statements.
pub type SQLHDBC = SQLHANDLE;
/// CLI statement/active cursor handle.
pub type SQLHSTMT = SQLHANDLE;
/// Native machine pointer to memory owned by the caller (64-bit on PASE).
pub type SQLPOINTER = *mut std::ffi::c_void;

// CLI return codes. SQL_SUCCESS_WITH_INFO is interpreted per operation;
// fetching data may require a diagnostic to distinguish truncation/warnings.
pub const SQL_SUCCESS: SQLRETURN = 0;
pub const SQL_SUCCESS_WITH_INFO: SQLRETURN = 1;
pub const SQL_NO_DATA_FOUND: SQLRETURN = 100;
#[cfg(test)]
pub const SQL_ERROR: SQLRETURN = -1;

// Handle-type identifiers passed to SQLAllocHandle, SQLFreeHandle and diag.
pub const SQL_HANDLE_ENV: SQLSMALLINT = 1;
pub const SQL_HANDLE_DBC: SQLSMALLINT = 2;
pub const SQL_HANDLE_STMT: SQLSMALLINT = 3;
// Root allocation has no parent; also represents unallocated handles.
pub const SQL_NULL_HANDLE: SQLHANDLE = 0;
// Data length/indicator sentinels (not return codes).
// SQL_NULL_DATA means SQL NULL, SQL_NTS means NUL-terminated text,
// SQL_NO_TOTAL means the length is not known.
pub const SQL_NULL_DATA: SQLINTEGER = -1;
pub const SQL_NTS: SQLINTEGER = -3;
pub const SQL_NO_TOTAL: SQLINTEGER = -4;

// Integer attribute values, not raw Rust bool storage.
pub const SQL_FALSE: SQLINTEGER = 0;
pub const SQL_TRUE: SQLINTEGER = 1;
// Environment attributes. INCLUDE_NULL_IN_LEN is set to SQL_FALSE so
// the native data length does not include the final character terminator.
pub const SQL_ATTR_SERVER_MODE: SQLINTEGER = 10004;
pub const SQL_ATTR_INCLUDE_NULL_IN_LEN: SQLINTEGER = 10031;
// Connection attributes. Attribute ID 10004 is reused in a different
// namespace (DBC, not ENV); keep the two types of calls distinct.
pub const SQL_ATTR_DBC_SYS_NAMING: SQLINTEGER = 10004;
pub const SQL_ATTR_TXN_ISOLATION: SQLINTEGER = 0;
// Native no-commit isolation selection. This is not an autocommit switch.
pub const SQL_TXN_NO_COMMIT: SQLINTEGER = 1;
// Input-only parameter direction; output and INOUT are not implemented.
pub const SQL_PARAM_INPUT: SQLSMALLINT = 1;

// Db2 for i type IDs (several differ from ODBC/LUW!).
pub const SQL_CHAR: SQLSMALLINT = 1;
pub const SQL_NUMERIC: SQLSMALLINT = 2;
pub const SQL_DECIMAL: SQLSMALLINT = 3;
pub const SQL_INTEGER: SQLSMALLINT = 4;
pub const SQL_SMALLINT: SQLSMALLINT = 5;
pub const SQL_FLOAT: SQLSMALLINT = 6;
pub const SQL_REAL: SQLSMALLINT = 7;
pub const SQL_DOUBLE: SQLSMALLINT = 8;
pub const SQL_BLOB: SQLSMALLINT = 13;
pub const SQL_BOOLEAN: SQLSMALLINT = 16;
pub const SQL_BIGINT: SQLSMALLINT = 19;
pub const SQL_BINARY: SQLSMALLINT = -2;
pub const SQL_VARBINARY: SQLSMALLINT = -3;
pub const SQL_TINYINT: SQLSMALLINT = -6;
pub const SQL_DECFLOAT: SQLSMALLINT = -360;
// Requested C/host representation when the native CLI converts values.
pub const SQL_C_CHAR: SQLSMALLINT = SQL_CHAR;
pub const SQL_C_BINARY: SQLSMALLINT = SQL_BINARY;

// The actual symbol names are exported from IBM's libdb400.a. Cargo's
// build.rs supplies the library search path and -ldb400 link directive.
// In a portable test build, the same extern declarations resolve to
// test-only Rust implementations of these symbols instead.
extern "C" {
    /// Set the PASE SQL CLI encoding override before other CLI calls.
    /// In this program new_ccsid=1208 (UTF-8); zero denotes success.
    /// The status is a C int, not a diagnostic record for a CLI handle.
    pub fn SQLOverrideCCSID400(new_ccsid: std::ffi::c_int) -> std::ffi::c_int;

    /// Allocate an ENV, DBC or STMT handle. Parent handle is 0 for ENV,
    /// ENV for DBC, and DBC for STMT. output_handle must point to writable
    /// SQLHANDLE storage. Free the allocated handle with SQLFreeHandle.
    pub fn SQLAllocHandle(
        handle_type: SQLSMALLINT,
        input_handle: SQLHANDLE,
        output_handle: *mut SQLHANDLE,
    ) -> SQLRETURN;
    /// Release a live handle of the given type, children before parents.
    /// Parameter memory must remain valid until its statement is freed.
    pub fn SQLFreeHandle(handle_type: SQLSMALLINT, handle: SQLHANDLE) -> SQLRETURN;

    /// Set an attribute in the ENV namespace. For this utility's integer
    /// attrs, value points to a 32-bit SQLINTEGER and length is zero.
    pub fn SQLSetEnvAttr(
        env: SQLHENV,
        attr: SQLINTEGER,
        value: SQLPOINTER,
        length: SQLINTEGER,
    ) -> SQLRETURN;
    /// Set an attribute in the DBC namespace. Integer attrs used here are
    /// passed by pointer to SQLINTEGER, not by integer-to-pointer cast.
    pub fn SQLSetConnectAttr(
        dbc: SQLHDBC,
        attr: SQLINTEGER,
        value: SQLPOINTER,
        length: SQLINTEGER,
    ) -> SQLRETURN;
    /// Establish the database connection. The caller passes null pointers
    /// and zero lengths for DSN/user/password to use local Db2/current profile.
    /// On successful connection, SQLDisconnect precedes freeing the DBC.
    pub fn SQLConnect(
        dbc: SQLHDBC,
        dsn: *mut SQLCHAR,
        dsn_len: SQLSMALLINT,
        user: *mut SQLCHAR,
        user_len: SQLSMALLINT,
        password: *mut SQLCHAR,
        password_len: SQLSMALLINT,
    ) -> SQLRETURN;
    /// Release the established connection (without freeing its DBC handle).
    pub fn SQLDisconnect(dbc: SQLHDBC) -> SQLRETURN;
    /// Prepare one SQL statement. sql addresses its encoded text, and length
    /// is SQL_NTS for a NUL-terminated string in this utility.
    pub fn SQLPrepare(stmt: SQLHSTMT, sql: *mut SQLCHAR, length: SQLINTEGER) -> SQLRETURN;
    /// Write the statement's parameter-marker count to a 16-bit output.
    pub fn SQLNumParams(stmt: SQLHSTMT, count: *mut SQLSMALLINT) -> SQLRETURN;
    /// Associate a one-based parameter marker with caller-owned data.
    ///
    /// input_output_type identifies the direction (SQL_PARAM_INPUT here).
    /// value_type is the host representation; parameter_type is the SQL
    /// type sent to the CLI. column_size and decimal_digits describe size
    /// and scale; buffer_length is the provided native length argument.
    /// length_indicator points to a 32-bit byte length or special indicator.
    ///
    /// The native driver may retain value and length_indicator through
    /// execute and statement cleanup. Neither address may be invalidated
    /// or its storage freed while the statement is using it.
    pub fn SQLBindParameter(
        stmt: SQLHSTMT,
        index: SQLSMALLINT,
        input_output_type: SQLSMALLINT,
        value_type: SQLSMALLINT,
        parameter_type: SQLSMALLINT,
        column_size: SQLINTEGER,
        decimal_digits: SQLSMALLINT,
        value: SQLPOINTER,
        buffer_length: SQLINTEGER,
        length_indicator: *mut SQLINTEGER,
    ) -> SQLRETURN;
    /// Execute a successfully prepared statement with its bound inputs.
    pub fn SQLExecute(stmt: SQLHSTMT) -> SQLRETURN;
    /// Write the result column count as SQLSMALLINT (zero for no result set).
    pub fn SQLNumResultCols(stmt: SQLHSTMT, count: *mut SQLSMALLINT) -> SQLRETURN;
    /// Describe a one-based result column. name points to writable character
    /// storage with name_capacity bytes; name_length, sql_type, scale and
    /// nullable are 16-bit output pointers. column_size is 32-bit.
    /// All output pointers must be valid for the native call.
    pub fn SQLDescribeCol(
        stmt: SQLHSTMT,
        index: SQLSMALLINT,
        name: *mut SQLCHAR,
        name_capacity: SQLSMALLINT,
        name_length: *mut SQLSMALLINT,
        sql_type: *mut SQLSMALLINT,
        column_size: *mut SQLINTEGER,
        decimal_digits: *mut SQLSMALLINT,
        nullable: *mut SQLSMALLINT,
    ) -> SQLRETURN;
    /// Advance the statement cursor. SQL_NO_DATA_FOUND signals end of rows;
    /// SQL_SUCCESS makes the current row available to SQLGetData.
    pub fn SQLFetch(stmt: SQLHSTMT) -> SQLRETURN;
    /// Read a one-based column of the current fetched row.
    ///
    /// target_type chooses character conversion (SQL_C_CHAR) or binary
    /// (SQL_C_BINARY). data points to writable storage of capacity bytes.
    /// capacity and the value written through length_indicator are BOTH
    /// SQLINTEGER (32-bit), even in this 64-bit PASE process.
    ///
    /// Character data can be requested in pieces subject to the driver's
    /// truncation and length semantics. native.rs deliberately caps each
    /// native transfer at 4096 bytes for text because a 16 MiB + 1 call was
    /// observed to terminate the process on IBM i. Do not pass the complete
    /// configured cell limit as the native capacity.
    pub fn SQLGetData(
        stmt: SQLHSTMT,
        index: SQLSMALLINT,
        target_type: SQLSMALLINT,
        data: SQLPOINTER,
        capacity: SQLINTEGER,
        length_indicator: *mut SQLINTEGER,
    ) -> SQLRETURN;
    /// Write the affected-row count to a signed 32-bit output pointer.
    pub fn SQLRowCount(stmt: SQLHSTMT, count: *mut SQLINTEGER) -> SQLRETURN;
    /// Read one CLI diagnostic record for a typed handle. The caller supplies
    /// at least six bytes for SQLSTATE (five chars + NUL), a 32-bit SQLCODE,
    /// a message buffer of message_capacity bytes, and a 16-bit returned
    /// message length. native.rs requests the first record after a failure
    /// or warning.
    pub fn SQLGetDiagRec(
        handle_type: SQLSMALLINT,
        handle: SQLHANDLE,
        record: SQLSMALLINT,
        state: *mut SQLCHAR,
        sqlcode: *mut SQLINTEGER,
        message: *mut SQLCHAR,
        message_capacity: SQLSMALLINT,
        message_length: *mut SQLSMALLINT,
    ) -> SQLRETURN;
}

// This module is only built by cargo test --no-default-features. The actual
// executable cannot silently use a simulation in place of Db2.
#[cfg(all(test, not(feature = "native")))]
#[path = "ffi_mock.rs"]
mod mock;
