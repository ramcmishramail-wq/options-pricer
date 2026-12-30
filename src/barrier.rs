//! Closed-form single-barrier options with continuous monitoring
//! (Reiner and Rubinstein, 1991).

use crate::math::{norm_cdf, norm_ln_cdf};
use crate::types::{invalid, non_negative, positive, Market, OptionKind, Result, Vanilla};

/// Which side the barrier is on, and what touching it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarrierType {
    DownIn,
    DownOut,
    UpIn,
    UpOut,
}

impl BarrierType {
    pub fn is_down(self) -> bool {
        matches!(self, BarrierType::DownIn | BarrierType::DownOut)
    }

    pub fn is_out(self) -> bool {
        matches!(self, BarrierType::DownOut | BarrierType::UpOut)
    }
}

/// A call or put that is switched on or off when the spot touches `level`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Barrier {
    pub option: Vanilla,
    pub barrier: BarrierType,
    pub level: f64,
    /// Cash paid when a knock-out is hit (at once), or at expiry when a
    /// knock-in was never hit.
    pub rebate: f64,
}

impl Barrier {
    pub(crate) fn validate(&self, m: &Market) -> Result<()> {
        m.validate()?;
        self.option.validate()?;
        positive("vol", m.vol)?;
        positive("expiry", self.option.expiry)?;
        positive("barrier level", self.level)?;
        non_negative("rebate", self.rebate)?;
        if self.barrier.is_down() && m.spot <= self.level {
            return Err(invalid("spot", m.spot, "above the level of a down barrier"));
        }
        if !self.barrier.is_down() && m.spot >= self.level {
            return Err(invalid("spot", m.spot, "below the level of an up barrier"));
        }
        Ok(())
    }
}

/// Price of a barrier option that has not touched its barrier yet.
pub fn price(m: &Market, b: &Barrier) -> Result<f64> {
    b.validate(m)?;
    let (s, x, h, t) = (m.spot, b.option.strike, b.level, b.option.expiry);
    let var = m.vol * m.vol;
    let sd = m.vol * t.sqrt();
    let mu = (m.rate - m.dividend - 0.5 * var) / var;
    // A strongly negative rate can make this imaginary; the rebate then has no
    // closed form of this shape.
    let lambda_sq = mu * mu + 2.0 * m.rate / var;
    if b.rebate > 0.0 && b.barrier.is_out() && lambda_sq < 0.0 {
        return Err(invalid(
            "rate",
            m.rate,
            "less negative when a knock-out pays a rebate",
        ));
    }
    let lambda = lambda_sq.max(0.0).sqrt();

    let phi = b.option.kind.sign();
    let eta = if b.barrier.is_down() { 1.0 } else { -1.0 };
    let drift = (1.0 + mu) * sd;
    let x1 = (s / x).ln() / sd + drift;
    let x2 = (s / h).ln() / sd + drift;
    let y1 = (h * h / (s * x)).ln() / sd + drift;
    let y2 = (h / s).ln() / sd + drift;
    let z = (h / s).ln() / sd + lambda * sd;

    let spot_pv = s * (-m.dividend * t).exp();
    let strike_pv = x * m.discount(t);
    // (h / s)^p N(d). At a low volatility the power overflows while the
    // probability underflows, so they are combined as logarithms.
    let log_ratio = (h / s).ln();
    let reflected = |p: f64, d: f64| (p * log_ratio + norm_ln_cdf(d)).exp();
    let direct =
        |d: f64| phi * (spot_pv * norm_cdf(phi * d) - strike_pv * norm_cdf(phi * (d - sd)));
    let mirrored = |d: f64| {
        phi * (spot_pv * reflected(2.0 * mu + 2.0, eta * d)
            - strike_pv * reflected(2.0 * mu, eta * (d - sd)))
    };
    let (a, bb, c, d) = (direct(x1), direct(x2), mirrored(y1), mirrored(y2));
    let e = b.rebate
        * m.discount(t)
        * (norm_cdf(eta * (x2 - sd)) - reflected(2.0 * mu, eta * (y2 - sd)));
    let f = b.rebate
        * (reflected(mu + lambda, eta * z) + reflected(mu - lambda, eta * (z - 2.0 * lambda * sd)));

    let above = x > h;
    use BarrierType::*;
    use OptionKind::*;
    let value = match (b.barrier, b.option.kind, above) {
        (DownIn, Call, true) | (UpIn, Put, false) => c + e,
        (DownIn, Call, false) | (UpIn, Put, true) => a - bb + d + e,
        (UpIn, Call, true) | (DownIn, Put, false) => a + e,
        (UpIn, Call, false) | (DownIn, Put, true) => bb - c + d + e,
        (DownOut, Call, true) | (UpOut, Put, false) => a - c + f,
        (DownOut, Call, false) | (UpOut, Put, true) => bb - d + f,
        (UpOut, Call, true) | (DownOut, Put, false) => f,
        (UpOut, Call, false) | (DownOut, Put, true) => a - bb + c - d + f,
    };
    Ok(value.max(0.0))
}
