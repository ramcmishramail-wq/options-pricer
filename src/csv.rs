//! A small reader for CSV files with a header line.

use crate::types::OptionKind;
use std::collections::HashMap;
use std::fmt;

/// A line of the file that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Counted from 1, including the header.
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

type Result<T> = std::result::Result<T, ParseError>;

/// One line below the header.
pub(crate) struct Row<'a> {
    line: usize,
    fields: HashMap<&'a str, &'a str>,
}

/// Reads a file that has exactly these columns, in any order. Blank lines and
/// lines starting with `#` are skipped.
pub(crate) fn rows<'a>(text: &'a str, columns: &[&'a str]) -> Result<Vec<Row<'a>>> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim()))
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'));
    let fail = |line, message| ParseError { line, message };

    let Some((line, header)) = lines.next() else {
        return Err(fail(1, "the file is empty".into()));
    };
    let place = |column: &&str| {
        header
            .split(',')
            .position(|name| name.trim().eq_ignore_ascii_case(column))
    };
    let places: Vec<usize> = columns.iter().filter_map(place).collect();
    let count = header.split(',').count();
    if places.len() != columns.len() || count != columns.len() {
        let columns = columns.join(",");
        return Err(fail(
            line,
            format!("the header must be {columns}, in any order"),
        ));
    }

    lines
        .map(|(line, text)| {
            let fields: Vec<&str> = text.split(',').map(str::trim).collect();
            if fields.len() != count {
                let found = fields.len();
                return Err(fail(
                    line,
                    format!("expected {count} fields, found {found}"),
                ));
            }
            let fields = columns.iter().zip(&places).map(|(&c, &p)| (c, fields[p]));
            Ok(Row {
                line,
                fields: fields.collect(),
            })
        })
        .collect()
}

impl Row<'_> {
    pub fn text(&self, column: &str) -> &str {
        self.fields[column]
    }

    pub fn fail<T>(&self, message: String) -> Result<T> {
        Err(ParseError {
            line: self.line,
            message,
        })
    }

    pub fn number(&self, column: &str) -> Result<f64> {
        let text = self.text(column);
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(v),
            _ => self.fail(format!("{column} `{text}` is not a number")),
        }
    }

    pub fn positive(&self, column: &str) -> Result<f64> {
        match self.number(column) {
            Ok(v) if v > 0.0 => Ok(v),
            _ => {
                let text = self.text(column);
                self.fail(format!("{column} `{text}` is not a number above zero"))
            }
        }
    }

    /// Years left, which can also be written as days, such as `90d`.
    pub fn expiry(&self) -> Result<f64> {
        let text = self.text("expiry");
        let years = match text.strip_suffix('d') {
            Some(days) => days.trim().parse::<f64>().map(|d| d / 365.0),
            None => text.parse::<f64>(),
        };
        match years {
            Ok(years) if years > 0.0 && years.is_finite() => Ok(years),
            _ => self.fail(format!(
                "expiry `{text}` is not a number of years or days (90d) above zero"
            )),
        }
    }

    pub fn kind(&self) -> Result<OptionKind> {
        let text = self.text("type");
        match text.to_ascii_lowercase().as_str() {
            "call" | "c" => Ok(OptionKind::Call),
            "put" | "p" => Ok(OptionKind::Put),
            _ => self.fail(format!("`{text}` is not call or put")),
        }
    }
}
