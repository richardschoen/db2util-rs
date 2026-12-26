# IBM i PASE ABI notes

The IBM i native SDK target reported by the user is `powerpc64-ibm-os400-pase` (OS `os400`, architecture `powerpc64`, pointer width 64). The build also accepts `powerpc64-ibm-aix` with OS `aix` when targeting PASE.

This is a direct binding to the local PASE library, not to unixODBC, IBM i Access ODBC, a Db2 LUW client library, or ILE service-program entry points. It uses the platform C calling convention through Rust's `extern "C"`. That does not compile any C code.

## Type and constant choices

For IBM i's documented 64-bit CLI:

| Name | Rust | Size |
|---|---|---:|
| SQLSMALLINT | i16 | 2 |
| SQLINTEGER | i32 | 4 |
| SQLRETURN | i32 | 4 |
| SQLHANDLE (also SQLHENV, SQLHDBC, SQLHSTMT) | i32 | 4 |
| SQLCHAR | std::ffi::c_char | 1 |
| SQLPOINTER | *mut std::ffi::c_void | 8 on PASE 64-bit |

In particular, `SQLHANDLE` is not a pointer, and lengths passed by reference to SQLGetData, SQLBindParameter and SQLRowCount are 32-bit. Do not substitute the ODBC 64-bit SQLLEN types. For example, IBM i uses 19 for BIGINT, 13 for BLOB and -360 for DECFLOAT. These differ from other Db2/ODBC implementations.

The Rust constants are deliberately limited to those used by the CLI. Their numeric values and function argument shapes come from IBM's public IBM i CLI documentation:

- IBM i 7.5 CLI include file (defines types, codes and declarations): https://www.ibm.com/docs/en/i/7.5.0?topic=interface-db2-i-cli-include-file
- IBM i 7.4 CLI include file: https://www.ibm.com/docs/en/i/7.4.0?topic=interface-db2-i-cli-include-file
- IBM i CLI PDF (includes SQLBindParameter, SQLGetData, SQLDescribeCol and SQLAllocHandle declarations): https://www.ibm.com/docs/en/ssw_ibm_i_74/pdf/rzadppdf.pdf
- PASE-specific encoding override (returns int): https://www.ibm.com/docs/en/i/7.6.0?topic=s-override-sql-cli-ccsid-pase-i-sqloverrideccsid400
- Environment attributes: https://www.ibm.com/docs/en/i/7.6.0?topic=functions-sqlsetenvattr-set-environment-attribute
- Connection attributes: https://www.ibm.com/docs/en/i/7.5.0?topic=functions-sqlsetconnectattr-set-connection-attribute
- Diagnostics: https://www.ibm.com/docs/en/i/7.5.0?topic=functions-sqlgetdiagrec-return-diagnostic-information-concise

The PASE convention for setting the integer attributes is to pass a pointer to a 32-bit integer, as in the upstream db2util program:
https://github.com/IBM-Labs/ibmi-db2util/blob/master/db2util.c

## Recommended target-side inspection (optional)

If you have the PASE CLI header package installed, inspect its actual definitions. This is *not* required for building the Rust project. It is advisable for the first deployment on a new IBM i release/PTF level.

```sh
ls -l /QOpenSys/usr/lib/libdb400.a
ls -l /QOpenSys/pkgs/include/cli/sqlcli1.h

grep -E 'SQL_ATTR_SERVER_MODE|SQL_ATTR_INCLUDE_NULL_IN_LEN|SQL_ATTR_DBC_SYS_NAMING|SQL_ATTR_TXN_ISOLATION|SQL_TXN_NO_COMMIT|SQL_DECFLOAT|SQL_BIGINT|SQL_BLOB|SQL_BOOLEAN' \
  /QOpenSys/pkgs/include/cli/*.h

grep -E 'typedef.*(SQLINTEGER|SQLHANDLE|SQLSMALLINT|SQLRETURN)' \
  /QOpenSys/pkgs/include/cli/*.h
```

Inspect any conditional compilation branches applicable to a 64-bit PASE build; some definitions may be aliases or in included headers. Compare these with `src/ffi.rs`. The documented signatures were cross-checked, but the locally installed PASE header itself was not accessible during development. Do not deploy if the installed ABI differs.

Build and inspect the binary:

```sh
./build.sh
file target/release/db2util-rs
dump -X64 -H target/release/db2util-rs
./tests/smoke-ibmi.sh
```

The executable should be native 64-bit XCOFF (not ELF). Inspect the loader dependencies for the Db2 library archive/member. For diagnostic loader errors, use the LIBPATH example in README. Rust may need the IBM SDK's usual runtime/linker components.

## Safety boundary

Only the low-level Rust driver invokes the FFI. It allocates all parameter buffers and length/NULL indicators before binding; they cannot be invalidated by a reallocation during the query. Cleanup frees the statement before the connection and environment, while all bound memory still exists. No handles are shared across threads. All native output lengths are checked and all text payloads are validated as UTF-8 before conversion. Starting in 0.2.3, the maximum transfer size for character retrieval is 4,096 bytes, separately from the overall cell limit. The continuation algorithm follows the IBM i SQLGetCol/SQLGetData documentation: a SQL_SUCCESS_WITH_INFO return accompanied by SQLSTATE 01004 and a consistent remaining-length indicator allows the next piece to be requested. Only the final piece is NUL-terminated. Inconsistent lengths, unrelated warnings, and oversize cells fail rather than silently truncate. Binary data uses a single bounded transfer (at most 64 KiB), as the referenced IBM i docs do not promise binary continuation. See https://www.ibm.com/docs/en/i/7.5.0?topic=functions-sqlgetcol-retrieve-one-column-row-result-set.

The CLI runs one prepared statement in a single local connection. It uses no-commit isolation, consistent with the C db2util utility. It cannot automatically roll back a modification on an output error.

## Tests

The Rust-only mock defines test symbols with the C calling convention so portable unit tests exercise calls through the same extern declarations. It does not simulate the real AIX linker, data conversion implementation or library. Run the native smoke test on IBM i to validate those aspects.
