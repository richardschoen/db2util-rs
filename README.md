
# Rust version of db2util query utility for IBM i
IBM delivered a running version of RUST today. (12/24/2026).   

Rust install instructions here:
https://github.com/richardschoen/howtostuff/blob/master/install_rust_ibmi.md

I vibe coded a version of db2util https://github.com/IBM-Labs/ibmi-db2util 
as an example of using RUST for something useful since it has minimal dependencies other than libdb400.

Quick build:
- Clone the repo to an IFS directory
- Make sure Rust is loaded on IBM i
- Run following commands to built the app
```
cd db2util-rs
cargo build --release
```
- Run a query using the  built app
```
cd db2util-rs/target/release
db2util-rs -o json "select * from qiws.qcustcdt"
```
See the resulting JSON. It works !

## Which binaries are needed to run my Rust app
If you're curious about which PASE libraries are needed for your binary to execute, run this against your binary:
```
dump -X64 -H ./db2util-rs
```

I got back this info:
```
      ***Loader Section***
                      Loader Header Information
VERSION#         #SYMtableENT     #RELOCent        LENidSTR
0x00000001       0x0000006d       0x00000c1f       0x000000c8

#IMPfilID        OFFidSTR         LENstrTBL        OFFstrTBL
0x00000005       0x0000cc60       0x00000668       0x0000cd28


                        ***Import File Strings***
INDEX  PATH                          BASE                MEMBER
0      /QOpenSys/pkgs/lib:/QOpenSys/usr/lib:/QOpenSys/pkgs/lib/rustlib/powerpc64-ibm-os400-pase/lib:/usr/lib:/lib
1                                    libc.a              shr_64.o
2                                    libpthread.a        shr_xpg5_64.o
3                                    libunwind.so.1      shr_64.o
4                                    libdb400.a          shr_64.o
```

# db2util-rs 0.2.4 — direct Rust FFI
Rust implementation of the IBM i PASE `db2util` command-line interface. It connects to the local Db2 for i engine using `libdb400.a`, the same native CLI library used by IBM's original C utility. No Java, Python, ODBC driver, JDBC, REST service, TCP database listener or child `db2util` command is involved.

**New in 0.2.4:** documentation-only release. All Rust source modules, native FFI declarations, mock tests and shell scripts now include explanatory comments. See [DEVELOPER.md](DEVELOPER.md) for architecture, call flow, ownership/lifetimes, native buffer policy, serialization, diagnostics and maintenance guidance. No SQL execution logic or FFI signatures changed from 0.2.3.

**New in 0.2.3:** avoids passing a 16 MiB buffer to `SQLGetData` for every column. The user's IBM i trace showed all calls succeeding through the first `SQLFetch`, then the process terminated inside `SQLGetData(column=1, capacity=16777217)`. Each character/numeric-as-text CLI transfer now uses at most 4,096 bytes; longer text is collected in Rust using IBM i's documented piecewise retrieval behavior. The overall `--max-cell-bytes` limit is unchanged. Binary values use a bounded, single-call buffer of up to 64 KiB; for larger binary values use SQL `HEX()` (optionally cast to CLOB) and an appropriate cell limit. Tracing includes each call's length indicator. The buffer-size hypothesis still needs confirmation on the user's IBM i.

**New in 0.2.2:** opt-in runtime tracing via `DB2UTIL_TRACE=1`. The trace shows entry into Rust main, buffer allocation, each native CLI call and return code, row completion and handle cleanup. It uses flushed stderr, never includes SQL text, credentials or parameter values, and does not change the default connection mode or FFI signatures. This is a diagnostic release for the shell-level `Terminated` failure; its cause is not yet established.

**New in 0.2.1:** the build recognizes IBM’s native `powerpc64-ibm-os400-pase` target (`target_os="os400"`), as reported by an IBM i SDK installation. Previously only the AIX target was allowed. Unsupported-target errors now include the actual Cargo target, OS, architecture and pointer width. The direct Rust FFI backend is unchanged.

**New in 0.2.0:** every application implementation file is Rust. The C bridge, its header, fake-C tests, GCC compilation and dependency on `sqlcli-devel` have been removed. The native backend uses direct `extern "C"` bindings to `libdb400.a`. The native library remains IBM-supplied; there is no attempt to reimplement Db2 itself in Rust.

**Status:** source release. Bindings were audited against IBM's published Db2 for i CLI definitions and PASE API documentation. Neither a Rust compiler nor a live IBM i PASE environment was available for this revision, so the Rust unit tests, native linkage and live query execution remain unverified. The build guard was corrected based on the user’s actual Cargo target configuration. The project includes portable Rust FFI simulation tests and a non-destructive PASE smoke test.

## Prerequisites

- IBM i 7.5 or 7.6 with PASE (5770-SS1 option 33). IBM's Rust SDK 1.96 prerequisites list these PASE releases. Older releases such as 7.3 and 7.4 are not a supported target for this build.
- IBM **Open SDK for Rust on AIX**, 1.84 or newer, installed into the IBM i PASE environment. Use a release supported by your OS/PTF level.
- Native `libdb400.a` (normally found at `/QOpenSys/usr/lib/libdb400.a`). The IBM Rust SDK and its normal linker/runtime prerequisites are required; this project does not compile C and does not require GCC or sqlcli-devel.
- Current IBM i profile must have appropriate Db2 object authorities. No database password required.

IBM provides SDK distributions, including a no-cost Community edition. Consult IBM's PASE installation and release-specific prerequisites before installing:
- https://www.ibm.com/products/open-sdk-for-rust-aix
- https://www.ibm.com/docs/en/osfroa/1.96.0?topic=prerequisites-system
- https://www.ibm.com/docs/en/osfroa/1.96.0?topic=compiler-installation-i-pase-system

For example, for the **1.96** distribution you downloaded from IBM, transfer it to a case-sensitive IFS directory. Use an authorized administrator profile for the SDK installation only.

```sh
# Run from a PASE terminal (CALL QP2TERM or SSH).
cd /QOpenSys/home/myuser
zcat IBM_OPEN_SDK_FOR_RUST_1.96.0_AIX.tar.Z | tar -xvf -
restore -qf usr/sys/inst.images/rustsdk.1.96.0.ndi ./opt/IBM/RustSDK/1.96/bin/rustndi
/QIBM/ProdData/DeveloperTools/pase/bin/perl ./opt/IBM/RustSDK/1.96/bin/rustndi \
  -d ./usr/sys/inst.images -b /QOpenSys/RustSDK

export PATH=/QOpenSys/RustSDK/opt/IBM/RustSDK/1.96/bin:/QOpenSys/pkgs/bin:$PATH
rustc -vV
cargo --version
```

Adjust the paths for the actual version and installation directory. The IBM i native compiler host triple is `powerpc64-ibm-os400-pase` on the SDK installation reported by the user; the build also accepts `powerpc64-ibm-aix` when used on IBM i PASE. Both must report 64-bit PowerPC. Check with `rustc -vV` and `rustc --print cfg`. Do not try to run a Linux ppc64le ELF binary in PASE; the native target uses 64-bit XCOFF.

Verify the native library exists:

```sh
ls -l /QOpenSys/usr/lib/libdb400.a
```

The application needs no C compiler or header installation. If you already have `sqlcli-devel`, you can optionally inspect the installed headers against the bindings using the guidance in `ABI.md`.

## Build

Upload and unzip the source package in a case-sensitive IFS directory, for example `/QOpenSys/home/myuser`. From the source directory:

```sh
chmod +x build.sh install.sh tests/smoke-ibmi.sh
./build.sh
./target/release/db2util-rs -v
./tests/smoke-ibmi.sh
```

Equivalent build:

```sh
cargo build --release --offline
```

If your native library directory differs:

```sh
DB2_LIBDIR=/your/path/to/ibmi/lib cargo build --release --offline
```

The build script validates a 64-bit IBM i PASE or AIX target and links IBM's native archive using Cargo's library-search and link-lib directives. There are no C bridge objects, bindgen dependencies or crate downloads. AIX/PASE libraries can be supplied in .a archives that contain shared/import members; the project does not force static embedding. If DSO/library loading fails, inspect dependencies with `dump -X64 -H target/release/db2util-rs`. For a diagnostic run you can prepend the PASE CLI library directory to your existing LIBPATH:

```sh
LIBPATH=/QOpenSys/usr/lib:/QOpenSys/pkgs/lib:/usr/lib:/lib${LIBPATH:+:$LIBPATH} \
  ./target/release/db2util-rs -v
```

You may need to adjust the SDK linker configuration for your particular SDK and PASE level; the build has not been verified on a live PASE installation. Do not use a Linux-target Rust toolchain for native Db2 execution.

## Diagnose a process that reports "Terminated"

Version 0.2.3 bounds the buffer size passed into the native API. In a normal read-only query the trace should show `SQLGetData(column=1, capacity=4096)` rather than the earlier 16,777,217 bytes. A successful return from that call would support the large-buffer hypothesis. If it still terminates, capture the last trace marker and the actual exit code; the failure is not yet proven to be a buffer-size limit.

References for incremental character retrieval: [IBM i SQLGetData](https://www.ibm.com/docs/en/i/7.5.0?topic=functions-sqlgetdata-get-data-from-column) and [IBM i SQLGetCol](https://www.ibm.com/docs/en/i/7.5.0?topic=functions-sqlgetcol-retrieve-one-column-row-result-set).

Run the newly built binary directly to rule out an older installed copy:

```sh
cargo build --release --offline
DB2UTIL_TRACE=1 ./target/release/db2util-rs --version
echo "exit=$?"

# One short result, with no table dependencies and a small cell buffer:
DB2UTIL_TRACE=1 ./target/release/db2util-rs --max-cell-bytes 65536 'values 1'
echo "exit=$?"

# Reproduce the issue with one row:
DB2UTIL_TRACE=1 ./target/release/db2util-rs --max-rows 1 'select * from qiws.qcustcdt'
echo "exit=$?"
```

Trace lines begin with `[db2util-rs trace]`. An entry marker (`->`) without a corresponding return marker (`<-`) identifies the native call that did not return. If the process ends before the "entered main" line even for `--version`, inspect the executable startup/runtime and its shared library dependencies:

```sh
file ./target/release/db2util-rs
dump -X64 -H ./target/release/db2util-rs
rustc -vV
```

To compare a Rust executable with no Db2 linkage, build a **separate** target directory:

```sh
cargo build --release --offline --no-default-features --target-dir target-portable
DB2UTIL_TRACE=1 ./target-portable/release/db2util-rs --version
echo "exit=$?"
```

The separate build cannot execute SQL and is only useful to isolate startup. Inspect the first error or incomplete native call and the process exit status. Do not change IBM i job settings or disable server mode before the trace establishes the failing stage. Trace can produce many lines for large result sets; use short, read-only queries and remove the environment variable for ordinary use. Although trace markers omit SQL/data, normal SQL diagnostics may still contain sensitive information; review output before sharing.

## Install

```sh
./install.sh
# Or install into an application-specific directory:
./install.sh /QOpenSys/home/myuser/bin
```

The installer uses a distinct executable name, `db2util-rs`, so it will not overwrite the original RPM-managed `db2util`.

## Examples

```sh
db2util-rs 'select * from QIWS/QCUSTCDT'
db2util-rs -o json 'select * from QIWS.QCUSTCDT'
db2util-rs -o json -p Jones -p Vine \
  'select CUSNUM,LSTNAM,BALDUE from QIWS.QCUSTCDT where LSTNAM=? or LSTNAM=?'
db2util-rs --header -o csv 'select * from QIWS/QCUSTCDT' > customers.csv

# Output only the array instead of {"records":[...]}
DB2UTIL_JSON_CONTAINER=array db2util-rs -o json 'select * from QIWS.QCUSTCDT'
db2util-rs -o json --json-container array 'select * from QIWS.QCUSTCDT'

# Preserve decimal precision in consumers using IEEE-754 number parsing
db2util-rs -o json --numbers-as-strings 'select BALDUE from QIWS.QCUSTCDT'

# NULL parameter and empty string parameter are distinct
db2util-rs --param-null -o json 'values cast(? as varchar(20))'
db2util-rs -p '' -o json 'values cast(? as varchar(20))'

# SQL script: one statement, not a semicolon-delimited batch
db2util-rs -o json -f select.sql
printf '%s\n' 'select CURRENT_USER from SYSIBM.SYSDUMMY1' | db2util-rs -o json -f -

# Large result set: stream rows, stop after optional threshold
db2util-rs -o json --max-rows 10000 'select * from MYLIB.MYTABLE' > result.json
db2util-rs --max-cell-bytes 33554432 -o json 'select MYCLOB from MYLIB.MYTABLE'
```

Example (illustrative JSON rather than a live result):

```json
{"records":[{"CUSNUM":839283,"LSTNAM":"Jones   ","BALDUE":100.00}]}
```

### Data changes

Like the C original, the utility is not restricted to SELECT. It can execute INSERT, UPDATE, DELETE, MERGE and DDL under the running profile's authority. It uses **no-commit isolation** (SQL_TXN_NO_COMMIT), so database changes are not part of a rollbackable transaction managed by this utility. A nonzero return code is not proof that a write was rolled back. Use a test schema and least-privilege profile.

Example, **only after creating your own test table**:

```sh
db2util-rs --count -p 42 -p 'Example' 'insert into MYTEST.MYTABLE (ID,NAME) values (?,?)'
db2util-rs --count -p 'Updated' -p 42 'update MYTEST.MYTABLE set NAME=? where ID=?'
db2util-rs --count -p 42 'delete from MYTEST.MYTABLE where ID=?'
```

With no result set, stdout is empty (matching the original utility); `--count` prints the affected row count to stderr.

## Compatibility and behavior

| Feature | Behavior |
|---|---|
| `-o csv`, `-o json`, `-o space` | All supported; CSV is default. |
| `-p <param>` | Up to 32 ordered input parameters, bound through SQLBindParameter. Supply values as text and Db2 converts to the inferred SQL type. Use an explicit CAST for ambiguous parameter markers. |
| `-h`, `-v` | Help/version; long aliases supported. |
| Local connection | Server mode; uses calling IBM i profile and native Db2 CLI. |
| Naming | System naming by default; `--sql-naming` to switch. |
| UTF-8 | Sets CCSID 1208 using the PASE CLI override, as upstream does. Non-UTF-8 result strings produce an error. |
| JSON container | Defaults to legacy records object; set DB2UTIL_JSON_CONTAINER=array or use --json-container array. |
| Numeric output | JSON numbers rendered directly from decimal strings; avoids f64 conversion and normalizes leading zero. Special values like NaN are strings. `--numbers-as-strings` avoids precision loss in downstream JSON parsers. |
| Character output | Preserves trailing spaces. Quotes and control characters are escaped in JSON. CSV and space formats use double-quoted fields, doubling internal quotes. |
| NULL | JSON null; empty unquoted field in delimited output. Empty string remains quoted. |
| Binary | Attempts SQL_C_BINARY retrieval, then uppercase hex output. If a particular column type is not convertible, select HEX(column) explicitly. |
| Result handling | Streams each row to a 64-KiB buffered stdout writer. Character data is retrieved with a reusable native buffer of at most 4 KiB, assembling longer values in Rust. The overall raw cell limit defaults to 16 MiB and is configurable from 2 bytes to 64 MiB. Only documented character truncation (SQLSTATE 01004 with consistent lengths) permits continuation; other warnings fail. Binary transfers are capped at 64 KiB and fail rather than truncate; use SQL HEX()/SUBSTR for larger binary values. Large LOB conversions must be verified on the target. |
| Column names | JSON object mode uses names as keys. Duplicate names are rejected; alias duplicate expressions in SQL. |
| Exit status | 0 success, 1 execution/IO failure, 2 invalid command-line argument. Diagnostics include SQLSTATE and SQLCODE when available. |
| Limits | --max-rows stops consumption after N rows; this is NOT an optimizer query limit. Set a SQL FETCH FIRST clause for server-side limiting. |
| Files/pipelines | Since rows stream, late errors may leave partial output, including incomplete JSON. Always check exit status before consuming the file or pipe. |
| Stored procedures | Input-only CALL statements can be attempted; only the first result set is processed. Output/inout parameters and multiple result sets are not implemented. |

Date/time/timestamp formatting follows Db2 native character conversion. CCSID 65535, graphic, XML, JSON, LOB and binary conversions should be verified on your particular PTF level. The native FFI backend does not impersonate another user or establish remote connections.

## Source code

For a maintainer-oriented walkthrough, see [DEVELOPER.md](DEVELOPER.md). The source contains Rustdoc-style module/function comments and inline implementation notes. On IBM i, generate the API/source docs with `cargo doc --no-deps --document-private-items`.

- `src/main.rs`: CLI parsing, options, file/stdin support, query orchestration, row streaming.
- `src/format.rs`: JSON, CSV and space output, escaping and precise decimal handling.
- `src/ffi.rs`: direct IBM i CLI FFI type aliases, numeric constants and foreign function declarations.
- `src/trace.rs`: opt-in flushed stage and native-call tracing.
- `src/native.rs`: safe Rust-facing wrapper, native handle ownership, parameter buffers/indicators, diagnostics and UTF-8 validation.
- `src/ffi_mock.rs`: Rust-only test symbols implementing the same FFI entry points, never linked into a normal executable.
- `build.rs`: link search path and target validation, written entirely in Rust.
- `ABI.md`: sources, ABI assumptions and guidance for checking against installed headers.

## Tests

On a machine with Rust (Linux, macOS, Windows or PASE), the dependency-free tests can run without Db2:

```sh
cargo test --no-default-features --offline
```

These cover numeric normalization, JSON escaping, CSV quoting, NULL vs empty string, JSON envelopes and command-line parsing. In this mode, the very same foreign function declarations resolve to test-only Rust symbols. Additional test cases cover connection cleanup, deferred parameter and indicator lifetimes, fetch, binary, decimal and Unicode result handling, diagnostics, bounded native buffers, multibyte UTF-8 spanning chunks, exact chunk boundaries, cell-size enforcement, and unexpected warnings. These tests do not certify IBM i's actual ABI. The non-native executable deliberately refuses to execute SQL.

On IBM i, build and run the integration script:

```sh
./build.sh
./tests/smoke-ibmi.sh
```

It uses only SELECT/VALUES and the public QIWS sample file; it does not modify data. The QIWS sample library needs to exist and be readable.

## References

The CLI behavior is based on the public interface of IBM's MIT-licensed db2util project:
https://github.com/IBM-Labs/ibmi-db2util

The Rust implementation is new; it is not the original C application embedded into Rust. IBM i CLI API reference:
https://www.ibm.com/docs/en/i/7.5.0?topic=programming-sql-call-level-interface-cli

Rust's native AIX platform target:
https://doc.rust-lang.org/stable/rustc/platform-support/aix.html
