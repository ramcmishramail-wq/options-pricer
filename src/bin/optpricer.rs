//! Command-line front end for the library.

use options_pricer::american::{self, American};
use options_pricer::asian::{Asian, Averaging};
use options_pricer::barrier::{self, Barrier, BarrierType};
use options_pricer::chain::{self, Verdict};
use options_pricer::finite_difference::{self, CashDividend, Grid};
use options_pricer::hedging::{self, HedgePlan};
use options_pricer::heston::VolQuote;
use options_pricer::parity::{self, Parity};
use options_pricer::portfolio::{self, Book, Change, Entry, Holding};
use options_pricer::strategy::{Instrument, Leg, Profile, Strategy};
use options_pricer::surface::{Arbitrage, Surface};
use options_pricer::table::{self, Source, Table};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    asian, black_scholes, heston, implied_vol, monte_carlo, vol_index, ForwardCurve, Greeks,
    HestonParams, Market, McConfig, McResult, OptionKind, Style, Vanilla,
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
  book      Value, Greeks and risk of a whole book from a CSV of positions
                                        --file <type,style,strike,expiry,
                                                quantity,price>
                                        [--days 7] [--confidence 99%]
  explain   Why a book gained or lost between two moments
                                        --file <before> --later-file <after>
                                        --later-spot <spot> [--later-rate <rate>]
  parity    Interest rate, dividend yield and forward prices behind the prices
            of European calls and puts  --file <type,strike,expiry,price>
  surface   Volatility surface from the same file, with arbitrage checks
  smile     Volatility of each quote in it, with a Heston fit
  chances   How likely the quotes make each final share price
                                        [--levels 90,110]
  index     The volatility that all of them expect together, as in India VIX
                                        [--days 30]
  strategy  A position as above, opened at these prices
                                        --name --strikes [--at 58d]
            These six read --spot, --rate and --dividend from the quotes if
            they are missing. The file can also be the option table of an
            exchange, with the calls left of the strike and the puts right of it.
            Then say when they expire   --file <table> --expiry 30d
            Several expiries at once    --file <one>,<other> --expiry 30d,58d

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

    fn number_if_given(&mut self, name: &str) -> CliResult<Option<f64>> {
        let given = self.values.contains_key(name);
        given.then(|| self.number(name)).transpose()
    }

    fn number_or(&mut self, name: &str, default: f64) -> CliResult<f64> {
        Ok(self.number_if_given(name)?.unwrap_or(default))
    }

    /// Numbers with commas between them.
    fn numbers(&mut self, name: &str) -> CliResult<Vec<f64>> {
        self.required(name)?
            .split(',')
            .map(|s| parse_number(s).ok_or_else(|| format!("--{name}: `{s}` is not a number")))
            .collect()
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
        parse_time("expiry", &self.required("expiry")?)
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

/// Years, or days when written like `90d`.
/// The time that `option` gives, in years.
fn parse_time(option: &str, text: &str) -> CliResult<f64> {
    let years = match text.strip_suffix('d') {
        Some(days) => parse_number(days).map(|d| d / 365.0),
        None => parse_number(text),
    };
    match years {
        Some(years) if years > 100.0 => Err(format!(
            "--{option}: `{text}` means over 100 years. Write the time left in years or days (90d)"
        )),
        Some(years) => Ok(years),
        None => Err(format!(
            "--{option}: `{text}` is not a number of years or days (90d)"
        )),
    }
}

fn say<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// A number with this many decimals, and without a minus sign if all of them
/// are zero.
fn fixed(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    match text.strip_prefix('-') {
        Some(rest) if rest.bytes().all(|b| matches!(b, b'0' | b'.')) => rest.into(),
        _ => text,
    }
}

fn percent(value: f64, digits: usize) -> String {
    fixed(100.0 * value, digits) + "%"
}

/// A percentage somebody typed, with only the decimals it needs.
fn typed_percent(value: f64) -> String {
    format!("{}%", (1e6 * value).round() / 1e4)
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
        let _ = writeln!(out, "{name:<8}{:>12}  {unit}", fixed(value, 6));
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
    Ok(format!("{vol:.6}  ({})\n", percent(vol, 2)))
}

fn cmd_compare(mut a: Args) -> CliResult<String> {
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
        let _ = writeln!(out, "{:<28}{}", "Black-Scholes volatility", percent(vol, 2));
    }
    if !p.satisfies_feller() {
        out += "Note: 2 kappa theta < xi^2, so the variance can touch zero.\n";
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

fn cmd_strategy(mut a: Args) -> CliResult<String> {
    if a.values.contains_key("file") {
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
        let (price, curve, remark) = match leg.instrument {
            Instrument::Underlying => (surface.spot(), surface.spot(), ""),
            Instrument::Option(o) => {
                let (quote, verdict) = chain.find(&o)?;
                let remark = match verdict {
                    Verdict::Odd(_) | Verdict::Impossible(_) => {
                        "  looks old or wrong, so you may not get it"
                    }
                    _ => "",
                };
                gap += leg.quantity.abs() * quote.error;
                let price = quote.price + leg.quantity.signum() * quote.error;
                (price, surface.price(&o).map_err(say)?, remark)
            }
        };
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
    let mut about_cost = vec![("By the curves", fixed(worth.abs(), 4))];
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
        let _ = writeln!(out, "{name:<22}{:>10}", fixed(value, 4));
    }
    Ok(out)
}

fn read_file(path: &str) -> CliResult<String> {
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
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
fn spot_or_found(given: Option<f64>, quotes: &[chain::Quote]) -> CliResult<f64> {
    let find = || parity::spot(quotes).map_err(|e| format!("--spot is required here: {e}"));
    given.map_or_else(find, Ok)
}

fn cmd_parity(mut a: Args) -> CliResult<String> {
    let given = a.number_if_given("spot")?;
    let (Table { quotes, .. }, mut note) = read_quotes(a)?;
    let spot = spot_or_found(given, &quotes)?;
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
    if !odd.is_empty() {
        out += "\n";
        out += &odd;
    }
    Ok(out)
}

/// Option prices from a file, and what they say about their market.
struct Chain {
    market: ForwardCurve,
    quotes: Vec<chain::Quote>,
    source: Source,
    /// What each quote is good for.
    verdicts: Vec<Verdict>,
    /// The volatilities that the curves follow.
    used: Vec<VolQuote>,
    /// Where the prices, the spot and the rates came from.
    note: String,
}

impl Chain {
    fn read(mut a: Args) -> CliResult<Self> {
        let given = a.number_if_given("spot")?;
        let rate = a.number_if_given("rate")?;
        let dividend = a.number_if_given("dividend")?;
        let (Table { quotes, source, .. }, mut note) = read_quotes(a)?;
        let spot = spot_or_found(given, &quotes)?;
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

    fn surface(&self) -> CliResult<Surface> {
        Surface::fit(&self.market, &self.used).map_err(say)
    }

    /// The quote of an option.
    fn find(&self, option: &Vanilla) -> CliResult<(&chain::Quote, &Verdict)> {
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

/// A price as people write it, without the noise of adding two others.
fn typed(price: f64) -> f64 {
    (1e6 * price).round() / 1e6
}

fn kind_name(q: &chain::Quote) -> String {
    format!("{:?}", q.option.kind).to_lowercase()
}

fn cmd_surface(a: Args) -> CliResult<String> {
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

fn cmd_chances(mut a: Args) -> CliResult<String> {
    let given = a.values.contains_key("levels");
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
fn cmd_index(mut a: Args) -> CliResult<String> {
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

fn cmd_smile(a: Args) -> CliResult<String> {
    let Chain {
        market,
        quotes,
        verdicts,
        used,
        note,
        ..
    } = Chain::read(a)?;
    let fit = heston::calibrate(&market, &used);

    let mut out = note;
    let _ = writeln!(
        out,
        "{:<6}{:>9}{:>9}{:>10}{:>10}{:>10}",
        "type", "strike", "expiry", "price", "vol", "Heston"
    );
    for (q, verdict) in quotes.iter().zip(&verdicts) {
        let _ = write!(
            out,
            "{:<6}{:>9.2}{:>9.3}{:>10.4}",
            kind_name(q),
            q.option.strike,
            q.option.expiry,
            q.price
        );
        let remark = match verdict {
            Verdict::Used(_) => "",
            Verdict::Odd(_) => "  not used: looks old or wrong",
            Verdict::Spare(_) | Verdict::Vague => "  not used: in the money",
            Verdict::Impossible(_) => "  not used: no volatility explains it",
        };
        let vol = verdict.vol().map_or("-".into(), |v| percent(v.vol, 2));
        let model = fit
            .as_ref()
            .ok()
            .and_then(|f| heston::smile_vol(&market.at(q.option.expiry), &f.params, &q.option).ok())
            .map_or("-".into(), |v| percent(v, 2));
        let _ = writeln!(out, "{vol:>10}{model:>10}{remark}");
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
            if used.iter().all(|q| q.expiry == used[0].expiry) {
                out += "One expiry alone says little about kappa and theta.\n";
            }
        }
        Err(e) => {
            let _ = writeln!(out, "\nNo Heston fit: {e}");
        }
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

fn cmd_book(mut a: Args) -> CliResult<String> {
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
    let vol = a
        .values
        .contains_key("vol")
        .then(|| a.number("vol"))
        .transpose()?;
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

fn in_days(years: f64) -> String {
    let days = (365e3 * years).round() / 1e3;
    format!("{days} day{}", if days == 1.0 { "" } else { "s" })
}

fn cmd_explain(mut a: Args) -> CliResult<String> {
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
        "book" => cmd_book,
        "explain" => cmd_explain,
        "parity" => cmd_parity,
        "surface" => cmd_surface,
        "smile" => cmd_smile,
        "chances" => cmd_chances,
        "index" => cmd_index,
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
