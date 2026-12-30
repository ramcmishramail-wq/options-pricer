//! Average-price options with evenly spaced fixings.

use crate::math::norm_cdf;
use crate::types::{at_least, Market, Result, Vanilla};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Averaging {
    Arithmetic,
    Geometric,
}

/// An option on the average of the spot at `fixings` evenly spaced dates, the
/// last of them at expiry. Today's spot is not part of the average.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Asian {
    pub option: Vanilla,
    pub averaging: Averaging,
    pub fixings: usize,
}

/// Exact price when the average is geometric, whatever `averaging` says.
///
/// The geometric average of lognormal prices is itself lognormal. There is no
/// such formula for the arithmetic average: use
/// [`crate::monte_carlo::asian`], which takes this price as its control.
pub fn geometric_price(m: &Market, a: &Asian) -> Result<f64> {
    m.validate()?;
    a.option.validate()?;
    at_least("fixings", a.fixings, 1, "at least 1")?;
    let n = a.fixings as f64;
    let (t, k) = (a.option.expiry, a.option.strike);
    let sign = a.option.kind.sign();
    let mean =
        m.spot.ln() + (m.rate - m.dividend - 0.5 * m.vol * m.vol) * t * (n + 1.0) / (2.0 * n);
    let var = m.vol * m.vol * t * (n + 1.0) * (2.0 * n + 1.0) / (6.0 * n * n);
    let forward = (mean + 0.5 * var).exp();
    if var <= 0.0 {
        return Ok(m.discount(t) * a.option.payoff(forward));
    }
    let sd = var.sqrt();
    let d2 = (mean - k.ln()) / sd;
    Ok(m.discount(t) * sign * (forward * norm_cdf(sign * (d2 + sd)) - k * norm_cdf(sign * d2)))
}
