//! Commands about a single option.

use crate::args::Args;
use crate::text::{fixed, greeks_table, percent, say, simulated};
use crate::CliResult;
use options_pricer::american::{self, American};
use options_pricer::asian::{self, Asian, Averaging};
use options_pricer::barrier::{self, Barrier, BarrierType};
use options_pricer::finite_difference::{self, Grid};
use options_pricer::hedging::{self, HedgePlan};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    bates, black_scholes, heston, implied_vol, merton, monte_carlo, BatesParams, Jumps, McConfig,
    MertonParams, OptionKind, Style,
};
use std::fmt::Write as _;

pub fn price(mut a: Args) -> CliResult<String> {
    let (m, o, style) = (a.market_with_vol()?, a.option()?, a.style()?);
    let dividends = a.cash_dividends()?;
    let default = match style {
        _ if !dividends.is_empty() => "fd",
        Style::European => "bs",
        Style::American => "boundary",
    };
    let method = a.text("method").unwrap_or_else(|| default.into());
    if !dividends.is_empty() && method != "fd" {
        return Err("--cash-dividends needs --method fd".into());
    }
    let line = match method.as_str() {
        "bs" if style == Style::American => {
            return Err(
                "there is no closed form for American options: use boundary, lr, crr, fd or mc"
                    .into(),
            )
        }
        "boundary" if style == Style::European => {
            return Err("--method boundary needs --style american".into())
        }
        "boundary" => format!("{:.6}", american::price(&m, &o).map_err(say)?),
        "bs" => format!("{:.6}", black_scholes::price(&m, &o).map_err(say)?),
        "lr" | "crr" => {
            let kind = if method == "lr" {
                TreeKind::LeisenReimer
            } else {
                TreeKind::CoxRossRubinstein
            };
            let steps = a.count_or("steps", 1001)?;
            format!(
                "{:.6}",
                tree::price(&m, &o, style, kind, steps).map_err(say)?.price
            )
        }
        "fd" => {
            let grid = Grid::default();
            let solution = finite_difference::solve_with_dividends(&m, &o, style, grid, &dividends);
            format!("{:.6}", solution.map_err(say)?.result.price)
        }
        "mc" => {
            let config = a.simulation()?;
            let r = match style {
                Style::European => monte_carlo::european(&m, &o, &config),
                Style::American => monte_carlo::american(&m, &o, &config),
            };
            simulated(&r.map_err(say)?)
        }
        other => {
            return Err(format!(
                "--method: `{other}` is not bs, boundary, lr, crr, fd or mc"
            ))
        }
    };
    a.finish()?;
    Ok(line + "\n")
}

pub fn greeks(mut a: Args) -> CliResult<String> {
    let (m, o, style) = (a.market_with_vol()?, a.option()?, a.style()?);
    a.finish()?;
    let (price, g) = match style {
        Style::European => (black_scholes::price(&m, &o), black_scholes::greeks(&m, &o)),
        Style::American => (american::price(&m, &o), american::greeks(&m, &o)),
    };
    let table = greeks_table(&g.map_err(say)?);
    let mut out = format!("{:<8}{:>12.6}\n{table}", "price", price.map_err(say)?);
    if style == Style::American {
        let solved = American::new(&m, &o).map_err(say)?;
        let side = match o.kind {
            OptionKind::Call => "above",
            OptionKind::Put => "below",
        };
        let _ = match solved.boundary(o.expiry) {
            Some(spot) => writeln!(out, "\nExercise at once if the spot is {side} {spot:.4}."),
            None => writeln!(out, "\nExercising early never pays."),
        };
    }
    Ok(out)
}

pub fn iv(mut a: Args) -> CliResult<String> {
    let (m, o, style) = (a.market()?, a.option()?, a.style()?);
    let quote = a.number("price")?;
    let vol = match style {
        Style::European => implied_vol::european(&m, &o, quote),
        Style::American => implied_vol::american(&m, &o, quote),
    }
    .map_err(say)?;
    a.finish()?;
    Ok(format!("{vol:.6}  ({})\n", percent(vol, 2)))
}

pub fn compare(mut a: Args) -> CliResult<String> {
    let (m, o, style) = (a.market_with_vol()?, a.option()?, a.style()?);
    let config = a.simulation()?;
    a.finish()?;
    let (best, exact) = match style {
        Style::European => ("Black-Scholes", black_scholes::price(&m, &o)),
        Style::American => ("Exercise boundary", american::price(&m, &o)),
    };
    let exact = exact.map_err(say)?;
    let on_tree = |kind| tree::price(&m, &o, style, kind, 1001).map(|r| r.price);
    let on_grid = finite_difference::price(&m, &o, style, Grid::default()).map(|r| r.price);
    let mut out = String::new();
    for (name, price) in [
        (best, Ok(exact)),
        ("Leisen-Reimer tree", on_tree(TreeKind::LeisenReimer)),
        (
            "Cox-Ross-Rubinstein tree",
            on_tree(TreeKind::CoxRossRubinstein),
        ),
        ("Finite differences", on_grid),
    ] {
        let _ = match price {
            Ok(p) => writeln!(out, "{name:<28}{p:.6}"),
            // Some methods refuse some rates, and the others still answer.
            Err(e) => writeln!(out, "{name:<28}{e}"),
        };
    }
    let r = match style {
        Style::European => monte_carlo::european(&m, &o, &config),
        Style::American => monte_carlo::american(&m, &o, &config),
    }
    .map_err(say)?;
    let _ = writeln!(out, "{:<28}{}", "Monte Carlo", simulated(&r));
    if style == Style::American && exact - r.price > r.std_error.max(1e-6) {
        let _ = writeln!(
            out,
            "\nThe simulation can exercise on {} dates only, so it sits a little lower.",
            config.steps
        );
    }
    Ok(out)
}

pub fn barrier(mut a: Args) -> CliResult<String> {
    let (m, option) = (a.market_with_vol()?, a.option()?);
    let barrier = match a.required("barrier")?.as_str() {
        "down-in" => BarrierType::DownIn,
        "down-out" => BarrierType::DownOut,
        "up-in" => BarrierType::UpIn,
        "up-out" => BarrierType::UpOut,
        other => {
            return Err(format!(
                "--barrier: `{other}` is not down-in, down-out, up-in or up-out"
            ))
        }
    };
    let b = Barrier {
        option,
        barrier,
        level: a.number("level")?,
        rebate: a.number_or("rebate", 0.0)?,
    };
    let config = a.simulation()?;
    a.finish()?;
    let exact = barrier::price(&m, &b).map_err(say)?;
    let mc = monte_carlo::barrier(&m, &b, &config).map_err(say)?;
    let vanilla = black_scholes::price(&m, &option).map_err(say)?;
    Ok(format!(
        "{:<28}{exact:.6}\n{:<28}{}\n{:<28}{vanilla:.6}\n",
        "Closed form",
        "Monte Carlo",
        simulated(&mc),
        "Without the barrier"
    ))
}

pub fn asian(mut a: Args) -> CliResult<String> {
    let (m, option) = (a.market_with_vol()?, a.option()?);
    let averaging = match a.text("average").as_deref() {
        None | Some("arithmetic") => Averaging::Arithmetic,
        Some("geometric") => Averaging::Geometric,
        Some(other) => {
            return Err(format!(
                "--average: `{other}` is not arithmetic or geometric"
            ))
        }
    };
    let contract = Asian {
        option,
        averaging,
        fixings: a.count_or("fixings", 12)?,
    };
    let config = a.simulation()?;
    a.finish()?;
    match averaging {
        Averaging::Geometric => {
            let p = asian::geometric_price(&m, &contract).map_err(say)?;
            Ok(format!("{p:.6}\n"))
        }
        Averaging::Arithmetic => {
            let r = monte_carlo::asian(&m, &contract, &config).map_err(say)?;
            Ok(simulated(&r) + "\n")
        }
    }
}

pub fn heston(mut a: Args) -> CliResult<String> {
    let (m, o, p) = (a.market()?, a.option()?, a.heston()?);
    a.finish()?;
    let price = heston::price(&m, &p, &o).map_err(say)?;
    let mut out = model_price(price, heston::smile_vol(&m, &p, &o).ok());
    if !p.satisfies_feller() {
        out += "Note: 2 kappa theta < xi^2, so the variance can touch zero.\n";
    }
    Ok(out)
}

pub fn merton(mut a: Args) -> CliResult<String> {
    let (m, o, jumps) = (a.market_with_vol()?, a.option()?, a.jumps()?);
    a.finish()?;
    let p = MertonParams { vol: m.vol, jumps };
    let price = merton::price(&m, &p, &o).map_err(say)?;
    let calm = black_scholes::price(&m, &o).map_err(say)?;
    let mut out = model_price(price, merton::smile_vol(&m, &p, &o).ok());
    out += &about_jumps(jumps, o.expiry, calm);
    if let Ok(g) = merton::greeks(&m, &p, &o) {
        let _ = write!(out, "\n{}", greeks_table(&g));
    }
    Ok(out)
}

pub fn bates(mut a: Args) -> CliResult<String> {
    let (m, o) = (a.market()?, a.option()?);
    let (heston, jumps) = (a.heston()?, a.jumps()?);
    a.finish()?;
    let p = BatesParams { heston, jumps };
    let price = bates::price(&m, &p, &o).map_err(say)?;
    let calm = heston::price(&m, &heston, &o).map_err(say)?;
    let out = model_price(price, bates::smile_vol(&m, &p, &o).ok());
    Ok(out + &about_jumps(jumps, o.expiry, calm))
}

fn model_price(price: f64, vol: Option<f64>) -> String {
    let mut out = format!("{:<28}{price:.6}\n", "Price");
    // Far in the wings the time value can be too small to invert.
    if let Some(vol) = vol {
        let _ = writeln!(out, "{:<28}{}", "Black-Scholes volatility", percent(vol, 2));
    }
    out
}

fn about_jumps(jumps: Jumps, expiry: f64, calm: f64) -> String {
    let chance = percent(-(-jumps.per_year * expiry).exp_m1(), 2);
    format!(
        "{:<28}{calm:.6}\n{:<28}{chance}\n",
        "Price without jumps", "Chance of a jump by then"
    )
}

pub fn hedge(mut a: Args) -> CliResult<String> {
    let (m, o) = (a.market_with_vol()?, a.option()?);
    let plan = HedgePlan {
        rebalances: a.count_or("rebalances", 63)?,
        realised_vol: a.number_or("realised-vol", m.vol)?,
        drift: a.number_or("drift", m.rate)?,
        jumps: a.jumps_if_given()?,
        cost: a.number_or("cost", 0.0)?,
    };
    let config = McConfig {
        paths: a.count_or("paths", 50_000)?,
        seed: a.count_or("seed", 42)? as u64,
        ..McConfig::default()
    };
    a.finish()?;
    let r = hedging::simulate(&m, &o, &plan, &config).map_err(say)?;
    let mut out = String::new();
    for (name, value) in [
        ("Option sold for", r.premium),
        ("Average profit", r.mean),
        ("Standard deviation", r.std_dev),
        ("Average trading cost", r.mean_cost),
        ("5th percentile", r.quantile(0.05)),
        ("Median", r.quantile(0.5)),
        ("95th percentile", r.quantile(0.95)),
        ("Average of worst 5%", -r.expected_shortfall(0.05)),
    ] {
        let _ = writeln!(out, "{name:<22}{:>10}", fixed(value, 4));
    }
    if plan.jumps != Jumps::NONE {
        let real = MertonParams {
            vol: plan.realised_vol,
            jumps: plan.jumps,
        };
        let _ = writeln!(
            out,
            "\nWith its jumps the price moves {} a year, and the option was sold for {}.",
            percent(real.total_vol(), 1),
            percent(m.vol, 1)
        );
    }
    Ok(out)
}
