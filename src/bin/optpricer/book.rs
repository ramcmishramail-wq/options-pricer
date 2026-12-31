//! A whole book of positions: its risk, and why it gained or lost.

use crate::args::Args;
use crate::text::{fixed, in_days, percent, say, typed_percent};
use crate::{read_file, CliResult};
use options_pricer::portfolio::{self, Book, Change, Entry, Holding};
use options_pricer::{Greeks, Market};
use std::fmt::Write as _;

pub fn book(mut a: Args) -> CliResult<String> {
    let m = a.market()?;
    let path = a.required("file")?;
    let days = a.number_or("days", 7.0)?;
    if days <= 0.0 {
        return Err(format!("--days is {days}, but it must be above zero"));
    }
    let confidence = a.number_or("confidence", 0.99)?;
    if confidence <= 0.0 || confidence >= 1.0 {
        return Err(format!(
            "--confidence is {confidence}, but it must be between 0 and 1, such as 95%"
        ));
    }
    let vol = a.number_if_given("vol")?;
    a.finish()?;
    let (book, entries, borrowed) = read_book(&path, m)?;
    let mut out = book_table(&book, &entries, &borrowed).map_err(say)?;
    let delta = book.greeks().map_err(say)?.delta;
    if delta.abs() >= 0.5 {
        let trade = if delta > 0.0 { "Selling" } else { "Buying" };
        let _ = writeln!(
            out,
            "{trade} {:.0} shares would protect the book from small moves.",
            delta.abs()
        );
    }

    let years = days / 365.0;
    let _ = writeln!(
        out,
        "\nProfit after {} if the spot (across) and every volatility (down) change",
        in_days(years)
    );
    out += &stress_table(&book, years).map_err(say)?;

    let vol = match vol {
        Some(vol) => vol,
        None => book
            .average_vol()
            .map_err(say)?
            .ok_or("--vol is required for a book without options")?,
    };
    let risk = book.tail_risk(vol, years, 1.0 - confidence).map_err(say)?;
    let _ = write!(
        out,
        "\nValue at risk        {:>10}  {} of {days}-day periods lose less than this\n\
         Expected shortfall   {:>10}  the average loss in the others\n\
         The spot is assumed to move at random with {} volatility. Real markets fall hard more often.\n",
        fixed(risk.value_at_risk, 2),
        typed_percent(confidence),
        fixed(risk.expected_shortfall, 2),
        percent(vol, 1)
    );
    Ok(out)
}

pub fn explain(mut a: Args) -> CliResult<String> {
    let m = a.market()?;
    let (path, later_path) = (a.required("file")?, a.required("later-file")?);
    let later = Market {
        spot: a.number("later-spot")?,
        rate: a.number_or("later-rate", m.rate)?,
        ..m
    };
    a.finish()?;
    let (before, _, _) = read_book(&path, m)?;
    let (after, _, _) = read_book(&later_path, later)?;
    let e = before.explain(&after).map_err(say)?;
    let value = before.value().map_err(say)?;
    let vol = |book: &Book| -> CliResult<String> {
        let vol = book.average_vol().map_err(say)?;
        Ok(vol.map_or("none".into(), |v| percent(v, 1)))
    };
    // How much closer the first option has come to its expiry.
    let expiry = |book: &Book| {
        book.positions.iter().find_map(|p| match p.holding {
            Holding::Share => None,
            Holding::Option { contract, .. } => Some(contract.expiry),
        })
    };
    let passed = expiry(&before)
        .zip(expiry(&after))
        .map_or("unknown".into(), |(a, b)| in_days(a - b));

    let p = e.parts;
    let mut out = String::new();
    for (name, amount, cause) in [
        ("Value before", value, String::new()),
        ("Value after", value + e.change, String::new()),
        ("Change", e.change, String::new()),
        (
            "  delta",
            p.delta,
            format!("spot {} to {}", m.spot, later.spot),
        ),
        ("  gamma", p.gamma, "delta changing on the way".into()),
        (
            "  vega",
            p.vega,
            format!("average volatility {} to {}", vol(&before)?, vol(&after)?),
        ),
        ("  theta", p.theta, format!("{passed} passing")),
        (
            "  rho",
            p.rho,
            format!(
                "rate {} to {}",
                typed_percent(m.rate),
                typed_percent(later.rate)
            ),
        ),
        (
            "  vanna, volga, charm",
            p.vanna + p.volga + p.charm,
            "several of these at once".into(),
        ),
        (
            "  unexplained",
            e.unexplained(),
            "what the Greeks leave out".into(),
        ),
    ] {
        let line = format!("{name:<22}{:>12}  {cause}", fixed(amount, 2));
        let _ = writeln!(out, "{}", line.trim_end());
    }
    Ok(out)
}

/// Reads a positions file and finds the volatility behind each price. Also
/// gives the lines whose price no volatility explains.
fn read_book(path: &str, m: Market) -> CliResult<(Book, Vec<Entry>, Vec<usize>)> {
    let entries = portfolio::parse_csv(&read_file(path)?).map_err(|e| format!("{path}: {e}"))?;
    if entries.is_empty() {
        return Err(format!("{path}: there are no positions"));
    }
    let (book, borrowed) = Book::from_prices(m, &entries).map_err(|e| format!("{path}: {e}"))?;
    Ok((book, entries, borrowed))
}

/// Every line of a book with its value and Greeks, and their totals.
fn book_table(
    book: &Book,
    entries: &[Entry],
    borrowed: &[usize],
) -> options_pricer::Result<String> {
    let mut out = format!(
        "{:<24}{:>9}{:>9}{:>8}{:>11}{:>9}{:>9}{:>9}{:>11}\n",
        "holding", "quantity", "price", "vol", "value", "delta", "gamma", "vega/pt", "theta/day"
    );
    let figures = |value: f64, g: &Greeks| {
        format!(
            "{:>11}{:>9}{:>9}{:>9}{:>11}\n",
            fixed(value, 2),
            fixed(g.delta, 2),
            fixed(g.gamma, 2),
            fixed(g.vega / 100.0, 2),
            fixed(g.theta / 365.0, 2)
        )
    };
    for (i, (p, e)) in book.positions.iter().zip(entries).enumerate() {
        let (name, price, vol) = match p.holding {
            Holding::Share => ("share".into(), book.market.spot, String::new()),
            Holding::Option {
                contract: o,
                style,
                vol,
            } => {
                let name = format!("{style:?} {:?} {}", o.kind, o.strike).to_lowercase();
                let mark = if borrowed.contains(&i) { '*' } else { '%' };
                (
                    format!("{name} {:.0}d", 365.0 * o.expiry),
                    e.price,
                    format!("{:.1}{mark}", 100.0 * vol),
                )
            }
        };
        let _ = write!(out, "{name:<24}{:>9}{price:>9.2}{vol:>8}", p.quantity);
        out += &figures(p.value(&book.market)?, &p.greeks(&book.market)?);
    }
    let _ = write!(out, "{:<50}", "total");
    out += &figures(book.value()?, &book.greeks()?);
    if !borrowed.is_empty() {
        out +=
            "* No volatility explains this price. The line uses that of its nearest neighbour.\n";
    }
    Ok(out)
}

/// Profit for a grid of spots and volatilities.
fn stress_table(book: &Book, years: f64) -> options_pricer::Result<String> {
    let moves = [-0.2, -0.1, -0.05, 0.0, 0.05, 0.1, 0.2];
    let spots = moves.map(|change| book.market.spot * (1.0 + change));
    let names = moves.map(|change| format!("{:>10}", format!("{:+.0}%", 100.0 * change)));
    let mut out = format!("     {}\n", names.concat());
    let now = book.value()?;
    let profits = |vol: f64| -> options_pricer::Result<(f64, Vec<f64>)> {
        let later = book.after(&Change {
            vol,
            years,
            ..Change::default()
        });
        let values = later.values_at(&spots)?;
        Ok((vol, values.iter().map(|value| value - now).collect()))
    };
    let rows = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0]
        .into_iter()
        .map(profits)
        .collect::<Result<Vec<_>, _>>()?;
    let largest = rows.iter().flat_map(|(_, row)| row);
    let digits = match largest.fold(0.0_f64, |top, p| top.max(p.abs())) {
        top if top >= 100.0 => 0,
        top if top >= 10.0 => 1,
        _ => 2,
    };
    for (vol, row) in rows {
        let _ = write!(out, "x{vol:.2}");
        for profit in row {
            let _ = write!(out, "{:>10}", fixed(profit, digits));
        }
        out += "\n";
    }
    Ok(out)
}
