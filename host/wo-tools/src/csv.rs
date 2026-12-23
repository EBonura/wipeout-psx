//! CSV the way Python's `csv` module (excel dialect) reads and writes it,
//! and the integer tables the emulator's logs are.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use crate::util::{read_text, Error, Result};

/// Split CSV text into records of fields (quotes, doubled quotes and
/// quoted line breaks handled). Blank lines give empty records.
pub fn records(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => {
                quoted = true;
                any = true;
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                any = true;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if any || !field.is_empty() {
                    row.push(std::mem::take(&mut field));
                }
                rows.push(std::mem::take(&mut row));
                any = false;
            }
            _ => {
                field.push(c);
                any = true;
            }
        }
    }
    if any || !field.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// One field as `csv.writer` writes it (QUOTE_MINIMAL).
pub fn field(text: &str) -> String {
    if text.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// One record as `csv.writer` writes it, with its `\r\n` terminator.
pub fn line(fields: &[String]) -> String {
    let mut out = fields
        .iter()
        .map(|f| field(f))
        .collect::<Vec<_>>()
        .join(",");
    out.push_str("\r\n");
    out
}

/// Column names of an integer table, shared by its rows.
#[derive(Debug)]
pub struct Header {
    names: Vec<String>,
    index: HashMap<String, usize>,
}

impl Header {
    /// A header with these column names.
    pub fn new(names: Vec<String>) -> Rc<Self> {
        let index = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        Rc::new(Self { names, index })
    }

    /// The column names in order.
    pub fn names(&self) -> &[String] {
        &self.names
    }
}

/// One row of an integer table, like the dicts `profile.read_csv` made.
#[derive(Clone, Debug)]
pub struct Row {
    header: Rc<Header>,
    values: Vec<i128>,
}

impl Row {
    /// A row from `(column, value)` pairs, for tests and fixtures.
    pub fn from_pairs(pairs: &[(&str, i64)]) -> Self {
        let header = Header::new(pairs.iter().map(|(k, _)| k.to_string()).collect());
        Self {
            header,
            values: pairs.iter().map(|(_, v)| i128::from(*v)).collect(),
        }
    }

    /// The value in column `key`; a missing column is a bug in the caller's
    /// capture, as Python's KeyError was.
    pub fn get(&self, key: &str) -> i128 {
        self.try_get(key)
            .unwrap_or_else(|| panic!("missing column {key:?}"))
    }

    /// The value in column `key`, if the table has it.
    pub fn try_get(&self, key: &str) -> Option<i128> {
        self.header.index.get(key).map(|&i| self.values[i])
    }

    /// `row.get(key, default)`.
    pub fn get_or(&self, key: &str, default: i128) -> i128 {
        self.try_get(key).unwrap_or(default)
    }

    /// True when the table has column `key`.
    pub fn has(&self, key: &str) -> bool {
        self.header.index.contains_key(key)
    }

    /// Set column `key`, adding it at the end when new (a dict assignment).
    pub fn set(&mut self, key: &str, value: impl Into<i128>) {
        let value = value.into();
        if let Some(&i) = self.header.index.get(key) {
            self.values[i] = value;
            return;
        }
        let mut names = self.header.names.clone();
        names.push(key.to_string());
        self.header = Header::new(names);
        self.values.push(value);
    }

    /// The column names, in order.
    pub fn columns(&self) -> &[String] {
        self.header.names()
    }

    /// The values, in column order.
    pub fn values(&self) -> &[i128] {
        &self.values
    }
}

/// Python's `int(text, 0)`: decimal without leading zeros, or a
/// `0x`/`0o`/`0b` prefix, with an optional sign.
pub fn int_auto(text: &str) -> Option<i128> {
    let text = text.trim();
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let body = body.replace('_', "");
    let lower = body.to_ascii_lowercase();
    let value = if let Some(hex) = lower.strip_prefix("0x") {
        i128::from_str_radix(hex, 16).ok()?
    } else if let Some(oct) = lower.strip_prefix("0o") {
        i128::from_str_radix(oct, 8).ok()?
    } else if let Some(bin) = lower.strip_prefix("0b") {
        i128::from_str_radix(bin, 2).ok()?
    } else {
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if body.len() > 1 && body.starts_with('0') && body.bytes().any(|b| b != b'0') {
            return None;
        }
        body.parse().ok()?
    };
    Some(if negative { -value } else { value })
}

/// `profile.read_csv`: a header row, then rows of integers (`int(v, 0)`).
pub fn read_int_table(path: &Path) -> Result<Vec<Row>> {
    let text = read_text(path)?;
    let mut records = records(&text).into_iter();
    let Some(names) = records.next() else {
        return Ok(Vec::new());
    };
    let header = Header::new(names);
    let mut rows = Vec::new();
    for record in records {
        if record.is_empty() {
            continue;
        }
        if record.len() != header.names.len() {
            return Err(Error::new(format!(
                "{}: a row has {} fields, the header {}",
                path.display(),
                record.len(),
                header.names.len()
            )));
        }
        let values = record
            .iter()
            .map(|v| {
                int_auto(v).ok_or_else(|| {
                    Error::new(format!(
                        "{}: invalid literal for int(): {v:?}",
                        path.display()
                    ))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        rows.push(Row {
            header: Rc::clone(&header),
            values,
        });
    }
    Ok(rows)
}

/// `csv.DictReader` over a file: each row's fields keyed by the header.
pub fn read_dicts(path: &Path) -> Result<Vec<Vec<(String, String)>>> {
    let text = read_text(path)?;
    let mut records = records(&text).into_iter();
    let Some(names) = records.next() else {
        return Ok(Vec::new());
    };
    Ok(records
        .filter(|r| !r.is_empty())
        .map(|r| {
            names
                .iter()
                .cloned()
                .zip(r.into_iter().chain(std::iter::repeat(String::new())))
                .collect()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_int_base_zero() {
        assert_eq!(int_auto("0x1f"), Some(31));
        assert_eq!(int_auto(" 12 "), Some(12));
        assert_eq!(int_auto("0"), Some(0));
        assert_eq!(int_auto("00"), Some(0));
        assert_eq!(int_auto("010"), None);
        assert_eq!(int_auto("-7"), Some(-7));
        assert_eq!(int_auto(""), None);
    }

    #[test]
    fn records_and_quoting() {
        assert_eq!(
            records("a,b\r\n1,\"x,\"\"y\"\"\"\n\n2,3"),
            vec![
                vec!["a".to_string(), "b".into()],
                vec!["1".into(), "x,\"y\"".into()],
                vec![],
                vec!["2".into(), "3".into()],
            ]
        );
        assert_eq!(line(&["a".into(), "b,c".into()]), "a,\"b,c\"\r\n");
    }
}
