//! Command-line front end for the library.

use options_pricer::american::{self, American};
use options_pricer::asian::{Asian, Averaging};
use options_pricer::barrier::{self, Barrier, BarrierType};
use options_pricer::finite_difference::{self, CashDividend, Grid};
use options_pricer::hedging::{self, HedgePlan};
use options_pricer::strategy::{Instrument, Strategy};
use options_pricer::surface::{Arbitrage, Surface};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    asian, black_scholes, chain, heston, implied_vol, monte_carlo, Greeks, HestonParams, Market,
    McConfig, McResult, OptionKind, Style, Vanilla,
};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::ExitCode;

const HELP: &str = "\
optpricer - price options from the command line

USAGE
  optpricer <command> [--name value]...

COMMANDS
  price     Price one option            --method bs|boundary|lr|crr|fd|mc
                                        --cash-dividends 0.25:1.50,0.75:1.50
  greeks    Sensitivities, and for an American option when to exercise
  iv        Implied volatility          --price <quote>
  compare   Price one option with every method side by side
  barrier   Knock-in or knock-out       --barrier down-in|down-out|up-in|up-out
                                        --level <spot> [--rebate 0]
  asian     Option on an average price  [--fixings 12] [--average arithmetic|geometric]
  heston    Stochastic volatility       --v0 --kappa --theta --xi --rho
  strategy  Multi-leg position          --name straddle|strangle|bull-call-spread|
                                        butterfly|iron-condor|covered-call
                                        --strikes 80,90,110,120
  hedge     Sell an option and delta-hedge it in discrete steps
                                        [--rebalances 63] [--cost 0.1%]
                                        [--realised-vol <vol>] [--drift <rate>]
  surface   Volatility surface from a CSV of quotes, with arbitrage checks
                                        --file <type,strike,expiry,price>
  smile     Volatilities from a CSV of quotes, with a Heston fit
                                        --file <type,strike,expiry,price>

MARKET AND CONTRACT
  --spot 100      Price of the underlying
  --strike 100    Strike price
  --expiry 0.5    Years to expiry; 90d means 90 days
  --vol 0.2       Annual volatility; 20% works too
  --rate 0        Interest rate, continuously compounded
  --dividend 0    Dividend yield, continuously compounded
  --type call     call or put
  --style european   european or american

ACCURACY
  --steps         Tree steps (1001) or simulated time steps (50)
  --paths 200000  Simulated paths
  --seed 42       Random seed

EXAMPLE
  optpricer price --type put --style american --spot 36 --strike 40 \\
                  --rate 6% --vol 20% --expiry 1
";

type CliResult<T> = Result<T, String>;

/// The `--name value` pairs, ticked off as commands read them so that a
/// misspelt option is reported instead of ignored.
struct Args {
    values: BTreeMap<String, String>,
}

impl Args {
    fn parse(raw: &[String]) -> CliResult<Self> {
        let mut values = BTreeMap::new();
        let mut raw = raw.iter();
        while let Some(token) = raw.next() {
            let name = token
                .strip_prefix("--")
                .ok_or_else(|| format!("expected an option such as --spot, found `{token}`"))?;
            let (name, value) = match name.split_once('=') {
                Some((name, value)) => (name, value.to_string()),
                None => {
                    let value = raw
                        .next()
                        .ok_or_else(|| format!("--{name} needs a value"))?;
                    (name, value.clone())
                }
            };
            if values.insert(name.to_string(), value).is_some() {
                return Err(format!("--{name} was given twice"));
            }
        }
        Ok(Args { values })
    }

    fn text(&mut self, name: &str) -> Option<String> {
        self.values.remove(name)
    }

    fn required(&mut self, name: &str) -> CliResult<String> {
        self.text(name)
            .ok_or_else(|| format!("--{name} is required"))
    }

    fn number(&mut self, name: &str) -> CliResult<f64> {
        let text = self.required(name)?;
        parse_number(&text).ok_or_else(|| format!("--{name}: `{text}` is not a number"))
    }

    fn number_or(&mut self, name: &str, default: f64) -> CliResult<f64> {
        if self.values.contains_key(name) {
            self.number(name)
        } else {
            Ok(default)
        }
    }

    fn count_or(&mut self, name: &str, default: usize) -> CliResult<usize> {
        match self.text(name) {
            None => Ok(default),
            Some(text) => text
                .replace('_', "")
                .parse()
                .map_err(|_| format!("--{name}: `{text}` is not a whole number")),
        }
    }

    fn expiry(&mut self) -> CliResult<f64> {
        let text = self.required("expiry")?;
        let years = match text.strip_suffix('d') {
            Some(days) => parse_number(days).map(|d| d / 365.0),
            None => parse_number(&text),
        };
        years.ok_or_else(|| format!("--expiry: `{text}` is not a number of years or days (90d)"))
    }

    /// Market without a volatility, for commands that do not take one.
    fn market(&mut self) -> CliResult<Market> {
        Ok(Market::new(
            self.number("spot")?,
            self.number_or("rate", 0.0)?,
            self.number_or("dividend", 0.0)?,
            0.0,
        ))
    }

    fn market_with_vol(&mut self) -> CliResult<Market> {
        let market = self.market()?;
        Ok(market.with_vol(self.number("vol")?))
    }

    fn option(&mut self) -> CliResult<Vanilla> {
        let kind = match self.text("type").as_deref() {
            None | Some("call") => OptionKind::Call,
            Some("put") => OptionKind::Put,
            Some(other) => return Err(format!("--type: `{other}` is not call or put")),
        };
        Ok(Vanilla {
            kind,
            strike: self.number("strike")?,
            expiry: self.expiry()?,
        })
    }

    /// Dated dividends written as `years:amount,years:amount`.
    fn cash_dividends(&mut self) -> CliResult<Vec<CashDividend>> {
        let Some(text) = self.text("cash-dividends") else {
            return Ok(Vec::new());
        };
        text.split(',')
            .map(|item| {
                let (time, amount) = item.split_once(':')?;
                Some(CashDividend {
                    time: parse_number(time)?,
                    amount: parse_number(amount)?,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(|| format!("--cash-dividends: `{text}` is not like 0.25:1.50,0.75:1.50"))
    }

    fn style(&mut self) -> CliResult<Style> {
        match self.text("style").as_deref() {
            None | Some("european") => Ok(Style::European),
            Some("american") => Ok(Style::American),
            Some(other) => Err(format!("--style: `{other}` is not european or american")),
        }
    }

    fn simulation(&mut self) -> CliResult<McConfig> {
        let default = McConfig::default();
        Ok(McConfig {
            paths: self.count_or("paths", default.paths)?,
            steps: self.count_or("steps", default.steps)?,
            seed: self.count_or("seed", default.seed as usize)? as u64,
            threads: 0,
        })
    }

    fn finish(self) -> CliResult<()> {
        match self.values.keys().next() {
            None => Ok(()),
            Some(name) => Err(format!("--{name} is not an option of this command")),
        }
    }
}

fn parse_number(text: &str) -> Option<f64> {
    let (digits, scale) = match text.strip_suffix('%') {
        Some(digits) => (digits, 0.01),
        None => (text, 1.0),
    };
    let value = digits.trim().parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}

fn say<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn simulated(r: &McResult) -> String {
    let (low, high) = r.confidence_interval();
    format!(
        "{:.6}  (standard error {:.6}, 95% interval {:.6} to {:.6})",
        r.price, r.std_error, low, high
    )
}

fn cmd_price(mut a: Args) -> CliResult<String> {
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

fn greeks_table(g: &Greeks) -> String {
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
        let _ = writeln!(out, "{name:<8}{value:>12.6}  {unit}");
    }
    out
}

fn cmd_greeks(mut a: Args) -> CliResult<String> {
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

fn cmd_iv(mut a: Args) -> CliResult<String> {
    let (m, o, style) = (a.market()?, a.option()?, a.style()?);
    let quote = a.number("price")?;
    let vol = match style {
        Style::European => implied_vol::european(&m, &o, quote),
        Style::American => implied_vol::american(&m, &o, quote),
    }
    .map_err(say)?;
    a.finish()?;
    Ok(format!("{vol:.6}  ({:.2}%)\n", 100.0 * vol))
}

fn cmd_compare(mut a: Args) -> CliResult<String> {
    let (m, o, style) = (a.market_with_vol()?, a.option()?, a.style()?);
    let config = a.simulation()?;
    a.finish()?;
    let european = black_scholes::price(&m, &o).map_err(say)?;
    let best = match style {
        Style::European => ("Black-Scholes", Ok(european)),
        Style::American => ("Exercise boundary", american::price(&m, &o)),
    };
    let on_tree = |kind| tree::price(&m, &o, style, kind, 1001).map(|r| r.price);
    let on_grid = finite_difference::price(&m, &o, style, Grid::default()).map(|r| r.price);
    let mut out = String::new();
    for (name, price) in [
        best,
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
    if style == Style::American {
        let _ = writeln!(
            out,
            "\nThe simulation can exercise on {} dates only, so it sits a little lower.",
            config.steps
        );
    }
    Ok(out)
}

fn cmd_barrier(mut a: Args) -> CliResult<String> {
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

fn cmd_asian(mut a: Args) -> CliResult<String> {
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

fn cmd_heston(mut a: Args) -> CliResult<String> {
    let (m, o) = (a.market()?, a.option()?);
    let p = HestonParams {
        v0: a.number("v0")?,
        kappa: a.number("kappa")?,
        theta: a.number("theta")?,
        xi: a.number("xi")?,
        rho: a.number("rho")?,
    };
    a.finish()?;
    let price = heston::price(&m, &p, &o).map_err(say)?;
    let mut out = format!("{:<28}{price:.6}\n", "Price");
    // Far in the wings the time value can be too small to invert.
    if let Ok(vol) = heston::smile_vol(&m, &p, &o) {
        let _ = writeln!(out, "{:<28}{:.2}%", "Black-Scholes volatility", 100.0 * vol);
    }
    if !p.satisfies_feller() {
        out += "Note: 2 kappa theta < xi^2, so the variance can touch zero.\n";
    }
    Ok(out)
}

fn cmd_strategy(mut a: Args) -> CliResult<String> {
    let m = a.market_with_vol()?;
    let expiry = a.expiry()?;
    let name = a.required("name")?;
    let strikes = a
        .required("strikes")?
        .split(',')
        .map(|s| parse_number(s).ok_or_else(|| format!("--strikes: `{s}` is not a number")))
        .collect::<CliResult<Vec<f64>>>()?;
    a.finish()?;
    let strategy = match (name.as_str(), &strikes[..]) {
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
    .map_err(say)?;

    let mut out = String::new();
    for leg in strategy.legs() {
        let what = match leg.instrument {
            Instrument::Underlying => "underlying".to_string(),
            Instrument::Option(o) => format!("{:?} {}", o.kind, o.strike).to_lowercase(),
        };
        let _ = writeln!(out, "{:>+4}  {what}", leg.quantity);
    }
    let p = strategy.profile(&m).map_err(say)?;
    let label = if p.cost >= 0.0 { "Cost" } else { "Credit" };
    let limit = |v: Option<f64>| v.map_or("unlimited".into(), |v| format!("{v:.4}"));
    let break_evens: Vec<String> = p.break_evens.iter().map(|b| format!("{b:.4}")).collect();
    let _ = writeln!(out, "\n{label:<14}{:.4}", p.cost.abs());
    let _ = writeln!(out, "{:<14}{}", "Max profit", limit(p.max_profit));
    let _ = writeln!(out, "{:<14}{}", "Max loss", limit(p.max_loss));
    let _ = writeln!(out, "{:<14}{}", "Break-even", break_evens.join(", "));
    let chance = 100.0 * p.chance_of_profit;
    let _ = writeln!(out, "{:<14}{chance:.1}%\n", "Profit chance");
    out += &greeks_table(&strategy.greeks(&m).map_err(say)?);
    Ok(out)
}

fn cmd_hedge(mut a: Args) -> CliResult<String> {
    let (m, o) = (a.market_with_vol()?, a.option()?);
    let plan = HedgePlan {
        rebalances: a.count_or("rebalances", 63)?,
        realised_vol: a.number_or("realised-vol", m.vol)?,
        drift: a.number_or("drift", m.rate)?,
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
        let _ = writeln!(out, "{name:<22}{value:>10.4}");
    }
    Ok(out)
}

fn read_quotes(path: &str) -> CliResult<Vec<chain::Quote>> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    chain::parse_csv(&text).map_err(|e| format!("{path}: {e}"))
}

fn cmd_surface(mut a: Args) -> CliResult<String> {
    let m = a.market()?;
    let path = a.required("file")?;
    a.finish()?;
    let quotes = read_quotes(&path)?;
    let vols: Vec<_> = chain::implied_vols(&m, &quotes)
        .into_iter()
        .filter_map(|v| v.ok())
        .collect();
    let surface = Surface::fit(&m, &vols).map_err(say)?;

    let mut out = format!(
        "{:>7}{:>10}{:>9}{:>9}{:>9}{:>9}{:>12}\n",
        "expiry", "a", "b", "rho", "m", "s", "vol error"
    );
    for s in surface.slices() {
        let v = s.svi;
        let _ = writeln!(
            out,
            "{:>7.3}{:>10.5}{:>9.4}{:>9.4}{:>9.4}{:>9.4}{:>11.3}%",
            s.expiry,
            v.a,
            v.b,
            v.rho,
            v.m,
            v.s,
            100.0 * s.rmse
        );
    }

    let _ = write!(out, "\nImplied / local volatility\n{:>7}", "expiry");
    let strikes = [0.8, 0.9, 1.0, 1.1, 1.2].map(|r| r * m.spot);
    for k in strikes {
        let _ = write!(out, "{k:>16.2}");
    }
    out.push('\n');
    for s in surface.slices() {
        let _ = write!(out, "{:>7.3}", s.expiry);
        for k in strikes {
            let implied = 100.0 * surface.vol(k, s.expiry).map_err(say)?;
            let local = surface
                .local_vol(k, s.expiry)
                .map_or("-".into(), |v| format!("{:.2}%", 100.0 * v));
            let _ = write!(out, "{:>16}", format!("{implied:.2}% / {local}"));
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
                "\nButterfly arbitrage near strike {strike:.2} at expiry {expiry}"
            ),
            Arbitrage::Calendar { strike, near, far } => writeln!(
                out,
                "\nCalendar arbitrage near strike {strike:.2} between expiries {near} and {far}"
            ),
        };
    }
    Ok(out)
}

fn cmd_smile(mut a: Args) -> CliResult<String> {
    let m = a.market()?;
    let path = a.required("file")?;
    a.finish()?;
    let quotes = read_quotes(&path)?;
    let vols = chain::implied_vols(&m, &quotes);
    let good: Vec<_> = vols
        .iter()
        .filter_map(|v| v.as_ref().ok().copied())
        .collect();
    let fit = heston::calibrate(&m, &good);

    let mut out = format!(
        "{:<6}{:>9}{:>9}{:>10}{:>10}{:>10}\n",
        "type", "strike", "expiry", "price", "vol", "Heston"
    );
    for (q, vol) in quotes.iter().zip(&vols) {
        let kind = format!("{:?}", q.option.kind).to_lowercase();
        let _ = write!(
            out,
            "{kind:<6}{:>9.2}{:>9.3}{:>10.4}",
            q.option.strike, q.option.expiry, q.price
        );
        match vol {
            Err(_) => out += "  outside the no-arbitrage bounds, skipped\n",
            Ok(v) => {
                let model = fit
                    .as_ref()
                    .ok()
                    .and_then(|f| heston::smile_vol(&m, &f.params, &q.option).ok())
                    .map_or("-".into(), |v| format!("{:.2}%", 100.0 * v));
                let _ = writeln!(out, "{:>9.2}%{model:>10}", 100.0 * v.vol);
            }
        }
    }
    match fit {
        Ok(f) => {
            let p = f.params;
            let _ = writeln!(
                out,
                "\nHeston fit: v0 {:.4}, kappa {:.3}, theta {:.4}, xi {:.3}, rho {:.3}",
                p.v0, p.kappa, p.theta, p.xi, p.rho
            );
            let _ = writeln!(
                out,
                "Typical error: {:.3} volatility points",
                100.0 * f.rmse
            );
        }
        Err(e) => {
            let _ = writeln!(out, "\nNo Heston fit: {e}");
        }
    }
    Ok(out)
}

fn run(raw: &[String]) -> CliResult<String> {
    let Some((command, rest)) = raw.split_first() else {
        return Ok(HELP.into());
    };
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        return Ok(HELP.into());
    }
    let handler = match command.as_str() {
        "help" | "--help" | "-h" => return Ok(HELP.into()),
        "--version" | "-V" => {
            return Ok(concat!("optpricer ", env!("CARGO_PKG_VERSION"), "\n").into())
        }
        "price" => cmd_price,
        "greeks" => cmd_greeks,
        "iv" => cmd_iv,
        "compare" => cmd_compare,
        "barrier" => cmd_barrier,
        "asian" => cmd_asian,
        "heston" => cmd_heston,
        "strategy" => cmd_strategy,
        "hedge" => cmd_hedge,
        "surface" => cmd_surface,
        "smile" => cmd_smile,
        other => return Err(format!("unknown command `{other}`; try `optpricer help`")),
    };
    handler(Args::parse(rest)?)
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match run(&raw) {
        Ok(text) => {
            // A closed pipe (for example `| head`) is not an error.
            let _ = std::io::stdout().write_all(text.as_bytes());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
