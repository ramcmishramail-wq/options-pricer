//! Reading a chain of option quotes and turning it into a volatility smile.

use crate::heston::VolQuote;
use crate::implied_vol;
use crate::types::{Market, OptionKind, PricingError, Vanilla};
use std::fmt;

/// One quoted option.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quote {
    pub option: Vanilla,
    pub price: f64,
}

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

/// Reads `type,strike,expiry,price` lines after a header line. Blank lines and
/// lines starting with `#` are skipped.
pub fn parse_csv(text: &str) -> Result<Vec<Quote>, ParseError> {
    let fail = |line: usize, message: String| ParseError { line, message };
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim()))
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'));

    let (number, header) = lines
        .next()
        .ok_or_else(|| fail(1, "the file is empty".into()))?;
    let names: Vec<String> = header
        .split(',')
        .map(|n| n.trim().to_ascii_lowercase())
        .collect();
    if names != ["type", "strike", "expiry", "price"] {
        return Err(fail(
            number,
            "the header must be type,strike,expiry,price".into(),
        ));
    }

    let mut quotes = Vec::new();
    for (number, line) in lines {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let [kind, strike, expiry, price] = fields[..] else {
            return Err(fail(
                number,
                format!("expected 4 fields, found {}", fields.len()),
            ));
        };
        let kind = match kind.to_ascii_lowercase().as_str() {
            "call" | "c" => OptionKind::Call,
            "put" | "p" => OptionKind::Put,
            _ => return Err(fail(number, format!("`{kind}` is not call or put"))),
        };
        let numeric = |name: &str, field: &str| match field.parse::<f64>() {
            Ok(v) if v.is_finite() && v > 0.0 => Ok(v),
            _ => Err(fail(
                number,
                format!("{name} `{field}` is not a number above zero"),
            )),
        };
        quotes.push(Quote {
            option: Vanilla {
                kind,
                strike: numeric("strike", strike)?,
                expiry: numeric("expiry", expiry)?,
            },
            price: numeric("price", price)?,
        });
    }
    Ok(quotes)
}

/// Implied volatility of every quote, in the same order. A quote outside the
/// no-arbitrage bounds gives an error for that quote only.
pub fn implied_vols(m: &Market, quotes: &[Quote]) -> Vec<Result<VolQuote, PricingError>> {
    quotes
        .iter()
        .map(|q| {
            implied_vol::european(m, &q.option, q.price).map(|vol| VolQuote {
                strike: q.option.strike,
                expiry: q.option.expiry,
                vol,
            })
        })
        .collect()
}
