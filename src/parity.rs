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
//! the dividend yield `q`. Strikes whose prices are vague, because buyers and
//! sellers are far apart, count less for the line.
//!
//! All of this needs European options. An American put is worth more than the
//! rule says, because it may be exercised early.

use crate::chain::{tick, Quote};
use crate::math::quantile;
use crate::types::{
    invalid, non_negative, positive, ForwardCurve, Market, OptionKind, Result, Vanilla,
};

/// What interest rates usually are, give or take 3%. Quotes with enough time left say
/// so much more that this makes no difference. In the last days, a few rounded prices
/// would fit any rate, and this keeps the answer sensible.
pub const USUAL_RATE: f64 = 0.04;
const USUAL_SPREAD: f64 = 0.03;

/// What a chain of quotes says about interest and dividends.
#[derive(Debug, Clone, PartialEq)]
pub struct Parity {
    /// The one rate that suits all expiries best: their average, weighted by
    /// how well the strikes of each pin it down. Where they leave it open, as in the
    /// last days before the expiry, it stays near [`USUAL_RATE`].
    pub rate: f64,
    /// The dividend yield that suits all expiries best.
    pub dividend: f64,
    /// How far the quotes decide these rates, from 0 to 1. The rest comes from
    /// [`USUAL_RATE`].
    pub trust: f64,
    /// Standard error of `rate`, or `None` with no more than two pairs in every
    /// expiry. It covers noise in the prices, not true differences between the
    /// expiries.
    pub error: Option<f64>,
    /// Soonest first.
    pub expiries: Vec<Forward>,
    spot: f64,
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
    /// How much the pair counts for the line: 1 if both prices are exact, and
    /// less the larger the [`Quote::error`] of either.
    pub weight: f64,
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
            non_negative("error of a price", q.error)?;
        }
        let mut dates: Vec<f64> = quotes.iter().map(|q| q.option.expiry).collect();
        dates.sort_by(f64::total_cmp);
        dates.dedup();

        let tick = tick(quotes);
        let mut most = 0;
        let mut expiries = Vec::new();
        for expiry in dates {
            let points = points(spot, quotes, expiry, tick);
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
        let measured = sum(&spare) > 0.0;
        let variance = match measured {
            true => sum(&squares) / sum(&spare),
            false => rounding(tick),
        } / total;

        let average = sum(&|e| e.weight() * e.rate) / total;
        let trust = USUAL_SPREAD.powi(2) / (USUAL_SPREAD.powi(2) + variance);
        let rate = USUAL_RATE + trust * (average - USUAL_RATE);
        Ok(Parity {
            rate,
            // The forward prices are certain, so the dividends move with the rate.
            dividend: sum(&|e| e.weight() * e.dividend) / total + rate - average,
            trust,
            error: measured.then_some((trust * variance).sqrt()),
            expiries,
            spot,
        })
    }

    /// The market behind the quotes: the forward price of each expiry as found, and
    /// one interest rate for all of them.
    ///
    /// Quotes fix the difference between interest and dividends. So if one of the
    /// two is known already, the other follows. If both are known, they set the
    /// forward prices, and the quotes no longer count.
    pub fn curve(&self, rate: Option<f64>, dividend: Option<f64>) -> Result<ForwardCurve> {
        if let (Some(rate), Some(dividend)) = (rate, dividend) {
            let curve = ForwardCurve::from(&Market::new(self.spot, rate, dividend, 0.0));
            return curve.validate().map(|()| curve);
        }
        let difference = self.rate - self.dividend;
        let rate = rate.unwrap_or(dividend.map_or(self.rate, |q| q + difference));
        let forwards: Vec<(f64, f64)> = self.expiries.iter().map(|e| (e.expiry, e.price)).collect();
        ForwardCurve::new(self.spot, rate, &forwards)
    }
}

/// The spot that a chain of quotes points to, for when it is not known. It gets more
/// exact if the interest rate or the dividend yield are.
///
/// The value today of the forward price is the spot less the dividends that are
/// paid before the expiry. Over several expiries this points back to the spot.
/// One expiry cannot tell how much of it is dividends, so they are taken as zero.
/// That does no harm to volatilities, which depend on the forward price only.
///
/// ```
/// use options_pricer::{black_scholes, chain::Quote, parity, Market, Vanilla};
/// let market = Market::new(100.0, 0.04, 0.01, 0.2);
/// let mut quotes = Vec::new();
/// for (strike, expiry) in [(90.0, 0.5), (110.0, 0.5), (90.0, 1.0), (110.0, 1.0)] {
///     for option in [Vanilla::call(strike, expiry), Vanilla::put(strike, expiry)] {
///         let price = black_scholes::price(&market, &option)?;
///         quotes.push(Quote { option, price, error: 0.0 });
///     }
/// }
/// let one = parity::spot(&quotes[..4], None, None)?;
/// assert!((one - 100.0 * f64::exp(-0.01 * 0.5)).abs() < 1e-9);
/// let both = parity::spot(&quotes, None, None)?;
/// assert!((both - 100.0).abs() < 0.05);
/// # Ok::<(), options_pricer::PricingError>(())
/// ```
pub fn spot(quotes: &[Quote], rate: Option<f64>, dividend: Option<f64>) -> Result<f64> {
    // To weigh the prices it is enough to know the spot roughly.
    let strikes: Vec<f64> = quotes.iter().map(|q| q.option.strike).collect();
    let about = if strikes.is_empty() {
        1.0
    } else {
        quantile(strikes, 0.5)
    };
    let found = Parity::fit(about, quotes)?;

    let sum = |value: &dyn Fn(&Forward) -> f64| found.expiries.iter().map(value).sum::<f64>();
    let middle = sum(&|e| e.weight() * e.expiry) / sum(&Forward::weight);

    // Each expiry gives the logarithm of the value today, and how far to trust it.
    let points = found.expiries.iter().map(|e| {
        // Interest rates change with the time to expiry, but seldom by more than 1%
        // from one year to the next. Where the quotes leave the rate open by more
        // than that, the one that suits all expiries counts.
        let drift = (0.01 * (e.expiry - middle)).powi(2);
        let open = e.error.map_or(f64::INFINITY, |error| error.powi(2));
        let own = drift / (drift + open).max(f64::MIN_POSITIVE);
        let (rate, doubt) = match rate {
            Some(known) => (known, 0.0),
            None => (
                found.rate + own * (e.rate - found.rate),
                drift * (1.0 - own),
            ),
        };
        // However exact the prices are, dividends come in lumps, and the share
        // moves while someone saves one table after the other.
        let error = e.price_error().map_or(1e-3, |error| error / e.price);
        let yearly = 0.002_f64.powi(2) + doubt;
        let variance = error.powi(2) + 0.0002_f64.powi(2) + yearly * e.expiry.powi(2);
        (e.expiry, e.price.ln() - rate * e.expiry, 1.0 / variance)
    });
    let points: Vec<(f64, f64, f64)> = points.collect();
    let sum = |value: &dyn Fn(&(f64, f64, f64)) -> f64| -> f64 {
        points.iter().map(|p| p.2 * value(p)).sum()
    };
    let total = sum(&|_| 1.0);
    let (time, value) = (sum(&|p| p.0) / total, sum(&|p| p.1) / total);
    // The value falls with the time to expiry, and the slope is the dividend yield.
    // Without any other sign, that is seldom beyond 3%.
    let spread = sum(&|p| (p.0 - time).powi(2)) + 0.03_f64.powi(-2);
    let slope = sum(&|p| (p.0 - time) * (p.1 - value)) / spread;
    Ok((value + dividend.unwrap_or(-slope) * time).exp())
}

impl Forward {
    fn fit(spot: f64, expiry: f64, points: &[Point], tick: f64) -> Result<Self> {
        let suspects = suspects(points, smallest_gap(spot, tick));
        let kept: Vec<&Point> = points
            .iter()
            .zip(&suspects)
            .filter(|(_, &suspect)| !suspect)
            .map(|(p, _)| p)
            .collect();

        let sum = |value: &dyn Fn(&Point) -> f64| -> f64 {
            kept.iter().map(|p| p.weight * value(p)).sum()
        };
        let total = sum(&|_| 1.0);
        let strike = sum(&|p| p.strike) / total;
        let difference = sum(&|p| p.difference) / total;
        let spread = sum(&|p| (p.strike - strike).powi(2));
        let both = sum(&|p| (p.strike - strike) * (p.difference - difference));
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

        let gap = |p: &Point| p.difference - discount * (price - p.strike);
        let squares = sum(&|p| gap(p).powi(2));
        let variance = (squares / (kept.len() as f64 - 2.0)).max(rounding(tick));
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
                    strike: p.strike,
                    gap: gap(p),
                    suspect,
                    weight: p.weight,
                })
                .collect(),
        })
    }

    /// Inverse variance of the rate, up to a factor that is the same for every
    /// expiry if exact prices are equally exact in all of them.
    fn weight(&self) -> f64 {
        let sum = |value: &dyn Fn(&Pair) -> f64| -> f64 {
            self.kept().map(|p| p.weight * value(p)).sum()
        };
        let mean = sum(&|p| p.strike) / sum(&|_| 1.0);
        let spread = sum(&|p| (p.strike - mean).powi(2));
        spread * (self.expiry * (-self.rate * self.expiry).exp()).powi(2)
    }

    /// Standard error of the price: that of the discount factor, for strikes this
    /// far away.
    fn price_error(&self) -> Option<f64> {
        let sum = |value: &dyn Fn(&Pair) -> f64| -> f64 {
            self.kept().map(|p| p.weight * value(p)).sum()
        };
        let away = sum(&|p| (p.strike - self.price).powi(2)) / sum(&|_| 1.0);
        Some(self.error? * self.expiry * away.sqrt())
    }

    /// The pairs that the line was fitted to.
    fn kept(&self) -> impl Iterator<Item = &Pair> {
        self.pairs.iter().filter(|p| !p.suspect)
    }
}

/// What a call and a put with the same strike say.
struct Point {
    strike: f64,
    /// Price of the call less that of the put.
    difference: f64,
    weight: f64,
}

/// One point for every strike quoted both ways, lowest first.
fn points(spot: f64, quotes: &[Quote], expiry: f64, tick: f64) -> Vec<Point> {
    // How exact a price can be at best: a ten-thousandth of the spot is too
    // little to matter, and rounding hides anything below a step.
    let best = tick.max(1e-4 * spot);
    let mut points: Vec<Point> = quotes
        .iter()
        .filter(|q| q.option.kind == OptionKind::Call && q.option.expiry == expiry)
        .filter_map(|call| {
            let twin = Vanilla::put(call.option.strike, expiry);
            let put = quotes.iter().find(|q| q.option == twin)?;
            let error = call.error.hypot(put.error);
            Some(Point {
                strike: call.option.strike,
                difference: call.price - put.price,
                weight: 1.0 / (1.0 + (error / best).powi(2)),
            })
        })
        .collect();
    points.sort_by(|a, b| a.strike.total_cmp(&b.strike));
    points.dedup_by_key(|p| p.strike);
    points
}

/// Strikes at which the call and the put of one expiry contradict each other, so
/// one of the two prices is probably wrong.
pub(crate) fn disputed(spot: f64, quotes: &[Quote], expiry: f64) -> Vec<f64> {
    let tick = tick(quotes);
    let points = points(spot, quotes, expiry, tick);
    let suspects = suspects(&points, smallest_gap(spot, tick));
    let strikes = points.iter().map(|p| p.strike).zip(suspects);
    strikes
        .filter(|&(_, suspect)| suspect)
        .map(|s| s.0)
        .collect()
}

/// The least variance that two prices rounded to a step have together.
fn rounding(tick: f64) -> f64 {
    tick * tick / 6.0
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
/// largest of these, and at least `smallest`. Vague prices count less, and their
/// distances are divided by how much vaguer they are than exact ones.
fn suspects(points: &[Point], smallest: f64) -> Vec<bool> {
    if points.len() < 5 {
        return vec![false; points.len()];
    }
    let mut slopes = Vec::new();
    for (i, a) in points.iter().enumerate() {
        slopes.extend(points[..i].iter().map(|b| {
            let slope = (a.difference - b.difference) / (a.strike - b.strike);
            (slope, (1.0 / a.weight + 1.0 / b.weight).powf(-0.5))
        }));
    }
    let slope = middle(slopes);
    let levels = points.iter().map(|p| {
        let level = p.difference - slope * p.strike;
        (level, p.weight.sqrt())
    });
    let level = middle(levels.collect());
    let off: Vec<f64> = points
        .iter()
        .map(|p| (p.difference - slope * p.strike - level).abs() * p.weight.sqrt())
        .collect();
    let limit = (4.0 * quantile(off.clone(), 0.7)).max(smallest);
    off.iter().map(|&distance| distance > limit).collect()
}

/// The value in the middle of all, each counted with its weight.
fn middle(mut values: Vec<(f64, f64)>) -> f64 {
    values.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = 0.5 * values.iter().map(|v| v.1).sum::<f64>();
    let mut below = 0.0;
    let passes = |v: &&(f64, f64)| {
        below += v.1;
        below > half
    };
    values.iter().find(passes).map_or(f64::NAN, |v| v.0)
}
