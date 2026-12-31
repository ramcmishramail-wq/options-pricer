//! One number for what options of all strikes expect together: the formula behind
//! India VIX and the VIX.
//!
//! An option out of the money is worth something only because the share may move.
//! Buy `1/K²` of the option at every strike `K`, puts below the forward price and
//! calls above it, and what the whole lot pays depends on how much the share moves
//! until the expiry, but not on where it goes (Demeterfi, Derman, Kamal and Zou
//! 1999). So its price is the volatility that the market expects:
//!
//! ```text
//! σ² = 2/T Σ ΔK/K² exp(rT) Q(K) - 1/T (F/K₀ - 1)²
//! ```
//!
//! `Q(K)` is the price of the option out of the money and `ΔK` half the distance
//! between the strikes on either side. `K₀` is the strike next below the forward
//! price `F`, where the call and the put count half each. The last term makes up for
//! the distance between the two.
//!
//! The formula knows nothing of the strikes that nobody quotes. When they end early,
//! the result is too low. [`Surface::expected_vol`] fills them in with the fitted
//! curves.
//!
//! [`Surface::expected_vol`]: crate::surface::Surface::expected_vol

use crate::chain::Quote;
use crate::types::{invalid, non_negative, positive, ForwardCurve, Market, OptionKind, Result};

/// The options of one expiry, added up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    pub expiry: f64,
    /// How many strikes count.
    pub strikes: usize,
    pub lowest: f64,
    pub highest: f64,
    /// The volatility that they expect together until the expiry.
    pub vol: f64,
}

/// Adds up the quotes of each expiry, soonest first. An expiry without a strike on
/// either side of the one next to its forward price is skipped.
///
/// Prices that are old or wrong go straight into the result, so
/// [`chain::screen`](crate::chain::screen) should pick the quotes first. The gap that
/// a missing one leaves does little harm, because its neighbours then count for more.
///
/// ```
/// use options_pricer::{black_scholes, chain::Quote, vol_index, Market, Vanilla};
/// let market = Market::new(100.0, 0.04, 0.01, 0.2);
/// let mut quotes = Vec::new();
/// for strike in 60..=160 {
///     let strike = f64::from(strike);
///     for option in [Vanilla::call(strike, 0.25), Vanilla::put(strike, 0.25)] {
///         let price = black_scholes::price(&market, &option)?;
///         quotes.push(Quote { option, price, error: 0.0 });
///     }
/// }
/// let strips = vol_index::strips(&market, &quotes)?;
/// assert_eq!(strips[0].strikes, 101);
/// assert!((strips[0].vol - 0.2).abs() < 1e-3);
/// # Ok::<(), options_pricer::PricingError>(())
/// ```
pub fn strips(m: impl Into<ForwardCurve>, quotes: &[Quote]) -> Result<Vec<Strip>> {
    let curve = m.into();
    curve.validate()?;
    for q in quotes {
        positive("strike", q.option.strike)?;
        positive("expiry", q.option.expiry)?;
        non_negative("price", q.price)?;
    }
    let mut dates: Vec<f64> = quotes.iter().map(|q| q.option.expiry).collect();
    dates.sort_by(f64::total_cmp);
    dates.dedup();
    let strips: Vec<Strip> = dates
        .into_iter()
        .filter_map(|expiry| Strip::of(&curve.at(expiry), quotes, expiry))
        .collect();
    if strips.is_empty() {
        let name = "number of expiries with options out of the money on both sides";
        return Err(invalid(name, 0.0, "at least 1"));
    }
    Ok(strips)
}

impl Strip {
    fn of(m: &Market, quotes: &[Quote], expiry: f64) -> Option<Strip> {
        // Strikes and prices, the lowest first. The first quote of an option counts.
        let side = |kind: OptionKind| {
            let mine = |q: &&Quote| q.option.kind == kind && q.option.expiry == expiry;
            let mut found: Vec<(f64, f64)> = quotes
                .iter()
                .filter(mine)
                .map(|q| (q.option.strike, q.price))
                .collect();
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            found.dedup_by_key(|option| option.0);
            found
        };
        let (puts, calls) = (side(OptionKind::Put), side(OptionKind::Call));
        let forward = m.forward(expiry);
        let call_at = |strike: f64| calls.iter().find(|call| call.0 == strike);
        let both = puts.iter().rev().filter(|put| put.0 <= forward);
        let (center, half) = both
            .filter_map(|put| Some((put.0, 0.5 * (put.1 + call_at(put.0)?.1))))
            .next()?;

        let mut options: Vec<(f64, f64)> = Vec::new();
        options.extend(puts.iter().filter(|put| put.0 < center));
        options.push((center, half));
        options.extend(calls.iter().filter(|call| call.0 > center));
        let last = options.len() - 1;
        if options[0].0 == center || options[last].0 == center {
            return None;
        }
        // At both ends, the distance to the only neighbour.
        let width = |i: usize| match i {
            0 => options[1].0 - options[0].0,
            _ if i == last => options[last].0 - options[last - 1].0,
            _ => 0.5 * (options[i + 1].0 - options[i - 1].0),
        };
        let parts = options.iter().enumerate();
        let sum: f64 = parts.map(|(i, o)| width(i) / (o.0 * o.0) * o.1).sum();
        let total = 2.0 * sum / m.discount(expiry) - (forward / center - 1.0).powi(2);
        (total > 0.0).then(|| Strip {
            expiry,
            strikes: options.len(),
            lowest: options[0].0,
            highest: options[last].0,
            vol: (total / expiry).sqrt(),
        })
    }
}

/// The volatility expected over a stretch of time from now, such as the 30 days that
/// the indices look ahead.
///
/// Between two expiries, the variance adds up at a steady pace. Before the first one
/// and after the last one, the volatility stays the same.
///
/// ```
/// use options_pricer::vol_index::{over, Strip};
/// let strip = |days: f64, vol| Strip {
///     expiry: days / 365.0,
///     strikes: 41,
///     lowest: 22_000.0,
///     highest: 26_000.0,
///     vol,
/// };
/// let strips = [strip(23.0, 0.13), strip(51.0, 0.15)];
/// let month = over(&strips, 30.0 / 365.0)?;
/// let variance = (0.75 * 23.0 * 0.13 * 0.13 + 0.25 * 51.0 * 0.15 * 0.15) / 30.0;
/// assert!((month - f64::sqrt(variance)).abs() < 1e-12);
/// # Ok::<(), options_pricer::PricingError>(())
/// ```
pub fn over(strips: &[Strip], time: f64) -> Result<f64> {
    positive("time", time)?;
    let after = strips.partition_point(|s| s.expiry < time);
    let near = after.checked_sub(1).and_then(|i| strips.get(i));
    match (near, strips.get(after)) {
        (None, None) => Err(invalid("number of strips", 0.0, "at least 1")),
        (Some(only), None) | (None, Some(only)) => Ok(only.vol),
        (Some(near), Some(far)) => {
            let total = |s: &Strip| s.vol * s.vol * s.expiry;
            let share = (time - near.expiry) / (far.expiry - near.expiry);
            let total = (1.0 - share) * total(near) + share * total(far);
            Ok((total / time).sqrt())
        }
    }
}
