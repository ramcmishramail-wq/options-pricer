//! Browser bindings for the page in this folder. `pricer.js` is the other half.
//!
//! Every function takes plain numbers, puts its results in one shared buffer
//! and returns how many there are, or -1 when an input was refused. JavaScript
//! then reads the buffer at [`output_ptr`], or the message at [`error_ptr`].
//! Text goes in through [`input_ptr`]. That is all the page needs, so there is
//! no binding generator.

use options_pricer::american::{self, American};
use options_pricer::chain::{self, Quote, Verdict};
use options_pricer::finite_difference::{self, Grid};
use options_pricer::hedging::{self, HedgePlan};
use options_pricer::parity::{self, Parity};
use options_pricer::portfolio::{self, Book, Change, Holding};
use options_pricer::strategy::{Instrument, Strategy};
use options_pricer::surface::{Arbitrage, Surface};
use options_pricer::table::{self, Source};
use options_pricer::tree::{self, TreeKind};
use options_pricer::VolQuote;
use options_pricer::{
    black_scholes, heston, implied_vol, monte_carlo, vol_index, ForwardCurve, HestonParams, Jumps,
    Market, McConfig, OptionKind, PricingError, Style, Vanilla,
};
use std::cell::RefCell;
use std::error::Error;

type Answer<T> = Result<T, Box<dyn Error>>;

thread_local! {
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
    static ERROR: RefCell<String> = const { RefCell::new(String::new()) };
    /// Read by [`open_chain`] and used by the functions after it.
    static QUOTES: RefCell<Vec<Quote>> = const { RefCell::new(Vec::new()) };
    /// Found by [`screen_chain`] and used by the functions after it.
    static SCREENED: RefCell<Option<Screened>> = const { RefCell::new(None) };
    /// Fitted by [`fit_chain`] and read by the functions after it.
    static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
    /// Read by [`read_book`] and used by the functions after it.
    static BOOK: RefCell<Option<Book>> = const { RefCell::new(None) };
}

/// What the quotes are good for.
struct Screened {
    market: ForwardCurve,
    /// The volatilities that the curves follow.
    used: Vec<VolQuote>,
    /// The quotes whose prices are neither vague nor wrong.
    trusted: Vec<Quote>,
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

/// The price by the most accurate method there is.
fn best(m: &Market, o: &Vanilla, style: Style) -> Answer<f64> {
    Ok(match style {
        Style::European => black_scholes::price(m, o)?,
        Style::American => american::price(m, o)?,
    })
}

/// `count` evenly spaced values from `low` to `high`.
fn spread(low: f64, high: f64, count: i32) -> impl Iterator<Item = f64> {
    let last = (count - 1).max(1) as f64;
    (0..count).map(move |i| low + (high - low) * i as f64 / last)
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
        let (price, g) = match style(american) {
            Style::European => (european, black_scholes::greeks(&m, &o)?),
            Style::American => (american::price(&m, &o)?, american::greeks(&m, &o)?),
        };
        Ok(vec![
            price, european, g.delta, g.gamma, g.vega, g.theta, g.rho,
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
        let m = Market::new(strike, rate, dividend, vol);
        let o = vanilla(put, strike, years);
        let flexible = match style(american) {
            Style::European => None,
            Style::American => Some(American::new(&m, &o)?),
        };
        let mut out = Vec::new();
        for spot in spread(low, high, count) {
            let value = match &flexible {
                None => black_scholes::price(&m.with_spot(spot), &o)?,
                Some(option) => option.at(spot)?.price,
            };
            out.extend([spot, value, o.payoff(spot)]);
        }
        Ok(out)
    })
}

/// Years left and the spot at which to exercise, from expiry back to today, for
/// `count` moments. Empty when exercising early never pays.
#[no_mangle]
pub extern "C" fn exercise_boundary(
    put: i32,
    strike: f64,
    years: f64,
    vol: f64,
    rate: f64,
    dividend: f64,
    count: i32,
) -> i32 {
    reply(|| {
        // The boundary does not depend on today's spot.
        let m = Market::new(strike, rate, dividend, vol);
        let option = American::new(&m, &vanilla(put, strike, years))?;
        // It moves fastest near expiry, so put more of the moments there.
        Ok(spread(0.0, 1.0, count)
            .map(|x| years * x * x)
            .filter_map(|left| Some([left, option.boundary(left)?]))
            .flatten()
            .collect())
    })
}

/// One option priced by one method: the price and its standard error, which is
/// zero for the methods without random numbers.
///
/// Methods: 0 closed form, or the exercise boundary for an American option, 1
/// Leisen-Reimer tree, 2 Cox-Ross-Rubinstein tree, 3 finite differences, 4
/// simulation.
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
        let on_tree = |kind| tree::price(&m, &o, style, kind, 501);
        let price = match method {
            0 => best(&m, &o, style)?,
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
            Style::American => implied_vol::american(&m, &o, price)?,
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
            jumps: Jumps::NONE,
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
        let mut out = vec![best(&m, &o, style(american))?];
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

fn input_text() -> String {
    INPUT.with(|i| String::from_utf8_lossy(&i.borrow()).into_owned())
}

/// Reads the positions written to [`input_ptr`] and keeps the book. Gives, for
/// each line: 0 for a call, 1 for a put or 2 for shares; 1 if it is American;
/// strike, expiry, quantity, price and volatility; 1 if that volatility is
/// borrowed from a neighbour; and value, delta, gamma, vega and theta.
#[no_mangle]
pub extern "C" fn read_book(spot: f64, rate: f64, dividend: f64) -> i32 {
    reply(|| {
        BOOK.with(|b| *b.borrow_mut() = None);
        let m = Market::new(spot, rate, dividend, 0.0);
        let entries = portfolio::parse_csv(&input_text())?;
        let (book, borrowed) = Book::from_prices(m, &entries)?;
        let mut out = Vec::new();
        for (i, (p, e)) in book.positions.iter().zip(&entries).enumerate() {
            out.extend(match p.holding {
                Holding::Share => [2.0, 0.0, 0.0, 0.0, p.quantity, spot, 0.0],
                Holding::Option {
                    contract: o,
                    style,
                    vol,
                } => [
                    f64::from(u8::from(o.kind == OptionKind::Put)),
                    f64::from(u8::from(style == Style::American)),
                    o.strike,
                    o.expiry,
                    p.quantity,
                    e.price,
                    vol,
                ],
            });
            let g = p.greeks(&m)?;
            let guess = f64::from(u8::from(borrowed.contains(&i)));
            out.extend([guess, p.value(&m)?, g.delta, g.gamma, g.vega, g.theta]);
        }
        BOOK.with(|b| *b.borrow_mut() = Some(book));
        Ok(out)
    })
}

fn with_book(calculate: impl FnOnce(&Book) -> Answer<Vec<f64>>) -> i32 {
    reply(|| {
        BOOK.with(|b| match b.borrow().as_ref() {
            Some(book) => calculate(book),
            None => Err("there is no book yet".into()),
        })
    })
}

/// Profit of the book after `years`, with every volatility multiplied by `vol`,
/// for `count` changes of the spot from `low` to `high`. They are multiples as
/// well, so 0.9 is a fall of 10%.
#[no_mangle]
pub extern "C" fn book_profits(vol: f64, years: f64, low: f64, high: f64, count: i32) -> i32 {
    with_book(|book| {
        let later = book.after(&Change {
            vol,
            years,
            ..Change::default()
        });
        let spots: Vec<f64> = spread(low, high, count)
            .map(|change| change * book.market.spot)
            .collect();
        let now = book.value()?;
        let values = later.values_at(&spots)?;
        Ok(values.iter().map(|value| value - now).collect())
    })
}

/// The average volatility of the options, and with it the loss over `years` that
/// only the worst cases exceed and the average loss in those. Empty if the book
/// has no options.
#[no_mangle]
pub extern "C" fn book_risk(years: f64, chance: f64) -> i32 {
    with_book(|book| {
        let Some(vol) = book.average_vol()? else {
            return Ok(Vec::new());
        };
        let risk = book.tail_risk(vol, years, chance)?;
        Ok(vec![vol, risk.value_at_risk, risk.expected_shortfall])
    })
}

/// Profit after a change, and how much of it comes from delta, gamma, vega,
/// theta, the other three Greeks together, and none of them.
#[no_mangle]
pub extern "C" fn book_explained(spot: f64, vol: f64, years: f64) -> i32 {
    with_book(|book| {
        let later = book.after(&Change {
            spot,
            vol,
            years,
            ..Change::default()
        });
        let e = book.explain(&later)?;
        let p = e.parts;
        Ok(vec![
            e.change,
            p.delta,
            p.gamma,
            p.vega,
            p.theta,
            p.vanna + p.volga + p.charm,
            e.unexplained(),
        ])
    })
}

/// Reads the option prices written to [`input_ptr`] and keeps them. Gives 1 if
/// the text does not say when the options of its first table expire, or 0; where
/// the prices come from, with 0 for a single price, 1 for halfway between bid and
/// ask and 2 for the last trade; and how many options have no such price. Then
/// come, for each quote, 1 for a put or 0 for a call, strike, expiry and price.
///
/// `years` is the time left where the text does not say it. As long as this is 0
/// too, the expiry of those quotes is 0, and none are kept.
#[no_mangle]
pub extern "C" fn open_chain(years: f64) -> i32 {
    reply(|| {
        QUOTES.with(|q| q.borrow_mut().clear());
        SCREENED.with(|s| *s.borrow_mut() = None);
        let text = input_text();
        let undated = !table::has_expiries(&text)?;
        let unknown = undated && years == 0.0;
        // Mistakes in a table should show before anybody looks up its date.
        const ANY: f64 = f64::MIN_POSITIVE;
        let given = undated.then_some(if unknown { ANY } else { years });
        let table = table::read(&text, given)?;
        let source = match table.source {
            Source::Price => 0.0,
            Source::BidAsk => 1.0,
            Source::LastTrade => 2.0,
        };
        let mut out = vec![f64::from(u8::from(undated)), source, table.unpriced as f64];
        for q in &table.quotes {
            let put = f64::from(u8::from(q.option.kind == OptionKind::Put));
            let expiry = Some(q.option.expiry).filter(|&years| years != ANY);
            out.extend([put, q.option.strike, expiry.unwrap_or(0.0), q.price]);
        }
        if !unknown {
            QUOTES.with(|q| *q.borrow_mut() = table.quotes);
        }
        Ok(out)
    })
}

fn with_quotes(calculate: impl FnOnce(&[Quote]) -> Answer<Vec<f64>>) -> i32 {
    reply(|| QUOTES.with(|q| calculate(&q.borrow())))
}

/// A number from the page, which sends "not a number" (NaN) for what nobody knows.
fn known(value: f64) -> Option<f64> {
    (!value.is_nan()).then_some(value)
}

/// The spot that the calls and puts of the chain point to. Either rate can be unknown.
#[no_mangle]
pub extern "C" fn chain_spot(rate: f64, dividend: f64) -> i32 {
    with_quotes(|quotes| Ok(vec![parity::spot(quotes, known(rate), known(dividend))?]))
}

/// Rates and forward prices behind the calls and puts of the chain. Each row
/// holds an expiry, the number of strikes quoted both ways, the forward price,
/// the interest rate, the dividend yield and the standard error of the rate,
/// which is not a number (NaN) if unknown. The first row, with expiry 0, is for all
/// expiries together. In place of a forward price it says how far the quotes decide
/// the rates, from 0 to 1.
#[no_mangle]
pub extern "C" fn chain_parity(spot: f64) -> i32 {
    with_quotes(|quotes| {
        let found = Parity::fit(spot, quotes)?;
        let count: usize = found.expiries.iter().map(|f| f.pairs.len()).sum();
        let mut out = vec![0.0, count as f64, found.trust];
        out.extend([found.rate, found.dividend, found.error.unwrap_or(f64::NAN)]);
        for f in &found.expiries {
            out.extend([f.expiry, f.pairs.len() as f64, f.price]);
            out.extend([f.rate, f.dividend, f.error.unwrap_or(f64::NAN)]);
        }
        Ok(out)
    })
}

/// Strike, expiry and gap of each pair that is out of line with the others.
#[no_mangle]
pub extern "C" fn chain_suspects(spot: f64) -> i32 {
    with_quotes(|quotes| {
        let found = Parity::fit(spot, quotes)?;
        Ok(found
            .expiries
            .iter()
            .flat_map(|f| f.pairs.iter().map(move |p| (f.expiry, p)))
            .filter(|(_, p)| p.suspect)
            .flat_map(|(expiry, p)| [p.strike, expiry, p.gap])
            .collect())
    })
}

/// The market behind the quotes, with the forward price that the calls and puts
/// of each expiry agree on. A rate that nobody knows is not a number (NaN). The
/// quotes tell it, or else it counts as 0.
fn market(spot: f64, rate: f64, dividend: f64, quotes: &[Quote]) -> Answer<ForwardCurve> {
    if let Ok(found) = Parity::fit(spot, quotes) {
        return Ok(found.curve(known(rate), known(dividend))?);
    }
    let [rate, dividend] = [rate, dividend].map(|rate| known(rate).unwrap_or(0.0));
    let m = Market::new(spot, rate, dividend, 0.0);
    m.validate()?;
    Ok(ForwardCurve::from(&m))
}

/// The volatility behind each quote of the chain, and whether the curve follows
/// it: 0 for yes, 1 for no because it is in the money, 2 for no because the price
/// looks wrong. The volatility is not a number (NaN) if the price does not tell.
/// Neither is a rate that nobody knows.
#[no_mangle]
pub extern "C" fn screen_chain(spot: f64, rate: f64, dividend: f64) -> i32 {
    with_quotes(|quotes| {
        let m = market(spot, rate, dividend, quotes)?;
        let place = |verdict: &Verdict| match verdict {
            Verdict::Used(_) => 0.0,
            Verdict::Spare(_) | Verdict::Vague => 1.0,
            Verdict::Odd(_) | Verdict::Impossible(_) => 2.0,
        };
        let verdicts = chain::screen(&m, quotes);
        let used = verdicts.iter().filter_map(Verdict::used).collect();
        let good = |verdict: &Verdict| matches!(verdict, Verdict::Used(_) | Verdict::Spare(_));
        let judged = quotes.iter().zip(&verdicts);
        let trusted = judged.filter(|(_, verdict)| good(verdict));
        let screened = Screened {
            market: m,
            used,
            trusted: trusted.map(|(quote, _)| *quote).collect(),
        };
        SCREENED.with(|s| *s.borrow_mut() = Some(screened));
        Ok(verdicts
            .iter()
            .flat_map(|v| [v.vol().map_or(f64::NAN, |vol| vol.vol), place(v)])
            .collect())
    })
}

/// Fits a volatility curve to each expiry, after [`screen_chain`]. Gives the expiry
/// and the typical fitting error of each.
#[no_mangle]
pub extern "C" fn fit_chain() -> i32 {
    reply(|| {
        SURFACE.with(|s| *s.borrow_mut() = None);
        let surface = SCREENED.with(|s| match &*s.borrow() {
            Some(screened) => Ok(Surface::fit(&screened.market, &screened.used)?),
            None => Err(Box::<dyn Error>::from("there are no quotes yet")),
        })?;
        let summary = surface
            .slices()
            .iter()
            .flat_map(|slice| [slice.expiry, slice.rmse])
            .collect();
        SURFACE.with(|s| *s.borrow_mut() = Some(surface));
        Ok(summary)
    })
}

fn with_surface(calculate: impl FnOnce(&Surface) -> Answer<Vec<f64>>) -> i32 {
    reply(|| {
        SURFACE.with(|s| match &*s.borrow() {
            Some(surface) => calculate(surface),
            None => Err("no volatility surface has been fitted".into()),
        })
    })
}

fn with_quoted(calculate: impl FnOnce(&Surface, &[Quote]) -> Answer<Vec<f64>>) -> i32 {
    with_surface(|surface| QUOTES.with(|q| calculate(surface, &q.borrow())))
}

/// Strike, volatility and the chance to end below that strike, as the fitted
/// surface has them for any expiry.
#[no_mangle]
pub extern "C" fn surface_curve(years: f64, low: f64, high: f64, count: i32) -> i32 {
    with_surface(|s| {
        let mut out = Vec::new();
        for strike in spread(low, high, count) {
            out.extend([
                strike,
                s.vol(strike, years)?,
                s.chance_below(strike, years)?,
            ]);
        }
        Ok(out)
    })
}

/// The price of a European option with any strike and expiry, quoted or not.
#[no_mangle]
pub extern "C" fn surface_price(put: i32, strike: f64, years: f64) -> i32 {
    with_surface(|s| Ok(vec![s.price(&vanilla(put, strike, years))?]))
}

/// The level that the price ends below with a given chance.
#[no_mangle]
pub extern "C" fn surface_quantile(chance: f64, years: f64) -> i32 {
    with_surface(|s| Ok(vec![s.quantile(chance, years)?]))
}

/// Arbitrages on the fitted surface, within three standard deviations: strike,
/// expiry, and the later expiry of a calendar spread or 0 for a butterfly.
#[no_mangle]
pub extern "C" fn surface_arbitrage() -> i32 {
    with_surface(|s| {
        Ok(s.arbitrage(3.0)
            .iter()
            .flat_map(|a| match *a {
                Arbitrage::Butterfly { strike, expiry } => [strike, expiry, 0.0],
                Arbitrage::Calendar { strike, near, far } => [strike, near, far],
            })
            .collect())
    })
}

/// What the fitted curves say about each quote in the chain: its volatility, its
/// price, and how far the quoted price may be off, such as half the bid-ask gap.
#[no_mangle]
pub extern "C" fn chain_by_curves() -> i32 {
    with_quoted(|surface, quotes| {
        let mut out = Vec::new();
        for quote in quotes {
            let option = &quote.option;
            let vol = surface.vol(option.strike, option.expiry)?;
            out.extend([vol, surface.price(option)?, quote.error]);
        }
        Ok(out)
    })
}

/// The volatility that all options expect together until some time from now: by the
/// fitted curves, and by the formula of India VIX from the strikes in the chain. The
/// second is not a number (NaN) if there are too few of them.
#[no_mangle]
pub extern "C" fn surface_expected_vol(years: f64) -> i32 {
    with_surface(|surface| {
        let formula = SCREENED.with(|s| {
            let screened = s.borrow();
            let screened = screened.as_ref()?;
            let strips = vol_index::strips(&screened.market, &screened.trusted).ok()?;
            vol_index::over(&strips, years).ok()
        });
        Ok(vec![
            surface.expected_vol(years)?,
            formula.unwrap_or(f64::NAN),
        ])
    })
}

/// A position opened at the prices of the chain, after [`fit_chain`]: its cost, what
/// it is worth by the curves, largest profit, largest loss (infinite when
/// unlimited), chance of profit, delta, gamma, vega and theta. Then come the number
/// of its parts and, for each, the quantity, 1 for a put, 0 for a call or -1 for the
/// share, the strike, what one costs or brings in, and what it is worth. The
/// break-even spots are at the end.
#[no_mangle]
pub extern "C" fn quoted_position(id: i32, k1: f64, k2: f64, k3: f64, k4: f64, years: f64) -> i32 {
    with_quoted(|surface, quotes| {
        let position = position(id, [k1, k2, k3, k4], years)?;
        let spot = surface.spot();
        let cost = position.cost(quotes, spot)?;
        let (p, g) = (
            position.profile_at(cost, surface)?,
            position.greeks(surface)?,
        );
        let mut out = vec![
            cost,
            position.value(surface)?,
            p.max_profit.unwrap_or(f64::INFINITY),
            p.max_loss.unwrap_or(f64::INFINITY),
            p.chance_of_profit,
            g.delta,
            g.gamma,
            g.vega,
            g.theta,
            position.legs().len() as f64,
        ];
        for leg in position.legs() {
            let (put, strike) = match leg.instrument {
                Instrument::Option(o) => (f64::from(u8::from(o.kind == OptionKind::Put)), o.strike),
                Instrument::Underlying => (-1.0, 0.0),
            };
            let price = leg.price(quotes, spot)?;
            out.extend([
                leg.quantity,
                put,
                strike,
                price,
                leg.value_at(spot, surface)?,
            ]);
        }
        out.extend(p.break_evens);
        Ok(out)
    })
}

/// Spot, profit at expiry and profit if the spot moved there today, for a position
/// opened at the prices of the chain. Each option keeps its volatility.
#[no_mangle]
pub extern "C" fn quoted_position_curve(
    id: i32,
    k1: f64,
    k2: f64,
    k3: f64,
    k4: f64,
    years: f64,
    low: f64,
    high: f64,
    count: i32,
) -> i32 {
    with_quoted(|surface, quotes| {
        let position = position(id, [k1, k2, k3, k4], years)?;
        let cost = position.cost(quotes, surface.spot())?;
        let mut out = Vec::new();
        for x in spread(low, high, count) {
            let today = position.value_at(x, surface)?;
            out.extend([x, position.payoff(x) - cost, today - cost]);
        }
        Ok(out)
    })
}
