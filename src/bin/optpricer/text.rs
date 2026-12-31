//! Numbers and tables as text.

use options_pricer::{Greeks, McResult};
use std::fmt::Write as _;

pub fn say<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// A number with this many decimals, and without a minus sign if all of them
/// are zero.
pub fn fixed(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    match text.strip_prefix('-') {
        Some(rest) if rest.bytes().all(|b| matches!(b, b'0' | b'.')) => rest.into(),
        _ => text,
    }
}

pub fn percent(value: f64, digits: usize) -> String {
    fixed(100.0 * value, digits) + "%"
}

/// A percentage somebody typed, with only the decimals it needs.
pub fn typed_percent(value: f64) -> String {
    format!("{}%", (1e6 * value).round() / 1e4)
}

/// A price as people write it, without the noise of adding two others.
pub fn typed(price: f64) -> f64 {
    (1e6 * price).round() / 1e6
}

pub fn in_days(years: f64) -> String {
    let days = (365e3 * years).round() / 1e3;
    format!("{days} day{}", if days == 1.0 { "" } else { "s" })
}

pub fn simulated(r: &McResult) -> String {
    let (low, high) = r.confidence_interval();
    format!(
        "{:.6}  (standard error {:.6}, 95% interval {:.6} to {:.6})",
        r.price, r.std_error, low, high
    )
}

pub fn greeks_table(g: &Greeks) -> String {
    let rows = [
        ("delta", g.delta, "per 1.00 of spot"),
        ("gamma", g.gamma, "change in delta per 1.00 of spot"),
        ("vega", g.vega / 100.0, "per volatility point"),
        ("theta", g.theta / 365.0, "per calendar day"),
        ("rho", g.rho / 100.0, "per percentage point of rate"),
        (
            "vanna",
            g.vanna / 100.0,
            "change in delta per volatility point",
        ),
        (
            "volga",
            g.volga / 1e4,
            "change in vega per volatility point",
        ),
        ("charm", g.charm / 365.0, "change in delta per calendar day"),
    ];
    let mut out = String::new();
    for (name, value, unit) in rows {
        let _ = writeln!(out, "{name:<8}{:>12}  {unit}", fixed(value, 6));
    }
    out
}
