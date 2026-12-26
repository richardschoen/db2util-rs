//! Streaming result serialization, independent of IBM i and FFI.
//!
//! Takes column names, coarse Db2 type categories, and optional UTF-8 values
//! from the driver. A generic Write sink allows unit testing using Vec<u8>
//! and production output using buffered stdout. No JSON/CSV crate is needed.
//!
//! The caller follows start -> (start_row -> column* -> end_row)* -> finish.
//! Header output is an optional delimited row before the result rows.
use std::io::{self, Write};

/// Supported wire/output representations for a result set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format { Csv, Json, Space }
/// Column category used to choose the JSON representation and native target
/// type. Binary values arrive here as uppercase hexadecimal strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Text, Numeric, Binary, Bool }
/// Minimal output metadata: displayed column name plus serialization category.
/// Type precision and nullability are not stored here; see native::execute.
#[derive(Clone, Debug)]
pub struct Column { pub name: String, pub kind: Kind }

/// Write one valid JSON string including surrounding quotes.
///
/// Escapes quote, backslash and control characters U+0000..U+001F; other
/// Unicode scalar values are encoded directly as UTF-8. Output is streamed,
/// so the complete escaped representation is not allocated first.
pub fn json_string(w: &mut impl Write, s: &str) -> io::Result<()> {
    w.write_all(b"\"")?;
    for ch in s.chars() {
        match ch {
            '"' => w.write_all(b"\\\"")?,
            '\\' => w.write_all(b"\\\\")?,
            '\n' => w.write_all(b"\\n")?,
            '\r' => w.write_all(b"\\r")?,
            '\t' => w.write_all(b"\\t")?,
            c if c <= '\u{1f}' => write!(w, "\\u{:04x}", c as u32)?,
            c => { let mut bytes = [0; 4]; w.write_all(c.encode_utf8(&mut bytes).as_bytes())?; }
        }
    }
    w.write_all(b"\"")
}

// Db2 can return ".5", "-.5", "+1", "001" and fractional values with
// arbitrary precision. Normalize lexically, without converting through f64.
/// Return a syntactically valid JSON number without floating-point conversion.
///
/// Remove a leading plus and superfluous leading zeros; supply a zero before
/// or after the decimal point when required. Preserve fractional digits and
/// exponent digits. Return None for invalid/special values so the formatter
/// can serialize their original text instead of emitting invalid JSON.
pub fn json_number(input: &str) -> Option<String> {
    fn digits(s: &str) -> bool { !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) }
    let input = input.trim();
    // Separate sign and exponent from the mantissa before validating digits.
    let (sign, rest) = if let Some(s) = input.strip_prefix('-') { ("-", s) }
        else if let Some(s) = input.strip_prefix('+') { ("", s) } else { ("", input) };
    let (mantissa, exponent) = if let Some(i) = rest.find(|c| c == 'e' || c == 'E') {
        let e = &rest[i+1..];
        let d = e.strip_prefix('+').or_else(|| e.strip_prefix('-')).unwrap_or(e);
        if !digits(d) { return None; }
        (&rest[..i], Some(e))
    } else { (rest, None) };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (mantissa, None),
    };
    let frac = fraction.unwrap_or("");
    if whole.is_empty() && frac.is_empty() { return None; }
    if (!whole.is_empty() && !digits(whole)) || (!frac.is_empty() && !digits(frac)) { return None; }
    // JSON permits a single zero before a decimal, but not leading zeros
    // in other integer parts. No rounding or precision loss occurs here.
    let whole = whole.trim_start_matches('0');
    let mut result = format!("{sign}{}", if whole.is_empty() { "0" } else { whole });
    if let Some(f) = fraction {
        result.push('.');
        result.push_str(if f.is_empty() { "0" } else { f });
    }
    if let Some(e) = exponent { result.push('e'); result.push_str(e); }
    Some(result)
}

/// Render each input byte as two uppercase hexadecimal characters.
/// Used for raw binary data rather than interpreting it as UTF-8.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes { out.push(DIGITS[(b >> 4) as usize] as char); out.push(DIGITS[(b & 15) as usize] as char); }
    out
}

/// Stateful writer for one result set.
///
/// `writer` is owned by the formatter; `format` selects delimiters/JSON.
/// `object` selects the legacy records envelope instead of an array.
/// `numbers_as_strings` affects numeric JSON values only. `first` tracks
/// whether a JSON row has already been opened for comma placement.
pub struct Formatter<W: Write> {
    writer: W, format: Format, object: bool, numbers_as_strings: bool, first: bool,
}
impl<W: Write> Formatter<W> {
    /// Initialize the output state without writing bytes yet.
    pub fn new(writer: W, format: Format, object: bool, numbers_as_strings: bool) -> Self {
        Self { writer, format, object, numbers_as_strings, first: true }
    }
    /// Emit the opening JSON envelope; delimited output needs no prefix.
    pub fn start(&mut self) -> io::Result<()> {
        if self.format == Format::Json {
            self.writer.write_all(if self.object { b"{\"records\":[" } else { b"[" })?;
        }
        Ok(())
    }
    /// Begin a row, placing a comma before JSON rows after the first.
    pub fn start_row(&mut self) -> io::Result<()> {
        if self.format == Format::Json {
            if !self.first { self.writer.write_all(b",")?; }
            self.writer.write_all(b"\n{")?;
        }
        self.first = false;
        Ok(())
    }
    /// Quote a delimited field and escape embedded double quotes by doubling
    /// them. Also preserves whitespace and embedded line breaks in the value.
    fn quote_delimited(&mut self, value: &str) -> io::Result<()> {
        self.writer.write_all(b"\"")?;
        for part in value.split_inclusive('"') {
            self.writer.write_all(part.as_bytes())?;
            if part.ends_with('"') { self.writer.write_all(b"\"")?; }
        }
        self.writer.write_all(b"\"")
    }
    /// Write one zero-based column of the current row.
    ///
    /// JSON: column names are keys, SQL NULL is null, numeric values are
    /// lexically normalized unless configured as strings, and recognizable
    /// Boolean values become true/false. Unknown numeric/Boolean text remains
    /// a string. CSV/space: all non-NULL fields are quoted, and NULL is an
    /// unquoted empty field, distinct from an empty quoted string.
    pub fn column(&mut self, index: usize, col: &Column, value: Option<&str>) -> io::Result<()> {
        if index != 0 { self.writer.write_all(if self.format == Format::Space { b" " } else { b"," })?; }
        if self.format == Format::Json {
            json_string(&mut self.writer, &col.name)?;
            self.writer.write_all(b":")?;
            match value {
                None => self.writer.write_all(b"null"),
                Some(v) if col.kind == Kind::Numeric && !self.numbers_as_strings => {
                    match json_number(v) {
                        Some(n) => self.writer.write_all(n.as_bytes()),
                        None => json_string(&mut self.writer, v), // NaN, Infinity etc.
                    }
                }
                Some(v) if col.kind == Kind::Bool => match v.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" => self.writer.write_all(b"true"),
                    "0" | "false" => self.writer.write_all(b"false"),
                    _ => json_string(&mut self.writer, v),
                },
                Some(v) => json_string(&mut self.writer, v),
            }
        } else {
            // Empty quoted strings differ from unquoted NULL. All non-null fields are quoted.
            match value { Some(v) => self.quote_delimited(v), None => Ok(()) }
        }
    }
    /// Close the current JSON object or terminate a delimited row with LF.
    pub fn end_row(&mut self) -> io::Result<()> {
        self.writer.write_all(if self.format == Format::Json { b"}" } else { b"\n" })
    }
    /// For CSV/space, emit column labels with the same quoting as data.
    /// JSON already includes labels as object keys, so no header is emitted.
    pub fn header(&mut self, columns: &[Column]) -> io::Result<()> {
        if self.format == Format::Json { return Ok(()); }
        self.start_row()?;
        for (i, c) in columns.iter().enumerate() { self.column(i, c, Some(&c.name))?; }
        self.end_row()
    }
    /// Close the JSON result envelope (including a valid empty array when
    /// there are no rows) and flush the underlying writer.
    pub fn finish(&mut self) -> io::Result<()> {
        if self.format == Format::Json {
            if !self.first { self.writer.write_all(b"\n")?; }
            self.writer.write_all(if self.object { b"]}\n" } else { b"]\n" })?;
        }
        self.writer.flush()
    }
}

/// Pure serialization tests: exact bytes, escaping, numeric fidelity and NULL.
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    /// Cover Db2 numeric spelling variants, long decimals and invalid tokens.
    fn number_normalization() {
        for (input, expected) in [(".25","0.25"), ("-.25","-0.25"), ("+001.2300","1.2300"), ("1.","1.0"), ("0E+9","0e+9"), ("123456789012345678901234567890.01","123456789012345678901234567890.01")] {
            assert_eq!(json_number(input).as_deref(), Some(expected));
        }
        for input in ["", ".", "-", "NaN", "Infinity", "1.2.3", "1e", "1e--2", "1,2"] { assert!(json_number(input).is_none(), "{input}"); }
    }
    #[test]
    /// Verify JSON escaping and mixed text, number, Boolean and NULL types.
    fn escaped_json_and_types() {
        let mut out = Vec::new();
        let mut f = Formatter::new(&mut out, Format::Json, true, false);
        f.start().unwrap(); f.start_row().unwrap();
        for (i, (name, kind, value)) in [("A", Kind::Text, Some("a\"\\\n\u{0000}é")), ("D", Kind::Numeric, Some("-.01")), ("N", Kind::Text, None), ("B", Kind::Bool, Some("1"))].into_iter().enumerate() {
            f.column(i, &Column { name: name.into(), kind }, value).unwrap();
        }
        f.end_row().unwrap(); f.finish().unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "{\"records\":[\n{\"A\":\"a\\\"\\\\\\n\\u0000é\",\"D\":-0.01,\"N\":null,\"B\":true}\n]}\n");
    }
    #[test]
    /// Distinguish NULL from empty string and escape a quoted CSV field.
    fn csv_quotes_null_and_empty() {
        let mut out = Vec::new();
        let mut f = Formatter::new(&mut out, Format::Csv, false, false);
        let col = Column { name: "C".into(), kind: Kind::Text };
        f.start().unwrap(); f.start_row().unwrap();
        for (i, v) in [Some("x,\"y\""), None, Some("")].into_iter().enumerate() { f.column(i, &col, v).unwrap(); }
        f.end_row().unwrap(); f.finish().unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "\"x,\"\"y\"\"\",,\"\"\n");
    }
    #[test]
    /// Verify a well-formed empty array and uppercase hexadecimal conversion.
    fn empty_json() {
        let mut out = Vec::new();
        let mut f = Formatter::new(&mut out, Format::Json, false, false);
        f.start().unwrap(); f.finish().unwrap();
        assert_eq!(out, b"[]\n");
        assert_eq!(hex(&[0, 255, 16]), "00FF10");
    }
}
