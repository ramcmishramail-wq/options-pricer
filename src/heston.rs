//! The Heston (1993) stochastic-volatility model: semi-closed-form prices,
//! simulation and calibration to a volatility surface.
//!
//! ```text
//! dS = (r - q) S dt + √v S dW₁
//! dv = κ (θ - v) dt + ξ √v dW₂,   dW₁ dW₂ = ρ dt
//! ```

use crate::black_scholes;
use crate::implied_vol;
use crate::math::{gauss_legendre, norm_cdf, Complex};
use crate::monte_carlo::{run, McConfig, McResult};
use crate::optimize::least_squares;
use crate::rng::Rng;
use crate::types::{
    invalid, non_negative, positive, ForwardCurve, Market, OptionKind, PricingError, Result,
    Vanilla,
};
use std::f64::consts::PI;
use std::sync::OnceLock;

/// Model parameters. Variances are annual, so `v0 = 0.04` is a volatility of 20%.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HestonParams {
    /// Variance today.
    pub v0: f64,
    /// Speed of mean reversion, κ.
    pub kappa: f64,
    /// Long-run variance, θ.
    pub theta: f64,
    /// Volatility of variance, ξ.
    pub xi: f64,
    /// Correlation between spot and variance, ρ.
    pub rho: f64,
}

impl HestonParams {
    pub fn validate(&self) -> Result<()> {
        positive("v0", self.v0)?;
        positive("kappa", self.kappa)?;
        positive("theta", self.theta)?;
        positive("xi", self.xi)?;
        // Written so that a NaN is rejected too.
        if self.rho > -1.0 && self.rho < 1.0 {
            Ok(())
        } else {
            Err(invalid("rho", self.rho, "strictly between -1 and 1"))
        }
    }

    /// Whether 2κθ ≥ ξ², in which case the variance never reaches zero.
    pub fn satisfies_feller(&self) -> bool {
        2.0 * self.kappa * self.theta >= self.xi * self.xi
    }

    /// Characteristic function of ln(S_T / F) at a complex argument, in the
    /// form of Albrecher et al. (2007) that stays on one branch of the
    /// logarithm. Differences are rationalised so it is also accurate for a
    /// small ξ.
    fn characteristic(&self, u: Complex, t: f64) -> Complex {
        let iu = Complex::new(-u.im, u.re);
        let xi_sq = self.xi * self.xi;
        let beta = Complex::new(self.kappa, 0.0) - iu.scale(self.rho * self.xi);
        let q = iu + u * u;
        let d = (beta * beta + q.scale(xi_sq)).sqrt();
        let sum = beta + d;
        // (beta - d) / ξ², using beta² - d² = -ξ² q.
        let r = -q / sum;
        let g = r.scale(xi_sq) / sum;
        let decay = (-d.scale(t)).exp();
        let gone = Complex::ONE - decay;
        let log = (g * gone / (Complex::ONE - g)).ln_1p();
        let c = (r.scale(t) - log.scale(2.0 / xi_sq)).scale(self.kappa * self.theta);
        let dd = r * gone / (Complex::ONE - g * decay);
        (c + dd.scale(self.v0)).exp()
    }
}

/// Integration rule, built once.
fn rule() -> &'static [(f64, f64)] {
    static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    RULE.get_or_init(|| gauss_legendre(24))
}

/// Steepest tilt of the integration path. Beyond a slope of 1 the integrand
/// would grow instead of falling.
const MAX_TILT: f64 = 0.27;

/// Price of a European option. The `vol` field of `m` is ignored.
///
/// Uses the single-integral form of Lewis (2001) along a tilted path, as
/// suggested by Andersen and Lake (2019), so that it stays fast and accurate
/// for short expiries, far strikes and extreme parameters.
///
/// ```
/// use options_pricer::{heston, HestonParams, Market, Vanilla};
/// let params = HestonParams { v0: 0.0175, kappa: 1.5768, theta: 0.0398, xi: 0.5751, rho: -0.5711 };
/// let market = Market::new(100.0, 0.0, 0.0, 0.0);
/// let call = heston::price(&market, &params, &Vanilla::call(100.0, 1.0)).unwrap();
/// // Same integral evaluated to 25 digits with mpmath.
/// assert!((call - 5.785155434376).abs() < 1e-10);
/// ```
pub fn price(m: &Market, params: &HestonParams, o: &Vanilla) -> Result<f64> {
    m.with_vol(0.0).validate()?;
    params.validate()?;
    o.validate()?;
    positive("expiry", o.expiry)?;
    let t = o.expiry;
    let spot_pv = m.spot * (-m.dividend * t).exp();
    let strike_pv = o.strike * m.discount(t);
    let k = (spot_pv / strike_pv).ln();

    // Far out the integrand behaves like exp((-decay + i phase) u). Tilting the
    // path from u to (1 + i tilt) u trades oscillation for decay.
    let reach = (params.v0 + params.kappa * params.theta * t) / params.xi;
    let decay = reach * (1.0 - params.rho * params.rho).sqrt();
    let phase = k - reach * params.rho;
    let tilt = if k * phase > 0.0 {
        (phase / decay).clamp(-MAX_TILT, MAX_TILT)
    } else {
        0.0
    };
    let direction = Complex::new(1.0, tilt);
    let integrand = |x: f64| {
        let u = direction.scale(x);
        let phi = params.characteristic(u - Complex::new(0.0, 0.5), t);
        let strike = Complex::new(-u.im * k, u.re * k).exp();
        (direction * phi * strike / (u * u + Complex::new(0.25, 0.0))).re
    };

    // The first panel is narrow because of the poles at ±i/2 and the width of
    // the bell in the middle. The next ones double, but never cover more than a
    // few oscillations. The strike turns the integrand at the rate k. The model
    // adds to that in proportion to u, up to the rate it has far out.
    let mean_var = params.theta
        + (params.v0 - params.theta) * -(-params.kappa * t).exp_m1() / (params.kappa * t);
    let far = reach * params.rho.abs() + decay * tilt.abs();
    let widest = |u: f64| 16.0 / (k.abs() + far.min(3.0 * mean_var * t * u));
    let mut width = widest(0.0).min(0.5).min(4.0 / (mean_var * t).sqrt());
    let mut start = 0.0;
    let mut total = 0.0;
    let mut quiet = 0;
    for _ in 0..2_000 {
        let mut size = 0.0;
        for &(x, w) in rule() {
            let f = integrand(start + 0.5 * width * (x + 1.0));
            total += 0.5 * width * w * f;
            size += 0.5 * width * w * f.abs();
        }
        start += width;
        width = (2.0 * width).min(widest(start));
        quiet = if size < 1e-14 { quiet + 1 } else { 0 };
        if quiet == 2 {
            let call = spot_pv - (spot_pv * strike_pv).sqrt() / PI * total;
            let value = match o.kind {
                OptionKind::Call => call,
                OptionKind::Put => call - spot_pv + strike_pv,
            };
            return Ok(value.max(0.0));
        }
    }
    Err(PricingError::NoConvergence {
        method: "Heston integral",
    })
}

/// Black-Scholes volatility implied by the Heston price: the model's smile.
pub fn smile_vol(m: &Market, params: &HestonParams, o: &Vanilla) -> Result<f64> {
    // Work with the out-of-the-money option, where the price is all time value.
    let kind = if o.strike >= m.forward(o.expiry) {
        OptionKind::Call
    } else {
        OptionKind::Put
    };
    let otm = Vanilla { kind, ..*o };
    let value = price(m, params, &otm)?;
    // The integral is accurate to about 1e-13 of the spot. Below this there are
    // too few correct digits left to say anything about the volatility.
    if value < 1e-10 * (m.spot * o.strike).sqrt() {
        return Err(invalid(
            "strike",
            o.strike,
            "closer to the forward, as the option is worth almost nothing",
        ));
    }
    implied_vol::european(m, &otm, value)
}

/// Prices a European option by simulating both spot and variance with the
/// quadratic-exponential scheme of Andersen (2008).
///
/// Unlike the closed form this carries a small time-stepping bias, which
/// shrinks as `config.steps` grows.
pub fn monte_carlo(
    m: &Market,
    params: &HestonParams,
    o: &Vanilla,
    config: &McConfig,
) -> Result<McResult> {
    m.with_vol(0.0).validate()?;
    params.validate()?;
    o.validate()?;
    positive("expiry", o.expiry)?;
    config.validate()?;
    let HestonParams {
        v0,
        kappa,
        theta,
        xi,
        rho,
    } = *params;
    let n = config.steps;
    let dt = o.expiry / n as f64;
    let e = (-kappa * dt).exp();
    let drift = (m.rate - m.dividend) * dt - rho * kappa * theta * dt / xi;
    let k1 = 0.5 * dt * (kappa * rho / xi - 0.5) - rho / xi;
    let k2 = 0.5 * dt * (kappa * rho / xi - 0.5) + rho / xi;
    let k3 = 0.5 * dt * (1.0 - rho * rho);
    let df = m.discount(o.expiry);

    let next_variance = move |v: f64, z: f64| {
        let mean = theta + (v - theta) * e;
        let var = v * xi * xi * e * (1.0 - e) / kappa
            + theta * xi * xi * (1.0 - e) * (1.0 - e) / (2.0 * kappa);
        let psi = var / (mean * mean);
        if psi <= 1.5 {
            let a = 2.0 / psi;
            let b_sq = a - 1.0 + (a * (a - 1.0)).sqrt();
            mean / (1.0 + b_sq) * (b_sq.sqrt() + z).powi(2)
        } else {
            let p = (psi - 1.0) / (psi + 1.0);
            let beta = (1.0 - p) / mean;
            // Upper tail probability of the same normal deviate.
            let tail = norm_cdf(-z);
            if tail >= 1.0 - p {
                0.0
            } else {
                ((1.0 - p) / tail.max(f64::MIN_POSITIVE)).ln() / beta
            }
        }
    };

    Ok(run(config, 0.0, || {
        let mut z = vec![(0.0, 0.0); n];
        move |rng: &mut Rng| {
            z.iter_mut().for_each(|z| *z = (rng.normal(), rng.normal()));
            let path = |sign: f64| {
                let (mut x, mut v) = (0.0, v0);
                for &(zv, zx) in &z {
                    let next = next_variance(v, sign * zv);
                    x += drift + k1 * v + k2 * next + (k3 * (v + next)).sqrt() * sign * zx;
                    v = next;
                }
                df * o.payoff(m.spot * x.exp())
            };
            (0.5 * (path(1.0) + path(-1.0)), 0.0)
        }
    }))
}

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

/// Result of [`calibrate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Calibration {
    pub params: HestonParams,
    /// Typical (root-mean-square) error in volatility, where 0.001 is a tenth of
    /// a point. Quotes count by how exact they are.
    pub rmse: f64,
    pub iterations: usize,
}

/// Fits the five parameters to market volatilities by Levenberg-Marquardt.
///
/// Parameters are searched on transformed scales that keep them in range. Price
/// errors are divided by vega, which makes them volatility errors to first
/// order without inverting a price at every step.
pub fn calibrate(m: impl Into<ForwardCurve>, quotes: &[VolQuote]) -> Result<Calibration> {
    let curve = m.into();
    if quotes.len() < 5 {
        return Err(invalid(
            "number of quotes",
            quotes.len() as f64,
            "at least 5, one for each parameter",
        ));
    }
    let targets = quotes
        .iter()
        .map(|q| {
            let o = Vanilla::call(q.strike, q.expiry);
            let m = curve.at(q.expiry).with_vol(q.vol);
            let vega = black_scholes::greeks(&m, &o)?.vega;
            non_negative("error", q.error)?;
            Ok((
                m,
                o,
                black_scholes::price(&m, &o)?,
                q.weight() / vega.max(1e-4 * m.spot),
            ))
        })
        .collect::<Result<Vec<_>>>()?;

    let decode = |x: &[f64; 5]| HestonParams {
        v0: x[0].exp(),
        kappa: x[1].exp(),
        theta: x[2].exp(),
        xi: x[3].exp(),
        rho: x[4].tanh(),
    };
    let residuals = |x: &[f64; 5]| -> Result<Vec<f64>> {
        let params = decode(x);
        targets
            .iter()
            .map(|(m, o, target, scale)| Ok(scale * (price(m, &params, o)? - target)))
            .collect()
    };
    let mean_var = quotes.iter().map(|q| q.vol * q.vol).sum::<f64>() / quotes.len() as f64;
    let start = [
        mean_var.ln(),
        1.5_f64.ln(),
        mean_var.ln(),
        0.5_f64.ln(),
        (-0.5_f64).atanh(),
    ];
    let fit = least_squares(start, 200, residuals)?;
    let weights: f64 = quotes.iter().map(|q| q.weight().powi(2)).sum();
    Ok(Calibration {
        params: decode(&fit.x),
        rmse: fit.rmse * (quotes.len() as f64 / weights).sqrt(),
        iterations: fit.iterations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characteristic_function_is_a_martingale() {
        let p = HestonParams {
            v0: 0.04,
            kappa: 2.0,
            theta: 0.05,
            xi: 0.6,
            rho: -0.7,
        };
        // E[(S/F)^0] = E[(S/F)^1] = 1.
        for u in [Complex::new(0.0, 0.0), Complex::new(0.0, -1.0)] {
            let phi = p.characteristic(u, 1.3);
            assert!((phi.re - 1.0).abs() < 1e-13 && phi.im.abs() < 1e-13);
        }
    }
}
