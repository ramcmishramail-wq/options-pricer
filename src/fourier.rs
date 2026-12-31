//! European prices from the characteristic function of the share price, for models
//! where the volatility moves and the price can jump.

use crate::bates::BatesParams;
use crate::math::{gauss_legendre, Complex};
use crate::merton::Jumps;
use crate::types::{positive, Market, OptionKind, PricingError, Result, Vanilla};
use std::f64::consts::PI;
use std::sync::OnceLock;

/// Integration rule, built once.
fn rule() -> &'static [(f64, f64)] {
    static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    RULE.get_or_init(|| gauss_legendre(24))
}

/// Steepest tilt of the integration path. Beyond a slope of 1 the integrand
/// would grow instead of falling.
const MAX_TILT: f64 = 0.27;

/// Price of a European option. The `vol` field of `m` is ignored.
pub(crate) fn price(m: &Market, params: &BatesParams, o: &Vanilla) -> Result<f64> {
    m.with_vol(0.0).validate()?;
    params.validate()?;
    o.validate()?;
    positive("expiry", o.expiry)?;
    let call = calls(m, &[*params], o.expiry, &[o.strike])?[0][0];
    let value = match o.kind {
        OptionKind::Call => call,
        OptionKind::Put => {
            let spot_pv = m.spot * (-m.dividend * o.expiry).exp();
            call - spot_pv + o.strike * m.discount(o.expiry)
        }
    };
    Ok(value.max(0.0))
}

/// Prices of calls that expire together, one list for each model. Strikes share most
/// of the work, and so do models that are close to each other, as a search for the
/// best parameters needs them. The inputs must be valid.
pub(crate) fn calls(
    m: &Market,
    models: &[BatesParams],
    expiry: f64,
    strikes: &[f64],
) -> Result<Vec<Vec<f64>>> {
    let spot_pv = m.spot * (-m.dividend * expiry).exp();
    let discount = m.discount(expiry);
    let moneyness: Vec<f64> = strikes
        .iter()
        .map(|strike| (spot_pv / (strike * discount)).ln())
        .collect();
    let value = |spot_pv: f64, strike: f64, integral: f64| {
        spot_pv - (spot_pv * strike * discount).sqrt() / PI * integral
    };
    if let Some(found) = integrals(models, 0.0, expiry, &moneyness, 300) {
        let prices = |found: &Vec<f64>| {
            let each = strikes.iter().zip(found);
            each.map(|(k, i)| value(spot_pv, *k, *i)).collect()
        };
        return Ok(found.iter().map(prices).collect());
    }

    // Jumps that are all alike keep the integrand from dying out. But once their
    // number is given, they only move the price and widen its distribution. So this
    // averages over the number of jumps, one strike at a time.
    let price = |model: &BatesParams, strike: f64, moneyness: f64| {
        let still = [BatesParams {
            jumps: Jumps::NONE,
            ..*model
        }];
        let cases = model.jumps.cases(expiry).map(|case| {
            let moneyness = [moneyness + case.shift];
            let found = integrals(&still, case.variance, expiry, &moneyness, 4_000);
            let found = found.ok_or(PricingError::NoConvergence {
                method: "Fourier integral",
            })?;
            Ok(case.probability * value(spot_pv * case.shift.exp(), strike, found[0][0]))
        });
        cases.sum()
    };
    let prices = |model| {
        let each = strikes.iter().zip(&moneyness);
        each.map(|(strike, k)| price(model, *strike, *k)).collect()
    };
    models.iter().map(prices).collect()
}

/// The integral behind the price for each model and each ln(F / K), in the
/// single-integral form of Lewis (2001), or `None` if it takes more than `limit`
/// panels. `extra` is normal variance on top of the models' own.
///
/// For a single strike and no jumps the path is tilted, as suggested by Andersen
/// and Lake (2019), so that it stays fast and accurate for short expiries, far
/// strikes and extreme parameters. The first model decides about the path.
fn integrals(
    models: &[BatesParams],
    extra: f64,
    t: f64,
    moneyness: &[f64],
    limit: usize,
) -> Option<Vec<Vec<f64>>> {
    let BatesParams { heston, jumps } = models[0];
    let expected = jumps.per_year * t;
    // Far out the integrand behaves like exp((-decay + i phase) u). Tilting the
    // path from u to (1 + i tilt) u trades oscillation for decay.
    let reach = (heston.v0 + heston.kappa * heston.theta * t) / heston.xi;
    let decay = reach * (1.0 - heston.rho * heston.rho).sqrt();
    let tilt = match moneyness {
        // The jumps and what makes up for them balance only on a straight path.
        &[k] if expected == 0.0 => {
            let phase = k - reach * heston.rho;
            if k * phase > 0.0 {
                (phase / decay).clamp(-MAX_TILT, MAX_TILT)
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    let direction = Complex::new(1.0, tilt);

    // The first panel is narrow because of the poles at ±i/2 and the width of
    // the bell in the middle. The next ones double, but never cover more than a
    // few oscillations. The strike turns the integrand at the rate k. The model
    // adds to that in proportion to u, up to the rate it has far out. The jumps
    // turn it too, until the spread of their sizes has blurred them.
    let mean_var = heston.theta
        + (heston.v0 - heston.theta) * -(-heston.kappa * t).exp_m1() / (heston.kappa * t);
    let far = reach * heston.rho.abs() + decay * tilt.abs();
    let drag = expected * jumps.mean.abs();
    let turns = jumps.log_mean().abs() * (expected + 4.0 * expected.sqrt() + 2.0);
    let widest_k = moneyness.iter().fold(0.0_f64, |top, k| top.max(k.abs()));
    let widest = |u: f64| {
        let jumping = match expected > 0.0 {
            true if u * jumps.spread < 7.0 => drag + turns,
            true => drag,
            false => 0.0,
        };
        16.0 / (widest_k + far.min(3.0 * mean_var * t * u) + jumping)
    };
    let mut width = widest(0.0)
        .min(0.5)
        .min(4.0 / (mean_var * t + extra).sqrt());
    let mut start = 0.0;
    let mut totals = vec![vec![0.0; moneyness.len()]; models.len()];
    let mut parts = vec![Complex::ZERO; models.len()];
    let mut quiet = 0;
    for _ in 0..limit {
        let mut size = 0.0;
        for &(x, weight) in rule() {
            let x = start + 0.5 * width * (x + 1.0);
            let u = direction.scale(x);
            let shifted = u - Complex::new(0.0, 0.5);
            let square = u * u + Complex::new(0.25, 0.0);
            let weight = direction.scale(0.5 * width * weight) / square;
            // Only a single strike tilts the path, and then it helps to end it.
            let fade = (-u.im * moneyness[0]).exp();
            for (part, model) in parts.iter_mut().zip(models) {
                let (jump, slack) = model.jumps.exponent(shifted, t);
                let exponent = model.heston.exponent(shifted, t) + jump;
                *part = weight * (exponent - square.scale(0.5 * extra)).exp();
                // Not the integrand itself, which can rest and come back.
                size += part.abs() * slack.exp() * fade;
            }
            for (i, k) in moneyness.iter().enumerate() {
                let strike = Complex::new(-u.im * k, u.re * k).exp();
                for (totals, part) in totals.iter_mut().zip(&parts) {
                    totals[i] += part.re * strike.re - part.im * strike.im;
                }
            }
        }
        start += width;
        width = (2.0 * width).min(widest(start));
        quiet = if size < 1e-14 * models.len() as f64 {
            quiet + 1
        } else {
            0
        };
        if quiet == 2 {
            return Some(totals);
        }
    }
    None
}
