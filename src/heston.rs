//! The Heston (1993) stochastic-volatility model: semi-closed-form prices,
//! simulation and calibration to a volatility surface.
//!
//! ```text
//! dS = (r - q) S dt + √v S dW₁
//! dv = κ (θ - v) dt + ξ √v dW₂,   dW₁ dW₂ = ρ dt
//! ```

use crate::bates::BatesParams;
use crate::calibration::{fit, Calibration, VolQuote};
use crate::fourier;
use crate::implied_vol;
use crate::math::{norm_cdf, Complex};
use crate::merton::Jumps;
use crate::monte_carlo::{run, McConfig, McResult};
use crate::rng::Rng;
use crate::types::{invalid, positive, ForwardCurve, Market, Result, Vanilla};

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

    /// The same model as one whose price can jump, but never does.
    fn without_jumps(&self) -> BatesParams {
        BatesParams {
            heston: *self,
            jumps: Jumps::NONE,
        }
    }

    /// Logarithm of the characteristic function of ln(S_T / F) at a complex
    /// argument, in the form of Albrecher et al. (2007) that stays on one branch
    /// of the logarithm. Differences are rationalised so it is also accurate for
    /// a small ξ.
    pub(crate) fn exponent(&self, u: Complex, t: f64) -> Complex {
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
        c + dd.scale(self.v0)
    }
}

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
    fourier::price(m, &params.without_jumps(), o)
}

/// Black-Scholes volatility implied by the Heston price: the model's smile.
pub fn smile_vol(m: &Market, params: &HestonParams, o: &Vanilla) -> Result<f64> {
    implied_vol::of_model(m, o, |otm| price(m, params, otm))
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
    simulate(m, &params.without_jumps(), o, config)
}

pub(crate) fn simulate(
    m: &Market,
    params: &BatesParams,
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
    } = params.heston;
    let jumps = params.jumps;
    let expected = jumps.per_year * o.expiry;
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
            // The jumps do not depend on the rest, so they can all come at the end.
            let (count, size) = match expected > 0.0 {
                true => (rng.poisson(expected), rng.normal()),
                false => (0, 0.0),
            };
            let path = |sign: f64| {
                let (mut x, mut v) = (-expected * jumps.mean, v0);
                for &(zv, zx) in &z {
                    let next = next_variance(v, sign * zv);
                    x += drift + k1 * v + k2 * next + (k3 * (v + next)).sqrt() * sign * zx;
                    v = next;
                }
                x += jumps.sum(count, sign * size);
                df * o.payoff(m.spot * x.exp())
            };
            (0.5 * (path(1.0) + path(-1.0)), 0.0)
        }
    }))
}

/// Fits the five parameters to market volatilities by Levenberg-Marquardt.
pub fn calibrate(
    m: impl Into<ForwardCurve>,
    quotes: &[VolQuote],
) -> Result<Calibration<HestonParams>> {
    fit(
        &m.into(),
        quotes,
        |vol| vec![start(vol)],
        |x| decode(*x),
        |m, models, expiry, strikes| {
            let models: Vec<_> = models.iter().map(HestonParams::without_jumps).collect();
            fourier::calls(m, &models, expiry, strikes)
        },
    )
}

/// Turns five unlimited numbers into parameters that are always valid.
pub(crate) fn decode([v0, kappa, theta, xi, rho]: [f64; 5]) -> HestonParams {
    HestonParams {
        v0: v0.exp(),
        kappa: kappa.exp(),
        theta: theta.exp(),
        xi: xi.exp(),
        rho: rho.tanh(),
    }
}

/// Where a search begins, given the average volatility of the quotes.
pub(crate) fn start(vol: f64) -> [f64; 5] {
    let variance = (vol * vol).ln();
    [
        variance,
        1.5_f64.ln(),
        variance,
        0.5_f64.ln(),
        (-0.5_f64).atanh(),
    ]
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
            let phi = p.exponent(u, 1.3).exp();
            assert!((phi.re - 1.0).abs() < 1e-13 && phi.im.abs() < 1e-13);
        }
    }
}
