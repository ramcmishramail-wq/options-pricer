//! Crank-Nicolson finite differences for European and American options.
//!
//! The Black-Scholes equation is solved in log-spot on a uniform grid centred
//! on the current spot. The first two steps are replaced by four implicit half
//! steps (Rannacher start-up) so the kink in the payoff does not leave
//! oscillations in gamma. Time levels are spaced quadratically, with more of
//! them near expiry, where an American exercise boundary moves fastest. Early
//! exercise is imposed inside the tridiagonal solve (Brennan and Schwartz).
//!
//! A call has no upper limit, and its values far up the grid would swamp the
//! ones that matter. The solver therefore works with a call's value divided by
//! the spot, which stays below one, and with a put's value as it is.
//!
//! Dividends can be a continuous yield, dated cash amounts, or both. The spot
//! falls by the cash amount on its date, so the solver stops there, reads the
//! option value at the lower spot, and carries on.

use crate::tree::GridResult;
use crate::types::{
    at_least, invalid, non_negative, positive, Market, OptionKind, Result, Style, Vanilla,
};

/// Number of intervals in each direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    /// Spot intervals. Rounded up to an even number.
    pub space: usize,
    pub time: usize,
}

impl Default for Grid {
    fn default() -> Self {
        Grid {
            space: 800,
            time: 400,
        }
    }
}

/// A point on the early-exercise boundary: with `time_left` years to go,
/// exercise once the spot passes `spot` (falls below it for a put, rises above
/// it for a call).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundaryPoint {
    pub time_left: f64,
    pub spot: f64,
}

/// A cash dividend per share, `time` years from now.
///
/// The spot drops by `amount` on that date, or to zero if it is worth less.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CashDividend {
    pub time: f64,
    pub amount: f64,
}

/// Full output of the finite-difference solver.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    pub result: GridResult,
    /// Empty for European options, and wherever no node is exercised.
    pub exercise_boundary: Vec<BoundaryPoint>,
}

/// Prices an option and returns its Greeks.
pub fn price(m: &Market, o: &Vanilla, style: Style, grid: Grid) -> Result<GridResult> {
    solve(m, o, style, grid).map(|s| s.result)
}

/// Prices an option and also returns the early-exercise boundary.
pub fn solve(m: &Market, o: &Vanilla, style: Style, grid: Grid) -> Result<Solution> {
    solve_with_dividends(m, o, style, grid, &[])
}

/// Like [`solve`], for an underlying that also pays dated cash dividends.
/// Those falling on or after expiry are ignored.
///
/// ```
/// use options_pricer::finite_difference::{solve_with_dividends, CashDividend, Grid};
/// use options_pricer::{Market, Style, Vanilla};
/// let market = Market::new(100.0, 0.05, 0.0, 0.25);
/// let call = Vanilla::call(95.0, 1.0);
/// let dividends = [CashDividend { time: 0.9, amount: 5.0 }];
/// let price = |style| {
///     solve_with_dividends(&market, &call, style, Grid::default(), &dividends)
///         .unwrap()
///         .result
///         .price
/// };
/// // It can pay to exercise a call just before a dividend.
/// assert!(price(Style::American) > price(Style::European) + 0.5);
/// ```
pub fn solve_with_dividends(
    m: &Market,
    o: &Vanilla,
    style: Style,
    grid: Grid,
    dividends: &[CashDividend],
) -> Result<Solution> {
    m.validate()?;
    o.validate()?;
    positive("vol", m.vol)?;
    positive("expiry", o.expiry)?;
    at_least("space steps", grid.space, 10, "at least 10")?;
    at_least("time steps", grid.time, 4, "at least 4")?;
    let american = style == Style::American;
    if american {
        // Outside these ranges there can be two exercise boundaries, which the
        // one-sweep solver below cannot represent.
        match o.kind {
            OptionKind::Put => non_negative("rate (American put)", m.rate)?,
            OptionKind::Call => non_negative("dividend (American call)", m.dividend)?,
        }
    }

    let mut dividends = dividends.to_vec();
    for d in &dividends {
        positive("dividend time", d.time)?;
        non_negative("dividend amount", d.amount)?;
    }
    dividends.retain(|d| d.time < o.expiry && d.amount > 0.0);
    // Time runs backwards from expiry, so the last dividend comes first.
    dividends.sort_by(|a, b| b.time.total_cmp(&a.time));
    let total_cash: f64 = dividends.iter().map(|d| d.amount).sum();

    let n = grid.space + grid.space % 2;
    let mid = n / 2;
    let sd = m.vol * o.expiry.sqrt();
    let var = m.vol * m.vol;
    // Dividing a call by the spot changes the equation to one of the same form,
    // with this drift of log-spot and this discount rate.
    let is_call = o.kind == OptionKind::Call;
    let (nu, discount_rate) = if is_call {
        (m.rate - m.dividend + 0.5 * var, m.dividend)
    } else {
        (m.rate - m.dividend - 0.5 * var, m.rate)
    };
    let unit = |s: f64| if is_call { s } else { 1.0 };
    let half_width = (5.0 * sd + (nu * o.expiry).abs())
        .max((o.strike / m.spot).ln().abs() + 3.0 * sd)
        + (1.0 + total_cash / m.spot).ln();
    let h = half_width / mid as f64;
    if nu.abs() * h > var {
        return Err(invalid(
            "space steps",
            grid.space as f64,
            "larger for a volatility this low",
        ));
    }

    // For a call the arrays run from high spot to low, so that the exercise
    // region is always at the start and one solver handles both kinds.
    let direction = -o.kind.sign();
    let spot_at = |i: usize| m.spot * (direction * (i as f64 - mid as f64) * h).exp();
    let spots: Vec<f64> = (0..=n).map(spot_at).collect();
    let payoff: Vec<f64> = spots.iter().map(|&s| o.payoff(s) / unit(s)).collect();

    // Generator coefficients: L v = lower v[i-1] + diag v[i] + upper v[i+1].
    let diffusion = 0.5 * var / (h * h);
    let advection = direction * nu / (2.0 * h);
    let lower = diffusion - advection;
    let upper = diffusion + advection;
    let diag = -2.0 * diffusion - discount_rate;

    // Value far from the strike: what the forward contract is worth, or what
    // exercising gives if that is more. `cash` lists the dividends between now
    // and expiry.
    let boundary_value = |s: f64, tau: f64, cash: &[CashDividend]| {
        let lost: f64 = cash
            .iter()
            .map(|d| {
                let left = o.expiry - d.time;
                d.amount * m.discount(tau - left) * (-m.dividend * left).exp()
            })
            .sum();
        let share = (s * (-m.dividend * tau).exp() - lost).max(0.0);
        let floor = if american { o.payoff(s) } else { 0.0 };
        (o.kind.sign() * (share - o.strike * m.discount(tau))).max(floor)
    };

    let mut v = payoff.clone();
    smooth_strike(&mut v, &spots, o, h);
    let mut rhs = vec![0.0; n + 1];
    let mut pivot = vec![0.0; n + 1];
    let mut boundary = Vec::new();

    let mut segment_start = 0.0;
    for next in 0..=dividends.len() {
        // March from the previous dividend (or expiry) to the next one (or now).
        let segment_end = dividends.get(next).map_or(o.expiry, |d| o.expiry - d.time);
        let length = segment_end - segment_start;
        let steps = ((grid.time as f64 * length / o.expiry).ceil() as usize)
            .max(if dividends.is_empty() { 4 } else { 40 });
        let paid = &dividends[..next];
        for (start, end, implicit) in schedule(segment_start, length, steps) {
            let dt = end - start;
            let explicit = (1.0 - implicit) * dt;
            for i in 1..n {
                rhs[i] = v[i] + explicit * (lower * v[i - 1] + diag * v[i] + upper * v[i + 1]);
            }
            let first = boundary_value(spots[0], end, paid) / unit(spots[0]);
            let last = boundary_value(spots[n], end, paid) / unit(spots[n]);
            let w = implicit * dt;
            let (a, b, c) = (-w * lower, 1.0 - w * diag, -w * upper);
            // Eliminate the upper diagonal from the far end, then substitute
            // from the exercise end, applying the constraint as we go.
            rhs[n - 1] -= c * last;
            pivot[n - 1] = b;
            for i in (1..n - 1).rev() {
                let factor = c / pivot[i + 1];
                pivot[i] = b - factor * a;
                rhs[i] -= factor * rhs[i + 1];
            }
            v[0] = first;
            v[n] = last;
            for i in 1..n {
                let hold = (rhs[i] - a * v[i - 1]) / pivot[i];
                v[i] = if american { hold.max(payoff[i]) } else { hold };
            }
            if american {
                if let Some(spot) = locate_boundary(&v, &payoff, &spots) {
                    boundary.push(BoundaryPoint {
                        time_left: end,
                        spot,
                    });
                }
            }
        }
        if let Some(d) = dividends.get(next) {
            let after = v.clone();
            for (i, value) in v.iter_mut().enumerate() {
                let s = (spots[i] - d.amount).max(0.0);
                let position = mid as f64 + direction * (s / m.spot).ln() / h;
                let ex_dividend = if position >= 0.0 && position <= n as f64 {
                    interpolate(&after, position) * unit(s)
                } else {
                    boundary_value(s, segment_end, paid)
                };
                *value = ex_dividend / unit(spots[i]);
                if american {
                    *value = value.max(payoff[i]);
                }
            }
        }
        segment_start = segment_end;
    }

    let slope = direction * (v[mid + 1] - v[mid - 1]) / (2.0 * h);
    let curvature = (v[mid + 1] - 2.0 * v[mid] + v[mid - 1]) / (h * h);
    // Back from derivatives in log-spot to derivatives in spot.
    let (price, delta, gamma) = if is_call {
        (
            m.spot * v[mid],
            v[mid] + slope,
            (slope + curvature) / m.spot,
        )
    } else {
        (
            v[mid],
            slope / m.spot,
            (curvature - slope) / (m.spot * m.spot),
        )
    };
    Ok(Solution {
        result: GridResult::from_equation(m, o, style, price, delta, gamma),
        exercise_boundary: boundary,
    })
}

/// Steps covering `length` years from `from`, as (start, end, implicitness).
/// They grow linearly in size, and the first two are split into implicit halves.
fn schedule(from: f64, length: f64, steps: usize) -> Vec<(f64, f64, f64)> {
    let time_at = |j: usize| from + length * (j as f64 / steps as f64).powi(2);
    let mut schedule = Vec::with_capacity(steps + 2);
    for j in 0..steps {
        let (start, end) = (time_at(j), time_at(j + 1));
        if j < 2 {
            let middle = 0.5 * (start + end);
            schedule.push((start, middle, 1.0));
            schedule.push((middle, end, 1.0));
        } else {
            schedule.push((start, end, 0.5));
        }
    }
    schedule
}

/// Cubic interpolation at a fractional index.
fn interpolate(v: &[f64], position: f64) -> f64 {
    let base = (position as usize).clamp(1, v.len() - 3);
    let t = position - base as f64;
    let (a, b, c, d) = (v[base - 1], v[base], v[base + 1], v[base + 2]);
    -a * t * (t - 1.0) * (t - 2.0) / 6.0 + b * (t + 1.0) * (t - 1.0) * (t - 2.0) / 2.0
        - c * (t + 1.0) * t * (t - 2.0) / 2.0
        + d * (t + 1.0) * t * (t - 1.0) / 6.0
}

/// Replaces the payoff in the cell holding the strike by its average over that
/// cell. Without this the error jumps about as the strike moves between nodes.
fn smooth_strike(v: &mut [f64], spots: &[f64], o: &Vanilla, h: f64) {
    for (value, &s) in v.iter_mut().zip(spots) {
        let (lo, hi) = (s * (-0.5 * h).exp(), s * (0.5 * h).exp());
        if lo < o.strike && o.strike < hi {
            // Average over log-spot, integrated exactly. A call's payoff is
            // divided by the spot, like everything else on its grid.
            let k = o.strike;
            let integral = match o.kind {
                OptionKind::Call => (hi / k).ln() - (1.0 - k / hi),
                OptionKind::Put => k * (k / lo).ln() - (k - lo),
            };
            *value = integral / h;
        }
    }
}

/// Finds the exercise boundary between grid nodes.
///
/// Just past the boundary the time value grows with the square of the
/// distance, so its square root is extrapolated linearly back to zero.
fn locate_boundary(v: &[f64], payoff: &[f64], spots: &[f64]) -> Option<f64> {
    let hold = (1..v.len() - 2).find(|&i| v[i] > payoff[i])?;
    if hold == 1 {
        return None;
    }
    let g1 = (v[hold] - payoff[hold]).sqrt();
    let g2 = (v[hold + 1] - payoff[hold + 1]).max(0.0).sqrt();
    let (s0, s1, s2) = (spots[hold - 1], spots[hold], spots[hold + 1]);
    if g2 <= g1 {
        return Some(s0);
    }
    let root = s1 - g1 * (s2 - s1) / (g2 - g1);
    Some(root.clamp(s0.min(s1), s0.max(s1)))
}
