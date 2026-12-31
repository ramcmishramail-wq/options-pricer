//! Option prices from files, and the market that they point to.

use crate::args::{parse_time, Args};
use crate::text::{fixed, percent, say};
use crate::{read_file, CliResult};
use options_pricer::chain::{self, Verdict};
use options_pricer::parity::{self, Parity};
use options_pricer::surface::Surface;
use options_pricer::table::{self, Source, Table};
use options_pricer::VolQuote;
use options_pricer::{ForwardCurve, Market, Vanilla};
use std::fmt::Write as _;

/// Option prices from a file, and what they say about their market.
pub struct Chain {
    pub market: ForwardCurve,
    pub quotes: Vec<chain::Quote>,
    pub source: Source,
    /// What each quote is good for.
    pub verdicts: Vec<Verdict>,
    /// The volatilities that the curves follow.
    pub used: Vec<VolQuote>,
    /// Where the prices, the spot and the rates came from.
    pub note: String,
}

impl Chain {
    pub fn read(mut a: Args) -> CliResult<Self> {
        let given = a.number_if_given("spot")?;
        let rate = a.number_if_given("rate")?;
        let dividend = a.number_if_given("dividend")?;
        let (Table { quotes, source, .. }, mut note) = read_quotes(a)?;
        let spot = spot_or_found(given, &quotes, rate, dividend)?;
        let mut read = Vec::new();
        if given.is_none() {
            read.push(format!("spot {}", fixed(spot, 2)));
        }
        let plain = Market::new(spot, rate.unwrap_or(0.0), dividend.unwrap_or(0.0), 0.0);
        let market = match Parity::fit(spot, &quotes) {
            _ if rate.is_some() && dividend.is_some() => ForwardCurve::from(&plain),
            Err(e) => {
                let missing = match (rate, dividend) {
                    (None, None) => "Rate and dividend yield",
                    (None, _) => "Rate",
                    _ => "Dividend yield",
                };
                note += &format!("{missing} taken as 0: {e}\n");
                ForwardCurve::from(&plain)
            }
            Ok(found) => {
                let curve = found.curve(rate, dividend).map_err(say)?;
                if rate.is_none() {
                    let error = found.error.map_or(String::new(), |error| {
                        format!(" (give or take {})", percent(error, 2))
                    });
                    read.push(format!("rate {}{error}", percent(curve.rate(), 2)));
                }
                if dividend.is_none() {
                    let yield_ = curve.rate() - found.rate + found.dividend;
                    read.push(format!("dividend yield {}", percent(yield_, 2)));
                }
                curve
            }
        };
        if !read.is_empty() {
            note += &format!("Read from the calls and puts: {}\n", read.join(", "));
        }
        if !note.is_empty() {
            note.push('\n');
        }
        let verdicts = chain::screen(&market, &quotes);
        let used = verdicts.iter().filter_map(Verdict::used).collect();
        Ok(Chain {
            market,
            quotes,
            source,
            verdicts,
            used,
            note,
        })
    }

    pub fn surface(&self) -> CliResult<Surface> {
        Surface::fit(&self.market, &self.used).map_err(say)
    }

    /// The quote of an option.
    pub fn find(&self, option: &Vanilla) -> CliResult<(&chain::Quote, &Verdict)> {
        let mut quotes = self.quotes.iter().zip(&self.verdicts);
        if let Some(found) = quotes.find(|(quote, _)| quote.option == *option) {
            return Ok(found);
        }
        // The nearest strikes on either side that would do.
        let like =
            |q: &&chain::Quote| q.option.kind == option.kind && q.option.expiry == option.expiry;
        let strikes = || self.quotes.iter().filter(like).map(|q| q.option.strike);
        let below = strikes().filter(|&k| k < option.strike).reduce(f64::max);
        let above = strikes().filter(|&k| k > option.strike).reduce(f64::min);
        let near = match (below, above) {
            (Some(a), Some(b)) => format!("The nearest that do are {a} and {b}"),
            (Some(k), None) | (None, Some(k)) => format!("The nearest that does is {k}"),
            (None, None) => "None with this expiry does".into(),
        };
        let kind = format!("{:?}", option.kind).to_lowercase();
        let missing = match self.source {
            Source::BidAsk => "bid and ask",
            Source::Price | Source::LastTrade => "price",
        };
        let strike = option.strike;
        Err(format!(
            "--strikes: the {kind} {strike} has no {missing}. {near}"
        ))
    }
}

/// Reads the files with the option prices, once all other options are taken. Also
/// gives a line on where the prices come from, unless it goes without saying.
fn read_quotes(mut a: Args) -> CliResult<(Table, String)> {
    let file = a.required("file")?;
    let expiries = a.text("expiry").unwrap_or_default();
    a.finish()?;
    // The name of one file can have a comma in it.
    let paths: Vec<&str> = match std::path::Path::new(&file).exists() {
        true => vec![&file],
        false => file.split(',').map(str::trim).collect(),
    };
    let texts: Vec<String> = paths
        .iter()
        .map(|p| read_file(p))
        .collect::<CliResult<_>>()?;
    let explain = |(place, e): (usize, table::ParseError)| format!("{}: {e}", paths[place]);

    // Every file that does not say when its options expire takes the next time.
    let mut left = expiries.split(',').filter(|_| !expiries.is_empty());
    let mut undated = Vec::new();
    let mut tables: Vec<(&str, Option<f64>)> = Vec::new();
    for (place, text) in texts.iter().enumerate() {
        let mut years = None;
        if !table::has_expiries(text).map_err(|e| explain((place, e)))? {
            undated.push(paths[place]);
            years = left
                .next()
                .map(|text| parse_time("expiry", text))
                .transpose()?;
        }
        if years.is_some_and(|years| years <= 0.0) {
            return Err("--expiry must be above zero".into());
        }
        tables.push((text, years));
    }
    let missing = tables.iter().filter(|table| table.1.is_some()).count() < undated.len();
    if missing || left.next().is_some() {
        return Err(match &undated[..] {
            [] => format!("--expiry is not needed: {file} already says when its options expire"),
            [path] => format!("--expiry must say when the options in {path} expire, such as 30d"),
            _ => format!(
                "--expiry must say when the options in {} expire, in this order, such as 30d,58d",
                undated.join(" and ")
            ),
        });
    }

    let table = table::read_all(&tables).map_err(explain)?;
    let (source, missing) = match table.source {
        Source::Price => ("", "price"),
        Source::BidAsk => ("Prices are halfway between bid and ask. ", "bid or no ask"),
        Source::LastTrade => ("Prices are the last trades, so some may be old. ", "trade"),
    };
    let left_out = match table.unpriced {
        0 => String::new(),
        1 => format!("Left out: 1 option with no {missing}."),
        n => format!("Left out: {n} options with no {missing}."),
    };
    let note = format!("{source}{left_out}");
    let end = if note.is_empty() { "" } else { "\n" };
    Ok((table, format!("{}{end}", note.trim_end())))
}

/// The spot that was given, or the one that the quotes point to.
fn spot_or_found(
    given: Option<f64>,
    quotes: &[chain::Quote],
    rate: Option<f64>,
    dividend: Option<f64>,
) -> CliResult<f64> {
    let needed = |e| format!("--spot is required here: {e}");
    given.map_or_else(|| parity::spot(quotes, rate, dividend).map_err(needed), Ok)
}

pub fn parity(mut a: Args) -> CliResult<String> {
    let given = a.number_if_given("spot")?;
    let (Table { quotes, .. }, mut note) = read_quotes(a)?;
    let spot = spot_or_found(given, &quotes, None, None)?;
    let found = Parity::fit(spot, &quotes).map_err(say)?;
    if given.is_none() {
        note += &format!("Read from the calls and puts: spot {}\n", fixed(spot, 2));
    }
    if !note.is_empty() {
        note.push('\n');
    }
    let mut out = format!(
        "{note}{:>6}{:>7}{:>12}{:>9}{:>10}{:>9}\n",
        "expiry", "pairs", "forward", "rate", "dividend", "error"
    );
    let error = |e: Option<f64>| e.map_or("?".into(), |e| percent(e, 2));
    let mut odd = String::new();
    for f in &found.expiries {
        let _ = writeln!(
            out,
            "{:>6.3}{:>7}{:>12.4}{:>9}{:>10}{:>9}",
            f.expiry,
            f.pairs.len(),
            f.price,
            percent(f.rate, 2),
            percent(f.dividend, 2),
            error(f.error),
        );
        for p in f.pairs.iter().filter(|p| p.suspect) {
            let _ = writeln!(
                odd,
                "The call and put at {} for expiry {:.3} are {:.2} out of line, so one price is probably wrong.",
                p.strike,
                f.expiry,
                p.gap.abs()
            );
        }
    }
    let _ = writeln!(
        out,
        "{:<25}{:>9}{:>10}{:>9}",
        "all",
        percent(found.rate, 2),
        percent(found.dividend, 2),
        error(found.error)
    );
    if found.trust < 0.8 {
        let _ = writeln!(
            out,
            "\nWith so little time left, the prices hardly tell the interest rate.\n\
             The last line leans towards a usual rate of {}.",
            percent(parity::USUAL_RATE, 0)
        );
    }
    if !odd.is_empty() {
        out += "\n";
        out += &odd;
    }
    Ok(out)
}
