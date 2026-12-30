//! Levenberg-Marquardt least squares, shared by the calibrations.

use crate::math::solve;
use crate::types::Result;

pub(crate) struct Fit<const N: usize> {
    pub x: [f64; N],
    /// Root-mean-square residual.
    pub rmse: f64,
    pub iterations: usize,
}

/// Minimises the sum of squared residuals from `x`, with a numerical Jacobian
/// and no more than `limit` steps. An error from `residuals` at a trial point
/// only shortens the step.
pub(crate) fn least_squares<const N: usize>(
    mut x: [f64; N],
    limit: usize,
    residuals: impl Fn(&[f64; N]) -> Result<Vec<f64>>,
) -> Result<Fit<N>> {
    const BUMP: f64 = 1e-5;
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let mut r = residuals(&x)?;
    let mut cost = dot(&r, &r);
    let mut damping = 1e-3;
    let mut iterations = 0;
    'outer: while iterations < limit {
        iterations += 1;
        let mut columns = Vec::with_capacity(N);
        for j in 0..N {
            let mut bumped = x;
            bumped[j] += BUMP;
            let column: Vec<f64> = residuals(&bumped)?
                .iter()
                .zip(&r)
                .map(|(up, r)| (up - r) / BUMP)
                .collect();
            columns.push(column);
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
                let r = residuals(&candidate).ok()?;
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
