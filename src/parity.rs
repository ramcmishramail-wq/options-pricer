//! Interest rate, dividends and forward prices, read from calls and puts.
//!
//! Holding a call and owing a put with the same strike `K` and expiry `T` ends
//! with the share less `K`, whatever happens in between. So the difference in
//! price does not depend on the volatility:
//!
//! ```text
//! C - P = exp(-rT) (F - K),   F = S exp((r - q) T)
//! ```
//!
//! Over the strikes of one expiry this is a straight line. Its slope gives the
//! interest rate `r`, and it crosses zero at the forward price `F`, which gives
//! the dividend yield `q`.
//!
//! All of this needs European options. An American put is worth more than the
//! rule says, because it may be exercised early.

use crate::chain::{tick, Quote};
use crate::math::quantile;
use crate::types::{invalid, non_negative, positive, OptionKind, Result, Vanilla};

/// What a chain of quotes says about interest and dividends.
#[derive(Debug, Clone, PartialEq)]
pub struct Parity {
    /// The one rate that suits all expiries best: their average, weighted by
    /// how well the strikes of each pin it down.
    pub rate: f64,
    /// The dividend yield that suits all expiries best.
    pub dividend: f64,
    /// Standard error of `rate`, or `None` with no more than two pairs in every
    /// expiry. It covers noise in the prices, not true differences between the
    /// expiries.
    pub error: Option<f64>,
    /// Soonest first.
    pub expiries: Vec<Forward>,
}

/// What the quotes of one expiry say.
#[derive(Debug, Clone, PartialEq)]
pub struct Forward {
    pub expiry: f64,
    /// Price agreed now for a share delivered at expiry.
    pub price: f64,
    pub rate: f64,
    pub dividend: f64,
    /// Standard error of the rate, judging by how far the pairs are off the
    /// line and how coarsely the prices are rounded. That of the dividend yield
    /// is about the same, and `price` is much more certain than either. Two
    /// pairs always fit, so they give `None`.
    pub error: Option<f64>,
    /// Every strike quoted as both a call and a put, lowest first.
    pub pairs: Vec<Pair>,
}

/// A call and a put with the same strike and expiry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    pub strike: f64,
    /// How much too dear the call is beside the put, going by the other
    /// strikes. Below zero the put is too dear.
    pub gap: f64,
    /// Whether the gap is so far out of line that one of the two prices is
    /// probably old or wrong. Such a pair is left out of the fit. It takes five
    /// pairs to tell which one is the odd one out.
    pub suspect: bool,
}

impl Parity {
    /// Fits a line to the pairs of each expiry. An expiry with fewer than two
    /// is skipped. If an option is quoted twice, the first quote counts.
    ///
    /// ```
    /// use options_pricer::{black_scholes, chain::Quote, parity::Parity, Market, Vanilla};
    /// let market = Market::new(100.0, 0.04, 0.01, 0.2);
    /// let mut quotes = Vec::new();
    /// for strike in [90.0, 100.0, 110.0] {
    ///     for option in [Vanilla::call(strike, 0.5), Vanilla::put(strike, 0.5)] {
    ///         let price = black_scholes::price(&market, &option)?;
    ///         quotes.push(Quote { option, price, error: 0.0 });
    ///     }
    /// }
    /// let found = Parity::fit(100.0, &quotes)?;
    /// assert!((found.rate - 0.04).abs() < 1e-10);
    /// assert!((found.dividend - 0.01).abs() < 1e-10);
    /// # Ok::<(), options_pricer::PricingError>(())
    /// ```
    pub fn fit(spot: f64, quotes: &[Quote]) -> Result<Self> {
        positive("spot", spot)?;
        for q in quotes {
            positive("strike", q.option.strike)?;
            positive("expiry", q.option.expiry)?;
            non_negative("price", q.price)?;
        }
        let mut dates: Vec<f64> = quotes.iter().map(|q| q.option.expiry).collect();
        dates.sort_by(f64::total_cmp);
        dates.dedup();

        let tick = tick(quotes);
        let mut most = 0;
        let mut expiries = Vec::new();
        for expiry in dates {
            let points = differences(quotes, expiry);
            most = most.max(points.len());
            if points.len() >= 2 {
                expiries.push(Forward::fit(spot, expiry, &points, tick)?);
            }
        }
        if expiries.is_empty() {
            return Err(invalid(
                "number of strikes with both a call and a put",
                most as f64,
                "at least 2 for one expiry",
            ));
        }
        let sum = |value: &dyn Fn(&Forward) -> f64| expiries.iter().map(value).sum::<f64>();
        let total = sum(&Forward::weight);
        // The variance of a price, up to the same factor as the weights. Every
        // pair beyond the first two of an expiry helps to measure it.
        let spare = |e: &Forward| e.kept().count() as f64 - 2.0;
        let squares = |e: &Forward| e.error.map_or(0.0, |s| spare(e) * s * s * e.weight());
        let variance = sum(&squares) / sum(&spare);
        Ok(Parity {
            rate: sum(&|e| e.weight() * e.rate) / total,
            dividend: sum(&|e| e.weight() * e.dividend) / total,
            error: (sum(&spare) > 0.0).then_some((variance / total).sqrt()),
            expiries,
        })
    }
}

impl Forward {
    fn fit(spot: f64, expiry: f64, points: &[(f64, f64)], tick: f64) -> Result<Self> {
        let suspects = suspects(points, smallest_gap(spot, tick));
        let kept: Vec<(f64, f64)> = points
            .iter()
            .zip(&suspects)
            .filter(|(_, &suspect)| !suspect)
            .map(|(&p, _)| p)
            .collect();

        let count = kept.len() as f64;
        let strike = kept.iter().map(|p| p.0).sum::<f64>() / count;
        let difference = kept.iter().map(|p| p.1).sum::<f64>() / count;
        let spread: f64 = kept.iter().map(|p| (p.0 - strike).powi(2)).sum();
        let both: f64 = kept
            .iter()
            .map(|p| (p.0 - strike) * (p.1 - difference))
            .sum();
        let above_zero = |name, value: f64| {
            if value > 0.0 {
                return Ok(value);
            }
            let value = (1e4 * value).round() / 1e4;
            Err(invalid(name, value, "above zero, so a price must be wrong"))
        };
        let discount = above_zero("discount factor behind the calls and puts", -both / spread)?;
        let price = above_zero(
            "forward price behind the calls and puts",
            strike + difference / discount,
        )?;

        let gap = |&(strike, difference): &(f64, f64)| difference - discount * (price - strike);
        let squares: f64 = kept.iter().map(|p| gap(p).powi(2)).sum();
        // Two prices rounded to a step have at least this variance together.
        let variance = (squares / (count - 2.0)).max(tick * tick / 6.0);
        let error = (variance / spread).sqrt() / (discount * expiry);
        let rate = -discount.ln() / expiry;
        Ok(Forward {
            expiry,
            price,
            rate,
            dividend: rate - (price / spot).ln() / expiry,
            error: (kept.len() > 2).then_some(error),
            pairs: points
                .iter()
                .zip(suspects)
                .map(|(p, suspect)| Pair {
                    strike: p.0,
                    gap: gap(p),
                    suspect,
                })
                .collect(),
        })
    }

    /// Inverse variance of the rate, up to a factor that is the same for every
    /// expiry if all prices are equally exact.
    fn weight(&self) -> f64 {
        let mean = self.kept().sum::<f64>() / self.kept().count() as f64;
        let spread: f64 = self.kept().map(|k| (k - mean).powi(2)).sum();
        spread * (self.expiry * (-self.rate * self.expiry).exp()).powi(2)
    }

    /// Strikes that the line was fitted to.
    fn kept(&self) -> impl Iterator<Item = f64> + '_ {
        self.pairs.iter().filter(|p| !p.suspect).map(|p| p.strike)
    }
}

/// Strike, and call less put, for every strike quoted both ways, lowest first.
fn differences(quotes: &[Quote], expiry: f64) -> Vec<(f64, f64)> {
    let mut points: Vec<(f64, f64)> = quotes
        .iter()
        .filter(|q| q.option.kind == OptionKind::Call && q.option.expiry == expiry)
        .filter_map(|call| {
            let twin = Vanilla::put(call.option.strike, expiry);
            let put = quotes.iter().find(|q| q.option == twin)?;
            Some((call.option.strike, call.price - put.price))
        })
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.dedup_by_key(|p| p.0);
    points
}

/// Strikes at which the call and the put of one expiry contradict each other, so
/// one of the two prices is probably wrong.
pub(crate) fn disputed(spot: f64, quotes: &[Quote], expiry: f64) -> Vec<f64> {
    let points = differences(quotes, expiry);
    let suspects = suspects(&points, smallest_gap(spot, tick(quotes)));
    let strikes = points.iter().map(|p| p.0).zip(suspects);
    strikes
        .filter(|&(_, suspect)| suspect)
        .map(|s| s.0)
        .collect()
}

/// Rounding alone moves a pair by a step or two, and a ten-thousandth of the
/// spot is too little to matter.
fn smallest_gap(spot: f64, tick: f64) -> f64 {
    (3.5 * tick).max(1e-4 * spot)
}

/// Marks the points far off the line through the rest. The line has the middle
/// one of all slopes between two points, which up to a quarter or so of wrong
/// prices cannot move far (Theil 1950, Sen 1968).
///
/// Seven in ten distances are taken as ordinary. Far means four times the
/// largest of these, and at least `smallest`.
fn suspects(points: &[(f64, f64)], smallest: f64) -> Vec<bool> {
    if points.len() < 5 {
        return vec![false; points.len()];
    }
    let mut slopes = Vec::new();
    for (i, a) in points.iter().enumerate() {
        slopes.extend(points[..i].iter().map(|b| (a.1 - b.1) / (a.0 - b.0)));
    }
    let slope = quantile(slopes, 0.5);
    let level = quantile(points.iter().map(|p| p.1 - slope * p.0).collect(), 0.5);
    let off: Vec<f64> = points
        .iter()
        .map(|p| (p.1 - slope * p.0 - level).abs())
        .collect();
    let limit = (4.0 * quantile(off.clone(), 0.7)).max(smallest);
    off.iter().map(|&distance| distance > limit).collect()
}
