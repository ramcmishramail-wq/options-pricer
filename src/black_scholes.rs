//! Closed-form prices and Greeks in the Black-Scholes-Merton model.

use crate::math::{norm_cdf, norm_pdf};
use crate::types::{invalid, positive, Market, Result, Vanilla};

/// Sensitivities of an option price.
///
/// Units are the raw derivatives: `vega` and `rho` are per 1.00 change in
/// volatility or rate (divide by 100 for "per percentage point"), and `theta`
/// and `charm` are per year (divide by 365 for "per calendar day").
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Greeks {
    /// dV/dS
    pub delta: f64,
    /// d²V/dS²
    pub gamma: f64,
    /// dV/dσ
    pub vega: f64,
    /// Change in value as time passes, -dV/dT
    pub theta: f64,
    /// dV/dr
    pub rho: f64,
    /// d²V/dS dσ
    pub vanna: f64,
    /// d²V/dσ²
    pub volga: f64,
    /// Change in delta as time passes, -d²V/dS dT
    pub charm: f64,
}

impl Greeks {
    /// `self + quantity * other`, for adding up a position.
    pub fn plus(self, quantity: f64, other: Greeks) -> Greeks {
        Greeks {
            delta: self.delta + quantity * other.delta,
            gamma: self.gamma + quantity * other.gamma,
            vega: self.vega + quantity * other.vega,
            theta: self.theta + quantity * other.theta,
            rho: self.rho + quantity * other.rho,
            vanna: self.vanna + quantity * other.vanna,
            volga: self.volga + quantity * other.volga,
            charm: self.charm + quantity * other.charm,
        }
    }
}

struct Terms {
    d1: f64,
    d2: f64,
    /// Volatility over the option's life, σ√T.
    sd: f64,
    dividend_discount: f64,
    discount: f64,
}

fn terms(m: &Market, o: &Vanilla) -> Terms {
    let sd = m.vol * o.expiry.sqrt();
    let d1 = ((m.spot / o.strike).ln() + (m.rate - m.dividend) * o.expiry) / sd + 0.5 * sd;
    Terms {
        d1,
        d2: d1 - sd,
        sd,
        dividend_discount: (-m.dividend * o.expiry).exp(),
        discount: m.discount(o.expiry),
    }
}

/// Price of a European option.
///
/// With zero volatility or zero time left this is the discounted payoff on the
/// forward.
///
/// ```
/// use options_pricer::{black_scholes, Market, Vanilla};
/// let market = Market::new(42.0, 0.10, 0.0, 0.20);
/// let call = black_scholes::price(&market, &Vanilla::call(40.0, 0.5)).unwrap();
/// assert!((call - 4.7594).abs() < 1e-4);
/// ```
pub fn price(m: &Market, o: &Vanilla) -> Result<f64> {
    m.validate()?;
    o.validate()?;
    Ok(price_unchecked(m, o))
}

pub(crate) fn price_unchecked(m: &Market, o: &Vanilla) -> f64 {
    let s = o.kind.sign();
    let t = terms(m, o);
    // Both have the sign, so that a worthless put costs 0 and not -0.
    let spot = s * m.spot * t.dividend_discount;
    let strike = s * o.strike * t.discount;
    if t.sd <= 0.0 {
        return (spot - strike).max(0.0);
    }
    spot * norm_cdf(s * t.d1) - strike * norm_cdf(s * t.d2)
}

/// All Greeks of a European option. Volatility and expiry must be above zero.
pub fn greeks(m: &Market, o: &Vanilla) -> Result<Greeks> {
    m.validate()?;
    o.validate()?;
    positive("vol", m.vol)?;
    positive("expiry", o.expiry)?;
    let s = o.kind.sign();
    let t = terms(m, o);
    let (big_t, sqrt_t) = (o.expiry, o.expiry.sqrt());
    let pdf = norm_pdf(t.d1);
    let (n1, n2) = (norm_cdf(s * t.d1), norm_cdf(s * t.d2));
    let spot_pv = m.spot * t.dividend_discount;
    let strike_pv = o.strike * t.discount;
    let vega = spot_pv * pdf * sqrt_t;
    Ok(Greeks {
        delta: s * t.dividend_discount * n1,
        gamma: t.dividend_discount * pdf / (m.spot * t.sd),
        vega,
        theta: -spot_pv * pdf * m.vol / (2.0 * sqrt_t) + s * m.dividend * spot_pv * n1
            - s * m.rate * strike_pv * n2,
        rho: s * big_t * strike_pv * n2,
        vanna: -t.dividend_discount * pdf * t.d2 / m.vol,
        volga: vega * t.d1 * t.d2 / m.vol,
        charm: s * m.dividend * t.dividend_discount * n1
            - t.dividend_discount * pdf * (2.0 * (m.rate - m.dividend) * big_t - t.d2 * t.sd)
                / (2.0 * big_t * t.sd),
    })
}

/// What a digital option pays when it finishes in the money.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DigitalPayout {
    /// A fixed amount of cash.
    Cash(f64),
    /// One unit of the underlying.
    Asset,
}

/// Price of a European digital (binary) option.
pub fn digital(m: &Market, o: &Vanilla, payout: DigitalPayout) -> Result<f64> {
    m.validate()?;
    o.validate()?;
    let s = o.kind.sign();
    let t = terms(m, o);
    let (p1, p2) = if t.sd <= 0.0 {
        let pays = s * (m.forward(o.expiry) - o.strike) > 0.0;
        let p = if pays { 1.0 } else { 0.0 };
        (p, p)
    } else {
        (norm_cdf(s * t.d1), norm_cdf(s * t.d2))
    };
    match payout {
        DigitalPayout::Cash(amount) if !amount.is_finite() => {
            Err(invalid("cash payout", amount, "a finite number"))
        }
        DigitalPayout::Cash(amount) => Ok(amount * t.discount * p2),
        DigitalPayout::Asset => Ok(m.spot * t.dividend_discount * p1),
    }
}
