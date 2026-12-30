//! Crank-Nicolson finite differences for European and American options.
//!
//! The Black-Scholes equation is solved in log-spot on a uniform grid centred
//! on the current spot. The first two steps are replaced by four implicit half
//! steps (Rannacher start-up) so the kink in the payoff does not leave
//! oscillations in gamma. Time levels are spaced quadratically, with more of
//! them near expiry, where an American exercise boundary moves fastest. Early
//! exercise is imposed inside the tridiagonal solve (Brennan and Schwartz).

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

    let n = grid.space + grid.space % 2;
    let mid = n / 2;
    let sd = m.vol * o.expiry.sqrt();
    let var = m.vol * m.vol;
    let nu = m.rate - m.dividend - 0.5 * var;
    let half_width =
        (5.0 * sd + (nu * o.expiry).abs()).max((o.strike / m.spot).ln().abs() + 3.0 * sd);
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
    let direction = match o.kind {
        OptionKind::Put => 1.0,
        OptionKind::Call => -1.0,
    };
    let spot_at = |i: usize| m.spot * (direction * (i as f64 - mid as f64) * h).exp();
    let spots: Vec<f64> = (0..=n).map(spot_at).collect();
    let payoff: Vec<f64> = spots.iter().map(|&s| o.payoff(s)).collect();

    // Generator coefficients: L v = lower v[i-1] + diag v[i] + upper v[i+1].
    let diffusion = 0.5 * var / (h * h);
    let advection = direction * nu / (2.0 * h);
    let lower = diffusion - advection;
    let upper = diffusion + advection;
    let diag = -2.0 * diffusion - m.rate;

    let boundary_value = |s: f64, tau: f64| {
        let forward_value =
            o.kind.sign() * (s * (-m.dividend * tau).exp() - o.strike * m.discount(tau));
        let floor = if american { o.payoff(s) } else { 0.0 };
        forward_value.max(floor)
    };

    let mut v = payoff.clone();
    smooth_strike(&mut v, &spots, o, h);
    let mut rhs = vec![0.0; n + 1];
    let mut pivot = vec![0.0; n + 1];
    let mut boundary = Vec::new();

    let time_at = |j: usize| o.expiry * (j as f64 / grid.time as f64).powi(2);
    let mut schedule = Vec::with_capacity(grid.time + 2);
    for j in 0..grid.time {
        let (start, end) = (time_at(j), time_at(j + 1));
        if j < 2 {
            let middle = 0.5 * (start + end);
            schedule.push((start, middle, 1.0));
            schedule.push((middle, end, 1.0));
        } else {
            schedule.push((start, end, 0.5));
        }
    }

    for (start, end, implicit) in schedule {
        let dt = end - start;
        let explicit = (1.0 - implicit) * dt;
        for i in 1..n {
            rhs[i] = v[i] + explicit * (lower * v[i - 1] + diag * v[i] + upper * v[i + 1]);
        }
        let first = boundary_value(spots[0], end);
        let last = boundary_value(spots[n], end);
        let w = implicit * dt;
        let (a, b, c) = (-w * lower, 1.0 - w * diag, -w * upper);
        // Eliminate the upper diagonal from the far end, then substitute from
        // the exercise end, applying the constraint as we go.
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

    let vx = direction * (v[mid + 1] - v[mid - 1]) / (2.0 * h);
    let vxx = (v[mid + 1] - 2.0 * v[mid] + v[mid - 1]) / (h * h);
    let delta = vx / m.spot;
    let gamma = (vxx - vx) / (m.spot * m.spot);
    Ok(Solution {
        result: GridResult::from_equation(m, o, style, v[mid], delta, gamma),
        exercise_boundary: boundary,
    })
}

/// Replaces the payoff in the cell holding the strike by its average over that
/// cell. Without this the error jumps about as the strike moves between nodes.
fn smooth_strike(v: &mut [f64], spots: &[f64], o: &Vanilla, h: f64) {
    for (value, &s) in v.iter_mut().zip(spots) {
        let (lo, hi) = (s * (-0.5 * h).exp(), s * (0.5 * h).exp());
        if lo < o.strike && o.strike < hi {
            // Average of the payoff over log-spot, integrated exactly.
            let k = o.strike;
            let integral = match o.kind {
                OptionKind::Call => (hi - k) - k * (hi / k).ln(),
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
