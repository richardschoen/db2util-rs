# db2util-rs — developer and maintainer guide

Source version: 0.2.4 (documentation-only revision of 0.2.3).

## 1. Purpose and scope

This program is a native IBM i PASE command-line utility for executing one
SQL statement against local Db2 for i. The implementation uses Rust's
standard library and direct foreign function interface (FFI) calls to IBM's
`libdb400.a`. The application does not compile a C adapter, invoke db2util as
a child process, or use JDBC, unixODBC, HTTP or a remote database connection.

Example: execute a query under the current IBM i profile and emit JSON.

```sh
db2util-rs -o json "select * from qiws.qcustcdt"
```

The executable supports CSV, JSON and space-delimited results, ordered input
parameters, SQL NULL, SQL text from a file/stdin, and optional row counts.
It performs a single prepare/execute cycle per process. SQL authority and
object access come from the current IBM i job/profile. It is not a
read-only SQL sandbox; the native connection uses no-commit isolation.

For installation, full options, usage examples and troubleshooting see
[README.md](README.md). For platform-dependent FFI types and reference URLs
see [ABI.md](ABI.md). Use this document to understand and extend the source.

## 2. Source inventory

| File | Responsibility |
|---|---|
| `Cargo.toml` / `Cargo.lock` | Package/version, minimum Rust version, native feature, binary entry point; no external crates. |
| `build.rs` | Validate the compilation target and library path, configure direct libdb400 linkage. |
| `src/main.rs` | Parse options, read and validate SQL, orchestrate one connection/statement, stream results, report exit codes. |
| `src/ffi.rs` | Native CLI aliases, constants, raw extern "C" declarations. |
| `src/native.rs` | Db handle owner, native calls, diagnostics, parameter storage, column description, cursor and cell retrieval. |
| `src/format.rs` | Pure Rust output formatting, type mapping support, JSON escaping, exact numeric rendering and hex. |
| `src/trace.rs` | Best-effort, flushed stderr trace around stages and each FFI invocation. |
| `src/ffi_mock.rs` | Test-only Rust functions exporting matching FFI symbols; simulated connection, metadata, parameters, rows and errors. |
| `build.sh` | Offline release build using an installed IBM Rust SDK. |
| `install.sh` | Copy built executable into an IFS bin directory. |
| `tests/smoke-ibmi.sh` | Read-only integration tests on IBM i, including large character retrieval. |

### Architecture

```text
 PASE shell / script
         |
         v
 main.rs (parse, sql_text, execute)
         |                      |
         |                      +-- format.rs --> buffered stdout
         v
 native.rs (Db, ownership, retrieval)
         |
         +-- trace.rs --> stderr
         v
 ffi.rs (extern "C" declarations)
         |
         v
 libdb400.a (IBM i PASE native CLI)
         |
         v
 Local Db2 for i

 cargo test --no-default-features:
 ffi.rs -> test-only ffi_mock.rs (no actual SQL engine)
```

Trace, SQL diagnostic errors and optional row counts go to stderr, never
into the serialized result on stdout. A result is written incrementally,
rather than accumulated as a whole in memory.

## 3. Build, feature selection and deployment

The default Cargo feature is `native`. The build script accepts these
64-bit PowerPC target/OS combinations:

| Target | Target OS |
|---|---|
| powerpc64-ibm-os400-pase | os400 |
| powerpc64-ibm-aix | aix |

It checks architecture and pointer width as well. On IBM i it looks for
`/QOpenSys/usr/lib/libdb400.a` by default. Set the environment variable
`DB2_LIBDIR` to override the directory. It passes the library directory and
the native db400 link directive to Cargo. A library with suffix .a on this
platform can contain shared archive members; this does not imply that every
part of the application is statically linked.

```sh
rustc -vV
cargo build --release --offline
./target/release/db2util-rs --version
./target/release/db2util-rs "values 1"
```

Run the build on a suitable PASE installation with the IBM Open SDK for Rust.
The shell can install the binary with `./install.sh /some/ifs/bin`. A
no-default-features binary can show help/version but intentionally cannot run
SQL. Keep it in a separate target directory if building both variants.

```sh
cargo test --no-default-features --offline
cargo build --no-default-features --target-dir target-portable
```

## 4. Main program and CLI

`main()` converts OS arguments to UTF-8. `parse()` returns one of
Action::Help, Action::Version or Action::Run(Config). The first two avoid a
database connection. Parsing validates exactly one quoted SQL argument or
`-f <file|->`, preserves parameter ordering, and rejects options outside the
supported limits.

`sql_text()` reads the supplied SQL literal, file or standard input.
It rejects empty input and embedded NUL characters, as SQLPrepare consumes
a C-style terminated string. It does not parse SQL or split SQL scripts.

`execute()`, when the native feature is enabled:

1. Reads SQL and calls Db::open.
2. Calls Db::prepare with the ordered input values.
3. Calls Db::execute to run SQL and obtain column metadata.
4. If there are no result columns, optionally asks for the affected-row count
   and returns without serializing an empty result set to stdout.
5. Validates JSON column names (duplicates are rejected).
6. Constructs a Formatter over a 64 KiB buffered stdout lock.
7. Calls Db::fetch until no data or the configured row limit is reached.
   For every row, calls Db::get for each column in order and writes it.
8. Finishes and flushes output, optionally reports returned rows to stderr,
   and drops the Db context.

Important defaults:

| Setting | Default |
|---|---|
| Result format | CSV |
| JSON container | Object with a records array |
| Naming | System naming |
| Parameters | Up to 32, ordered |
| Row limit | Unlimited |
| Overall raw cell limit | 16 MiB; configurable 2 bytes to 64 MiB |
| Numeric JSON | Number when valid; special/unrecognized values as strings |
| Trace | Disabled (set DB2UTIL_TRACE=1 to enable) |

An explicit `--json-container` option overrides DB2UTIL_JSON_CONTAINER.
The `--max-rows` option caps *consumed* rows; it is not a SQL optimizer
directive. Use a SQL FETCH FIRST clause when you need a database-side limit.

Exit status: 0 success; 1 execution/I/O error; 2 command-line validation error.
An OS-level signal can terminate the process with another status; that is
not an application-generated Db2 error.

## 5. Native ABI and connection lifecycle

The unsafe boundary is narrow. `ffi.rs` declares native symbols, and
`native.rs` calls them inside unsafe blocks. The SDK/linker supplies their
implementation; Rust's extern "C" calling convention does not require an
application C bridge.

For the IBM i CLI bindings in this package:

| Type | Rust representation |
|---|---|
| SQLSMALLINT | i16 |
| SQLINTEGER / SQLRETURN | i32 |
| SQLHANDLE / SQLHENV / SQLHDBC / SQLHSTMT | i32 |
| SQLCHAR | std::ffi::c_char |
| SQLPOINTER | *mut std::ffi::c_void (machine pointer) |

Keep signed widths and calling conventions in sync with IBM i's installed
PASE library. In particular, the 64-bit process does not imply that
SQLHANDLE or the SQLGetData length indicator is 64 bits. IBM CLI constants
also differ from familiar ODBC/LUW ones. Review ABI.md before changing FFI.

### Open and prepare sequence

| Order | CLI function | Purpose / inputs |
|---|---|---|
| 1 | SQLOverrideCCSID400 | Request CCSID 1208 before creating handles. |
| 2 | SQLAllocHandle(ENV) | Allocate root environment (parent = 0). |
| 3 | SQLSetEnvAttr | Set server mode (10004 = true), exclude NUL in reported lengths (10031 = false). |
| 4 | SQLAllocHandle(DBC) | Allocate connection using environment handle. |
| 5 | SQLConnect | Connect locally with null DSN, user and password pointers and zero lengths. |
| 6 | SQLSetConnectAttr | Set naming (10004 = configured boolean), no-commit isolation (attribute 0, value 1). |
| 7 | SQLAllocHandle(STMT) | Allocate statement using connection handle. |
| 8 | SQLPrepare | Supply writable NUL-terminated SQL text with SQL_NTS length. |
| 9 | SQLNumParams | Get expected marker count from the driver. |
| 10 | SQLBindParameter | Bind each ordered input with a one-based index, character host/SQL type, and stable indicator pointer. |
| 11 | SQLExecute | Execute prepared statement. |
| 12 | SQLNumResultCols | Determine whether a result set exists and its column count. |
| 13 | SQLDescribeCol | Retrieve each result column name and SQL type/size/scale/nullability. |
| 14 | SQLFetch / SQLGetData | Fetch a row and retrieve its one-based columns, repeat. |
| 15 | SQLRowCount (optional) | Obtain affected rows for a non-result statement when --count is specified. |

The integer environment/connection attribute values are passed **by address**
as pointers to 32-bit storage. Do not encode these values directly in a
pointer, as some other driver APIs do. API identifiers are scoped to the
handle type; ENV and DBC both use ID 10004 for different properties.

### Handle ownership and cleanup

```text
 Db context
   ENV
     DBC -- connected flag
       STMT -- may reference bound parameter storage

 Drop:
   SQLFreeHandle(STMT)
   SQLDisconnect(DBC)       if connected
   SQLFreeHandle(DBC)
   SQLFreeHandle(ENV)
   Rust fields are then destroyed
```

Db is initialized with null handles before any allocations. Each allocation
writes directly into the owning field. If an open/setup/execute step returns
Err, Rust drops the partially constructed or fully initialized context and
frees the handles it owns. The connected flag prevents disconnecting an
unconnected DBC. SQLFreeHandle return codes are traced but not propagated by
Drop. This is best-effort cleanup, not a guarantee if native code terminates
the process.

The `PhantomData<Rc<()>>` field makes Db neither Send nor Sync. Native handles
and their buffers must not be shared between threads. Do not add concurrent
operations to this owner without reconsidering the native CLI contract.

## 6. Parameter binding and memory lifetimes

Use parameters instead of constructing SQL with interpolated values:

```sh
db2util-rs -o json -p Jones \
  "select cusnum,lstnam from qiws.qcustcdt where lstnam=?"
db2util-rs -o json --param-null "values cast(? as varchar(20))"
```

Config::params is a `Vec<Option<String>>`. Some holds the supplied string,
including a legitimate empty string. None represents SQL NULL.

Db::prepare converts each argument to a Param record. The `value` field
owns a NUL-terminated `Vec<u8>`, or a one-byte placeholder for NULL. The
`indicator` field is a 32-bit SQLINTEGER: SQL_NTS for strings, SQL_NULL_DATA
for NULL. A value containing an embedded NUL is rejected.

The native driver can retain the address of both fields rather than reading
them immediately. To protect those addresses, Db::prepare builds the entire
parameter vector before binding anything. No resize/rebind occurs after the
loop, and the statement handle is freed before those fields are dropped.

SQLNumParams supplies the true parameter count. For ambiguous parameter
types, add an explicit CAST in SQL. The CLI passes inputs as character
data and lets Db2 convert to the SQL type required by the statement. Only
input parameters are implemented; OUT/INOUT and multiple result sets are not.

## 7. Column metadata, buffer limits and large values

Db::execute gathers result column metadata once. `kind_of()` groups selected
Db2 type IDs into Text, Numeric, Binary and Bool. Integer, decimal, floating
point and DECFLOAT data are retrieved as character text to preserve numeric
precision. Date/time, timestamps and unrecognized types are attempted as
character text. Binary types selected by kind_of are read with SQL_C_BINARY
and subsequently represented as hexadecimal.

### Why 4 KiB?

A first-generation build (0.2.2) successfully opened the native connection,
prepared the query, executed it, described all columns, and fetched the
first row. It then terminated at:

```text
-> SQLGetData(column=1, capacity=16777217)
Terminated
```

A user-side test of that build with `--max-cell-bytes 4096` succeeded. In
0.2.2, this changed both the total cell cap and the size of the native
buffer; it established that the large call/buffer was implicated. It did
not establish a precise native maximum or the internal IBM error.

Starting with 0.2.3, and unchanged in this revision, the code separates the
logical result limit from the native transfer size.

| Limit | Meaning |
|---|---|
| TEXT_GET_DATA_BYTES (4096) | Maximum capacity per SQLGetData character call, including space for the final NUL when applicable. |
| BINARY_GET_DATA_BYTES (65536) | Maximum capacity per SQLGetData binary call (one call only). |
| max_cell_bytes | Maximum accumulated raw bytes before hex output; default 16 MiB. |
| Formatter buffer | 64 KiB buffered stdout; independent of native retrieval. |

A normal numeric or character cell requires only one native call, then UTF-8
validation and creation of its result string. The reusable native buffer is
initially small and only grows when a binary column is accessed. A subsequent
character transfer remains capped at 4096 bytes even if the allocation is
larger.

### Piecewise character retrieval

The long-character branch implements the IBM i SQLGetData/SQLGetCol
remaining-length and truncation semantics referenced in ABI.md. It is
intentionally stricter than blindly accepting any warning.

```text
get(column):
    compute native transfer capacity from remaining overall limit
    SQLGetData(..., data pointer, capacity, &length_indicator)
    if SQL_SUCCESS_WITH_INFO:
        get CLI diagnostic
        require character data and SQLSTATE 01004
        require consistent known remaining length within cell limit
        append entire documented intermediate piece
        repeat with expected_remaining = reported available - capacity
    else if SQL_SUCCESS:
        handle NULL or validate the final length and terminator
        return ordinary one-call result, or append final character piece
    else if SQL_NO_DATA_FOUND and expected_remaining == 0:
        finish exact-boundary value
    else:
        report error
    validate assembled text as UTF-8
```

For an intermediate character piece, the implementation expects the full
capacity to be payload bytes; only the final piece is NUL-terminated. It
checks that the remaining-length indicator agrees with previous chunks.
It does not strip or decode chunks individually; a UTF-8 sequence can cross
a native-call boundary. This is the documented model used for the mock tests,
but actual long-value behavior on the target PASE/PTF level still needs
verification.

If the driver returns SQL_NO_TOTAL, inconsistent lengths, invalid UTF-8,
an unexpected warning, or an oversize value, the utility fails rather than
silently returning truncated data. SQL NULL is None; a zero-byte non-NULL
string is Some("").

Binary data uses one bounded retrieval rather than assuming binary
continuation is supported. Large binary columns that trigger a warning
fail explicitly; select HEX(column), potentially cast to CLOB or chunked
with SQL SUBSTR, when appropriate. Hex output doubles the raw byte count.
The 64 KiB native capacity is not a guarantee that all such values or LOB
conversions are supported by every runtime.

## 8. Serialization

The formatter receives a Column (name, Kind) and `Option<&str>` value.
It owns a generic Write target, so it is testable using a byte vector.

| Source value | JSON | CSV/space |
|---|---|---|
| SQL NULL | null | unquoted empty field |
| Empty string | "" | "" |
| Character/date-time | quoted, escaped string | quoted field |
| Numeric text | normalized JSON number, or quoted with --numbers-as-strings | quoted field |
| Unrecognized numeric token (e.g. NaN) | quoted original text | quoted field |
| Boolean "1"/"true", "0"/"false" | true, false | quoted original text |
| Binary bytes | uppercase hexadecimal string | quoted hexadecimal field |

The JSON numeric function operates on string digits and the exponent,
not f64, so it does not introduce binary floating-point rounding. It
normalizes leading signs/zeros and decimal-point syntax without discarding
fractional digits. Consumers that cannot represent arbitrary precision
should use --numbers-as-strings.

JSON object mode yields a records array, whereas array mode emits the array
directly. CSV uses commas; space format uses single spaces. Every non-NULL
delimited field is quoted and embedded quotes are doubled. The --header
option adds a delimited row of column names (not available for JSON).

Because results stream, a failure after output starts can leave a partial
CSV or unfinished JSON document. Always inspect the exit status, especially
in shell pipelines and applications that consume the output.

## 9. Diagnostics and tracing

Most setup/execution calls accept SQL_SUCCESS and SQL_SUCCESS_WITH_INFO;
get/fetch/describe apply stricter policies to avoid lossy output. A native
failure is converted to a Rust String using the stage and first
SQLGetDiagRec record (SQLSTATE, SQLCODE, message), falling back to return
code if a diagnostic cannot be obtained. The program does not enumerate
all diagnostic records. Diagnostics may include database-provided text.

Enable tracing for a bounded read-only query:

```sh
DB2UTIL_TRACE=1 ./target/release/db2util-rs --max-rows 1 \
  "select * from qiws.qcustcdt" > results.csv 2> trace.log
rc=$?
echo "exit=$rc"
```

The trace module caches the flag, writes to stderr and flushes before and
after each native call. Match the entry marker (->) to the return marker
(<-); a missing return marker identifies the operation in progress when the
process stopped. SQLGetData also traces the length indicator. No SQL text,
input parameter values or result values are included in these explicit
trace markers. Normal SQL diagnostics may still contain sensitive text.

If --version fails before the "entered main" marker, check executable/loader
startup rather than SQL execution. For a process killed inside a native
call, preserve the trace and relevant IBM i job diagnostics. Do not try to
continue with or reuse an invalidated cursor.

## 10. Testing and future changes

### Portable unit tests

```sh
cargo test --no-default-features --offline
```

This configuration does not link libdb400. The test mock supplies Rust
functions with exported C-compatible symbol names matched to the real FFI
declarations. It does not understand arbitrary SQL, support a real database,
or verify the installed IBM i library. Its thread-local state avoids
interference between test threads.

Coverage includes:

- CLI argument validation, defaults and parameter ordering.
- JSON and CSV byte formatting, null vs. empty, exact numeric spelling and escaping.
- Deferred parameter-pointer use, handle cleanup and failure injection.
- Metadata, NULL, binary, Boolean and Unicode conversion paths.
- Native call capacity bound, character continuation across a UTF-8 boundary,
  exact chunk size, overall cell limit and unexpected warning rejection.
- Trace closure invoked once and original return value retained.

### Native smoke test

```sh
cargo build --release --offline
./tests/smoke-ibmi.sh ./target/release/db2util-rs
```

The script requires a readable QIWS sample table, SYSIBM.SYSDUMMY1, and
standard shell tools. It runs only read-only queries. A multi-chunk VARCHAR
test checks the complete 9,000-character value, not only its reported size.

User testing confirmed that version 0.2.2 builds on the IBM i PASE target
and succeeds with a 4 KiB cell-limit workaround for QIWS.QCUSTCDT. The 0.2.3
chunked retrieval implementation was then added. Version 0.2.4 only adds
source comments and documentation; Rust compiler and live native tests were
not available to verify the newly packaged build. Verify on the target before
using new code in production.

### Generate browsable Rust source documentation

On IBM i, with the native SDK and library available:

```sh
cargo doc --no-deps --document-private-items
```

Open target/doc/db2util_rs/index.html (or transfer the generated HTML to a
development workstation). On other platforms add --no-default-features,
which documents the portable modules; native modules are excluded from that
non-test configuration. The complete comments remain in the source in
either case.

### Safe extension checklist

1. Keep FFI aliases/constants synchronized with installed IBM i headers and
   API documentation; never assume the ABI of unixODBC or Db2 LUW.
2. Keep any memory retained by a driver stable until the owning handle is
   released; avoid reallocation of the bound parameter vector.
3. Keep per-native-call capacities separate from accumulated cell limits.
4. Ensure every new CLI call has matching trace entry/return markers and an
   appropriate warning/error policy.
5. For new SQL data types, update ffi.rs, kind_of, formatting tests and the
   native integration test; verify CCSID handling and numeric precision.
6. For new CLI options update HELP, Config, parse, README and tests together.
7. Do not emit trace, diagnostics or row counts into stdout.
8. Preserve cleanup order and explicit transaction semantics; do not claim
   that a write was rolled back merely because output or cleanup failed.
9. Run portable tests and native smoke tests. Add representative cases for
   your PTF level before broad deployment.

### Current limitations

Local connection only; no remote DSN or explicit credentials. Single
statement and first result set only. Input-only parameters. No explicit
transaction manager (no-commit isolation). Native binary transfer is
bounded, and large LOB/CCSID 65535/graphic/XML conversions depend on the
IBM i native CLI. Trace is diagnostic instrumentation, not a signal handler.

The implementation is a CLI, not yet a general-purpose published Rust
library, connection pool, web server or driver for concurrent queries.
