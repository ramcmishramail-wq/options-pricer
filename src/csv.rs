//! Reads tables from text: a header with the names of the columns, and rows of
//! cells separated by tabs, semicolons or commas.

use crate::types::OptionKind;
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

pub(crate) type Result<T> = std::result::Result<T, ParseError>;

/// A line of the text, cut into cells.
#[derive(Debug, Clone)]
pub(crate) struct Row<'a> {
    pub line: usize,
    cells: Vec<&'a str>,
}

/// A column by its place in the header and the name it has there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Column<'a> {
    pub place: usize,
    pub name: &'a str,
}

/// The header and the rows below it.
pub(crate) struct Sheet<'a> {
    pub header: Row<'a>,
    pub rows: Vec<Row<'a>>,
}

impl<'a> Sheet<'a> {
    /// Takes the first row that `is_header` accepts as the header and leaves out
    /// what is above it. `None` if there is no header.
    pub fn read(rows: &[Row<'a>], is_header: impl Fn(&Row) -> bool) -> Option<Self> {
        let place = rows.iter().position(is_header)?;
        Some(Sheet {
            header: rows[place].clone(),
            rows: rows[place + 1..].to_vec(),
        })
    }

    /// For a table copied from a web page, which can have each name of the header
    /// on a line of its own: takes the names from the lines above the first row of
    /// numbers. They can be out of step with the columns, so check them.
    pub fn below_names(rows: &[Row<'a>]) -> Option<Self> {
        let numbers = |row: &Row| row.cells.iter().filter(|c| number(c).is_some()).count();
        let (above, rows) = rows.split_at(rows.iter().position(|row| numbers(row) > 2)?);
        let line = above.last()?.line;
        let mut names: Vec<&str> = above.iter().flat_map(|row| row.cells.clone()).collect();
        let cells = names.split_off(names.len().checked_sub(rows[0].cells.len())?);
        Some(Sheet {
            header: Row { line, cells },
            rows: rows.to_vec(),
        })
    }

    /// Reads a file that has exactly these columns, in any order.
    pub fn exact<const N: usize>(
        text: &'a str,
        names: [&'a str; N],
    ) -> Result<(Self, [Column<'a>; N])> {
        let Some(sheet) = Self::read(&rows(text), |_| true) else {
            return Err(ParseError {
                line: 1,
                message: "the file is empty".into(),
            });
        };
        let columns = names.map(|name| {
            let mut found = sheet.header.cells.iter();
            let place = found.position(|cell| cell.eq_ignore_ascii_case(name));
            place.map(|place| Column { place, name })
        });
        if sheet.header.cells.len() != N || columns.iter().any(Option::is_none) {
            let names = names.join(",");
            return sheet
                .header
                .fail(format!("the header must be {names}, in any order"));
        }
        for row in &sheet.rows {
            row.fits(&sheet.header)?;
        }
        Ok((sheet, columns.map(|column| column.expect("checked above"))))
    }
}

/// The lines of the text, without blank ones and those starting with `#`.
pub(crate) fn rows(text: &str) -> Vec<Row<'_>> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .filter(|(_, text)| !text.trim().is_empty() && !text.trim().starts_with('#'))
        .map(|(place, text)| Row {
            line: place + 1,
            cells: cells(text),
        })
        .collect()
}

/// Splits a line at its tabs, which a table copied from a web page has, or else
/// at its semicolons or commas. Separators between double quotes do not count.
fn cells(text: &str) -> Vec<&str> {
    let found = ['\t', ';'].into_iter().find(|&c| text.contains(c));
    let separator = found.unwrap_or(',');
    let mut quoted = false;
    text.split(|c| {
        quoted ^= c == '"';
        c == separator && !quoted
    })
    .map(|cell| cell.trim().trim_matches('"').trim())
    .collect()
}

/// A number as people and exchanges write it, so `1,234.50` and the Indian
/// `1,23,456` are fine. A comma in any other place is not.
fn number(text: &str) -> Option<f64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let mut groups = whole.trim_start_matches(['+', '-']).rsplit(',');
    let last = groups.next()?;
    let mut earlier = groups.peekable();
    let grouped = earlier.peek().is_some();
    if fraction.contains(',') || (grouped && last.len() != 3) {
        return None;
    }
    while let Some(group) = earlier.next() {
        let shortest = if earlier.peek().is_some() { 2 } else { 1 };
        if !(shortest..=3).contains(&group.len()) {
            return None;
        }
    }
    let value = text.replace(',', "").parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

/// Years, which can also be written as days, such as `90d` or `90 days`.
fn years(text: &str) -> Option<f64> {
    let mut units = ["d", "day", "days"].iter();
    match units.find_map(|unit| text.strip_suffix(unit)) {
        Some(days) => number(days.trim()).map(|days| days / 365.0),
        None => number(text),
    }
}

impl<'a> Row<'a> {
    /// The time in a line such as `Expiry 30d`, which stands above a table that
    /// does not say when its options expire.
    pub fn heading(&self) -> Option<f64> {
        let text = self.cells.join(" ").to_lowercase();
        let time = text.strip_prefix("expiry")?;
        let time = time.trim_matches(|c: char| c == ':' || c.is_whitespace());
        years(time).filter(|&years| years > 0.0 && years <= 100.0)
    }

    /// The columns, if this row is the header.
    pub fn columns(&self) -> impl Iterator<Item = Column<'a>> + '_ {
        let numbered = self.cells.iter().enumerate();
        numbered.map(|(place, &name)| Column { place, name })
    }

    /// The cell in this column, which is empty if the row ends before it.
    pub fn text(&self, column: Column) -> &'a str {
        self.cells.get(column.place).copied().unwrap_or_default()
    }

    pub fn fail<T>(&self, message: String) -> Result<T> {
        Err(ParseError {
            line: self.line,
            message,
        })
    }

    /// Fails if this row does not have as many cells as the header, apart from
    /// empty ones at the end.
    pub fn fits(&self, header: &Row) -> Result<()> {
        let (expected, found) = (header.cells.len(), self.cells.len());
        let unnamed = self.cells.iter().skip(expected);
        let missing = header.cells.iter().skip(found);
        if unnamed.chain(missing).all(|cell| cell.is_empty()) {
            return Ok(());
        }
        self.fail(format!("expected {expected} fields, found {found}"))
    }

    pub fn number(&self, column: Column) -> Result<f64> {
        let (name, text) = (column.name, self.text(column));
        match number(text) {
            Some(value) => Ok(value),
            None => self.fail(format!("{name} `{text}` is not a number")),
        }
    }

    pub fn positive(&self, column: Column) -> Result<f64> {
        let (name, text) = (column.name, self.text(column));
        match number(text) {
            Some(value) if value > 0.0 => Ok(value),
            _ => self.fail(format!("{name} `{text}` is not a number above zero")),
        }
    }

    /// The time left.
    pub fn expiry(&self, column: Column) -> Result<f64> {
        let (name, text) = (column.name, self.text(column));
        match years(text) {
            // A date written as one number, for example.
            Some(years) if years > 100.0 => self.fail(format!(
                "{name} `{text}` means over 100 years. Write the time left in years or days (90d)"
            )),
            Some(years) if years > 0.0 => Ok(years),
            _ => self.fail(format!(
                "{name} `{text}` is not a number of years or days (90d) above zero"
            )),
        }
    }

    pub fn kind(&self, column: Column) -> Result<OptionKind> {
        let text = self.text(column);
        match text.to_ascii_lowercase().as_str() {
            "call" | "c" | "ce" => Ok(OptionKind::Call),
            "put" | "p" | "pe" => Ok(OptionKind::Put),
            _ => self.fail(format!("`{text}` is not call or put")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::number;

    #[test]
    fn commas_only_separate_thousands() {
        for (text, value) in [
            ("24,000.50", 24000.5),
            ("1,23,456", 123456.0),
            ("-1,234,567.8", -1234567.8),
            ("0.05", 0.05),
            (".5", 0.5),
            ("1e-3", 0.001),
        ] {
            assert_eq!(number(text), Some(value), "{text}");
        }
        for text in [
            "", "-", "0,5", "12,50", "1234,567", "1,2,345", ",345", "1.234,50", "1,,234", "inf",
            "x",
        ] {
            assert_eq!(number(text), None, "{text}");
        }
    }
}
