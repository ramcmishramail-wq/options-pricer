//! Levenberg-Marquardt least squares, shared by the calibrations.

use crate::math::solve;
use crate::types::Result;

#[derive(Clone, Copy)]
pub(crate) struct Fit<const N: usize> {
    pub x: [f64; N],
    /// Root-mean-square residual.
    pub rmse: f64,
    pub iterations: usize,
}

/// The best fit that a search from one of these starts finds. `None` only if there
/// are no starts.
pub(crate) fn best_of<const N: usize>(
    starts: &[[f64; N]],
    limit: usize,
    residuals: impl Fn(&[[f64; N]]) -> Result<Vec<Vec<f64>>>,
) -> Result<Option<Fit<N>>> {
    let mut best: Option<Fit<N>> = None;
    for &start in starts {
        let found = least_squares(start, limit, &residuals)?;
        if best.map_or(true, |b| found.rmse < b.rmse) {
            best = Some(found);
        }
    }
    Ok(best)
}

/// Minimises the sum of squared residuals from `x`, with a numerical Jacobian
/// and no more than `limit` steps.
///
/// `residuals` gets several points at once, which can save work when they are close
/// to each other. An error from it at a trial point only shortens the step.
pub(crate) fn least_squares<const N: usize>(
    mut x: [f64; N],
    limit: usize,
    residuals: impl Fn(&[[f64; N]]) -> Result<Vec<Vec<f64>>>,
) -> Result<Fit<N>> {
    const BUMP: f64 = 1e-5;
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let mut r = residuals(&[x])?.remove(0);
    let mut cost = dot(&r, &r);
    let mut damping = 1e-3;
    let mut iterations = 0;
    'outer: while iterations < limit {
        iterations += 1;
        let bumped: [[f64; N]; N] = std::array::from_fn(|i| {
            let mut x = x;
            x[i] += BUMP;
            x
        });
        let mut columns = residuals(&bumped)?;
        for column in &mut columns {
            for (up, r) in column.iter_mut().zip(&r) {
                *up = (*up - r) / BUMP;
            }
        }
        loop {
            let mut a = [[0.0; N]; N];
            let mut b = [0.0; N];
            for i in 0..N {
                b[i] = -dot(&columns[i], &r);
                for j in 0..N {
                    a[i][j] = dot(&columns[i], &columns[j]);
                }
                a[i][i] += damping * a[i][i].max(1e-12);
            }
            // Cap each move so one bad step cannot throw the search away.
            let step = solve(a, b).map(|s| s.map(|v| v.clamp(-1.0, 1.0)));
            let trial = step.and_then(|step| {
                let candidate = std::array::from_fn(|i| x[i] + step[i]);
                let r = residuals(&[candidate]).ok()?.remove(0);
                Some((candidate, step, r))
            });
            if let Some((candidate, step, new_r)) = trial {
                let new_cost = dot(&new_r, &new_r);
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
    Ok(Fit {
        x,
        rmse: (cost / r.len() as f64).sqrt(),
        iterations,
    })
}
