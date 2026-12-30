//! American options priced from their early-exercise boundary, in the manner of
//! Andersen, Lake and Offengenden (2016). Usually right to about ten digits.
//!
//! An American put is worth the European one, plus the interest earned and less
//! the dividends lost by exercising it below the boundary. At the boundary the
//! option is worth exactly its payoff, which gives an equation for the boundary
//! itself. Here that curve is a polynomial in the square root of the time left,
//! and Newton's method finds it. A call is the mirror image of a put: the spot
//! and strike change places, and so do the interest rate and dividend yield.

use crate::black_scholes::{self, Greeks};
use crate::math::{gauss_legendre, norm_cdf, norm_pdf, solve};
use crate::tree::GridResult;
use crate::types::{invalid, positive, Market, OptionKind, PricingError, Result, Style, Vanilla};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::sync::OnceLock;

/// Moments, besides expiry itself, at which the boundary is solved for.
const NODES: usize = 16;
/// Points in each integral.
const POINTS: usize = 24;

/// An American option whose exercise boundary has been found, ready to be
/// valued at any spot.
///
/// ```
/// use options_pricer::{american::American, Market, Vanilla};
/// let market = Market::new(36.0, 0.06, 0.0, 0.20);
/// let put = American::new(&market, &Vanilla::put(40.0, 1.0))?;
/// assert!((put.at(36.0)?.price - 4.486674).abs() < 1e-6);
/// // Exercise at once if the spot falls this low.
/// assert!((put.boundary(1.0).unwrap() - 32.9147).abs() < 1e-4);
/// # Ok::<(), options_pricer::PricingError>(())
/// ```
#[derive(Debug, Clone)]
pub struct American {
    market: Market,
    option: Vanilla,
    put: UnitPut,
    /// `None` when it never pays to exercise early.
    curve: Option<Curve>,
}

impl American {
    /// Finds the exercise boundary, which does not depend on the spot in `m`.
    pub fn new(m: &Market, o: &Vanilla) -> Result<Self> {
        m.validate()?;
        o.validate()?;
        positive("vol", m.vol)?;
        positive("expiry", o.expiry)?;
        let (rate, dividend) = match o.kind {
            OptionKind::Put => (m.rate, m.dividend),
            OptionKind::Call => (m.dividend, m.rate),
        };
        if rate < 0.0 && dividend < rate {
            // It then pays to exercise between two boundaries, not beyond one.
            return Err(match o.kind {
                OptionKind::Put => invalid(
                    "rate (American put)",
                    rate,
                    "zero or above, or no higher than the dividend (a tree has no such limit)",
                ),
                OptionKind::Call => invalid(
                    "dividend (American call)",
                    rate,
                    "zero or above, or no higher than the rate (a tree has no such limit)",
                ),
            });
        }
        let put = UnitPut {
            rate,
            dividend,
            vol: m.vol,
            expiry: o.expiry,
        };
        let never = rate <= 0.0 && dividend >= rate;
        Ok(American {
            market: *m,
            option: *o,
            put,
            curve: if never { None } else { Some(put.boundary()?) },
        })
    }

    /// Price, delta, gamma and theta at `spot`.
    pub fn at(&self, spot: f64) -> Result<GridResult> {
        positive("spot", spot)?;
        let Vanilla { kind, strike, .. } = self.option;
        let payoff = self.option.payoff(spot);
        let x = match kind {
            OptionKind::Put => spot / strike,
            OptionKind::Call => strike / spot,
        };
        let Some((v, d, g)) = self.put.value(self.curve.as_ref(), x)? else {
            return Ok(GridResult {
                price: payoff,
                delta: kind.sign(),
                gamma: 0.0,
                theta: 0.0,
            });
        };
        let (price, delta, gamma) = match kind {
            OptionKind::Put => (strike * v, d, g / strike),
            OptionKind::Call => (spot * v, v - x * d, x * x * g / spot),
        };
        Ok(GridResult::from_equation(
            &self.market.with_spot(spot),
            &self.option,
            Style::American,
            price.max(payoff),
            delta,
            gamma,
        ))
    }

    /// The spot at which to exercise with `time_left` years to go: at or below
    /// it for a put, at or above it for a call. `None` if that never pays.
    pub fn boundary(&self, time_left: f64) -> Option<f64> {
        let root = time_left.clamp(0.0, self.option.expiry).sqrt();
        let level = self.curve.as_ref()?.log_level(root).exp();
        Some(match self.option.kind {
            OptionKind::Put => self.option.strike * level,
            OptionKind::Call => self.option.strike / level,
        })
    }
}

/// Price of an American option.
pub fn price(m: &Market, o: &Vanilla) -> Result<f64> {
    Ok(American::new(m, o)?.at(m.spot)?.price)
}

/// Greeks of an American option. Once it should be exercised, only delta is
/// left.
pub fn greeks(m: &Market, o: &Vanilla) -> Result<Greeks> {
    let now = American::new(m, o)?.at(m.spot)?;
    if now.price <= o.payoff(m.spot) {
        return Ok(Greeks {
            delta: now.delta,
            ..Greeks::default()
        });
    }
    let bumped = |dv: f64, dr: f64, dt: f64| {
        let m = Market {
            vol: m.vol + dv,
            rate: m.rate + dr,
            ..*m
        };
        let expiry = o.expiry + dt;
        American::new(&m, &Vanilla { expiry, ..*o })?.at(m.spot)
    };
    let (dv, dr, dt) = (1e-3 * m.vol, 1e-5, 1e-3 * o.expiry);
    let (calmer, wilder) = (bumped(-dv, 0.0, 0.0)?, bumped(dv, 0.0, 0.0)?);
    let (sooner, later) = (bumped(0.0, 0.0, -dt)?, bumped(0.0, 0.0, dt)?);
    let dearer = bumped(0.0, dr, 0.0)?;
    // A slightly lower rate can need two boundaries, which `new` refuses.
    let rho = match bumped(0.0, -dr, 0.0) {
        Ok(cheaper) => (dearer.price - cheaper.price) / (2.0 * dr),
        Err(_) => (dearer.price - now.price) / dr,
    };
    Ok(Greeks {
        delta: now.delta,
        gamma: now.gamma,
        vega: (wilder.price - calmer.price) / (2.0 * dv),
        theta: now.theta,
        rho,
        vanna: (wilder.delta - calmer.delta) / (2.0 * dv),
        volga: (wilder.price - 2.0 * now.price + calmer.price) / (dv * dv),
        charm: (sooner.delta - later.delta) / (2.0 * dt),
    })
}

/// A put with a strike of 1.
#[derive(Debug, Clone, Copy)]
struct UnitPut {
    rate: f64,
    dividend: f64,
    vol: f64,
    expiry: f64,
}

/// The boundary of a [`UnitPut`], as its logarithm.
///
/// Near expiry it drops too steeply for a polynomial. The square of the drop
/// does not, so that is what the nodes hold.
#[derive(Debug, Clone)]
struct Curve {
    /// Square root of the time to expiry.
    span: f64,
    /// The boundary an instant before expiry.
    start: f64,
    squared_drops: [f64; NODES],
}

impl Curve {
    fn log_level(&self, root: f64) -> f64 {
        let square = dot(&interpolation(root / self.span), &self.squared_drops);
        self.start - square.max(0.0).sqrt()
    }
}

/// What the nodes and integrals have in common for every option.
struct Tables {
    /// The nodes, as a fraction of √expiry. The one at zero is left out: there
    /// the drop is zero.
    roots: [f64; NODES],
    rule: Vec<(f64, f64)>,
    /// Sine, cosine and weight of each point of the boundary's integrals.
    angles: Vec<(f64, f64, f64)>,
    /// For each node and each point, the weights that interpolate there.
    rows: Vec<Vec<[f64; NODES]>>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let rule = gauss_legendre(POINTS);
        let angles: Vec<_> = rule
            .iter()
            .map(|&(y, w)| angle(y, w, 0.0, FRAC_PI_2))
            .collect();
        let roots = std::array::from_fn(node);
        let row = |root: f64| angles.iter().map(|a| interpolation(root * a.1)).collect();
        let rows = roots.iter().map(|&root| row(root)).collect();
        Tables {
            roots,
            rule,
            angles,
            rows,
        }
    })
}

/// The Chebyshev points, from 1 down to 0.
fn node(i: usize) -> f64 {
    0.5 * (1.0 + (PI * i as f64 / NODES as f64).cos())
}

/// Weights of the nodes in the polynomial's value at `x`, by the barycentric
/// formula.
fn interpolation(x: f64) -> [f64; NODES] {
    let mut weights = [0.0; NODES];
    let mut total = 0.0;
    for i in 0..=NODES {
        let gap = x - node(i);
        if gap == 0.0 {
            weights = [0.0; NODES];
            if i < NODES {
                weights[i] = 1.0;
            }
            return weights;
        }
        let end = if i == 0 || i == NODES { 0.5 } else { 1.0 };
        let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
        let w = sign * end / gap;
        total += w;
        if i < NODES {
            weights[i] = w;
        }
    }
    weights.map(|w| w / total)
}

fn dot(a: &[f64; NODES], b: &[f64; NODES]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Largest size of any element. A NaN counts as infinite.
fn largest(values: &[f64; NODES]) -> f64 {
    values.iter().fold(0.0, |most: f64, v| {
        if v.is_nan() {
            f64::INFINITY
        } else {
            most.max(v.abs())
        }
    })
}

/// The integrals run over the time `s` since exercise began to matter, out of
/// `t`. With `s = t sin²θ`, both √s and √(t - s) are smooth in θ, and a few
/// points suffice. Gives sin θ, cos θ and the weight of ds / t for the point
/// `y` of a rule on [-1, 1] stretched from `low` to `high`.
fn angle(y: f64, weight: f64, low: f64, high: f64) -> (f64, f64, f64) {
    let half = 0.5 * (high - low);
    let (sin, cos) = (low + half * (y + 1.0)).sin_cos();
    (sin, cos, half * weight * 2.0 * sin * cos)
}

impl UnitPut {
    /// Solves for the boundary.
    ///
    /// Value matching says that at the boundary b, with τ left,
    ///
    /// ```text
    /// b = N / D
    /// N = exp(-rτ) Φ(d₋(τ, b)) + r ∫ exp(-rs) Φ(d₋(s, b / b(τ - s))) ds
    /// D = exp(-qτ) Φ(d₊(τ, b)) + q ∫ exp(-qs) Φ(d₊(s, b / b(τ - s))) ds
    /// ```
    ///
    /// Newton's method solves the logarithm of this at every node at once. A
    /// step that makes matters worse is halved until it does not.
    fn boundary(&self) -> Result<Curve> {
        let span = self.expiry.sqrt();
        let start = if self.dividend > self.rate {
            (self.rate / self.dividend).ln()
        } else {
            0.0
        };
        // How far the boundary has dropped from `start`, in logarithms.
        let mut drops = tables().roots.map(|root| self.guess(span * root, start));
        let (mut misses, mut slopes) = self.mismatch(span, start, &drops);
        for _ in 0..50 {
            let step = solve(slopes, misses).ok_or(NO_CONVERGENCE)?;
            // A drop is positive, so one that has to shrink is divided instead.
            let moved = |scale: f64| {
                std::array::from_fn(|i| match (drops[i], scale * step[i]) {
                    (d, s) if s > 0.0 => d + s,
                    (d, s) => d * d / (d - s),
                })
            };
            // Each step squares the error, so after one this small only
            // rounding is left.
            if largest(&step) < 1e-8 {
                return Ok(Curve {
                    span,
                    start,
                    squared_drops: moved(1.0).map(|d: f64| d * d),
                });
            }
            let better = (0..30).find_map(|halvings| {
                let next = moved(0.5f64.powi(halvings));
                let (m, s) = self.mismatch(span, start, &next);
                (largest(&m) < largest(&misses)).then_some((next, m, s))
            });
            (drops, misses, slopes) = better.ok_or(NO_CONVERGENCE)?;
        }
        Err(NO_CONVERGENCE)
    }

    /// How far each node is from solving its equation, and minus the change in
    /// that as each drop grows.
    fn mismatch(
        &self,
        span: f64,
        start: f64,
        drops: &[f64; NODES],
    ) -> ([f64; NODES], [[f64; NODES]; NODES]) {
        let (r, q) = (self.rate, self.dividend);
        let tables = tables();
        let squares = drops.map(|d| d * d);
        let mut misses = [0.0; NODES];
        let mut slopes = [[0.0; NODES]; NODES];
        for i in 0..NODES {
            let t = (span * tables.roots[i]).powi(2);
            let sd = self.vol * span * tables.roots[i];
            let level = start - drops[i];
            let d = (level + (r - q) * t) / sd - 0.5 * sd;
            let (a, b) = ((-r * t).exp(), (-q * t).exp());
            let (mut n, mut own_n) = (a * norm_cdf(d), a * norm_pdf(d) / sd);
            let (mut m, mut own_m) = (b * norm_cdf(d + sd), b * norm_pdf(d + sd) / sd);
            // How N and D respond to the drop at each point of the integral.
            let mut pulls = [(0.0, 0.0); POINTS];
            for (k, &(sin, _, weight)) in tables.angles.iter().enumerate() {
                let drop = dot(&tables.rows[i][k], &squares).max(0.0).sqrt();
                let s = t * sin * sin;
                let sd = sd * sin;
                let d = (drop - drops[i] + (r - q) * s) / sd - 0.5 * sd;
                let a = r * (-r * s).exp() * weight * t;
                let b = q * (-q * s).exp() * weight * t;
                n += a * norm_cdf(d);
                m += b * norm_cdf(d + sd);
                let (pull_n, pull_m) = (a * norm_pdf(d) / sd, b * norm_pdf(d + sd) / sd);
                own_n += pull_n;
                own_m += pull_m;
                if drop > 0.0 {
                    pulls[k] = (pull_n / drop, pull_m / drop);
                }
            }
            misses[i] = (n / m).ln() - level;
            for (row, (pull_n, pull_m)) in tables.rows[i].iter().zip(pulls) {
                let pull = pull_n / n - pull_m / m;
                for j in 0..NODES {
                    slopes[i][j] -= pull * row[j] * drops[j];
                }
            }
            slopes[i][i] += own_n / n - own_m / m - 1.0;
        }
        (misses, slopes)
    }

    /// A first guess at the boundary's drop: its known behaviour close to
    /// expiry, bending towards the level for a put that never expires.
    fn guess(&self, root: f64, start: f64) -> f64 {
        let (r, q, var, t) = (self.rate, self.dividend, self.vol * self.vol, root * root);
        let steep = 2.0 * (1.0 + 0.14 / (r.max(q) * t)).ln();
        let bend = (1.0 + 0.04 * var / ((r - q).powi(2) * t)).ln();
        let early = self.vol * root * steep.min(bend).max(0.816).sqrt();
        let a = (r - q) / var - 0.5;
        let power = a + (a * a + 2.0 * r / var).sqrt();
        // Infinite when the rate is zero.
        let furthest = start - (power / (1.0 + power)).ln();
        early / (1.0 + early / furthest)
    }

    /// Value, delta and gamma at spot `x`, or `None` if the put should be
    /// exercised there.
    fn value(&self, curve: Option<&Curve>, x: f64) -> Result<Option<(f64, f64, f64)>> {
        let UnitPut {
            rate: r,
            dividend: q,
            vol,
            expiry,
        } = *self;
        let m = Market::new(x, r, q, vol);
        let o = Vanilla::put(1.0, expiry);
        let european = black_scholes::greeks(&m, &o)?;
        let (mut v, mut delta, mut gamma) = (
            black_scholes::price(&m, &o)?,
            european.delta,
            european.gamma,
        );
        let Some(curve) = curve else {
            return Ok(Some((v, delta, gamma)));
        };
        let log_x = x.ln();
        let above = log_x - curve.log_level(curve.span);
        if above <= 0.0 {
            return Ok(None);
        }
        // Just above the boundary the integrand changes quickly at first, so
        // the integral is split into pieces that grow fourfold. A strong drift
        // or a large spread makes a step further on, which limits their size.
        let spread = vol * curve.span;
        let widest = 8.0 / (spread + (r - q).abs() * curve.span / vol);
        let mut low = 0.0;
        let mut high = above / spread;
        while low < FRAC_PI_2 {
            high = high.min(low + widest);
            if high > FRAC_PI_4 && low + widest > FRAC_PI_2 {
                high = FRAC_PI_2;
            }
            for &(y, w) in &tables().rule {
                let (sin, cos, weight) = angle(y, w, low, high);
                let s = expiry * sin * sin;
                let sd = vol * curve.span * sin;
                let d = (log_x - curve.log_level(curve.span * cos) + (r - q) * s) / sd - 0.5 * sd;
                let a = r * (-r * s).exp() * weight * expiry;
                let b = q * (-q * s).exp() * weight * expiry;
                let (pdf_a, pdf_b) = (a * norm_pdf(d) / sd, b * norm_pdf(d + sd) / sd);
                v += a * norm_cdf(-d) - x * b * norm_cdf(-d - sd);
                delta += pdf_b - pdf_a / x - b * norm_cdf(-d - sd);
                gamma += pdf_a * (1.0 + d / sd) / (x * x) + pdf_b * (1.0 - (d + sd) / sd) / x;
            }
            low = high;
            high *= 4.0;
        }
        Ok(Some((v, delta, gamma)))
    }
}

const NO_CONVERGENCE: PricingError = PricingError::NoConvergence {
    method: "American exercise boundary",
};
