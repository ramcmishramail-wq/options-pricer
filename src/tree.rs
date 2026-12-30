//! Binomial trees for European and American options.

use crate::types::{at_least, invalid, positive, Market, Result, Style, Vanilla};

/// How the up and down moves are chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKind {
    /// Cox, Ross and Rubinstein (1979). Error shrinks like 1/n and oscillates.
    CoxRossRubinstein,
    /// Leisen and Reimer (1996). Centres the tree on the strike, so European
    /// prices converge like 1/n². Uses an odd number of steps: an even request
    /// is rounded up.
    LeisenReimer,
}

/// Price with the sensitivities that can be read off a grid or tree directly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridResult {
    pub price: f64,
    pub delta: f64,
    pub gamma: f64,
    /// Per year, as in [`crate::Greeks`].
    pub theta: f64,
}

impl GridResult {
    /// Completes a result using the Black-Scholes equation for theta. Where an
    /// American option should be exercised now, its value no longer depends on
    /// time.
    pub(crate) fn from_equation(
        m: &Market,
        o: &Vanilla,
        style: Style,
        price: f64,
        delta: f64,
        gamma: f64,
    ) -> Self {
        let exercised = style == Style::American && price <= o.payoff(m.spot);
        let theta = if exercised {
            0.0
        } else {
            m.rate * price
                - (m.rate - m.dividend) * m.spot * delta
                - 0.5 * (m.vol * m.spot).powi(2) * gamma
        };
        GridResult {
            price,
            delta,
            gamma,
            theta,
        }
    }
}

/// Peizer-Pratt method 2 inversion of the binomial distribution. Returns the
/// probability and its complement, each to full relative accuracy.
fn peizer_pratt(z: f64, n: f64) -> (f64, f64) {
    let a = z / (n + 1.0 / 3.0 + 0.1 / (n + 1.0));
    let e = (-a * a * (n + 1.0 / 6.0)).exp();
    let root = (1.0 - e).sqrt();
    let large = 0.5 * (1.0 + root);
    let small = 0.5 * e / (1.0 + root);
    if z >= 0.0 {
        (large, small)
    } else {
        (small, large)
    }
}

/// Prices an option on a recombining tree with the given number of steps.
pub fn price(
    m: &Market,
    o: &Vanilla,
    style: Style,
    kind: TreeKind,
    steps: usize,
) -> Result<GridResult> {
    m.validate()?;
    o.validate()?;
    positive("vol", m.vol)?;
    positive("expiry", o.expiry)?;
    at_least("steps", steps, 3, "at least 3")?;
    let n = match kind {
        TreeKind::LeisenReimer => steps | 1,
        TreeKind::CoxRossRubinstein => steps,
    };
    let dt = o.expiry / n as f64;
    let growth = ((m.rate - m.dividend) * dt).exp();
    let (up, down, p_up, p_down) = match kind {
        TreeKind::CoxRossRubinstein => {
            let up = (m.vol * dt.sqrt()).exp();
            let down = 1.0 / up;
            let p = (growth - down) / (up - down);
            (up, down, p, 1.0 - p)
        }
        TreeKind::LeisenReimer => {
            let sd = m.vol * o.expiry.sqrt();
            let d2 = (m.forward(o.expiry) / o.strike).ln() / sd - 0.5 * sd;
            let (p_up, p_down) = peizer_pratt(d2, n as f64);
            let (star_up, star_down) = peizer_pratt(d2 + sd, n as f64);
            let up = growth * star_up / p_up;
            let down = growth * star_down / p_down;
            (up, down, p_up, p_down)
        }
    };
    // Also catches a NaN from a degenerate Leisen-Reimer tree.
    if !(p_up > 0.0 && p_down > 0.0 && 0.0 < down && down < up && up.is_finite()) {
        return Err(invalid(
            "steps",
            steps as f64,
            "large enough for the tree's probabilities to lie between 0 and 1",
        ));
    }

    let discount = (-m.rate * dt).exp();
    let (pu, pd) = (discount * p_up, discount * p_down);
    let (log_up, log_down) = (up.ln(), down.ln());
    let ratio = up / down;
    let bottom = |level: usize| m.spot * (level as f64 * log_down).exp();

    // values[j] is the option after j up moves at the current level.
    let mut values: Vec<f64> = (0..=n)
        .map(|j| {
            let s = m.spot * (j as f64 * log_up + (n - j) as f64 * log_down).exp();
            o.payoff(s)
        })
        .collect();
    let mut early = [[0.0; 3]; 3];
    for level in (0..n).rev() {
        let mut s = bottom(level);
        for j in 0..=level {
            let hold = pu * values[j + 1] + pd * values[j];
            values[j] = match style {
                Style::European => hold,
                Style::American => hold.max(o.payoff(s)),
            };
            s *= ratio;
        }
        if level <= 2 {
            early[level][..=level].copy_from_slice(&values[..=level]);
        }
    }

    // Differences over the first two levels give delta and gamma.
    let (su, sd) = (m.spot * up, m.spot * down);
    let delta = (early[1][1] - early[1][0]) / (su - sd);
    let (suu, sud, sdd) = (su * up, su * down, sd * down);
    let upper = (early[2][2] - early[2][1]) / (suu - sud);
    let lower = (early[2][1] - early[2][0]) / (sud - sdd);
    let gamma = (upper - lower) / (0.5 * (suu - sdd));
    Ok(GridResult::from_equation(
        m,
        o,
        style,
        early[0][0],
        delta,
        gamma,
    ))
}
