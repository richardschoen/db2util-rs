//! # db2util-rs — IBM i PASE command-line SQL utility
//!
//! ENTRY POINT: parse arguments, obtain one SQL statement, open a local Db2
//! connection, and stream results to standard output. No database credentials
//! are accepted here; the native connection uses the IBM i job's user profile.
//!
//! The program has three boundaries:
//!
//! - `native` owns Db2 CLI handles and performs database calls through `ffi`.
//! - `format` converts typed column values to JSON/CSV/space-delimited output.
//! - `trace` emits opt-in diagnostics to stderr, separate from result data.
//!
//! No third-party Rust crate or C bridge is required. See DEVELOPER.md for the
//! complete call sequence and the native ABI and lifetime invariants.
mod format;
mod trace;
#[cfg(any(feature = "native", test))]
mod ffi;
#[cfg(any(feature = "native", test))]
mod native;

use format::Format;
use std::{env, fs, io::{self, Read}, process::ExitCode};

/// User-facing command reference. Keep this synchronized with the parser
/// and README whenever adding or changing a command-line option.
const HELP: &str = "db2util-rs [options] <SQL statement>
db2util-rs [options] -f <file|->

Options:
  -o, --output <csv|json|space>   Output format (default: csv)
  -p, --param <value>             Bind an input parameter (repeatable, max 32)
      --param-null               Bind SQL NULL at this position
  -f, --file <path|->              Read SQL from file or stdin (-)
      --json-container <object|array>  Override DB2UTIL_JSON_CONTAINER
      --numbers-as-strings       Preserve numeric JSON values as strings
      --header                   Include column names in CSV/space output
      --sql-naming               Use SQL naming instead of system naming
      --system-naming            Use IBM i system naming (default)
      --max-rows <n>             Stop after n result rows (default: unlimited)
      --max-cell-bytes <n>       Maximum total raw bytes per cell (default: 16777216)
      --count                    Write affected/returned row count to stderr
  -h, --help                     Show help
  -v, --version                  Show version
      --                         End options

Examples:
  db2util-rs -o json \"select * from QIWS/QCUSTCDT\"
  db2util-rs -p Jones -o json \"select * from QIWS.QCUSTCDT where LSTNAM=?\"
  db2util-rs --param-null \"values cast(? as varchar(10))\"
";

/// Separates requests that need no database (help/version) from SQL execution.
/// Returning an action allows the parser to be unit-tested without Db2.
#[derive(Debug)]
enum Action { Help, Version, Run(Config) }
/// Validated options for exactly one SQL statement.
///
/// `sql` is the literal SQL argument; `file` is a path or "-" for stdin.
/// Only one may be set. `params` preserves the positional order of SQL markers
/// (Some = UTF-8 string including empty string; None = SQL NULL).
///
/// `format`, `object`, `numbers_as_strings` and `header` describe serialization.
/// `system_naming` controls the native naming mode. `max_rows` limits rows
/// consumed (not rows evaluated by Db2); `max_cell_bytes` limits the total
/// raw bytes in each returned cell, not the size of one native transfer.
/// `count` requests result/affected row counts on stderr.
#[derive(Debug)]
struct Config {
    sql: Option<String>, file: Option<String>, params: Vec<Option<String>>,
    format: Format, object: bool, numbers_as_strings: bool, header: bool,
    system_naming: bool, max_rows: Option<usize>, max_cell_bytes: usize, count: bool,
}
/// Parse the three supported result encodings; reject unsupported values.
fn format_arg(s: &str) -> Result<Format, String> {
    match s { "csv" => Ok(Format::Csv), "json" => Ok(Format::Json), "space" => Ok(Format::Space), _ => Err(format!("Unknown output format: {s}")) }
}
/// Decode JSON container mode: true = {"records":[...]}, false = [...].
fn container_arg(s: &str) -> Result<bool, String> {
    match s { "object" => Ok(true), "array" => Ok(false), _ => Err("JSON container must be object or array".into()) }
}
/// Convert argument strings and optional container environment override to an action.
///
/// Defaults are CSV, system naming, 16 MiB per raw cell, no row limit, and
/// no column header. SQL input must be one shell argument or a file/stdin.
/// An explicit --json-container option takes priority over the environment.
/// Help/version short-circuit normal required-SQL validation.
fn parse(args: Vec<String>, env_container: Option<String>) -> Result<Action, String> {
    let mut cfg = Config {
        sql: None, file: None, params: Vec::new(), format: Format::Csv, object: true, numbers_as_strings: false, header: false,
        system_naming: true, max_rows: None, max_cell_bytes: 16 * 1024 * 1024, count: false,
    };
    // Retain the explicit override separately so it can take priority over
    // DB2UTIL_JSON_CONTAINER after the output format is known.
    let mut container_override = None;
    let mut opts = true;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // End-of-options marker allows a SQL argument beginning with a dash.
        // Values consumed by `next` are treated literally, even if prefixed "-".
        if opts && arg == "--" { opts = false; continue; }
        if opts && arg.starts_with('-') && arg != "-" {
            let mut next = || args.next().ok_or_else(|| format!("{arg} requires a value"));
            match arg.as_str() {
                "-h" | "--help" => return Ok(Action::Help),
                "-v" | "--version" => return Ok(Action::Version),
                "-o" | "--output" => cfg.format = format_arg(&next()?)?,
                "-p" | "--param" => cfg.params.push(Some(next()?)),
                "--param-null" => cfg.params.push(None),
                "-f" | "--file" => {
                    if cfg.file.is_some() { return Err("Only one SQL file can be specified".into()); }
                    cfg.file = Some(next()?);
                }
                "--json-container" => container_override = Some(container_arg(&next()?)?),
                "--numbers-as-strings" => cfg.numbers_as_strings = true,
                "--header" => cfg.header = true,
                "--sql-naming" => cfg.system_naming = false,
                "--system-naming" => cfg.system_naming = true,
                "--count" => cfg.count = true,
                "--max-rows" => {
                    let n: usize = next()?.parse().map_err(|_| "Invalid --max-rows")?;
                    if n == 0 { return Err("--max-rows must be positive".into()); }
                    cfg.max_rows = Some(n);
                }
                "--max-cell-bytes" => {
                    let n: usize = next()?.parse().map_err(|_| "Invalid --max-cell-bytes")?;
                    if !(2..=64*1024*1024).contains(&n) { return Err("--max-cell-bytes must be between 2 and 67108864".into()); }
                    cfg.max_cell_bytes = n;
                }
                _ => return Err(format!("Unknown option: {arg}")),
            }
        } else {
            if cfg.sql.is_some() { return Err("Specify SQL as one quoted argument, or use -f".into()); }
            cfg.sql = Some(arg);
        }
        // Keep the CLI limit in sync with native::MAX_PARAMS.
        if cfg.params.len() > 32 { return Err("Maximum of 32 parameters exceeded".into()); }
    }
    // Equality means both sources were supplied or neither was supplied.
    if cfg.file.is_some() == cfg.sql.is_some() { return Err("Specify exactly one SQL statement or -f <file|->".into()); }
    if cfg.format == Format::Json {
        cfg.object = match container_override {
            Some(v) => v,
            None => match env_container { Some(v) => container_arg(&v)?, None => true },
        };
        if cfg.header { return Err("--header is for CSV or space output only".into()); }
    }
    Ok(Action::Run(cfg))
}
/// Read the complete statement from the selected source as UTF-8 text.
///
/// The utility does not split semicolon-delimited scripts. An embedded NUL
/// would terminate a C string prematurely, so reject it before crossing FFI.
fn sql_text(cfg: &Config) -> Result<String, String> {
    let text = if let Some(path) = &cfg.file {
        if path == "-" {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf).map_err(|e| format!("Reading SQL from stdin: {e}"))?;
            buf
        } else { fs::read_to_string(path).map_err(|e| format!("Reading SQL file {path}: {e}"))? }
    } else { cfg.sql.clone().ok_or("Missing SQL statement")? };
    if text.trim().is_empty() { return Err("SQL statement is empty".into()); }
    if text.contains('\0') { return Err("SQL contains an embedded NUL".into()); }
    Ok(text)
}
/// Execute one statement on local Db2 and stream a single result set.
///
/// On any returned error, the owned Db context drops and attempts native
/// cleanup automatically. The formatter writes one column at a time; it
/// does not retain the full result in memory. Late failures can leave partial
/// stdout (including incomplete JSON), so callers must check the exit status.
#[cfg(feature = "native")]
fn execute(cfg: Config) -> Result<(), String> {
    use format::Formatter;
    use std::{collections::HashSet, io::{BufWriter}};
    trace::log(format_args!("reading SQL input"));
    let sql = sql_text(&cfg)?;
    trace::log(format_args!("opening local Db2 connection"));
    let mut db = native::Db::open(cfg.system_naming, cfg.max_cell_bytes)?;
    trace::log(format_args!("connection opened; preparing statement"));
    db.prepare(&sql, &cfg.params)?;
    let columns = db.execute()?;
    trace::log(format_args!("statement executed; result columns={}", columns.len()));
    if columns.is_empty() {
        // As in db2util, non-result statements normally write nothing to stdout.
        if cfg.count { eprintln!("Rows affected: {}", db.row_count()?); }
        return Ok(());
    }
    // Every result row is a JSON object; duplicate column names would make
    // keys ambiguous or cause downstream parsers to discard values.
    if cfg.format == Format::Json {
        let mut names = HashSet::new();
        for c in &columns {
            if !names.insert(c.name.as_str()) { return Err(format!("Duplicate JSON column name '{}'; use distinct SQL aliases", c.name)); }
        }
    }
    // Lock stdout once, then amortize output writes with a 64 KiB buffer.
    // Traces/errors/counts use stderr and must not corrupt piped data.
    let stdout = io::stdout();
    let sink = BufWriter::with_capacity(64 * 1024, stdout.lock());
    let mut format = Formatter::new(sink, cfg.format, cfg.object, cfg.numbers_as_strings);
    let output_error = |e: io::Error| format!("Writing output: {e}");
    format.start().map_err(output_error)?;
    if cfg.header { format.header(&columns).map_err(output_error)?; }
    let mut rows: usize = 0;
    // Check the limit before fetching. A reached limit ends consumption
    // without proving that the database has no more rows.
    while cfg.max_rows.map_or(true, |limit| rows < limit) && db.fetch()? {
        format.start_row().map_err(output_error)?;
        // The wrapper uses zero-based Rust indexes and converts to the CLI's
        // one-based column numbering. `None` denotes a database NULL.
        for (i, column) in columns.iter().enumerate() {
            let value = db.get(i, column.kind)?;
            format.column(i, column, value.as_deref()).map_err(output_error)?;
        }
        format.end_row().map_err(output_error)?;
        rows += 1;
    }
    // Only a completed result closes the JSON envelope and flushes stdout.
    format.finish().map_err(output_error)?;
    trace::log(format_args!("output finished; rows={rows}"));
    if cfg.count {
        if cfg.max_rows == Some(rows) { eprintln!("Rows returned: {rows} (configured limit reached)"); }
        else { eprintln!("Rows returned: {rows}"); }
    }
    Ok(())
}
/// Explicit non-native stub. Portable builds can display help/version and
/// run tests, but cannot silently execute SQL using the mock database.
#[cfg(not(feature = "native"))]
fn execute(cfg: Config) -> Result<(), String> {
    let _ = sql_text(&cfg)?;
    Err("Native Db2 execution is unavailable in this test build; compile with the native feature on IBM i PASE".into())
}

/// Process entry point. Returns 0 on success, 1 on execution/I/O failure,
/// or 2 on malformed command-line input.
///
/// Validate OS arguments as UTF-8 before parsing; never terminate through
/// `process::exit` in the database path, so Rust can drop owned handles.
fn main() -> ExitCode {
    trace::log(format_args!("entered main; db2util-rs {}; native={}; pointer_bits={}",
        env!("CARGO_PKG_VERSION"), cfg!(feature = "native"), usize::BITS));
    let args: Result<Vec<_>, _> = env::args_os().skip(1).map(|a| a.into_string()).collect();
    let args = match args { Ok(a) => a, Err(_) => { eprintln!("db2util-rs: arguments must be UTF-8"); return ExitCode::from(2); } };
    match parse(args, env::var("DB2UTIL_JSON_CONTAINER").ok()) {
        Ok(Action::Help) => { print!("{HELP}"); ExitCode::SUCCESS }
        Ok(Action::Version) => { println!("db2util-rs {}", env!("CARGO_PKG_VERSION")); ExitCode::SUCCESS }
        Ok(Action::Run(cfg)) => match execute(cfg) {
            Ok(()) => { trace::log(format_args!("execution and cleanup finished")); ExitCode::SUCCESS },
            Err(e) => { eprintln!("db2util-rs: {e}"); ExitCode::from(1) }
        },
        Err(e) => { eprintln!("db2util-rs: {e}\nUse -h for help."); ExitCode::from(2) }
    }
}

/// Parser regression tests, callable without native Db2 dependencies.
#[cfg(test)]
mod tests {
    use super::*;
    fn p(args: &[&str], container: Option<&str>) -> Result<Action, String> {
        parse(args.iter().map(|a| (*a).into()).collect(), container.map(str::to_owned))
    }
    #[test]
    /// Verify order, SQL NULL, negative parameter text and JSON env override.
    fn bind_order_and_env() {
        let Action::Run(cfg) = p(&["-o","json","-p","Jones","--param-null","-p","-2","select 1"], Some("array")).unwrap() else { panic!() };
        assert_eq!(cfg.params, vec![Some("Jones".into()), None, Some("-2".into())]);
        assert_eq!(cfg.format, Format::Json); assert!(!cfg.object);
    }
    #[test]
    /// Reject malformed input and confirm explicit container/help precedence.
    fn validation() {
        for args in [vec!["-p"], vec!["-o","bad","x"], vec!["--max-rows","0","x"], vec!["-f","a","x"], vec!["x","y"], vec![]] {
            assert!(p(&args, None).is_err(), "{args:?}");
        }
        assert!(p(&["-o","json","values 1"], Some("bad")).is_err());
        assert!(p(&["-o","json","--json-container","array","values 1"], Some("bad")).is_ok());
        assert!(p(&["-h"], Some("bad")).is_ok());
    }
}
