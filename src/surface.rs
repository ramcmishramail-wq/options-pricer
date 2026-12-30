//! An implied-volatility surface built from SVI slices.
//!
//! Each expiry gets Gatheral's "raw SVI" curve for total variance
//! `w = σ² T` as a function of log-moneyness `k = ln(K / F)`:
//!
//! ```text
//! w(k) = a + b (ρ (k - m) + √((k - m)² + s²))
//! ```
//!
//! Between expiries, total variance is interpolated linearly at fixed `k`. The
//! surface can be checked for static arbitrage and turned into Dupire's local
//! volatility.

use crate::heston::VolQuote;
use crate::monte_carlo::{run, McConfig, McResult};
use crate::optimize::least_squares;
use crate::rng::Rng;
use crate::types::{finite, invalid, non_negative, positive, Market, Result, Vanilla};

/// Raw SVI parameters of one expiry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Svi {
    /// Overall level.
    pub a: f64,
    /// Steepness of the wings.
    pub b: f64,
    /// Tilt, between -1 and 1.
    pub rho: f64,
    /// Horizontal shift.
    pub m: f64,
    /// Roundness of the bottom (often written σ).
    pub s: f64,
}

/// A volatility for a curve to follow, at log-moneyness `k`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Target {
    pub k: f64,
    pub vol: f64,
    pub weight: f64,
}

impl Target {
    /// How far a curve is above it, times its weight.
    pub fn miss(&self, svi: &Svi, expiry: f64) -> f64 {
        self.weight * ((svi.total_variance(self.k).0 / expiry).sqrt() - self.vol)
    }
}

/// Where the search for a curve stands: the parameters on scales without limits.
type Search = [f64; 5];

/// The best curve that a search has found.
pub(crate) struct Fitted {
    pub svi: Svi,
    /// Typical distance from the targets, each counted by its weight.
    pub rmse: f64,
    /// Another search can start here.
    pub end: Search,
}

impl Svi {
    /// Total variance and its first two derivatives at log-moneyness `k`.
    pub fn total_variance(&self, k: f64) -> (f64, f64, f64) {
        let x = k - self.m;
        let root = x.hypot(self.s);
        (
            self.a + self.b * (self.rho * x + root),
            self.b * (self.rho + x / root),
            self.b * self.s * self.s / (root * root * root),
        )
    }

    /// The lowest total variance is kept above zero.
    fn decode(x: &Search) -> Svi {
        let (b, rho, s) = (x[1].exp(), x[2].tanh(), x[4].exp());
        Svi {
            a: x[0].exp() - b * s * (1.0 - rho * rho).sqrt(),
            b,
            rho,
            m: x[3],
            s,
        }
    }

    /// Several shapes to start from, because the search can end in a dead end.
    fn starts(targets: &[Target], expiry: f64) -> Vec<Search> {
        let vol = targets.iter().map(|t| t.vol).fold(f64::INFINITY, f64::min);
        let lowest = vol * vol * expiry;
        let mut starts = Vec::new();
        for shift in [-0.1, 0.0, 0.1, 0.3] {
            for roundness in [0.05_f64, 0.2] {
                starts.push([
                    (0.9 * lowest).ln(),
                    (0.5 * lowest / roundness).ln(),
                    -0.3,
                    shift,
                    roundness.ln(),
                ]);
            }
        }
        starts
    }

    /// Finds the curve closest to the targets. A short search from each start
    /// shows which one is worth following to the end.
    pub(crate) fn fit(targets: &[Target], expiry: f64) -> Result<Fitted> {
        let starts = Svi::starts(targets, expiry);
        let first = Svi::search(&starts, 30, targets, expiry)?;
        Svi::fit_from(first.end, targets, expiry)
    }

    /// The same, but starting from where another search has ended.
    pub(crate) fn fit_from(start: Search, targets: &[Target], expiry: f64) -> Result<Fitted> {
        Svi::search(&[start], 200, targets, expiry)
    }

    fn search(starts: &[Search], steps: usize, targets: &[Target], expiry: f64) -> Result<Fitted> {
        // Compare volatilities, not variances, so the error has a clear unit.
        let residuals = |x: &Search| {
            let svi = Svi::decode(x);
            Ok(targets.iter().map(|t| t.miss(&svi, expiry)).collect())
        };
        let mut best: Option<(f64, Search)> = None;
        for &start in starts {
            let fit = least_squares(start, steps, residuals)?;
            if best.map_or(true, |(rmse, _)| fit.rmse < rmse) {
                best = Some((fit.rmse, fit.x));
            }
        }
        let (rmse, end) =
            best.ok_or_else(|| invalid("number of quotes", 0.0, "at least 5 for each expiry"))?;
        let weights: f64 = targets.iter().map(|t| t.weight * t.weight).sum();
        Ok(Fitted {
            svi: Svi::decode(&end),
            rmse: rmse * (targets.len() as f64 / weights).sqrt(),
            end,
        })
    }
}

/// One expiry of a [`Surface`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slice {
    pub expiry: f64,
    pub svi: Svi,
    /// Typical (root-mean-square) distance between the curve and the quotes, in
    /// volatility. Quotes count by how exact they are.
    pub rmse: f64,
}

/// A static arbitrage in a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Arbitrage {
    /// A butterfly at this strike would have a negative price, which means a
    /// negative probability for the spot to end there.
    Butterfly { strike: f64, expiry: f64 },
    /// The later expiry has less total variance than the earlier one, so a
    /// calendar spread would have a negative price.
    Calendar { strike: f64, near: f64, far: f64 },
}

/// Volatility for any strike and expiry.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    market: Market,
    slices: Vec<Slice>,
}

/// Total variance with its derivatives in moneyness and in time.
struct Point {
    w: f64,
    w_k: f64,
    w_kk: f64,
    w_t: f64,
}

impl Point {
    /// Durrleman's function: proportional to the risk-neutral density, so it
    /// must not be negative.
    fn density(&self, k: f64) -> f64 {
        let Point { w, w_k, w_kk, .. } = *self;
        (1.0 - 0.5 * k * w_k / w).powi(2) - 0.25 * w_k * w_k * (1.0 / w + 0.25) + 0.5 * w_kk
    }
}

impl Surface {
    /// Fits one curve for each expiry with at least five strikes. An expiry with
    /// fewer gets none of its own: like on any other day, the volatility there
    /// follows from the curves around it. The `vol` field of `m` is ignored.
    ///
    /// The curves follow every quote, so a wrong price bends them. For prices
    /// from a real market, [`chain::screen`](crate::chain::screen) first picks
    /// the quotes worth following.
    pub fn fit(m: &Market, quotes: &[VolQuote]) -> Result<Self> {
        let market = m.with_vol(0.0);
        market.validate()?;
        let mut quotes = quotes.to_vec();
        for q in &quotes {
            positive("strike", q.strike)?;
            positive("expiry", q.expiry)?;
            positive("vol", q.vol)?;
            non_negative("error", q.error)?;
        }
        quotes.sort_by(|a, b| a.expiry.total_cmp(&b.expiry));
        let mut slices = Vec::new();
        let mut most = 0; // strikes for one expiry
        let mut rest = &quotes[..];
        while let Some(first) = rest.first() {
            let expiry = first.expiry;
            let count = rest.iter().take_while(|q| q.expiry == expiry).count();
            let (group, others) = rest.split_at(count);
            rest = others;
            let forward = market.forward(expiry);
            let targets: Vec<Target> = group
                .iter()
                .map(|q| Target {
                    k: (q.strike / forward).ln(),
                    vol: q.vol,
                    weight: q.weight(),
                })
                .collect();
            let mut strikes: Vec<f64> = group.iter().map(|q| q.strike).collect();
            strikes.sort_by(f64::total_cmp);
            strikes.dedup();
            most = most.max(strikes.len());
            if strikes.len() < 5 {
                continue;
            }
            let Fitted { svi, rmse, .. } = Svi::fit(&targets, expiry)?;
            slices.push(Slice { expiry, svi, rmse });
        }
        if slices.is_empty() {
            let name = "number of strikes for one expiry";
            return Err(invalid(name, most as f64, "at least 5"));
        }
        Ok(Surface { market, slices })
    }

    /// Builds a surface from known curves.
    pub fn from_slices(m: &Market, mut slices: Vec<Slice>) -> Result<Self> {
        m.with_vol(0.0).validate()?;
        if slices.is_empty() {
            return Err(invalid("number of slices", 0.0, "at least 1"));
        }
        for s in &slices {
            positive("expiry", s.expiry)?;
            non_negative("b", s.svi.b)?;
            finite("m", s.svi.m)?;
            positive("s", s.svi.s)?;
            let lowest = s.svi.a + s.svi.b * s.svi.s * (1.0 - s.svi.rho * s.svi.rho).sqrt();
            positive("smallest total variance", lowest)?;
        }
        slices.sort_by(|a, b| a.expiry.total_cmp(&b.expiry));
        Ok(Surface {
            market: m.with_vol(0.0),
            slices,
        })
    }

    pub fn slices(&self) -> &[Slice] {
        &self.slices
    }

    /// Before the first expiry and after the last one volatility is constant in
    /// time, so total variance is proportional to it.
    fn point(&self, k: f64, t: f64) -> Point {
        let scaled = |s: &Slice| {
            let (w, w_k, w_kk) = s.svi.total_variance(k);
            let r = t / s.expiry;
            Point {
                w: r * w,
                w_k: r * w_k,
                w_kk: r * w_kk,
                w_t: w / s.expiry,
            }
        };
        let after = self.slices.partition_point(|s| s.expiry < t);
        if after == 0 {
            return scaled(&self.slices[0]);
        }
        if after == self.slices.len() {
            return scaled(&self.slices[after - 1]);
        }
        let (near, far) = (&self.slices[after - 1], &self.slices[after]);
        let gap = far.expiry - near.expiry;
        let r = (t - near.expiry) / gap;
        let (a, b) = (near.svi.total_variance(k), far.svi.total_variance(k));
        let mix = |x: f64, y: f64| (1.0 - r) * x + r * y;
        Point {
            w: mix(a.0, b.0),
            w_k: mix(a.1, b.1),
            w_kk: mix(a.2, b.2),
            w_t: (b.0 - a.0) / gap,
        }
    }

    /// The logarithm of a level over the forward price.
    fn moneyness(&self, level: f64, time: f64) -> Result<f64> {
        let forward = self.market.forward(time);
        // Extreme rates can carry it out of range.
        positive("forward price", forward)?;
        Ok((level / forward).ln())
    }

    /// Implied volatility at a strike and expiry.
    pub fn vol(&self, strike: f64, expiry: f64) -> Result<f64> {
        positive("strike", strike)?;
        positive("expiry", expiry)?;
        let k = self.moneyness(strike, expiry)?;
        Ok((self.point(k, expiry).w / expiry).sqrt())
    }

    /// Dupire's local volatility: the only volatility that depends on just the
    /// spot and the date and reprices every option on the surface.
    ///
    /// Fails where the surface has an arbitrage, as no such volatility exists.
    pub fn local_vol(&self, spot: f64, time: f64) -> Result<f64> {
        positive("spot", spot)?;
        positive("time", time)?;
        let k = self.moneyness(spot, time)?;
        let p = self.point(k, time);
        let variance = p.w_t / p.density(k);
        if variance.is_finite() && variance > 0.0 && p.w_t > 0.0 {
            Ok(variance.sqrt())
        } else {
            Err(invalid(
                "local variance",
                variance,
                "above zero, so the surface has an arbitrage here",
            ))
        }
    }

    /// Looks for static arbitrage at each fitted expiry, on strikes within
    /// `width` standard deviations of the forward. Reports at most one
    /// butterfly per expiry and one calendar spread per pair of expiries.
    pub fn arbitrage(&self, width: f64) -> Vec<Arbitrage> {
        let mut found = Vec::new();
        const NODES: i32 = 400;
        for (i, slice) in self.slices.iter().enumerate() {
            let t = slice.expiry;
            let sd = self.point(0.0, t).w.sqrt();
            let strike = |k: f64| self.market.forward(t) * k.exp();
            let nodes = || (-NODES..=NODES).map(|j| width * sd * j as f64 / NODES as f64);
            if let Some(k) = nodes().find(|&k| self.point(k, t).density(k) < 0.0) {
                found.push(Arbitrage::Butterfly {
                    strike: strike(k),
                    expiry: t,
                });
            }
            if let Some(next) = self.slices.get(i + 1) {
                let falls =
                    |k: &f64| next.svi.total_variance(*k).0 < slice.svi.total_variance(*k).0;
                if let Some(k) = nodes().find(falls) {
                    found.push(Arbitrage::Calendar {
                        strike: strike(k),
                        near: t,
                        far: next.expiry,
                    });
                }
            }
        }
        found
    }

    /// Prices an option by simulating the local-volatility model. A European
    /// price must agree with the surface it came from, up to sampling and
    /// time-stepping error.
    pub fn monte_carlo(&self, o: &Vanilla, config: &McConfig) -> Result<McResult> {
        o.validate()?;
        positive("expiry", o.expiry)?;
        config.validate()?;
        let m = &self.market;
        let n = config.steps;
        // Shorter steps at the start, where the local volatility is steepest.
        let times: Vec<f64> = (0..=n)
            .map(|j| o.expiry * (j as f64 / n as f64).powf(1.5))
            .collect();
        let tables: Vec<LocalVolTable> = times
            .windows(2)
            .map(|w| LocalVolTable::new(self, 0.5 * (w[0] + w[1])))
            .collect::<Result<_>>()?;
        let df = m.discount(o.expiry);
        let forward = m.forward(o.expiry);
        let result = run(config, df * forward, || {
            let mut z = vec![0.0; n];
            let (tables, times) = (&tables, &times);
            move |rng: &mut Rng| {
                z.iter_mut().for_each(|z| *z = rng.normal());
                let path = |sign: f64| {
                    let mut x = 0.0;
                    for (i, z) in z.iter().enumerate() {
                        let vol = tables[i].at(x);
                        let dt = times[i + 1] - times[i];
                        x += -0.5 * vol * vol * dt + vol * dt.sqrt() * sign * z;
                    }
                    let s = forward * x.exp();
                    (df * o.payoff(s), df * s)
                };
                let (a, b) = (path(1.0), path(-1.0));
                (0.5 * (a.0 + b.0), 0.5 * (a.1 + b.1))
            }
        });
        Ok(result)
    }
}

/// Local volatility at one date, tabulated in log-moneyness.
struct LocalVolTable {
    low: f64,
    step: f64,
    vols: Vec<f64>,
}

impl LocalVolTable {
    fn new(surface: &Surface, time: f64) -> Result<Self> {
        const NODES: usize = 200;
        let sd = surface.point(0.0, time).w.sqrt();
        let low = -6.0 * sd;
        let step = 12.0 * sd / NODES as f64;
        let forward = surface.market.forward(time);
        let vols = (0..=NODES)
            .map(|j| surface.local_vol(forward * (low + step * j as f64).exp(), time))
            .collect::<Result<_>>()?;
        Ok(LocalVolTable { low, step, vols })
    }

    fn at(&self, k: f64) -> f64 {
        let last = self.vols.len() - 1;
        let position = ((k - self.low) / self.step).clamp(0.0, last as f64);
        let i = (position as usize).min(last - 1);
        let t = position - i as f64;
        (1.0 - t) * self.vols[i] + t * self.vols[i + 1]
    }
}
