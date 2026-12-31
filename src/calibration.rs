//! Fits the parameters of a model to the volatilities of quotes.

use crate::black_scholes;
use crate::optimize::{best_of, least_squares};
use crate::types::{invalid, non_negative, ForwardCurve, Market, Result, Vanilla};

/// One point on an observed volatility surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolQuote {
    pub strike: f64,
    pub expiry: f64,
    pub vol: f64,
    /// How far the true volatility may be from `vol`. 0 if it is exact.
    pub error: f64,
}

impl VolQuote {
    /// How much the quote counts in a fit, up to 1. An error far below a fifth
    /// of a volatility point makes no difference, because no smooth curve gets
    /// that close to real quotes.
    pub(crate) fn weight(&self) -> f64 {
        VOL_DETAIL / VOL_DETAIL.hypot(self.error)
    }
}

/// The smallest difference in volatility worth fitting.
pub(crate) const VOL_DETAIL: f64 = 0.002;

/// A model fitted to quotes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Calibration<P> {
    pub params: P,
    /// Typical (root-mean-square) error in volatility, where 0.001 is a tenth of
    /// a point. Quotes count by how exact they are.
    pub rmse: f64,
    pub iterations: usize,
}

/// The quotes of one expiry, as calls with their prices.
struct Expiry {
    market: Market,
    years: f64,
    strikes: Vec<f64>,
    prices: Vec<f64>,
    /// Turns an error in price into one in volatility, times the weight.
    scales: Vec<f64>,
}

/// What it costs to move a parameter one step of its scale away from its usual
/// value: as much as missing one quote by 0.03 points of volatility. That settles
/// what the quotes leave open, and hardly touches what they say clearly.
const PULL: f64 = 0.0003;

/// Fits a model to quotes by Levenberg-Marquardt.
///
/// `starts` gets the average volatility and says where to begin, with the most usual
/// parameters first. `decode` turns a point of the search into parameters that are
/// always valid, and `calls` prices calls of one expiry with several models that are
/// close to each other. Price errors are divided by vega, which makes them volatility
/// errors to first order without inverting a price at every step.
pub(crate) fn fit<const N: usize, P: Copy>(
    curve: &ForwardCurve,
    quotes: &[VolQuote],
    starts: impl Fn(f64) -> Vec<[f64; N]>,
    decode: impl Fn(&[f64; N]) -> P,
    calls: impl Fn(&Market, &[P], f64, &[f64]) -> Result<Vec<Vec<f64>>>,
) -> Result<Calibration<P>> {
    if quotes.len() < N {
        return Err(invalid(
            "number of quotes",
            quotes.len() as f64,
            "at least one for each parameter of the model",
        ));
    }
    let mut expiries: Vec<Expiry> = Vec::new();
    for q in quotes {
        let market = curve.at(q.expiry);
        let o = Vanilla::call(q.strike, q.expiry);
        let vega = black_scholes::greeks(&market.with_vol(q.vol), &o)?.vega;
        non_negative("error", q.error)?;
        let place = expiries.iter().position(|e| e.years == q.expiry);
        let place = place.unwrap_or_else(|| {
            expiries.push(Expiry {
                market,
                years: q.expiry,
                strikes: Vec::new(),
                prices: Vec::new(),
                scales: Vec::new(),
            });
            expiries.len() - 1
        });
        let e = &mut expiries[place];
        e.strikes.push(q.strike);
        e.prices
            .push(black_scholes::price(&market.with_vol(q.vol), &o)?);
        e.scales.push(q.weight() / vega.max(1e-4 * market.spot));
    }

    let mean_var = quotes.iter().map(|q| q.vol * q.vol).sum::<f64>() / quotes.len() as f64;
    let starts = starts(mean_var.sqrt());
    let usual = starts[0];
    let residuals = |points: &[[f64; N]]| -> Result<Vec<Vec<f64>>> {
        let models: Vec<P> = points.iter().map(&decode).collect();
        let mut all = vec![Vec::with_capacity(quotes.len() + N); points.len()];
        for e in &expiries {
            let prices = calls(&e.market, &models, e.years, &e.strikes)?;
            for (out, model) in all.iter_mut().zip(prices) {
                let errors = model.iter().zip(&e.prices).zip(&e.scales);
                out.extend(errors.map(|((model, price), scale)| scale * (model - price)));
            }
        }
        for (out, x) in all.iter_mut().zip(points) {
            out.extend(x.iter().zip(&usual).map(|(x, usual)| PULL * (x - usual)));
        }
        Ok(all)
    };
    let sum = |misses: &[f64]| misses.iter().map(|r| r * r).sum::<f64>();

    // A look at every start costs little. Only the most promising ones are followed,
    // and only the best of those to the end.
    let mut starts = starts
        .into_iter()
        .map(|x| Ok((sum(&residuals(&[x])?[0]), x)))
        .collect::<Result<Vec<(f64, [f64; N])>>>()?;
    starts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let promising: Vec<_> = starts.iter().take(3).map(|(_, x)| *x).collect();
    let first = best_of(&promising, 10, residuals)?.expect("there is at least one start");
    let best = least_squares(first.x, 200, residuals)?;
    let misses = sum(&residuals(&[best.x])?[0][..quotes.len()]);
    let weights: f64 = quotes.iter().map(|q| q.weight().powi(2)).sum();
    Ok(Calibration {
        params: decode(&best.x),
        rmse: (misses / weights).sqrt(),
        iterations: first.iterations + best.iterations,
    })
}
