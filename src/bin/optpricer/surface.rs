//! What the volatilities behind a table of option prices say.

use crate::args::Args;
use crate::quotes::Chain;
use crate::text::{in_days, percent, say, typed};
use crate::CliResult;
use options_pricer::chain::{self, Verdict};
use options_pricer::surface::Arbitrage;
use options_pricer::{
    bates, heston, merton, vol_index, BatesParams, ForwardCurve, HestonParams, Jumps, Market,
    MertonParams, Result, Vanilla, VolQuote,
};
use std::fmt::Write as _;

pub fn surface(a: Args) -> CliResult<String> {
    let chain = Chain::read(a)?;
    let surface = chain.surface()?;
    let Chain {
        market,
        quotes,
        verdicts,
        used,
        note,
        ..
    } = chain;

    let mut out = note;
    let _ = writeln!(
        out,
        "{:>7} {:>7} {:>10} {:>9} {:>8} {:>8} {:>8} {:>8} {:>11}",
        "expiry", "quotes", "forward", "a", "b", "rho", "m", "s", "vol error"
    );
    for s in surface.slices() {
        let v = s.svi;
        let _ = writeln!(
            out,
            "{:>7.3} {:>7} {:>10.2} {:>9.5} {:>8.4} {:>8.4} {:>8.4} {:>8.4} {:>11}",
            s.expiry,
            used.iter().filter(|q| q.expiry == s.expiry).count(),
            surface.forward(s.expiry).map_err(say)?,
            v.a,
            v.b,
            v.rho,
            v.m,
            v.s,
            percent(s.rmse, 3)
        );
    }
    let has_curve = |expiry: f64| surface.slices().iter().any(|s| s.expiry == expiry);
    let _ = write!(
        out,
        "\nThe curves follow {} of the {} quotes.",
        used.iter().filter(|q| has_curve(q.expiry)).count(),
        quotes.len()
    );
    let spare = |v: &&Verdict| matches!(v, Verdict::Spare(_) | Verdict::Vague);
    match verdicts.iter().filter(spare).count() {
        0 => out.push('\n'),
        n => {
            let _ = writeln!(
                out,
                " Another {n} are in the money and say less about volatility."
            );
        }
    }
    let mut thin: Vec<f64> = quotes.iter().map(|q| q.option.expiry).collect();
    thin.sort_by(f64::total_cmp);
    thin.dedup();
    for expiry in thin.into_iter().filter(|&expiry| !has_curve(expiry)) {
        let _ = writeln!(
            out,
            "Expiry {expiry:.3} has too few usable strikes for a curve of its own."
        );
    }
    for (q, verdict) in quotes.iter().zip(&verdicts) {
        let Vanilla { strike, expiry, .. } = q.option;
        let name = format!("The {} {strike} for expiry {expiry:.3}", kind_name(q));
        let _ = match verdict {
            Verdict::Odd(v) => {
                let curve = surface.vol(strike, expiry).map_err(say)?;
                writeln!(
                    out,
                    "{name} looks old or wrong: {} means {} volatility, and the curve says {}.",
                    typed(q.price),
                    percent(v.vol, 2),
                    percent(curve, 2)
                )
            }
            Verdict::Impossible(_) => {
                writeln!(
                    out,
                    "{name} cannot be worth {} at any volatility.",
                    typed(q.price)
                )
            }
            _ => Ok(()),
        };
    }

    let _ = write!(out, "\nImplied / local volatility\n{:>7}", "expiry");
    let strikes = levels_around(market.spot(), &used);
    for k in strikes {
        let _ = write!(out, "{k:>17.2}");
    }
    out.push('\n');
    for s in surface.slices() {
        let _ = write!(out, "{:>7.3}", s.expiry);
        for k in strikes {
            let implied = percent(surface.vol(k, s.expiry).map_err(say)?, 2);
            let local = surface
                .local_vol(k, s.expiry)
                .map_or("-".into(), |v| percent(v, 2));
            let _ = write!(out, "{:>17}", format!("{implied} / {local}"));
        }
        out.push('\n');
    }

    let found = surface.arbitrage(3.0);
    if found.is_empty() {
        out += "\nNo static arbitrage within 3 standard deviations.\n";
    }
    for problem in found {
        let _ = match problem {
            Arbitrage::Butterfly { strike, expiry } => writeln!(
                out,
                "\nButterfly arbitrage near strike {strike:.2} at expiry {expiry:.3}"
            ),
            Arbitrage::Calendar { strike, near, far } => writeln!(
                out,
                "\nCalendar arbitrage near strike {strike:.2} between expiries {near:.3} and {far:.3}"
            ),
        };
    }
    Ok(out)
}

/// The parameters of a fitted model.
enum Model {
    Heston(HestonParams),
    Merton(MertonParams),
    Bates(BatesParams),
}

impl Model {
    /// The volatility that it gives an option.
    fn vol(&self, market: &Market, option: &Vanilla) -> Result<f64> {
        match self {
            Model::Heston(p) => heston::smile_vol(market, p, option),
            Model::Merton(p) => merton::smile_vol(market, p, option),
            Model::Bates(p) => bates::smile_vol(market, p, option),
        }
    }

    /// The parameters as options of the model's own command, in one or two lines.
    fn options(&self) -> Vec<String> {
        let moving = |p: &HestonParams| {
            format!(
                "--v0 {:.5} --kappa {:.3} --theta {:.5} --xi {:.3} --rho {:.3}",
                p.v0, p.kappa, p.theta, p.xi, p.rho
            )
        };
        let jumping = |j: &Jumps| {
            format!(
                "--jumps {:.3} --jump-mean {} --jump-spread {}",
                j.per_year,
                percent(j.mean, 2),
                percent(j.spread, 2)
            )
        };
        match self {
            Model::Heston(p) => vec![moving(p)],
            Model::Merton(p) => {
                vec![format!("--vol {} {}", percent(p.vol, 2), jumping(&p.jumps))]
            }
            Model::Bates(p) => vec![moving(&p.heston), jumping(&p.jumps)],
        }
    }
}

/// Every model with its typical error in volatility, or why it could not be fitted.
type Models = [(&'static str, Result<(f64, Model)>); 3];

fn fit_models(market: &ForwardCurve, quotes: &[VolQuote]) -> Models {
    let heston = heston::calibrate(market, quotes);
    let merton = merton::calibrate(market, quotes);
    let bates = bates::calibrate(market, quotes);
    [
        ("heston", heston.map(|f| (f.rmse, Model::Heston(f.params)))),
        ("merton", merton.map(|f| (f.rmse, Model::Merton(f.params)))),
        ("bates", bates.map(|f| (f.rmse, Model::Bates(f.params)))),
    ]
}

fn describe_models(models: &Models, quotes: &[VolQuote]) -> String {
    let mut out = format!("{:<9}{:>7}  fitted parameters\n", "model", "error");
    for (name, model) in models {
        let _ = match model {
            Ok((error, model)) => {
                let options = model.options().join(&format!("\n{:18}", ""));
                writeln!(out, "{name:<9}{:>7.3}  {options}", 100.0 * error)
            }
            Err(e) => writeln!(out, "{name:<9}{:>7}  {e}", "-"),
        };
    }
    out += "The error is the typical distance from the quotes in volatility points.\n";
    if quotes.iter().all(|q| q.expiry == quotes[0].expiry) {
        out += "One expiry alone says little about kappa and theta.\n";
    }
    out
}

/// How well each model explains the quotes, and with which parameters.
pub fn fit(a: Args) -> CliResult<String> {
    let chain = Chain::read(a)?;
    let models = fit_models(&chain.market, &chain.used);
    Ok(chain.note + &describe_models(&models, &chain.used))
}

/// The same for every quote.
pub fn smile(a: Args) -> CliResult<String> {
    let Chain {
        market,
        quotes,
        verdicts,
        used,
        note,
        ..
    } = Chain::read(a)?;
    let models = fit_models(&market, &used);

    let mut out = note;
    let _ = write!(
        out,
        "{:<6}{:>9}{:>9}{:>10}{:>10}",
        "type", "strike", "expiry", "price", "vol"
    );
    for (name, _) in &models {
        let _ = write!(out, "{name:>9}");
    }
    out.push('\n');
    for (q, verdict) in quotes.iter().zip(&verdicts) {
        let vol = verdict.vol().map_or("-".into(), |v| percent(v.vol, 2));
        let _ = write!(
            out,
            "{:<6}{:>9.2}{:>9.3}{:>10.4}{vol:>10}",
            kind_name(q),
            q.option.strike,
            q.option.expiry,
            q.price
        );
        let market = market.at(q.option.expiry);
        for (_, model) in &models {
            let fitted = model.as_ref().ok();
            let vol = fitted.and_then(|(_, model)| model.vol(&market, &q.option).ok());
            let _ = write!(out, "{:>9}", vol.map_or("-".into(), |v| percent(v, 2)));
        }
        out += match verdict {
            Verdict::Used(_) => "",
            Verdict::Odd(_) => "  not used: looks old or wrong",
            Verdict::Spare(_) | Verdict::Vague => "  not used: in the money",
            Verdict::Impossible(_) => "  not used: no volatility explains it",
        };
        out.push('\n');
    }
    Ok(out + "\n" + &describe_models(&models, &used))
}

pub fn chances(mut a: Args) -> CliResult<String> {
    let given = a.has("levels");
    let levels = given.then(|| a.numbers("levels")).transpose()?;
    let chain = Chain::read(a)?;
    let surface = chain.surface()?;
    let Chain {
        market, used, note, ..
    } = chain;
    let levels = levels.unwrap_or_else(|| {
        // The quoted strikes next to them, which people know.
        let away = |q: &VolQuote, level: f64| (q.strike - level).abs();
        let mut strikes = levels_around(market.spot(), &used)
            .iter()
            .filter_map(|&l| used.iter().min_by(|a, b| away(a, l).total_cmp(&away(b, l))))
            .map(|q| q.strike)
            .collect::<Vec<_>>();
        strikes.dedup();
        strikes
    });

    let mut out = note;
    out += "Levels that the price ends below with this chance\n";
    let _ = write!(out, "{:>7}{:>11}", "expiry", "forward");
    let chances = [0.1, 0.25, 0.5, 0.75, 0.9];
    for chance in chances {
        let _ = write!(out, "{:>11}", percent(chance, 0));
    }
    for s in surface.slices() {
        let forward = surface.forward(s.expiry).map_err(say)?;
        let _ = write!(out, "\n{:>7.3}{forward:>11.2}", s.expiry);
        for chance in chances {
            let level = surface.quantile(chance, s.expiry).map_err(say)?;
            let _ = write!(out, "{level:>11.2}");
        }
    }
    let _ = write!(out, "\n\nChance to end below\n{:>7}", "expiry");
    for level in &levels {
        let _ = write!(out, "{level:>11.2}");
    }
    for s in surface.slices() {
        let _ = write!(out, "\n{:>7.3}", s.expiry);
        for &level in &levels {
            let chance = surface.chance_below(level, s.expiry).map_err(say)?;
            let _ = write!(out, "{:>11}", percent(chance, 1));
        }
    }
    out += "\n\n";
    out += "This is what the prices of options imply. It is not a forecast.\n";
    Ok(out)
}

/// The volatility that the options of all strikes expect together.
pub fn index(mut a: Args) -> CliResult<String> {
    let days = a.number_or("days", 30.0)?;
    if days <= 0.0 {
        return Err(format!("--days is {days}, but it must be above zero"));
    }
    let chain = Chain::read(a)?;
    let surface = chain.surface()?;
    let judged = chain.quotes.iter().zip(&chain.verdicts);
    let trusted: Vec<chain::Quote> = judged
        .filter(|(_, verdict)| matches!(verdict, Verdict::Used(_) | Verdict::Spare(_)))
        .map(|(quote, _)| *quote)
        .collect();
    let strips = vol_index::strips(&chain.market, &trusted).unwrap_or_default();

    let mut out = chain.note;
    let _ = writeln!(
        out,
        "{:>7}{:>9}{:>11}{:>11}{:>10}{:>10}",
        "expiry", "strikes", "lowest", "highest", "formula", "curves"
    );
    for s in surface.slices() {
        let curves = percent(surface.expected_vol(s.expiry).map_err(say)?, 2);
        let _ = match strips.iter().find(|strip| strip.expiry == s.expiry) {
            Some(strip) => writeln!(
                out,
                "{:>7.3}{:>9}{:>11.2}{:>11.2}{:>10}{curves:>10}",
                s.expiry,
                strip.strikes,
                strip.lowest,
                strip.highest,
                percent(strip.vol, 2)
            ),
            None => writeln!(out, "{:>7.3}{:>41}{curves:>10}", s.expiry, "-"),
        };
    }
    let time = days / 365.0;
    let vols = [
        vol_index::over(&strips, time).ok(),
        Some(surface.expected_vol(time).map_err(say)?),
    ];
    let row = |name: &str, scale: f64| {
        let [formula, curves] =
            vols.map(|vol| vol.map_or("-".into(), |vol| percent(scale * vol, 2)));
        format!("{name:<38}{formula:>10}{curves:>10}\n")
    };
    out.push('\n');
    out += &row(&format!("Volatility for the next {}", in_days(time)), 1.0);
    out += &row("Move on a typical day", 252_f64.sqrt().recip());
    let slices = surface.slices();
    let outside = match (slices.first(), slices.last()) {
        (Some(first), _) if time < first.expiry - 1e-9 => Some("soon"),
        (_, Some(last)) if time > last.expiry + 1e-9 => Some("late"),
        _ => None,
    };
    if let Some(far) = outside {
        let _ = writeln!(
            out,
            "No option here expires that {far}, so this is a guess."
        );
    }
    out +=
        "\nThe formula is the one behind India VIX. It adds up the strikes in the table alone.\n\
            The curves fill in those between and beyond them.\n";
    Ok(out)
}

/// Five levels around the spot, a round step apart, that stay within the strikes
/// of the quotes.
fn levels_around(spot: f64, quotes: &[VolQuote]) -> [f64; 5] {
    let reach = |q: &VolQuote| (q.strike / spot - 1.0).abs();
    let reach = quotes.iter().map(reach).fold(0.0, f64::max);
    let steps = [0.1, 0.05, 0.025, 0.01, 0.005];
    let fits = |step: &f64| 2.0 * step <= reach + 1e-9;
    let step = steps.into_iter().find(fits).unwrap_or(0.0025);
    [-2.0, -1.0, 0.0, 1.0, 2.0].map(|n| spot * (1.0 + n * step))
}

fn kind_name(q: &chain::Quote) -> String {
    format!("{:?}", q.option.kind).to_lowercase()
}
