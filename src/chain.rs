//! Reading a chain of option quotes and turning it into a volatility smile.

use crate::csv;
use crate::heston::VolQuote;
use crate::implied_vol;
use crate::types::{Market, PricingError, Vanilla};

pub use crate::csv::ParseError;

/// One quoted option.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quote {
    pub option: Vanilla,
    pub price: f64,
}

/// Reads a file with the columns `type,strike,expiry,price`. The expiry is in
/// years, or in days when written like `90d`. Blank lines and lines starting
/// with `#` are skipped.
pub fn parse_csv(text: &str) -> Result<Vec<Quote>, ParseError> {
    csv::rows(text, &["type", "strike", "expiry", "price"])?
        .iter()
        .map(|row| {
            Ok(Quote {
                option: Vanilla {
                    kind: row.kind()?,
                    strike: row.positive("strike")?,
                    expiry: row.expiry()?,
                },
                price: row.positive("price")?,
            })
        })
        .collect()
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
