//! What a delta hedge really earns when it is not adjusted continuously.
//!
//! Black-Scholes assumes the hedge is rebalanced at every instant, for free,
//! that the volatility is known, and that the price never jumps. This module sells
//! one option, hedges it at a fixed number of dates with trading costs, and lets the
//! market move with a volatility, a drift and jumps of its own.

use crate::black_scholes::{greeks, price_unchecked};
use crate::math::norm_cdf;
use crate::merton::Jumps;
use crate::monte_carlo::{run_batches, McConfig};
use crate::types::{at_least, finite, non_negative, positive, Market, Result, Vanilla};

/// The experiment to run. The `vol` of the market passed alongside is the
/// volatility used to sell the option and to compute its delta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HedgePlan {
    /// Number of times the hedge is set, counting the first trade. Spread
    /// evenly over the option's life.
    pub rebalances: usize,
    /// Volatility the market really has, apart from jumps.
    pub realised_vol: f64,
    /// Annual growth rate the spot really has, before dividends. It includes what
    /// the jumps add on average.
    pub drift: f64,
    /// Sudden moves the spot really makes. A hedge cannot follow those.
    pub jumps: Jumps,
    /// Cost of trading, as a fraction of the value traded (0.001 is 0.1%).
    pub cost: f64,
}

/// Distribution of the final profit for the seller of one option.
#[derive(Debug, Clone, PartialEq)]
pub struct HedgeResult {
    /// What the option was sold for.
    pub premium: f64,
    pub mean: f64,
    pub std_dev: f64,
    /// Average trading cost paid, valued at expiry.
    pub mean_cost: f64,
    /// Final profit of every path, in ascending order.
    pub profits: Vec<f64>,
}

impl HedgeResult {
    /// Profit below which a fraction `p` of the paths end.
    pub fn quantile(&self, p: f64) -> f64 {
        let last = self.profits.len() - 1;
        let position = p.clamp(0.0, 1.0) * last as f64;
        let i = position as usize;
        let next = self.profits[(i + 1).min(last)];
        self.profits[i] + (position - i as f64) * (next - self.profits[i])
    }

    /// Average loss, as a positive number, over the worst fraction `p` of
    /// paths (expected shortfall).
    pub fn expected_shortfall(&self, p: f64) -> f64 {
        let count = ((p.clamp(0.0, 1.0) * self.profits.len() as f64) as usize).max(1);
        -self.profits[..count].iter().sum::<f64>() / count as f64
    }
}

/// Sells one option at its Black-Scholes price and delta-hedges it to expiry.
///
/// The stock is financed at the market's interest rate and earns its dividend
/// yield. `config.steps` is ignored in favour of `plan.rebalances`.
pub fn simulate(
    m: &Market,
    o: &Vanilla,
    plan: &HedgePlan,
    config: &McConfig,
) -> Result<HedgeResult> {
    // Also checks the market and the option.
    let first_delta = greeks(m, o)?.delta;
    config.validate()?;
    at_least("rebalances", plan.rebalances, 1, "at least 1")?;
    positive("realised volatility", plan.realised_vol)?;
    finite("drift", plan.drift)?;
    plan.jumps.validate()?;
    non_negative("cost", plan.cost)?;

    let n = plan.rebalances;
    let dt = o.expiry / n as f64;
    let premium = price_unchecked(m, o);
    let jumps = plan.jumps;
    let expected = jumps.per_year * dt;
    let step_drift = (plan.drift - m.dividend - 0.5 * plan.realised_vol * plan.realised_vol) * dt
        - expected * jumps.mean;
    let step_sd = plan.realised_vol * dt.sqrt();
    let interest = (m.rate * dt).exp();
    let dividend = (m.dividend * dt).exp_m1();

    // The option's delta on each date is `scale * N(slope * ln(S/K) + shift)`,
    // where only the spot S differs between paths.
    let sign = o.kind.sign();
    let deltas: Vec<[f64; 3]> = (1..n)
        .map(|i| {
            let left = o.expiry - i as f64 * dt;
            let sd = m.vol * left.sqrt();
            let shift = (m.rate - m.dividend) * left / sd + 0.5 * sd;
            let scale = (-m.dividend * left).exp();
            [sign * scale, sign / sd, sign * shift]
        })
        .collect();

    let batches = run_batches(config.paths, config.seed, config.threads, |rng, count| {
        let mut results = Vec::with_capacity(count);
        for _ in 0..count {
            let mut moneyness = (m.spot / o.strike).ln();
            let mut spot = m.spot;
            let mut held = first_delta;
            let mut costs = plan.cost * held.abs() * spot;
            let mut cash = premium - held * spot - costs;
            for i in 0..n {
                moneyness += step_drift + step_sd * rng.normal();
                let count = rng.poisson(expected);
                if count > 0 {
                    moneyness += jumps.sum(count, rng.normal());
                }
                spot = o.strike * moneyness.exp();
                cash = cash * interest + held * spot * dividend;
                costs *= interest;
                if let Some([scale, slope, shift]) = deltas.get(i) {
                    let target = scale * norm_cdf(slope * moneyness + shift);
                    let fee = plan.cost * (target - held).abs() * spot;
                    cash -= (target - held) * spot + fee;
                    costs += fee;
                    held = target;
                }
            }
            let fee = plan.cost * held.abs() * spot;
            results.push((cash + held * spot - fee - o.payoff(spot), costs + fee));
        }
        results
    });

    let all: Vec<(f64, f64)> = batches.into_iter().flatten().collect();
    let count = all.len() as f64;
    let mean_cost = all.iter().map(|r| r.1).sum::<f64>() / count;
    let mut profits: Vec<f64> = all.into_iter().map(|r| r.0).collect();
    profits.sort_by(f64::total_cmp);
    let mean = profits.iter().sum::<f64>() / count;
    let var = profits.iter().map(|p| (p - mean).powi(2)).sum::<f64>() / (count - 1.0);
    Ok(HedgeResult {
        premium,
        mean,
        std_dev: var.sqrt(),
        mean_cost,
        profits,
    })
}
