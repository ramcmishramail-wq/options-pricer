//! Parallel Monte Carlo pricing with antithetic paths and control variates.
//!
//! Paths are split into a fixed number of batches, each with its own random
//! stream. The answer therefore depends on the seed and the path count but not
//! on how many threads ran it.

use crate::asian::{self, Asian, Averaging};
use crate::barrier::Barrier;
use crate::black_scholes::price_unchecked;
use crate::math::solve;
use crate::rng::Rng;
use crate::types::{at_least, positive, Market, OptionKind, Result, Vanilla};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

const BATCHES: usize = 64;

/// Simulation settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McConfig {
    /// Total paths, counting both halves of each antithetic pair.
    pub paths: usize,
    /// Time steps per path, for the methods that need the whole path.
    pub steps: usize,
    pub seed: u64,
    /// Worker threads. Zero means one per available core.
    pub threads: usize,
}

impl Default for McConfig {
    fn default() -> Self {
        McConfig {
            paths: 200_000,
            steps: 50,
            seed: 42,
            threads: 0,
        }
    }
}

impl McConfig {
    pub(crate) fn validate(&self) -> Result<()> {
        at_least("paths", self.paths, 1_000, "at least 1000")?;
        at_least("steps", self.steps, 1, "at least 1")
    }
}

/// A simulated price and its sampling error.
///
/// The standard error is itself estimated from the paths. It is too small when
/// the price hangs on something so rare that hardly any path shows it, such as a
/// barrier many standard deviations away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct McResult {
    pub price: f64,
    pub std_error: f64,
    pub paths: usize,
}

impl McResult {
    /// 95% confidence interval.
    pub fn confidence_interval(&self) -> (f64, f64) {
        let half = 1.959_964 * self.std_error;
        (self.price - half, self.price + half)
    }
}

/// Running first and second moments of a sample and its control.
#[derive(Debug, Clone, Copy, Default)]
struct Moments {
    n: f64,
    mean_y: f64,
    mean_x: f64,
    yy: f64,
    xx: f64,
    xy: f64,
}

impl Moments {
    fn push(&mut self, y: f64, x: f64) {
        self.merge(&Moments {
            n: 1.0,
            mean_y: y,
            mean_x: x,
            ..Moments::default()
        });
    }

    fn merge(&mut self, o: &Moments) {
        let n = self.n + o.n;
        if n == 0.0 {
            return;
        }
        let (dy, dx) = (o.mean_y - self.mean_y, o.mean_x - self.mean_x);
        let w = self.n * o.n / n;
        self.yy += o.yy + w * dy * dy;
        self.xx += o.xx + w * dx * dx;
        self.xy += o.xy + w * dx * dy;
        self.mean_y += dy * o.n / n;
        self.mean_x += dx * o.n / n;
        self.n = n;
    }
}

/// Splits `samples` draws into batches with separate random streams and runs
/// them on several threads. `work` gets a generator and the number of draws to
/// make. Results come back in batch order, whichever thread produced them.
pub(crate) fn run_batches<T: Send>(
    samples: usize,
    seed: u64,
    threads: usize,
    work: impl Fn(&mut Rng, usize) -> T + Sync,
) -> Vec<T> {
    let mut stream = Rng::new(seed);
    let streams: Vec<Rng> = (0..BATCHES)
        .map(|_| {
            let own = stream.clone();
            stream.jump();
            own
        })
        .collect();
    let threads = match threads {
        0 => thread::available_parallelism().map_or(1, |n| n.get()),
        n => n,
    }
    .min(BATCHES);

    let next = AtomicUsize::new(0);
    let worker = || {
        let mut done = Vec::new();
        loop {
            let batch = next.fetch_add(1, Ordering::Relaxed);
            if batch >= BATCHES {
                return done;
            }
            let count = samples / BATCHES + usize::from(batch < samples % BATCHES);
            done.push((batch, work(&mut streams[batch].clone(), count)));
        }
    };
    let mut parts: Vec<(usize, T)> = if threads == 1 {
        // Also the only way to run in a browser, where threads cannot start.
        worker()
    } else {
        thread::scope(|scope| {
            let handles: Vec<_> = (0..threads).map(|_| scope.spawn(worker)).collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("a simulation thread panicked"))
                .collect()
        })
    };
    parts.sort_by_key(|(batch, _)| *batch);
    parts.into_iter().map(|(_, part)| part).collect()
}

/// Averages a sampler over `config.paths / 2` independent draws. Each draw
/// returns a value and a control whose true mean is `control_mean`; a control
/// that never varies is ignored.
pub(crate) fn run<S, F>(config: &McConfig, control_mean: f64, new_sampler: S) -> McResult
where
    S: Fn() -> F + Sync,
    F: FnMut(&mut Rng) -> (f64, f64),
{
    let samples = (config.paths / 2).max(1);
    let parts = run_batches(samples, config.seed, config.threads, |rng, count| {
        let mut sampler = new_sampler();
        let mut moments = Moments::default();
        for _ in 0..count {
            let (y, x) = sampler(rng);
            moments.push(y, x);
        }
        moments
    });
    let mut total = Moments::default();
    for part in &parts {
        total.merge(part);
    }

    let beta = if total.xx > 0.0 {
        total.xy / total.xx
    } else {
        0.0
    };
    let residual = (total.yy - beta * total.xy).max(0.0);
    McResult {
        price: total.mean_y - beta * (total.mean_x - control_mean),
        std_error: (residual / (total.n - 1.0).max(1.0) / total.n).sqrt(),
        paths: samples * 2,
    }
}

/// Averages a path functional over an antithetic pair.
fn antithetic(
    z: &[f64],
    mut f: impl FnMut(&mut dyn Iterator<Item = f64>) -> (f64, f64),
) -> (f64, f64) {
    let a = f(&mut z.iter().copied());
    let b = f(&mut z.iter().map(|z| -z));
    (0.5 * (a.0 + b.0), 0.5 * (a.1 + b.1))
}

struct Step {
    drift: f64,
    sd: f64,
}

fn step(m: &Market, dt: f64) -> Step {
    Step {
        drift: (m.rate - m.dividend - 0.5 * m.vol * m.vol) * dt,
        sd: m.vol * dt.sqrt(),
    }
}

/// European option, using the discounted spot at expiry as the control.
pub fn european(m: &Market, o: &Vanilla, config: &McConfig) -> Result<McResult> {
    m.validate()?;
    o.validate()?;
    config.validate()?;
    let st = step(m, o.expiry);
    let df = m.discount(o.expiry);
    let control_mean = m.spot * (-m.dividend * o.expiry).exp();
    Ok(run(config, control_mean, || {
        |rng: &mut Rng| {
            antithetic(&[rng.normal()], |z| {
                let z = z.next().unwrap_or(0.0);
                let s = m.spot * (st.drift + st.sd * z).exp();
                (df * o.payoff(s), df * s)
            })
        }
    }))
}

/// Average-price (Asian) option. An arithmetic average uses the geometric one,
/// which has a closed form, as its control. `config.steps` is ignored: the path
/// has one step per fixing.
pub fn asian(m: &Market, a: &Asian, config: &McConfig) -> Result<McResult> {
    let control_mean = asian::geometric_price(m, a)?;
    config.validate()?;
    let n = a.fixings;
    let st = step(m, a.option.expiry / n as f64);
    let df = m.discount(a.option.expiry);
    Ok(run(config, control_mean, || {
        let mut z = vec![0.0; n];
        move |rng: &mut Rng| {
            z.iter_mut().for_each(|z| *z = rng.normal());
            antithetic(&z, |z| {
                let (mut x, mut sum, mut log_sum) = (0.0, 0.0, 0.0);
                for z in z {
                    x += st.drift + st.sd * z;
                    sum += x.exp();
                    log_sum += x;
                }
                let arithmetic = m.spot * sum / n as f64;
                let geometric = m.spot * (log_sum / n as f64).exp();
                let control = df * a.option.payoff(geometric);
                match a.averaging {
                    Averaging::Arithmetic => (df * a.option.payoff(arithmetic), control),
                    // Its own control would be exact, so report plain sampling.
                    Averaging::Geometric => (control, 0.0),
                }
            })
        }
    }))
}

/// Barrier option with continuous monitoring, using the vanilla option as the
/// control.
///
/// Between two simulated points the path may still have touched the barrier.
/// The chance of that is known exactly for a Brownian bridge, so each path is
/// weighted by its survival probability instead of being checked only at the
/// steps. That removes the discretisation bias; only the discounting of a
/// rebate paid on touching still depends on the step size.
pub fn barrier(m: &Market, b: &Barrier, config: &McConfig) -> Result<McResult> {
    b.validate(m)?;
    config.validate()?;
    let n = config.steps;
    let dt = b.option.expiry / n as f64;
    let st = step(m, dt);
    let df = m.discount(b.option.expiry);
    let start = (m.spot / b.level).ln().abs();
    let side = if b.barrier.is_down() { 1.0 } else { -1.0 };
    let var = st.sd * st.sd;
    Ok(run(config, price_unchecked(m, &b.option), || {
        let mut z = vec![0.0; n];
        move |rng: &mut Rng| {
            z.iter_mut().for_each(|z| *z = rng.normal());
            antithetic(&z, |z| {
                // Distance from the barrier in log-spot, positive while alive.
                let mut distance = start;
                let mut alive = 1.0;
                let mut touch_pv = 0.0;
                for (i, z) in z.enumerate() {
                    let next = distance + side * (st.drift + st.sd * z);
                    let survive = if alive == 0.0 || next <= 0.0 {
                        0.0
                    } else {
                        -(-2.0 * distance * next / var).exp_m1()
                    };
                    touch_pv += alive * (1.0 - survive) * m.discount((i as f64 + 0.5) * dt);
                    alive *= survive;
                    distance = next;
                }
                let s = b.level * (side * distance).exp();
                let vanilla = df * b.option.payoff(s);
                let value = if b.barrier.is_out() {
                    vanilla * alive + b.rebate * touch_pv
                } else {
                    vanilla * (1.0 - alive) + b.rebate * df * alive
                };
                (value, vanilla)
            })
        }
    }))
}

/// Exercise rule for one date: a polynomial for how much the right to exercise
/// later is worth on top of the European price.
type Premium = [f64; 4];

/// Largest number of spot prices kept in memory while fitting the rule.
const MAX_STORED: usize = 20_000_000;

/// Value of exercising now, if that is the better choice.
///
/// Holding is worth the European price plus the fitted premium. The premium
/// cannot be negative, so an option is never exercised for less than its
/// European price.
fn exercise(m: &Market, left: &Vanilla, s: f64, premium: &Premium) -> Option<Stop> {
    let payoff = left.payoff(s);
    if payoff <= 0.0 {
        return None;
    }
    // A cheap lower bound on the European price settles most cases for a call.
    let forward_value = left.kind.sign()
        * (s * (-m.dividend * left.expiry).exp() - left.strike * m.discount(left.expiry));
    if payoff <= forward_value {
        return None;
    }
    let european = price_unchecked(&m.with_spot(s), left);
    let (unit, basis) = regressors(left, s);
    let extra: f64 = basis.iter().zip(premium).map(|(b, c)| b * c).sum();
    (payoff > european + unit * extra.max(0.0)).then_some(Stop { payoff, european })
}

struct Stop {
    payoff: f64,
    european: f64,
}

/// Unit in which the premium is measured, and powers of a moneyness that runs
/// from 0 at the strike to 1 deep in the money. Measuring a call in units of the
/// spot keeps the few paths that rise very far from dominating the fit.
fn regressors(o: &Vanilla, s: f64) -> (f64, Premium) {
    let (unit, ratio) = match o.kind {
        OptionKind::Call => (s, o.strike / s),
        OptionKind::Put => (o.strike, s / o.strike),
    };
    let x = 1.0 - ratio;
    (unit, [1.0, x, x * x, x * x * x])
}

/// American option by least-squares Monte Carlo (Longstaff and Schwartz, 2001).
///
/// The exercise rule is fitted on one set of paths (a quarter of the budget)
/// and valued on a fresh set. The estimate is then the value of a rule somebody
/// could actually follow, so it is biased low if at all, never high by
/// overfitting. The matching European option is the control, both in the
/// valuation and in the regression, which only has to learn what early exercise
/// adds to it.
///
/// The option can be exercised at the end of each of the `config.steps` steps.
pub fn american(m: &Market, o: &Vanilla, config: &McConfig) -> Result<McResult> {
    m.validate()?;
    o.validate()?;
    config.validate()?;
    positive("vol", m.vol)?;
    positive("expiry", o.expiry)?;
    let n = config.steps;
    let dt = o.expiry / n as f64;
    let st = step(m, dt);
    let fitting_pairs = (config.paths / 8).min(MAX_STORED / (2 * n)).max(50);
    let rule = fit_exercise_rule(m, o, config, &st, fitting_pairs);

    let valuation = McConfig {
        paths: config.paths.saturating_sub(2 * fitting_pairs).max(2),
        ..*config
    };
    let mut result = run(&valuation, price_unchecked(m, o), || {
        let mut z = vec![0.0; n];
        let (rule, st) = (&rule, &st);
        move |rng: &mut Rng| {
            z.iter_mut().for_each(|z| *z = rng.normal());
            antithetic(&z, |z| {
                let mut x = 0.0;
                for (i, z) in z.enumerate() {
                    x += st.drift + st.sd * z;
                    let s = m.spot * x.exp();
                    let t = (i + 1) as f64 * dt;
                    if i + 1 == n {
                        let pv = m.discount(o.expiry) * o.payoff(s);
                        return (pv, pv);
                    }
                    let left = remaining(o, t);
                    let stop = rule[i].and_then(|premium| exercise(m, &left, s, &premium));
                    if let Some(stop) = stop {
                        // The discounted European price is a martingale, so
                        // stopping it early leaves its mean unchanged.
                        let df = m.discount(t);
                        return (df * stop.payoff, df * stop.european);
                    }
                }
                unreachable!("there is at least one step, and the last one returns")
            })
        }
    });
    result.paths = config.paths;
    result.price = result.price.max(o.payoff(m.spot));
    Ok(result)
}

fn remaining(o: &Vanilla, elapsed: f64) -> Vanilla {
    Vanilla {
        expiry: (o.expiry - elapsed).max(0.0),
        ..*o
    }
}

/// Fits the early-exercise premium at each date, working back from expiry.
/// `None` means too few paths are in the money there to say, so hold.
fn fit_exercise_rule(
    m: &Market,
    o: &Vanilla,
    config: &McConfig,
    st: &Step,
    pairs: usize,
) -> Vec<Option<Premium>> {
    let n = config.steps;
    let dt = o.expiry / n as f64;
    let df = m.discount(dt);
    let mut rng = Rng::new(config.seed ^ 0x5bd1_e995_9e37_79b9);
    let mut logs = vec![0.0; pairs * 2];
    // spots[i] holds every path after step i + 1.
    let spots: Vec<Vec<f64>> = (0..n)
        .map(|_| {
            for pair in logs.chunks_exact_mut(2) {
                let z = rng.normal();
                pair[0] += st.drift + st.sd * z;
                pair[1] += st.drift - st.sd * z;
            }
            logs.iter().map(|x| m.spot * x.exp()).collect()
        })
        .collect();

    let mut rule = vec![None; n];
    // For each path, what stopping by the later rules pays beyond the European
    // price at that moment. Its expected value today is the premium. A path held
    // to expiry earns nothing extra.
    let mut extra = vec![0.0; pairs * 2];
    for i in (0..n - 1).rev() {
        extra.iter_mut().for_each(|e| *e *= df);
        let mut xtx = [[0.0; 4]; 4];
        let mut xty = [0.0; 4];
        let mut in_the_money = 0;
        for (&s, &e) in spots[i].iter().zip(&extra) {
            if o.payoff(s) > 0.0 {
                in_the_money += 1;
                let (unit, row) = regressors(o, s);
                for j in 0..4 {
                    xty[j] += row[j] * e / unit;
                    for k in 0..4 {
                        xtx[j][k] += row[j] * row[k];
                    }
                }
            }
        }
        if in_the_money < 40 {
            continue;
        }
        let Some(premium) = solve(xtx, xty) else {
            continue;
        };
        rule[i] = Some(premium);
        let left = remaining(o, (i + 1) as f64 * dt);
        for (&s, e) in spots[i].iter().zip(extra.iter_mut()) {
            if let Some(stop) = exercise(m, &left, s, &premium) {
                *e = stop.payoff - stop.european;
            }
        }
    }
    rule
}
