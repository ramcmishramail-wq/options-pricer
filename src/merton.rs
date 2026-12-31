//! Merton's (1976) jump diffusion: a share price that moves a little all the time
//! and now and then jumps.
//!
//! ```text
//! dS = (r - q - λk) S dt + σ S dW + (J - 1) S dN,   ln J ~ N(ln(1 + k) - δ²/2, δ²)
//! ```
//!
//! `N` counts the jumps, λ of them a year on average, and `J` is the price after
//! a jump divided by the price before it.

use crate::black_scholes::{self, price_unchecked, Greeks};
use crate::calibration::{fit, Calibration, VolQuote};
use crate::implied_vol;
use crate::math::{norm_cdf, Complex};
use crate::monte_carlo::{run, McConfig, McResult};
use crate::rng::Rng;
use crate::types::{
    finite, invalid, non_negative, positive, ForwardCurve, Market, Result, Vanilla,
};

/// Sudden moves of the price, which come at random times and have random sizes.
///
/// ```
/// use options_pricer::Jumps;
/// // One every two years on average. Most are falls, by 10% on average.
/// let jumps = Jumps { per_year: 0.5, mean: -0.10, spread: 0.08 };
/// assert!(jumps.validate().is_ok());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Jumps {
    /// How many there are in a year on average, λ.
    pub per_year: f64,
    /// Average change of the price in a jump, k. `-0.1` is a fall of 10%.
    pub mean: f64,
    /// How much the sizes differ: the standard deviation of the logarithm of the
    /// price after a jump divided by the price before it, δ.
    pub spread: f64,
}

/// More jumps than this in a year are not sudden moves but ordinary volatility.
const MOST_JUMPS: f64 = 1000.0;
const HIGHEST_MEAN: f64 = 10.0;
const WIDEST_SPREAD: f64 = 3.0;

impl Jumps {
    /// A price that never jumps.
    pub const NONE: Jumps = Jumps {
        per_year: 0.0,
        mean: 0.0,
        spread: 0.0,
    };

    /// Jumps as many papers describe them, with the average of the logarithm of the
    /// price after a jump divided by the price before it, often written μ.
    pub fn with_log_mean(per_year: f64, log_mean: f64, spread: f64) -> Self {
        Jumps {
            per_year,
            mean: (log_mean + 0.5 * spread * spread).exp_m1(),
            spread,
        }
    }

    /// Average of the logarithm of the price after a jump divided by the price
    /// before it, μ.
    pub fn log_mean(&self) -> f64 {
        self.mean.ln_1p() - 0.5 * self.spread * self.spread
    }

    /// What the jumps add to the variance of the logarithm of the price in a year.
    /// The square root of it is comparable to a volatility.
    pub fn variance(&self) -> f64 {
        self.per_year * (self.log_mean().powi(2) + self.spread * self.spread)
    }

    pub fn validate(&self) -> Result<()> {
        non_negative("jumps a year", self.per_year)?;
        if self.per_year > MOST_JUMPS {
            return Err(invalid("jumps a year", self.per_year, "at most 1000"));
        }
        finite("average jump", self.mean)?;
        if self.mean <= -1.0 || self.mean > HIGHEST_MEAN {
            let range = "above -1, which would leave nothing of the price, and at most 10";
            return Err(invalid("average jump", self.mean, range));
        }
        non_negative("spread of the jumps", self.spread)?;
        if self.spread > WIDEST_SPREAD {
            return Err(invalid("spread of the jumps", self.spread, "at most 3"));
        }
        Ok(())
    }

    /// The jumps' part of the logarithm of the characteristic function of
    /// ln(S_t / F) at `u`, and how much larger it could be: the turning of
    /// `exp(iu ln J)` can make it small for a while.
    pub(crate) fn exponent(&self, u: Complex, t: f64) -> (Complex, f64) {
        let expected = self.per_year * t;
        if expected == 0.0 {
            return (Complex::ZERO, 0.0);
        }
        let iu = Complex::new(-u.im, u.re);
        let one =
            (iu.scale(self.log_mean()) - (u * u).scale(0.5 * self.spread * self.spread)).exp();
        let all = (one - Complex::ONE - iu.scale(self.mean)).scale(expected);
        (all, expected * (one.abs() - one.re))
    }

    /// Adds up the jumps in some time, given how many there are and a standard
    /// normal deviate.
    pub(crate) fn sum(&self, count: usize, z: f64) -> f64 {
        let n = count as f64;
        n * self.log_mean() + self.spread * n.sqrt() * z
    }

    /// Every number of jumps that `t` years could bring and that matters to a price.
    pub(crate) fn cases(self, t: f64) -> impl Iterator<Item = Case> {
        let expected = self.per_year * t;
        // Calls depend on the probabilities times the spot, and those belong to a
        // different average number of jumps.
        let most = expected * (1.0 + self.mean).max(1.0);
        let last = match expected > 0.0 {
            true => (most + 10.0 * most.sqrt() + 20.0) as usize,
            false => 0,
        };
        let mut ln_probability = -expected;
        (0..=last).filter_map(move |count| {
            let count = count as f64;
            if count > 0.0 {
                ln_probability += (expected / count).ln();
            }
            let shift = count * self.mean.ln_1p() - expected * self.mean;
            let matters = ln_probability.max(ln_probability + shift) > 1e-18_f64.ln();
            matters.then(|| Case {
                count,
                probability: ln_probability.exp(),
                shift,
                variance: count * self.spread * self.spread,
            })
        })
    }
}

/// What is known once the number of jumps is given.
pub(crate) struct Case {
    pub count: f64,
    pub probability: f64,
    /// Logarithm of how much the jumps, and what makes up for them, move the
    /// average final price.
    pub shift: f64,
    /// What the jumps add to the variance of the logarithm of the final price.
    pub variance: f64,
}

/// Model parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MertonParams {
    /// Annual volatility between the jumps, σ.
    pub vol: f64,
    pub jumps: Jumps,
}

impl MertonParams {
    pub fn validate(&self) -> Result<()> {
        non_negative("vol", self.vol)?;
        self.jumps.validate()
    }

    /// Volatility of the price in all, with the jumps.
    pub fn total_vol(&self) -> f64 {
        (self.vol * self.vol + self.jumps.variance()).sqrt()
    }

    /// The market as it is for each number of jumps until `years`. Given the
    /// number, Black-Scholes holds: the jumps have moved the spot, and the
    /// volatility covers the spread of their sizes.
    fn cases(self, m: &Market, years: f64) -> impl Iterator<Item = (Case, Market)> {
        let m = *m;
        self.jumps.cases(years).map(move |case| {
            // Without any time there are no jumps either.
            let extra = if case.count > 0.0 {
                case.variance / years
            } else {
                0.0
            };
            let market = Market {
                spot: m.spot * case.shift.exp(),
                vol: (self.vol * self.vol + extra).sqrt(),
                ..m
            };
            (case, market)
        })
    }
}

fn check(m: &Market, params: &MertonParams, o: &Vanilla) -> Result<()> {
    m.with_vol(0.0).validate()?;
    params.validate()?;
    o.validate()
}

/// Price of a European option. The `vol` field of `m` is ignored.
///
/// It is an average of Black-Scholes prices, one for each number of jumps, by how
/// likely that number is.
///
/// ```
/// use options_pricer::{merton, Jumps, Market, MertonParams, Vanilla};
/// let params = MertonParams { vol: 0.15, jumps: Jumps::with_log_mean(0.1, -0.9, 0.45) };
/// let market = Market::new(100.0, 0.05, 0.0, 0.0);
/// let put = merton::price(&market, &params, &Vanilla::put(100.0, 0.25)).unwrap();
/// // From d'Halluin, Forsyth and Vetzal (2005).
/// assert!((put - 3.149026).abs() < 1e-6);
/// ```
pub fn price(m: &Market, params: &MertonParams, o: &Vanilla) -> Result<f64> {
    check(m, params, o)?;
    Ok(price_checked(m, params, o))
}

fn price_checked(m: &Market, params: &MertonParams, o: &Vanilla) -> f64 {
    params
        .cases(m, o.expiry)
        .map(|(case, market)| case.probability * price_unchecked(&market, o))
        .sum()
}

/// All Greeks of a European option. The volatility between the jumps and the time
/// to expiry must be above zero.
///
/// Vega, vanna and volga are about the volatility between the jumps.
pub fn greeks(m: &Market, params: &MertonParams, o: &Vanilla) -> Result<Greeks> {
    check(m, params, o)?;
    positive("vol", params.vol)?;
    positive("expiry", o.expiry)?;
    let t = o.expiry;
    let Jumps { per_year, mean, .. } = params.jumps;
    // Per year, the compensation for the jumps lowers the spot by this share.
    let drag = per_year * mean;
    let mut total = Greeks::default();
    for (case, market) in params.cases(m, t) {
        let g = black_scholes::greeks(&market, o)?;
        let value = price_unchecked(&market, o);
        let lift = market.spot / m.spot;
        // How the volatility in this case moves with `vol`, and falls with time.
        let slope = params.vol / market.vol;
        let fall = case.variance / (2.0 * t * t * market.vol);
        // The number of jumps to expect grows with time, and with it the
        // probability of this case.
        let growth = case.count / t - per_year;
        let part = Greeks {
            delta: lift * g.delta,
            gamma: lift * lift * g.gamma,
            vega: slope * g.vega,
            theta: g.theta + drag * market.spot * g.delta + fall * g.vega - growth * value,
            rho: g.rho,
            vanna: lift * slope * g.vanna,
            volga: slope * slope * g.volga + g.vega * (1.0 - slope * slope) / market.vol,
            charm: lift
                * (g.charm + drag * (g.delta + market.spot * g.gamma) + fall * g.vanna
                    - growth * g.delta),
        };
        total = total.plus(case.probability, part);
    }
    Ok(total)
}

/// The chance that the price ends below `level`.
pub fn chance_below(m: &Market, params: &MertonParams, level: f64, years: f64) -> Result<f64> {
    let o = Vanilla::put(level, years);
    check(m, params, &o)?;
    let below = |market: &Market| {
        let sd = market.vol * years.sqrt();
        let distance = (level / market.forward(years)).ln();
        match sd > 0.0 {
            true => norm_cdf(distance / sd + 0.5 * sd),
            false if distance > 0.0 => 1.0,
            false => 0.0,
        }
    };
    let chance: f64 = params
        .cases(m, years)
        .map(|(case, market)| case.probability * below(&market))
        .sum();
    Ok(chance.min(1.0))
}

/// Black-Scholes volatility implied by the price: the model's smile.
pub fn smile_vol(m: &Market, params: &MertonParams, o: &Vanilla) -> Result<f64> {
    implied_vol::of_model(m, o, |otm| price(m, params, otm))
}

/// Prices a European option by simulating the final share price. `config.steps` is
/// ignored, because one step is exact.
pub fn monte_carlo(
    m: &Market,
    params: &MertonParams,
    o: &Vanilla,
    config: &McConfig,
) -> Result<McResult> {
    check(m, params, o)?;
    config.validate()?;
    let MertonParams { vol, jumps } = *params;
    let t = o.expiry;
    let expected = jumps.per_year * t;
    let drift = (m.rate - m.dividend - 0.5 * vol * vol - jumps.per_year * jumps.mean) * t;
    let sd = vol * t.sqrt();
    let df = m.discount(t);
    let control_mean = m.spot * (-m.dividend * t).exp();
    Ok(run(config, control_mean, || {
        |rng: &mut Rng| {
            let count = rng.poisson(expected);
            let (z, size) = (rng.normal(), rng.normal());
            let mut sums = (0.0, 0.0);
            for sign in [0.5, -0.5] {
                let x = drift + sd * 2.0 * sign * z + jumps.sum(count, 2.0 * sign * size);
                let spot = m.spot * x.exp();
                sums.0 += 0.5 * df * o.payoff(spot);
                sums.1 += 0.5 * df * spot;
            }
            sums
        }
    }))
}

/// Fits the four parameters to market volatilities by Levenberg-Marquardt.
///
/// It needs strikes on both sides of the share price. The number of jumps and their
/// sizes are hard to tell apart, so [`Jumps::variance`] is more certain than any of
/// the three.
pub fn calibrate(
    m: impl Into<ForwardCurve>,
    quotes: &[VolQuote],
) -> Result<Calibration<MertonParams>> {
    let decode = |x: &[f64; 4]| MertonParams {
        vol: x[0].exp(),
        jumps: decode_jumps([x[1], x[2], x[3]]),
    };
    fit(
        &m.into(),
        quotes,
        |vol| {
            let (between, jumps) = starts(vol);
            let with = |[a, b, c]: [f64; 3]| [between.ln(), a, b, c];
            jumps.into_iter().map(with).collect()
        },
        decode,
        |m, models, expiry, strikes| {
            let calls = |params: &MertonParams| {
                let call = |&strike| price_checked(m, params, &Vanilla::call(strike, expiry));
                strikes.iter().map(call).collect()
            };
            Ok(models.iter().map(calls).collect())
        },
    )
}

/// Turns three unlimited numbers into jumps that are always valid, on scales where a
/// step of one is a large change.
pub(crate) fn decode_jumps([per_year, mean, spread]: [f64; 3]) -> Jumps {
    Jumps {
        per_year: per_year.exp().min(MOST_JUMPS),
        mean: (0.1 * mean).exp_m1().min(HIGHEST_MEAN),
        spread: spread.exp().min(WIDEST_SPREAD),
    }
}

/// Where searches for the jumps begin, given the average volatility of the quotes:
/// few large jumps or many small ones, mostly down, both ways or mostly up. They
/// explain a third of the variance, and the volatility in between the rest.
pub(crate) fn starts(vol: f64) -> (f64, Vec<[f64; 3]>) {
    const SHARE: f64 = 1.0 / 3.0;
    let mut jumps = Vec::new();
    for per_year in [3.0_f64, 0.5, 15.0] {
        let size = vol * (SHARE / per_year).sqrt();
        for (log_mean, spread) in [(-0.8, 0.6), (0.0, 1.0), (0.6, 0.8)] {
            jumps.push([per_year.ln(), 10.0 * size * log_mean, (size * spread).ln()]);
        }
    }
    (vol * (1.0 - SHARE).sqrt(), jumps)
}
