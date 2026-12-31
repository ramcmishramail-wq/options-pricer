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

use crate::black_scholes;
use crate::heston::VolQuote;
use crate::math::{norm_cdf, norm_pdf, quantile};
use crate::monte_carlo::{run, McConfig, McResult};
use crate::optimize::least_squares;
use crate::rng::Rng;
use crate::types::{
    finite, invalid, non_negative, positive, ForwardCurve, Market, OptionKind, PricingError,
    Result, Vanilla,
};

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

    fn density(&self, k: f64) -> f64 {
        let (w, w_k, w_kk) = self.total_variance(k);
        durrleman(k, w, w_k, w_kk)
    }

    /// The lowest total variance is kept above zero.
    fn decode(x: &Search, sharpest: f64) -> Svi {
        let (b, rho, s) = (x[1].exp(), x[2].tanh(), sharpest + x[4].exp());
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
        let goal = Goal::new(targets, expiry, 20);
        let first = goal.search(&Svi::starts(targets, expiry), 30)?;
        goal.search(&[first.end], 200)
    }

    /// The same, but starting from where another search has ended.
    pub(crate) fn fit_from(start: Search, targets: &[Target], expiry: f64) -> Result<Fitted> {
        Goal::new(targets, expiry, 20).search(&[start], 200)
    }

    /// The same as [`fit`](Self::fit), but looks closer for free money and insists
    /// until it is gone.
    fn fit_strictly(targets: &[Target], expiry: f64) -> Result<Fitted> {
        let mut found = Svi::fit(targets, expiry)?;
        let mut goal = Goal::new(targets, expiry, 100);
        for strictness in [0.1, 1.0, 10.0] {
            let clean = |&k: &f64| found.svi.density(k) >= 0.5 * MARGIN;
            if goal.nodes.iter().all(clean) {
                break;
            }
            goal.strictness = strictness;
            found = goal.search(&[found.end], 200)?;
        }
        Ok(found)
    }
}

/// A search keeps the density of a curve this far above zero, so that nothing is
/// left below it. With one volatility for all strikes it would be 1.
const MARGIN: f64 = 0.01;

/// What a curve should do: follow the targets without offering free money.
///
/// Beyond the last strike no quote stops a curve from turning up steeply. The
/// chances of prices out there would then be nonsense, and only the second rule
/// prevents it.
struct Goal<'a> {
    targets: &'a [Target],
    expiry: f64,
    /// Where to look for free money.
    nodes: Vec<f64>,
    /// How much it counts beside the distance from the targets.
    strictness: f64,
    /// The smallest roundness. A sharper corner would put a lump of chances on a
    /// single price.
    sharpest: f64,
}

impl<'a> Goal<'a> {
    /// Looks at the strikes of all targets, and at least five standard
    /// deviations to both sides of the forward price.
    fn new(targets: &'a [Target], expiry: f64, count: usize) -> Self {
        let sd = quantile(targets.iter().map(|t| t.vol).collect(), 0.5) * expiry.sqrt();
        let low = targets.iter().map(|t| t.k).fold(-5.0 * sd, f64::min);
        let high = targets.iter().map(|t| t.k).fold(5.0 * sd, f64::max);
        let node = |i| low + (high - low) * i as f64 / count as f64;
        Goal {
            targets,
            expiry,
            nodes: (0..=count).map(node).collect(),
            strictness: 0.01,
            sharpest: 0.1 * sd,
        }
    }

    /// How far a curve is from this goal. The first ones are volatilities, not
    /// variances, so the error of a curve has a clear unit.
    fn misses(&self, svi: &Svi) -> Vec<f64> {
        let targets = self.targets.iter().map(|t| t.miss(svi, self.expiry));
        let butterflies = self.nodes.iter().map(|&k| svi.density(k) - MARGIN);
        // In the end, total variance rises by at most 2 for each unit of k (Lee
        // 2004).
        let wings = 2.0 - svi.b * (1.0 + svi.rho.abs());
        let room = butterflies.chain([wings]);
        targets
            .chain(room.map(|room| self.strictness * room.min(0.0)))
            .collect()
    }

    /// The best curve that a search from one of these starts finds.
    fn search(&self, starts: &[Search], steps: usize) -> Result<Fitted> {
        let decode = |x: &Search| Svi::decode(x, self.sharpest);
        let mut best: Option<(f64, Search)> = None;
        for &start in starts {
            let fit = least_squares(start, steps, |x| Ok(self.misses(&decode(x))))?;
            if best.map_or(true, |(rmse, _)| fit.rmse < rmse) {
                best = Some((fit.rmse, fit.x));
            }
        }
        let (_, end) =
            best.ok_or_else(|| invalid("number of quotes", 0.0, "at least 5 for each expiry"))?;
        let svi = decode(&end);
        let sum = |part: &dyn Fn(&Target) -> f64| -> f64 {
            self.targets.iter().map(|t| part(t).powi(2)).sum()
        };
        Ok(Fitted {
            svi,
            rmse: (sum(&|t| t.miss(&svi, self.expiry)) / sum(&|t| t.weight)).sqrt(),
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
    /// Log-moneyness of the lowest and the highest strike that the curve follows.
    /// Beyond them it is a guess.
    pub reach: (f64, f64),
}

impl Slice {
    /// A curve that is known instead of fitted, so it holds for every strike.
    pub fn known(expiry: f64, svi: Svi) -> Self {
        Slice {
            expiry,
            svi,
            rmse: 0.0,
            reach: (f64::NEG_INFINITY, f64::INFINITY),
        }
    }

    /// Total variance that goes on in a straight line beyond the last strikes, and
    /// level where the curve is falling there.
    ///
    /// Far out, a curve can turn up steeply although no quote says so. That makes no
    /// difference to the options near its strikes, but it does to a sum over all.
    fn straight(&self, k: f64) -> f64 {
        let last = k.clamp(self.reach.0, self.reach.1);
        let (w, slope, _) = self.svi.total_variance(last);
        w + (slope * (k - last)).max(0.0)
    }

    /// Total variance until the expiry that options of all strikes expect together:
    /// `2/K²` of the option out of the money at every strike `K`, with everything
    /// measured in forward prices.
    fn expected_variance(&self) -> Result<f64> {
        let step = 0.05 * self.straight(0.0).sqrt();
        let mut total = 0.0;
        for kind in [OptionKind::Put, OptionKind::Call] {
            let part = |i: usize| -> Result<f64> {
                let k = kind.sign() * step * i as f64;
                let vol = (self.straight(k) / self.expiry).sqrt();
                let (strike, expiry) = (k.exp(), self.expiry);
                let option = Vanilla {
                    kind,
                    strike,
                    expiry,
                };
                let price = black_scholes::price(&Market::new(1.0, 0.0, 0.0, vol), &option)?;
                Ok(2.0 * price / strike)
            };
            let (mut sum, mut i) = (0.0, 0);
            loop {
                let more = step / 3.0 * (part(i)? + 4.0 * part(i + 1)? + part(i + 2)?);
                sum += more;
                i += 2;
                if more < 1e-12 * sum {
                    break;
                }
                if i == 20_000 {
                    // Options at far strikes get cheaper too slowly to add them up.
                    return Err(PricingError::NoConvergence {
                        method: "the sum over all strikes",
                    });
                }
            }
            total += sum;
        }
        Ok(total)
    }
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
    curve: ForwardCurve,
    slices: Vec<Slice>,
}

/// Durrleman's function: proportional to the risk-neutral density, so it must not
/// be negative.
fn durrleman(k: f64, w: f64, w_k: f64, w_kk: f64) -> f64 {
    (1.0 - 0.5 * k * w_k / w).powi(2) - 0.25 * w_k * w_k * (1.0 / w + 0.25) + 0.5 * w_kk
}

/// Total variance with its derivatives in moneyness and in time.
struct Point {
    w: f64,
    w_k: f64,
    w_kk: f64,
    w_t: f64,
}

impl Point {
    fn d2(&self, k: f64) -> f64 {
        let sd = self.w.sqrt();
        -k / sd - 0.5 * sd
    }

    /// The chance to end below log-moneyness `k`.
    fn chance_below(&self, k: f64) -> f64 {
        let d2 = self.d2(k);
        norm_cdf(-d2) + 0.5 * norm_pdf(d2) * self.w_k / self.w.sqrt()
    }

    fn density(&self, k: f64) -> f64 {
        durrleman(k, self.w, self.w_k, self.w_kk)
    }
}

impl Surface {
    /// Fits one curve for each expiry with at least five strikes. An expiry with
    /// fewer gets none of its own: like on any other day, the volatility there
    /// follows from the curves around it. The volatility of a market is ignored.
    ///
    /// No curve offers a butterfly for less than nothing, even if the quotes do.
    /// Apart from that the curves follow every quote, so a wrong price bends them.
    /// For prices from a real market, [`chain::screen`](crate::chain::screen)
    /// first picks the quotes worth following.
    pub fn fit(m: impl Into<ForwardCurve>, quotes: &[VolQuote]) -> Result<Self> {
        let curve = m.into();
        curve.validate()?;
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
            let forward = curve.at(expiry).forward(expiry);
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
            let Fitted { svi, rmse, .. } = Svi::fit_strictly(&targets, expiry)?;
            let moneyness = targets.iter().map(|t| t.k);
            slices.push(Slice {
                expiry,
                svi,
                rmse,
                reach: (
                    moneyness.clone().fold(f64::INFINITY, f64::min),
                    moneyness.fold(f64::NEG_INFINITY, f64::max),
                ),
            });
        }
        if slices.is_empty() {
            let name = "number of strikes for one expiry";
            return Err(invalid(name, most as f64, "at least 5"));
        }
        Ok(Surface { curve, slices })
    }

    /// Builds a surface from known curves.
    pub fn from_slices(m: impl Into<ForwardCurve>, mut slices: Vec<Slice>) -> Result<Self> {
        let curve = m.into();
        curve.validate()?;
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
            if s.reach.0.is_nan() || s.reach.0 > s.reach.1 {
                return Err(invalid("reach", s.reach.0, "no higher than its end"));
            }
        }
        slices.sort_by(|a, b| a.expiry.total_cmp(&b.expiry));
        Ok(Surface { curve, slices })
    }

    pub fn slices(&self) -> &[Slice] {
        &self.slices
    }

    /// The curves on either side of a time: how much of the total variance of each
    /// makes up the one at that time, and how fast that share changes.
    ///
    /// Before the first expiry and after the last one volatility is constant in
    /// time, so total variance is proportional to it.
    fn around(&self, t: f64) -> [(&Slice, f64, f64); 2] {
        let after = self.slices.partition_point(|s| s.expiry < t);
        let near = &self.slices[after.saturating_sub(1)];
        let far = &self.slices[after.min(self.slices.len() - 1)];
        let gap = far.expiry - near.expiry;
        if gap == 0.0 {
            return [(near, t / near.expiry, 1.0 / near.expiry), (far, 0.0, 0.0)];
        }
        let share = (t - near.expiry) / gap;
        [(near, 1.0 - share, -1.0 / gap), (far, share, 1.0 / gap)]
    }

    fn point(&self, k: f64, t: f64) -> Point {
        let mut point = Point {
            w: 0.0,
            w_k: 0.0,
            w_kk: 0.0,
            w_t: 0.0,
        };
        for (slice, share, pace) in self.around(t) {
            let (w, w_k, w_kk) = slice.svi.total_variance(k);
            point.w += share * w;
            point.w_k += share * w_k;
            point.w_kk += share * w_kk;
            point.w_t += pace * w;
        }
        point
    }

    /// The share price today.
    pub fn spot(&self) -> f64 {
        self.curve.spot()
    }

    /// The forward price at any expiry.
    pub fn forward(&self, expiry: f64) -> Result<f64> {
        let forward = self.curve.at(expiry).forward(expiry);
        // Extreme rates can carry it out of range.
        positive("forward price", forward)?;
        Ok(forward)
    }

    /// The logarithm of a level over the forward price.
    fn moneyness(&self, level: f64, time: f64) -> Result<f64> {
        Ok((level / self.forward(time)?).ln())
    }

    /// Implied volatility at a strike and expiry.
    pub fn vol(&self, strike: f64, expiry: f64) -> Result<f64> {
        positive("strike", strike)?;
        positive("expiry", expiry)?;
        let k = self.moneyness(strike, expiry)?;
        Ok((self.point(k, expiry).w / expiry).sqrt())
    }

    /// The market for one option, with the volatility of its strike and expiry.
    pub fn market(&self, strike: f64, expiry: f64) -> Result<Market> {
        let vol = self.vol(strike, expiry)?;
        Ok(self.curve.at(expiry).with_vol(vol))
    }

    /// The price of a European option with any strike and expiry, quoted or not.
    pub fn price(&self, o: &Vanilla) -> Result<f64> {
        black_scholes::price(&self.market(o.strike, o.expiry)?, o)
    }

    /// The volatility that options of all strikes expect together until some time from
    /// now, by whatever path the share gets there. India VIX and the VIX estimate it
    /// from the quoted strikes alone; see [`vol_index`](crate::vol_index).
    ///
    /// The curves fill the gaps between the strikes. Beyond the last ones, total
    /// variance goes on in a straight line. Between two expiries, the expected
    /// variance adds up at a steady pace. Before the first one and after the last one,
    /// the expected volatility stays the same.
    pub fn expected_vol(&self, time: f64) -> Result<f64> {
        positive("time", time)?;
        let mut total = 0.0;
        for (slice, share, _) in self.around(time) {
            if share > 0.0 {
                total += share * slice.expected_variance()?;
            }
        }
        Ok((total / time).sqrt())
    }

    /// The chance that the share ends below a level, as the prices of options
    /// imply it.
    ///
    /// A bet that pays 1 below the level is the limit of a narrow put spread, so
    /// the puts around the level price it (Breeden and Litzenberger 1978). The
    /// second term is what the slope of the volatility curve adds:
    ///
    /// ```text
    /// P(S < K) = N(-d2) + n(d2) w'(k) / (2 √w)
    /// ```
    ///
    /// This is the chance in a world where nobody asks for a reward for taking
    /// risk. It is not a forecast.
    pub fn chance_below(&self, level: f64, expiry: f64) -> Result<f64> {
        positive("level", level)?;
        positive("expiry", expiry)?;
        let k = self.moneyness(level, expiry)?;
        Ok(self.point(k, expiry).chance_below(k))
    }

    /// The level that the share ends below with a given chance: the median for
    /// 0.5. The opposite of [`chance_below`](Self::chance_below).
    pub fn quantile(&self, chance: f64, expiry: f64) -> Result<f64> {
        positive("expiry", expiry)?;
        if !(chance > 0.0 && chance < 1.0) {
            return Err(invalid("chance", chance, "between 0 and 1"));
        }
        let forward = self.forward(expiry)?;
        let below = |k: f64| self.point(k, expiry).chance_below(k) < chance;
        let mut reach = self.point(0.0, expiry).w.sqrt();
        let (mut low, mut high) = (-reach, reach);
        for _ in 0..60 {
            match (below(low), below(high)) {
                (true, false) => break,
                (false, _) => low -= reach,
                (true, true) => high += reach,
            }
            reach *= 1.5;
        }
        for _ in 0..100 {
            let middle = 0.5 * (low + high);
            if below(middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        Ok(forward * high.exp())
    }

    /// How the chances are spread over the final share price: the chance per unit
    /// of price around a level. Below zero where the curve has a butterfly
    /// arbitrage.
    pub fn density(&self, level: f64, expiry: f64) -> Result<f64> {
        positive("level", level)?;
        positive("expiry", expiry)?;
        let k = self.moneyness(level, expiry)?;
        let p = self.point(k, expiry);
        Ok(p.density(k) * norm_pdf(p.d2(k)) / (p.w.sqrt() * level))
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
            let strike = |k: f64| self.curve.at(t).forward(t) * k.exp();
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
        let m = self.curve.at(o.expiry);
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
        let forward = surface.forward(time)?;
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
