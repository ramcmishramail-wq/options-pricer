//! Positions of several options, priced with one volatility or opened at the prices
//! of an option table.

use crate::args::{parse_time, Args};
use crate::quotes::Chain;
use crate::text::{fixed, greeks_table, in_days, percent, say};
use crate::CliResult;
use options_pricer::chain::Verdict;
use options_pricer::strategy::{Instrument, Leg, Profile, Strategy};
use options_pricer::table::Source;
use std::fmt::Write as _;

pub fn strategy(mut a: Args) -> CliResult<String> {
    if a.has("file") {
        return strategy_at_quotes(a);
    }
    let m = a.market_with_vol()?;
    let expiry = a.expiry()?;
    let name = a.required("name")?;
    let strikes = a.numbers("strikes")?;
    a.finish()?;
    let strategy = named_strategy(&name, &strikes, expiry)?;

    let mut out = String::new();
    for leg in strategy.legs() {
        let _ = writeln!(out, "{:>+4}  {}", leg.quantity, leg_name(leg));
    }
    out.push('\n');
    out += &profile_table(&strategy.profile(&m).map_err(say)?, &[]);
    out.push('\n');
    out += &greeks_table(&strategy.greeks(&m).map_err(say)?);
    Ok(out)
}

/// A position opened at the prices of an option table.
fn strategy_at_quotes(mut a: Args) -> CliResult<String> {
    let name = a.required("name")?;
    let strikes = a.numbers("strikes")?;
    let at = a.text("at").map(|text| parse_time("at", &text));
    let at = at.transpose()?;
    let chain = Chain::read(a)?;
    let surface = chain.surface()?;

    let mut dates: Vec<f64> = chain.quotes.iter().map(|q| q.option.expiry).collect();
    dates.sort_by(f64::total_cmp);
    dates.dedup();
    let expiry = match at {
        None => dates[0],
        Some(at) => *dates
            .iter()
            .find(|&&date| (date - at).abs() < 1e-6)
            .ok_or_else(|| {
                let dates: Vec<String> = dates.iter().map(|&date| in_days(date)).collect();
                format!(
                    "--at is {}, but the options expire in {}",
                    in_days(at),
                    dates.join(" or ")
                )
            })?,
    };
    let strategy = named_strategy(&name, &strikes, expiry)?;

    let mut out = chain.note.clone();
    let title = format!("expiry {expiry:.3}");
    let _ = writeln!(out, " {title:<23}{:>10}{:>10}", "price", "curve");
    let mut gap = 0.0;
    for leg in strategy.legs() {
        let mut remark = "";
        if let Instrument::Option(o) = leg.instrument {
            let (quote, verdict) = chain.find(&o)?;
            gap += leg.quantity.abs() * quote.error;
            if matches!(verdict, Verdict::Odd(_) | Verdict::Impossible(_)) {
                remark = "  looks old or wrong, so you may not get it";
            }
        }
        let price = leg.price(&chain.quotes, surface.spot()).map_err(say)?;
        let curve = leg.value_at(surface.spot(), &surface).map_err(say)?;
        let _ = writeln!(
            out,
            "{:>+4}  {:<18}{:>10}{:>10}{remark}",
            leg.quantity,
            leg_name(leg),
            fixed(price, 2),
            fixed(curve, 2)
        );
    }
    let cost = strategy.cost(&chain.quotes, surface.spot()).map_err(say)?;
    let worth = strategy.value(&surface).map_err(say)?;
    // Counted like the line above it, which is a cost or a credit.
    let worth = if cost < 0.0 { -worth } else { worth };
    let mut about_cost = vec![("By the curves", fixed(worth, 4))];
    if chain.source == Source::BidAsk {
        let note = "  for buying at the ask and selling at the bid";
        about_cost.push(("Bid-ask gap", fixed(gap, 4) + note));
    }
    let profile = strategy.profile_at(cost, &surface).map_err(say)?;
    out.push('\n');
    out += &profile_table(&profile, &about_cost);
    out.push('\n');
    out += &greeks_table(&strategy.greeks(&surface).map_err(say)?);
    out += "\nThe chance is what the prices of options imply. It is not a forecast.\n";
    if chain.source != Source::BidAsk {
        out += "There are no bids and asks in this file, so the real cost is a little higher.\n";
    }
    Ok(out)
}

/// One of the positions that have a name.
fn named_strategy(name: &str, strikes: &[f64], expiry: f64) -> CliResult<Strategy> {
    match (name, strikes) {
        ("straddle", &[k]) => Strategy::straddle(k, expiry),
        ("covered-call", &[k]) => Strategy::covered_call(k, expiry),
        ("strangle", &[p, c]) => Strategy::strangle(p, c, expiry),
        ("bull-call-spread", &[l, h]) => Strategy::bull_call_spread(l, h, expiry),
        ("butterfly", &[l, k, h]) => Strategy::butterfly(l, k, h, expiry),
        ("iron-condor", &[a, b, c, d]) => Strategy::iron_condor([a, b, c, d], expiry),
        ("straddle" | "covered-call", _) => return Err(format!("{name} takes 1 strike")),
        ("strangle" | "bull-call-spread", _) => return Err(format!("{name} takes 2 strikes")),
        ("butterfly", _) => return Err("butterfly takes 3 strikes".into()),
        ("iron-condor", _) => return Err("iron-condor takes 4 strikes".into()),
        _ => return Err(format!("--name: `{name}` is not a known strategy")),
    }
    .map_err(say)
}

fn leg_name(leg: &Leg) -> String {
    match leg.instrument {
        Instrument::Underlying => "underlying".into(),
        Instrument::Option(o) => format!("{:?} {}", o.kind, o.strike).to_lowercase(),
    }
}

/// What a position costs and can earn, with other lines about the cost.
fn profile_table(p: &Profile, about_cost: &[(&str, String)]) -> String {
    let label = if p.cost >= 0.0 { "Cost" } else { "Credit" };
    let limit = |v: Option<f64>| v.map_or("unlimited".into(), |v| fixed(v, 4));
    let break_evens: Vec<String> = p.break_evens.iter().map(|&b| fixed(b, 4)).collect();
    let break_evens = match &break_evens[..] {
        [] => "none".into(),
        some => some.join(", "),
    };
    let mut rows = vec![(label, fixed(p.cost.abs(), 4))];
    rows.extend_from_slice(about_cost);
    rows.extend([
        ("Max profit", limit(p.max_profit)),
        ("Max loss", limit(p.max_loss)),
        ("Break-even", break_evens),
        ("Profit chance", percent(p.chance_of_profit, 1)),
    ]);
    let rows = rows.iter();
    rows.map(|(name, value)| format!("{name:<14}{value}\n"))
        .collect()
}
