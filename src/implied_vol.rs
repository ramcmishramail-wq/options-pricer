//! Implied volatility: the volatility at which a model matches a quoted price.

use crate::american;
use crate::black_scholes::price_unchecked;
use crate::math::norm_pdf;
use crate::tree::{self, TreeKind};
use crate::types::{invalid, positive, Market, OptionKind, PricingError, Result, Style, Vanilla};

/// Implied volatility of a European option. The `vol` field of `m` is ignored.
///
/// The quote is first turned into the matching out-of-the-money option, which
/// removes the intrinsic value that would otherwise swamp the time value. The
/// search is Newton's method on the logarithm of the price, starting from the
/// point of greatest vega, with bisection whenever a step leaves the bracket.
///
/// ```
/// use options_pricer::{black_scholes, implied_vol, Market, Vanilla};
/// let market = Market::new(100.0, 0.03, 0.01, 0.27);
/// let option = Vanilla::put(80.0, 0.75);
/// let quote = black_scholes::price(&market, &option).unwrap();
/// let vol = implied_vol::european(&market, &option, quote).unwrap();
/// assert!((vol - 0.27).abs() < 1e-10);
/// ```
pub fn european(m: &Market, o: &Vanilla, quote: f64) -> Result<f64> {
    let m = m.with_vol(0.0);
    m.validate()?;
    o.validate()?;
    positive("expiry", o.expiry)?;
    let spot_pv = m.spot * (-m.dividend * o.expiry).exp();
    let strike_pv = o.strike * m.discount(o.expiry);
    let intrinsic = (o.kind.sign() * (spot_pv - strike_pv)).max(0.0);
    let ceiling = match o.kind {
        OptionKind::Call => spot_pv,
        OptionKind::Put => strike_pv,
    };
    // Also rejects a NaN quote.
    if !(quote > intrinsic && quote < ceiling) {
        return Err(PricingError::NoImpliedVol {
            price: quote,
            lower: intrinsic,
            upper: ceiling,
        });
    }
    let time_value = quote - intrinsic;
    let otm = Vanilla {
        kind: if spot_pv < strike_pv {
            OptionKind::Call
        } else {
            OptionKind::Put
        },
        ..*o
    };

    let sqrt_t = o.expiry.sqrt();
    let moneyness = (spot_pv / strike_pv).ln();
    let log_error = |vol: f64| {
        let p = price_unchecked(&m.with_vol(vol), &otm);
        let sd = vol * sqrt_t;
        let vega = spot_pv * norm_pdf(moneyness / sd + 0.5 * sd) * sqrt_t;
        ((p / time_value).ln(), vega / p)
    };

    let mut vol = ((2.0 * moneyness.abs()).sqrt() / sqrt_t).max(0.1);
    let (mut low, mut high) = (0.0, f64::INFINITY);
    for _ in 0..200 {
        let (error, slope) = log_error(vol);
        if error == 0.0 {
            return Ok(vol);
        }
        // A price too small to represent gives ln(0): the volatility is low.
        if error > 0.0 {
            high = vol;
        } else {
            low = vol;
        }
        let newton = vol - error / slope;
        let next = if newton > low && newton < high {
            newton
        } else if high.is_finite() {
            0.5 * (low + high)
        } else {
            2.0 * vol
        };
        if (next - vol).abs() <= 1e-14 * vol || (high.is_finite() && high - low <= 1e-15 * high) {
            return Ok(next);
        }
        vol = next;
    }
    // Rounding can make the last digits cycle; the bracket is tight by then.
    if high.is_finite() && high - low < 1e-8 * high {
        return Ok(vol);
    }
    Err(PricingError::NoConvergence {
        method: "implied volatility",
    })
}

/// The volatility that gives the same price as another model does. `price` gets the
/// contract to price.
pub(crate) fn of_model(
    m: &Market,
    o: &Vanilla,
    price: impl Fn(&Vanilla) -> Result<f64>,
) -> Result<f64> {
    // Work with the out-of-the-money option, where the price is all time value.
    let kind = if o.strike >= m.forward(o.expiry) {
        OptionKind::Call
    } else {
        OptionKind::Put
    };
    let otm = Vanilla { kind, ..*o };
    let value = price(&otm)?;
    // Integrals are accurate to about 1e-13 of the spot. Below this there are too
    // few correct digits left to say anything about the volatility.
    if value < 1e-10 * (m.spot * o.strike).sqrt() {
        return Err(invalid(
            "strike",
            o.strike,
            "closer to the forward, as the option is worth almost nothing",
        ));
    }
    european(m, &otm, value)
}

/// Implied volatility of an American option. The `vol` field of `m` is ignored.
///
/// Prices come from [`crate::american`], or from a tree for the rare contracts
/// with two exercise boundaries, which that method refuses.
pub fn american(m: &Market, o: &Vanilla, quote: f64) -> Result<f64> {
    m.with_vol(0.0).validate()?;
    o.validate()?;
    positive("expiry", o.expiry)?;
    let ceiling = match o.kind {
        OptionKind::Call => m.spot * (-m.dividend * o.expiry).exp().max(1.0),
        OptionKind::Put => o.strike * m.discount(o.expiry).max(1.0),
    };
    let model = |vol: f64| {
        let m = m.with_vol(vol);
        match american::price(&m, o) {
            Err(PricingError::InvalidInput { .. }) => {
                tree::price(&m, o, Style::American, TreeKind::LeisenReimer, 1001).map(|r| r.price)
            }
            price => price,
        }
    };
    // Walk down to a volatility that is too low. A tree cannot be built for a
    // tiny one, and no market quotes 0.01%.
    let mut low = 0.2;
    let mut low_price = model(low)?;
    while low_price >= quote && low > 1e-4 {
        match model(0.5 * low) {
            Ok(p) => {
                low *= 0.5;
                low_price = p;
            }
            Err(_) => break,
        }
    }
    let no_vol = PricingError::NoImpliedVol {
        price: quote,
        lower: low_price.min(ceiling),
        upper: ceiling,
    };
    if !(quote > low_price && quote < ceiling) {
        return Err(no_vol);
    }
    let mut high = 2.0 * low;
    while model(high)? < quote {
        low = high;
        high *= 2.0;
        if high > 100.0 {
            return Err(no_vol);
        }
    }

    // Regula falsi with the Illinois correction.
    let (mut f_low, mut f_high) = (model(low)? - quote, model(high)? - quote);
    let mut last_side = 0;
    for _ in 0..200 {
        let vol = (low * f_high - high * f_low) / (f_high - f_low);
        let f = model(vol)? - quote;
        if f.abs() < 1e-12 * quote.max(1.0) || high - low < 1e-12 {
            return Ok(vol);
        }
        if f < 0.0 {
            low = vol;
            f_low = f;
            if last_side == -1 {
                f_high *= 0.5;
            }
            last_side = -1;
        } else {
            high = vol;
            f_high = f;
            if last_side == 1 {
                f_low *= 0.5;
            }
            last_side = 1;
        }
    }
    Err(PricingError::NoConvergence {
        method: "American implied volatility",
    })
}
