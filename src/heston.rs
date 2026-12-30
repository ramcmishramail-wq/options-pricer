//! The Heston (1993) stochastic-volatility model: semi-closed-form prices,
//! simulation and calibration to a volatility surface.
//!
//! ```text
//! dS = (r - q) S dt + √v S dW₁
//! dv = κ (θ - v) dt + ξ √v dW₂,   dW₁ dW₂ = ρ dt
//! ```

use crate::black_scholes;
use crate::implied_vol;
use crate::math::{gauss_legendre, norm_cdf, solve, Complex};
use crate::monte_carlo::{run, McConfig, McResult};
use crate::rng::Rng;
use crate::types::{invalid, positive, Market, OptionKind, PricingError, Result, Vanilla};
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

/// Price of a European option. The `vol` field of `m` is ignored.
///
/// Uses the single-integral form of Lewis (2001), integrated panel by panel
/// until the remaining tail is negligible.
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
    let integrand = |u: f64| {
        let phi = params.characteristic(Complex::new(u, -0.5), t);
        let (sin, cos) = (u * k).sin_cos();
        (phi.re * cos - phi.im * sin) / (u * u + 0.25)
    };
    // Resolve both the decay of the characteristic function and the
    // oscillation from the strike.
    let mean_var = params.theta
        + (params.v0 - params.theta) * -(-params.kappa * t).exp_m1() / (params.kappa * t);
    let max_width = (2.0 / (mean_var * t).sqrt()).min(PI / k.abs().max(1e-12));
    let mut total = 0.0;
    let mut quiet = 0;
    // The denominator has poles at ±i/2, so the first panels are narrow.
    let mut width = max_width.min(0.5);
    let mut start = 0.0;
    for _ in 0..20_000 {
        let mut size = 0.0;
        for &(x, w) in rule() {
            let f = integrand(start + 0.5 * width * (x + 1.0));
            total += 0.5 * width * w * f;
            size += 0.5 * width * w * f.abs();
        }
        start += width;
        width = (1.5 * width).min(max_width);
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
    implied_vol::european(m, &otm, price(m, params, &otm)?)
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
}

/// Result of [`calibrate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Calibration {
    pub params: HestonParams,
    /// Root-mean-square error in volatility (0.001 is a tenth of a point).
    pub rmse: f64,
    pub iterations: usize,
}

/// Fits the five parameters to market volatilities by Levenberg-Marquardt.
///
/// Parameters are searched on transformed scales that keep them in range. Price
/// errors are divided by vega, which makes them volatility errors to first
/// order without inverting a price at every step.
pub fn calibrate(m: &Market, quotes: &[VolQuote]) -> Result<Calibration> {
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
            let market = m.with_vol(q.vol);
            let vega = black_scholes::greeks(&market, &o)?.vega;
            Ok((
                o,
                black_scholes::price(&market, &o)?,
                vega.max(1e-4 * m.spot),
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
            .map(|(o, target, vega)| Ok((price(m, &params, o)? - target) / vega))
            .collect()
    };
    let sum_sq = |r: &[f64]| r.iter().map(|r| r * r).sum::<f64>();

    let mean_var = quotes.iter().map(|q| q.vol * q.vol).sum::<f64>() / quotes.len() as f64;
    let mut x = [
        mean_var.ln(),
        1.5_f64.ln(),
        mean_var.ln(),
        0.5_f64.ln(),
        (-0.5_f64).atanh(),
    ];
    let mut r = residuals(&x)?;
    let mut cost = sum_sq(&r);
    let mut damping = 1e-3;
    let mut iterations = 0;
    'outer: while iterations < 200 {
        iterations += 1;
        const BUMP: f64 = 1e-5;
        let mut columns = Vec::with_capacity(5);
        for j in 0..5 {
            let mut bumped = x;
            bumped[j] += BUMP;
            let up = residuals(&bumped)?;
            columns.push(
                up.iter()
                    .zip(&r)
                    .map(|(u, r)| (u - r) / BUMP)
                    .collect::<Vec<_>>(),
            );
        }
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        loop {
            let mut a = [[0.0; 5]; 5];
            let mut b = [0.0; 5];
            for i in 0..5 {
                b[i] = -dot(&columns[i], &r);
                for j in 0..5 {
                    a[i][j] = dot(&columns[i], &columns[j]);
                }
                a[i][i] += damping * a[i][i].max(1e-12);
            }
            // Cap each move so one bad step cannot throw the search away.
            let step = solve(a, b).map(|s| s.map(|v| v.clamp(-1.0, 1.0)));
            let trial = step.and_then(|step| {
                let candidate = std::array::from_fn(|i| x[i] + step[i]);
                let r = residuals(&candidate).ok()?;
                Some((candidate, step, r))
            });
            if let Some((candidate, step, new_r)) = trial {
                let new_cost = sum_sq(&new_r);
                if new_cost < cost {
                    let gain = cost - new_cost;
                    let small = step.iter().all(|s| s.abs() < 1e-9);
                    let done = gain <= 1e-12 * cost || new_cost < 1e-24 || small;
                    (x, r, cost) = (candidate, new_r, new_cost);
                    damping = (damping * 0.2).max(1e-12);
                    if done {
                        break 'outer;
                    }
                    break;
                }
            }
            damping *= 5.0;
            if damping > 1e10 {
                break 'outer;
            }
        }
    }
    Ok(Calibration {
        params: decode(&x),
        rmse: (cost / quotes.len() as f64).sqrt(),
        iterations,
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
