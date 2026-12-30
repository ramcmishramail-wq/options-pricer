//! Browser bindings for the page in this folder. `pricer.js` is the other half.
//!
//! Every function takes plain numbers, puts its results in one shared buffer
//! and returns how many there are, or -1 when an input was refused. JavaScript
//! then reads the buffer at [`output_ptr`], or the message at [`error_ptr`].
//! Text goes in through [`input_ptr`]. That is all the page needs, so there is
//! no binding generator.

use options_pricer::finite_difference::{self, Grid};
use options_pricer::hedging::{self, HedgePlan};
use options_pricer::strategy::Strategy;
use options_pricer::surface::{Arbitrage, Surface};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    black_scholes, chain, heston, implied_vol, monte_carlo, HestonParams, Market, McConfig,
    OptionKind, PricingError, Style, Vanilla,
};
use std::cell::RefCell;
use std::error::Error;

type Answer<T> = Result<T, Box<dyn Error>>;

thread_local! {
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
    static ERROR: RefCell<String> = const { RefCell::new(String::new()) };
    /// Fitted by [`fit_chain`] and read by the functions after it.
    static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
}

/// Makes room for `len` bytes of text and returns where to write them.
#[no_mangle]
pub extern "C" fn input_ptr(len: usize) -> *mut u8 {
    INPUT.with(|i| {
        let mut input = i.borrow_mut();
        *input = vec![0; len];
        input.as_mut_ptr()
    })
}

#[no_mangle]
pub extern "C" fn output_ptr() -> *const f64 {
    OUTPUT.with(|o| o.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn error_ptr() -> *const u8 {
    ERROR.with(|e| e.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn error_len() -> usize {
    ERROR.with(|e| e.borrow().len())
}

/// Runs a calculation and leaves its values, or its error, for JavaScript.
fn reply(calculate: impl FnOnce() -> Answer<Vec<f64>>) -> i32 {
    match calculate() {
        Ok(values) => {
            let count = values.len() as i32;
            OUTPUT.with(|o| *o.borrow_mut() = values);
            count
        }
        Err(error) => {
            let message = match error.downcast_ref() {
                // The page cannot change the steps, so name what it can change.
                Some(PricingError::InvalidInput {
                    name: "steps" | "space steps",
                    ..
                }) => "the volatility is too low beside these interest and dividend rates".into(),
                _ => error.to_string(),
            };
            ERROR.with(|e| *e.borrow_mut() = message);
            -1
        }
    }
}

fn vanilla(put: i32, strike: f64, years: f64) -> Vanilla {
    let kind = match put {
        0 => OptionKind::Call,
        _ => OptionKind::Put,
    };
    Vanilla {
        kind,
        strike,
        expiry: years,
    }
}

fn style(american: i32) -> Style {
    match american {
        0 => Style::European,
        _ => Style::American,
    }
}

/// Settings that keep a simulation on the browser's only thread.
fn simulation(paths: usize) -> McConfig {
    McConfig {
        paths,
        threads: 1,
        ..McConfig::default()
    }
}

/// `count` evenly spaced values from `low` to `high`.
fn spread(low: f64, high: f64, count: i32) -> impl Iterator<Item = f64> {
    let last = (count - 1).max(1) as f64;
    (0..count).map(move |i| low + (high - low) * i as f64 / last)
}

/// Steps in the tree behind American prices, Greeks and implied volatilities.
const STEPS: usize = 501;

fn american_price(m: &Market, o: &Vanilla, steps: usize) -> Answer<f64> {
    Ok(tree::price(m, o, Style::American, TreeKind::LeisenReimer, steps)?.price)
}

/// Price, European price, delta, gamma, vega, theta and rho.
#[no_mangle]
pub extern "C" fn quote(
    put: i32,
    american: i32,
    spot: f64,
    strike: f64,
    years: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, vol);
        let o = vanilla(put, strike, years);
        let european = black_scholes::price(&m, &o)?;
        if american == 0 {
            let g = black_scholes::greeks(&m, &o)?;
            return Ok(vec![
                european, european, g.delta, g.gamma, g.vega, g.theta, g.rho,
            ]);
        }

        let r = tree::price(&m, &o, Style::American, TreeKind::LeisenReimer, STEPS)?;
        // A tree gives no vega or rho, so take differences between trees.
        let slope = |bump: f64, moved: &dyn Fn(f64) -> Market| -> Answer<f64> {
            let up = american_price(&moved(bump), &o, STEPS)?;
            let down = american_price(&moved(-bump), &o, STEPS)?;
            Ok((up - down) / (2.0 * bump))
        };
        let vega = slope(0.01 * vol, &|bump| m.with_vol(vol + bump))?;
        let rho = slope(1e-4, &|bump| Market {
            rate: rate + bump,
            ..m
        })?;
        Ok(vec![
            r.price, european, r.delta, r.gamma, vega, r.theta, rho,
        ])
    })
}

/// Spot, value today and value at expiry, for `count` spots.
#[no_mangle]
pub extern "C" fn value_curve(
    put: i32,
    american: i32,
    strike: f64,
    years: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
    low: f64,
    high: f64,
    count: i32,
) -> i32 {
    reply(|| {
        let o = vanilla(put, strike, years);
        let mut out = Vec::new();
        for spot in spread(low, high, count) {
            let m = Market::new(spot, rate, dividend, vol);
            let value = match style(american) {
                Style::European => black_scholes::price(&m, &o)?,
                Style::American => american_price(&m, &o, 151)?,
            };
            out.extend([spot, value, o.payoff(spot)]);
        }
        Ok(out)
    })
}

/// Years left and the spot at which to exercise, from expiry back to today.
/// Empty when exercising early never pays.
#[no_mangle]
pub extern "C" fn exercise_boundary(
    put: i32,
    strike: f64,
    years: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
) -> i32 {
    reply(|| {
        // The boundary does not depend on today's spot.
        let m = Market::new(strike, rate, dividend, vol);
        let o = vanilla(put, strike, years);
        let grid = Grid {
            space: 2000,
            time: 150,
        };
        let solution = finite_difference::solve(&m, &o, Style::American, grid)?;
        Ok(solution
            .exercise_boundary
            .iter()
            .flat_map(|p| [p.time_left, p.spot])
            .collect())
    })
}

/// One option priced by one method: the price and its standard error, which is
/// zero for the methods without random numbers.
///
/// Methods: 0 closed form (European only), 1 Leisen-Reimer tree, 2
/// Cox-Ross-Rubinstein tree, 3 finite differences, 4 simulation.
#[no_mangle]
pub extern "C" fn price_by(
    method: i32,
    put: i32,
    american: i32,
    spot: f64,
    strike: f64,
    years: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, vol);
        let o = vanilla(put, strike, years);
        let style = style(american);
        let on_tree = |kind| tree::price(&m, &o, style, kind, STEPS);
        let price = match method {
            0 => black_scholes::price(&m, &o)?,
            1 => on_tree(TreeKind::LeisenReimer)?.price,
            2 => on_tree(TreeKind::CoxRossRubinstein)?.price,
            3 => finite_difference::price(&m, &o, style, Grid::default())?.price,
            _ => {
                let r = match style {
                    Style::European => monte_carlo::european(&m, &o, &simulation(100_000)),
                    Style::American => monte_carlo::american(&m, &o, &simulation(20_000)),
                }?;
                return Ok(vec![r.price, r.std_error]);
            }
        };
        Ok(vec![price, 0.0])
    })
}

/// The volatility that explains a quoted price.
#[no_mangle]
pub extern "C" fn implied(
    put: i32,
    american: i32,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    dividend: f64,
    price: f64,
) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, 0.0);
        let o = vanilla(put, strike, years);
        let vol = match style(american) {
            Style::European => implied_vol::european(&m, &o, price)?,
            Style::American => implied_vol::american(&m, &o, price, STEPS)?,
        };
        Ok(vec![vol])
    })
}

/// Positions: 0 straddle, 1 strangle, 2 bull call spread, 3 butterfly, 4 iron
/// condor, 5 covered call. A position ignores the strikes it does not use.
fn position(id: i32, k: [f64; 4], years: f64) -> Answer<Strategy> {
    Ok(match id {
        0 => Strategy::straddle(k[0], years)?,
        1 => Strategy::strangle(k[0], k[1], years)?,
        2 => Strategy::bull_call_spread(k[0], k[1], years)?,
        3 => Strategy::butterfly(k[0], k[1], k[2], years)?,
        4 => Strategy::iron_condor(k, years)?,
        5 => Strategy::covered_call(k[0], years)?,
        _ => return Err("there is no such position".into()),
    })
}

/// Cost, largest profit, largest loss (infinite when unlimited), chance of
/// profit, delta, gamma, vega, theta, rho, and then the break-even spots.
#[no_mangle]
pub extern "C" fn strategy(
    id: i32,
    k1: f64,
    k2: f64,
    k3: f64,
    k4: f64,
    years: f64,
    spot: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, vol);
        let s = position(id, [k1, k2, k3, k4], years)?;
        let (p, g) = (s.profile(&m)?, s.greeks(&m)?);
        let mut out = vec![
            p.cost,
            p.max_profit.unwrap_or(f64::INFINITY),
            p.max_loss.unwrap_or(f64::INFINITY),
            p.chance_of_profit,
            g.delta,
            g.gamma,
            g.vega,
            g.theta,
            g.rho,
        ];
        out.extend(p.break_evens);
        Ok(out)
    })
}

/// Spot, profit at expiry and profit if the spot moved there today.
#[no_mangle]
pub extern "C" fn strategy_curve(
    id: i32,
    k1: f64,
    k2: f64,
    k3: f64,
    k4: f64,
    years: f64,
    spot: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
    low: f64,
    high: f64,
    count: i32,
) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, vol);
        let s = position(id, [k1, k2, k3, k4], years)?;
        let cost = s.value(&m)?;
        let mut out = Vec::new();
        for x in spread(low, high, count) {
            out.extend([x, s.payoff(x) - cost, s.value(&m.with_spot(x))? - cost]);
        }
        Ok(out)
    })
}

/// Sells an option and hedges it: premium, mean, standard deviation, mean cost,
/// 5th and 95th percentiles, the average of the worst 5%, and then the result of
/// every path in ascending order.
#[no_mangle]
pub extern "C" fn hedge(
    put: i32,
    spot: f64,
    strike: f64,
    years: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
    rebalances: u32,
    realised_vol: f64,
    cost: f64,
    paths: u32,
) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, vol);
        let plan = HedgePlan {
            rebalances: rebalances as usize,
            realised_vol,
            drift: rate,
            cost,
        };
        let r = hedging::simulate(
            &m,
            &vanilla(put, strike, years),
            &plan,
            &simulation(paths as usize),
        )?;
        let mut out = vec![
            r.premium,
            r.mean,
            r.std_dev,
            r.mean_cost,
            r.quantile(0.05),
            r.quantile(0.95),
            -r.expected_shortfall(0.05),
        ];
        out.extend(r.profits);
        Ok(out)
    })
}

/// A Heston model with a spot of 100 and no interest or dividends.
fn heston_model(v0: f64, kappa: f64, theta: f64, xi: f64, rho: f64) -> (Market, HestonParams) {
    let params = HestonParams {
        v0,
        kappa,
        theta,
        xi,
        rho,
    };
    (Market::new(100.0, 0.0, 0.0, 0.0), params)
}

/// Strike and Black-Scholes volatility for `count` strikes of a Heston smile.
/// Strikes whose price is too small to have a volatility are left out.
#[no_mangle]
pub extern "C" fn smile(
    v0: f64,
    kappa: f64,
    theta: f64,
    xi: f64,
    rho: f64,
    years: f64,
    low: f64,
    high: f64,
    count: i32,
) -> i32 {
    reply(|| {
        let (m, params) = heston_model(v0, kappa, theta, xi, rho);
        params.validate()?;
        Ok(spread(low, high, count)
            .filter_map(|strike| {
                let vol = heston::smile_vol(&m, &params, &Vanilla::call(strike, years)).ok()?;
                Some([strike, vol])
            })
            .flatten()
            .collect())
    })
}

/// What Heston prices say about the final spot, beside a lognormal spot with the
/// at-the-money volatility. For `count` levels: the level, the chance of ending
/// within half a step of it, and the chance of ending below it, each in Heston
/// and then lognormal.
#[no_mangle]
pub extern "C" fn density(
    v0: f64,
    kappa: f64,
    theta: f64,
    xi: f64,
    rho: f64,
    years: f64,
    low: f64,
    high: f64,
    count: i32,
) -> i32 {
    reply(|| {
        let (m, params) = heston_model(v0, kappa, theta, xi, rho);
        let vol = heston::smile_vol(&m, &params, &Vanilla::call(m.spot, years))?;
        let step = (high - low) / (count - 1).max(1) as f64;
        // Without interest, a call price has the slope of the distribution
        // function (less one) and the curvature of the density.
        let calls = spread(low - step, high + step, count + 2)
            .map(|strike| {
                let call = Vanilla::call(strike, years);
                let flat = black_scholes::price(&m.with_vol(vol), &call)?;
                Ok([strike, heston::price(&m, &params, &call)?, flat])
            })
            .collect::<Answer<Vec<_>>>()?;
        Ok(calls
            .windows(3)
            .flat_map(|w| {
                let within = |i: usize| (w[0][i] - 2.0 * w[1][i] + w[2][i]) / step;
                let below = |i: usize| 1.0 + (w[2][i] - w[0][i]) / (2.0 * step);
                [w[1][0], within(1), within(2), below(1), below(2)]
            })
            .collect())
    })
}

/// How the two trees settle down: an accurate price, and then the number of
/// steps with the Cox-Ross-Rubinstein and Leisen-Reimer prices. A tree too
/// coarse for the contract has no price (NaN).
#[no_mangle]
pub extern "C" fn convergence(
    put: i32,
    american: i32,
    spot: f64,
    strike: f64,
    years: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
    low: u32,
    high: u32,
) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, vol);
        let o = vanilla(put, strike, years);
        let accurate = match style(american) {
            Style::European => black_scholes::price(&m, &o)?,
            Style::American => american_price(&m, &o, 2001)?,
        };
        let mut out = vec![accurate];
        for steps in low..=high {
            let on_tree = |kind| {
                tree::price(&m, &o, style(american), kind, steps as usize)
                    .map_or(f64::NAN, |r| r.price)
            };
            out.extend([
                f64::from(steps),
                on_tree(TreeKind::CoxRossRubinstein),
                on_tree(TreeKind::LeisenReimer),
            ]);
        }
        Ok(out)
    })
}

fn read_input() -> Answer<Vec<chain::Quote>> {
    let text = INPUT.with(|i| String::from_utf8_lossy(&i.borrow()).into_owned());
    Ok(chain::parse_csv(&text)?)
}

/// Reads the option chain written to [`input_ptr`]. Gives, for each quote, 1 for
/// a put or 0 for a call, strike, expiry, price and implied volatility. The
/// volatility is not a number (NaN) when none explains the price.
#[no_mangle]
pub extern "C" fn read_chain(spot: f64, rate: f64, dividend: f64) -> i32 {
    reply(|| {
        let m = Market::new(spot, rate, dividend, 0.0);
        m.validate()?;
        let quotes = read_input()?;
        Ok(chain::implied_vols(&m, &quotes)
            .iter()
            .zip(&quotes)
            .flat_map(|(vol, q)| {
                let put = f64::from(u8::from(q.option.kind == OptionKind::Put));
                let vol = vol.as_ref().map_or(f64::NAN, |v| v.vol);
                [put, q.option.strike, q.option.expiry, q.price, vol]
            })
            .collect())
    })
}

/// Fits a volatility curve to each expiry of the same chain, without the quotes
/// that no volatility explains. Gives the expiry and fitting error of each.
#[no_mangle]
pub extern "C" fn fit_chain(spot: f64, rate: f64, dividend: f64) -> i32 {
    reply(|| {
        SURFACE.with(|s| *s.borrow_mut() = None);
        let m = Market::new(spot, rate, dividend, 0.0);
        let quotes: Vec<_> = chain::implied_vols(&m, &read_input()?)
            .into_iter()
            .flatten()
            .collect();
        let surface = Surface::fit(&m, &quotes)?;
        let summary = surface
            .slices()
            .iter()
            .flat_map(|slice| [slice.expiry, slice.rmse])
            .collect();
        SURFACE.with(|s| *s.borrow_mut() = Some(surface));
        Ok(summary)
    })
}

fn with_surface(calculate: impl FnOnce(&Surface) -> Vec<f64>) -> i32 {
    reply(|| {
        SURFACE.with(|s| match &*s.borrow() {
            Some(surface) => Ok(calculate(surface)),
            None => Err("no volatility surface has been fitted".into()),
        })
    })
}

/// Strike and volatility on the fitted surface, for any expiry.
#[no_mangle]
pub extern "C" fn surface_curve(years: f64, low: f64, high: f64, count: i32) -> i32 {
    with_surface(|s| {
        spread(low, high, count)
            .filter_map(|strike| Some([strike, s.vol(strike, years).ok()?]))
            .flatten()
            .collect()
    })
}

/// Arbitrages on the fitted surface, within three standard deviations: strike,
/// expiry, and the later expiry of a calendar spread or 0 for a butterfly.
#[no_mangle]
pub extern "C" fn surface_arbitrage() -> i32 {
    with_surface(|s| {
        s.arbitrage(3.0)
            .iter()
            .flat_map(|a| match *a {
                Arbitrage::Butterfly { strike, expiry } => [strike, expiry, 0.0],
                Arbitrage::Calendar { strike, near, far } => [strike, near, far],
            })
            .collect()
    })
}
