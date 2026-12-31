//! Turning a chain of option quotes into a volatility smile.

use crate::calibration::{VolQuote, VOL_DETAIL};
use crate::implied_vol;
use crate::math::quantile;
use crate::parity;
use crate::surface::{Svi, Target};
use crate::types::{ForwardCurve, OptionKind, PricingError, Vanilla};

/// One quoted option.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quote {
    pub option: Vanilla,
    pub price: f64,
    /// How far the true price may be from `price`, such as half the gap between
    /// the buying and the selling price. 0 if that is not known.
    pub error: f64,
}

/// Implied volatility of every quote, in the same order. A quote outside the
/// no-arbitrage bounds gives an error for that quote only.
///
/// The error of a price, which is never less than half the step that the prices
/// are rounded to, becomes an error of the volatility. That is how later fits
/// know which quotes to trust.
pub fn implied_vols(
    m: impl Into<ForwardCurve>,
    quotes: &[Quote],
) -> Vec<Result<VolQuote, PricingError>> {
    let curve = m.into();
    let rounding = 0.5 * tick(quotes);
    quotes
        .iter()
        .map(|q| {
            let m = &curve.at(q.option.expiry);
            let vol = implied_vol::european(m, &q.option, q.price)?;
            // Tiny prices do not change in proportion to the volatility, so solve
            // for both ends. Below the lowest possible price, any volatility from
            // zero up would do.
            let away = |price: f64| {
                implied_vol::european(m, &q.option, price).map_or(vol, |end| (end - vol).abs())
            };
            let error = q.error.max(rounding);
            Ok(VolQuote {
                strike: q.option.strike,
                expiry: q.option.expiry,
                vol,
                error: if error > 0.0 {
                    away(q.price - error).max(away(q.price + error))
                } else {
                    0.0
                },
            })
        })
        .collect()
}

/// The step that every price is a multiple of, or 0 if it is not a usual one.
pub(crate) fn tick(quotes: &[Quote]) -> f64 {
    let fits = |&step: &f64| {
        quotes.iter().all(|q| {
            let steps = q.price / step;
            (steps - steps.round()).abs() < 1e-6
        })
    };
    [1.0, 0.5, 0.25, 0.1, 0.05, 0.025, 0.01, 0.005, 0.001]
        .into_iter()
        .find(fits)
        .unwrap_or(0.0)
}

/// What a quote is good for when looking for the volatility curve of its expiry.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Counts for the curve.
    Used(VolQuote),
    /// In the money, so other quotes say the same about volatility but more
    /// exactly.
    Spare(VolQuote),
    /// In the money, with a price so close to what the option would pay at once
    /// that its error hides the part that depends on volatility.
    Vague,
    /// Far off the curve through the others, so the price is probably old or
    /// wrong.
    Odd(VolQuote),
    /// No volatility explains the price.
    Impossible(PricingError),
}

impl Verdict {
    /// The volatility behind the price, whatever it is worth.
    pub fn vol(&self) -> Option<VolQuote> {
        match *self {
            Verdict::Used(v) | Verdict::Spare(v) | Verdict::Odd(v) => Some(v),
            Verdict::Vague | Verdict::Impossible(_) => None,
        }
    }

    /// The volatility, if it counts for the curve.
    pub fn used(&self) -> Option<VolQuote> {
        match *self {
            Verdict::Used(v) => Some(v),
            _ => None,
        }
    }
}

/// Picks the quotes that a volatility curve should follow, and singles out
/// prices that are old or wrong. Gives one verdict for each quote, in the same
/// order.
///
/// An option in the money costs mostly what it would pay at once. The little
/// that depends on volatility is lost in the gap between the buying and selling
/// price, so at each strike the option out of the money counts.
///
/// Then every quote is compared with a smooth curve through the others of its
/// expiry. If one curve passes close to all of them, nothing is wrong. If not,
/// the first curve goes through the middle one of every three neighbours, or
/// more in a long list, which a few wrong prices cannot move far. After that the
/// curve is fitted again and again, always without the quotes that are out of
/// line, until these stay the same. Strikes whose call and put contradict each
/// other only join in once the curve can tell which of the two is right.
///
/// This takes more than five strikes, as a curve fits any five.
///
/// ```
/// use options_pricer::chain::{self, Quote};
/// use options_pricer::surface::Surface;
/// use options_pricer::{black_scholes, Market, Vanilla};
/// let market = Market::new(100.0, 0.04, 0.0, 0.0);
/// let mut quotes = Vec::new();
/// for i in 0..9 {
///     let strike = 80.0 + 5.0 * i as f64;
///     let vol = 0.2 + 0.001 * (100.0 - strike);
///     for option in [Vanilla::call(strike, 0.5), Vanilla::put(strike, 0.5)] {
///         let price = black_scholes::price(&market.with_vol(vol), &option)?;
///         quotes.push(Quote { option, price, error: 0.0 });
///     }
/// }
/// // The 90 put costs twice what it should.
/// quotes[5].price *= 2.0;
///
/// let verdicts = chain::screen(&market, &quotes);
/// assert!(matches!(verdicts[5], chain::Verdict::Odd(_)));
/// let used: Vec<_> = verdicts.iter().filter_map(|v| v.used()).collect();
/// let surface = Surface::fit(&market, &used)?;
/// assert!((surface.vol(90.0, 0.5)? - 0.21).abs() < 1e-3);
/// # Ok::<(), options_pricer::PricingError>(())
/// ```
pub fn screen(m: impl Into<ForwardCurve>, quotes: &[Quote]) -> Vec<Verdict> {
    let curve = m.into();
    let rounding = 0.5 * tick(quotes);
    let mut verdicts: Vec<Verdict> = implied_vols(&curve, quotes)
        .into_iter()
        .zip(quotes)
        .map(|(vol, quote)| match vol {
            Ok(vol) => Verdict::Spare(vol),
            Err(PricingError::NoImpliedVol {
                price,
                lower,
                upper,
            }) if (price - price.clamp(lower, upper)).abs() <= quote.error.max(rounding) => {
                Verdict::Vague
            }
            Err(e) => Verdict::Impossible(e),
        })
        .collect();
    let mut dates: Vec<f64> = quotes.iter().map(|q| q.option.expiry).collect();
    dates.sort_by(f64::total_cmp);
    dates.dedup();
    for expiry in dates {
        let forward = curve.at(expiry).forward(expiry);
        let disputed = parity::disputed(curve.spot(), quotes, expiry);
        let mut entries: Vec<Entry> = Vec::new();
        for (place, (quote, verdict)) in quotes.iter().zip(&verdicts).enumerate() {
            let Some(vol) = verdict.vol().filter(|v| v.expiry == expiry) else {
                continue;
            };
            let target = Target {
                k: (vol.strike / forward).ln(),
                vol: vol.vol,
                weight: vol.weight(),
            };
            entries.push(Entry {
                place,
                vol,
                target,
                outside: (quote.option.kind == OptionKind::Call) == (target.k >= 0.0),
                disputed: disputed.contains(&vol.strike),
            });
        }
        entries.sort_by(|a, b| a.target.k.total_cmp(&b.target.k));
        for (entry, verdict) in entries.iter().zip(judge(&entries, expiry)) {
            verdicts[entry.place] = verdict(entry.vol);
        }
    }
    verdicts
}

/// A quote of one expiry that some volatility explains.
struct Entry {
    /// Where it stands in the chain.
    place: usize,
    vol: VolQuote,
    target: Target,
    /// Out of the money.
    outside: bool,
    /// The call and the put with this strike contradict each other.
    disputed: bool,
}

/// The verdict on each quote of one expiry. The lowest strike comes first.
fn judge(entries: &[Entry], expiry: f64) -> Vec<fn(VolQuote) -> Verdict> {
    let count = entries.len();
    let same_strike = |a: &Entry, b: &Entry| a.vol.strike == b.vol.strike;
    let twins: Vec<Option<usize>> = entries
        .iter()
        .map(|a| {
            entries
                .iter()
                .position(|b| same_strike(a, b) && a.outside != b.outside)
        })
        .collect();

    // Options in the money only step in on a side with few others, as in a list
    // of calls.
    let above = |e: &Entry| e.target.k >= 0.0;
    let scarce = [false, true].map(|side| {
        let all = entries.iter().filter(|e| above(e) == side);
        3 * all.clone().filter(|e| e.outside).count() < all.count()
    });
    let preferred: Vec<bool> = entries
        .iter()
        .zip(&twins)
        .map(|(e, twin)| e.outside || twin.is_none() && scarce[usize::from(above(e))])
        .collect();

    let mut used = preferred.clone();
    let mut odd = vec![false; count];
    let targets = |chosen: &dyn Fn(usize) -> bool| -> Vec<Target> {
        let chosen = (0..count).filter(|&i| chosen(i));
        chosen.map(|i| entries[i].target).collect()
    };
    let mut strikes = targets(&|i| preferred[i]);
    strikes.dedup_by_key(|t| t.k);
    if strikes.len() > 5 {
        let mut start = targets(&|i| preferred[i] && !entries[i].disputed);
        if start.len() < 5 {
            start = targets(&|i| preferred[i]);
        }
        let mut curve = Svi::fit(&start, expiry);
        let close = |svi: &Svi| {
            start
                .iter()
                .all(|t| t.miss(svi, expiry).abs() <= VOL_DETAIL)
        };
        if !curve.as_ref().is_ok_and(|found| close(&found.svi)) {
            curve = Svi::fit(&smooth(&start), expiry);
        }
        for round in 0..10 {
            let Ok(found) = curve else { break };
            let off: Vec<f64> = entries
                .iter()
                .map(|e| e.target.miss(&found.svi, expiry).abs())
                .collect();
            // Seven in ten distances are taken as ordinary. No curve follows real
            // quotes to the last detail, least of all at its ends.
            let ordinary = (0..count).filter(|&i| preferred[i]).map(|i| off[i]);
            let limit = (4.0 * quantile(ordinary.collect(), 0.7)).max(2.0 * VOL_DETAIL);
            let far: Vec<bool> = off.iter().map(|&distance| distance > limit).collect();
            if round > 0 && far == odd {
                break;
            }
            odd = far;
            used = (0..count)
                .map(|i| match twins[i] {
                    _ if odd[i] => false,
                    Some(twin) if odd[twin] => true,
                    Some(twin) if entries[i].disputed => off[i] <= off[twin],
                    _ => preferred[i],
                })
                .collect();
            curve = Svi::fit_from(found.end, &targets(&|i| used[i]), expiry);
        }
    }
    let verdict = |i: usize| -> fn(VolQuote) -> Verdict {
        match (odd[i], used[i]) {
            // In the money, a volatility can be far off although the price is
            // not. It takes a contradiction with its twin to blame the price.
            (true, _) if preferred[i] || entries[i].disputed => Verdict::Odd,
            (_, true) => Verdict::Used,
            _ => Verdict::Spare,
        }
    };
    (0..count).map(verdict).collect()
}

/// Replaces each volatility by the middle one of its neighbours. At both ends
/// this is the middle one of the volatility itself, the next one, and where the
/// line through the next two leads (Tukey 1977).
fn smooth(targets: &[Target]) -> Vec<Target> {
    let count = targets.len();
    let reach = (count / 20).clamp(1, 5);
    let mut vols: Vec<f64> = (0..count)
        .map(|i| {
            let reach = reach.min(i).min(count - 1 - i);
            let near = &targets[i - reach..=i + reach];
            quantile(near.iter().map(|t| t.vol).collect(), 0.5)
        })
        .collect();
    let end =
        |own: f64, next: f64, after: f64| quantile(vec![own, next, 3.0 * next - 2.0 * after], 0.5);
    let last = count - 1;
    vols[0] = end(vols[0], vols[1], vols[2]);
    vols[last] = end(vols[last], vols[last - 1], vols[last - 2]);
    let smoothed = targets.iter().zip(vols);
    smoothed.map(|(t, vol)| Target { vol, ..*t }).collect()
}
