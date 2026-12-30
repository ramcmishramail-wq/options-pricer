//! Writes the made-up positions in `data/sample_book.csv`, and the same ones a
//! day later in `data/sample_book_later.csv`.
//!
//! The prices come from a Heston model with known parameters and are rounded
//! to the nearest 0.01, like a real quote. They are not market data.
//!
//! ```text
//! cargo run --release --example sample_book
//! ```

use options_pricer::{american, heston, HestonParams, Market, OptionKind, Style, Vanilla};
use std::error::Error;
use std::fmt::Write;
use std::fs;

const POSITIONS: [(OptionKind, Style, f64, u32, i32); 7] = [
    (OptionKind::Call, Style::American, 105.0, 30, -800),
    (OptionKind::Call, Style::American, 110.0, 91, -600),
    (OptionKind::Call, Style::European, 100.0, 182, 400),
    (OptionKind::Put, Style::American, 95.0, 30, -700),
    (OptionKind::Put, Style::American, 90.0, 91, -500),
    (OptionKind::Put, Style::American, 80.0, 91, 900),
    (OptionKind::Put, Style::European, 95.0, 182, 300),
];

/// Prices every position with `v0` as the variance now, `days` after the start.
fn book(spot: f64, v0: f64, days: u32) -> Result<String, Box<dyn Error>> {
    let market = Market::new(spot, 0.04, 0.01, 0.0);
    let params = HestonParams {
        v0,
        kappa: 2.0,
        theta: 0.055,
        xi: 0.55,
        rho: -0.65,
    };
    let mut out = format!(
        "# Made-up positions from examples/sample_book.rs: spot {spot}, rate 4%, dividend 1%\n\
         type,style,strike,expiry,quantity,price\n\
         share,,,,250,\n"
    );
    for (kind, style, strike, expiry, quantity) in POSITIONS {
        let left = expiry - days;
        let option = Vanilla {
            kind,
            strike,
            expiry: f64::from(left) / 365.0,
        };
        let vol = heston::smile_vol(&market, &params, &option)?;
        let price = match style {
            Style::European => heston::price(&market, &params, &option)?,
            Style::American => american::price(&market.with_vol(vol), &option)?,
        };
        let names = format!("{kind:?},{style:?}").to_lowercase();
        writeln!(out, "{names},{strike},{left}d,{quantity},{price:.2}")?;
    }
    Ok(out)
}

fn main() -> Result<(), Box<dyn Error>> {
    fs::write("data/sample_book.csv", book(100.0, 0.045, 0)?)?;
    // The share price has fallen by 3% and volatility has risen.
    fs::write("data/sample_book_later.csv", book(97.0, 0.058, 1)?)?;
    Ok(())
}
