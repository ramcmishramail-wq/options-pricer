//! American options priced from their exercise boundary.

use options_pricer::american::{self, American};
use options_pricer::finite_difference::{self, Grid};
use options_pricer::rng::Rng;
use options_pricer::{black_scholes, Market, OptionKind, Style, Vanilla};

fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: got {got}, want {want}");
}

const KINDS: [OptionKind; 2] = [OptionKind::Call, OptionKind::Put];

#[test]
fn a_very_long_option_approaches_the_perpetual_one() {
    // Merton (1973): without an expiry the boundary is a constant level, and
    // the price has a closed form.
    let (rate, dividend, vol) = (0.10, 0.08, 0.25);
    let m = Market::new(100.0, rate, dividend, vol);
    let var = vol * vol;
    let drift = (rate - dividend) / var - 0.5;
    let root = (drift * drift + 2.0 * rate / var).sqrt();
    for kind in KINDS {
        let power = -drift + kind.sign() * root;
        let level = 100.0 * power / (power - 1.0);
        let price = kind.sign() * (level - 100.0) * (100.0 / level).powf(power);
        let o = Vanilla {
            kind,
            strike: 100.0,
            expiry: 300.0,
        };
        let long = American::new(&m, &o).unwrap();
        close(long.at(100.0).unwrap().price, price, 2e-4, "price");
        close(
            long.boundary(300.0).unwrap(),
            level,
            1e-3 * level,
            "boundary",
        );
    }
}

#[test]
fn holding_and_exercising_are_worth_the_same_at_the_boundary() {
    let m = Market::new(100.0, 0.04, 0.05, 0.3);
    for kind in KINDS {
        let o = Vanilla {
            kind,
            strike: 100.0,
            expiry: 0.8,
        };
        let option = American::new(&m, &o).unwrap();
        let edge = option.boundary(0.8).unwrap();
        // A step to the side where the option is held, and one to the other.
        let held = option.at(edge * (1.0 - kind.sign() * 1e-6)).unwrap();
        let gone = option.at(edge * (1.0 + kind.sign() * 1e-6)).unwrap();
        close(held.price, o.payoff(edge), 1e-3, "price");
        close(held.delta, kind.sign(), 1e-4, "delta");
        assert!(held.gamma > 0.0);
        assert_eq!(gone.price, o.payoff(edge * (1.0 + kind.sign() * 1e-6)));
        assert_eq!((gone.delta, gone.gamma), (kind.sign(), 0.0));
    }
}

#[test]
fn the_boundary_matches_the_grid() {
    let m = Market::new(100.0, 0.06, 0.02, 0.25);
    for kind in KINDS {
        let o = Vanilla {
            kind,
            strike: 100.0,
            expiry: 1.0,
        };
        let option = American::new(&m, &o).unwrap();
        let fine = Grid {
            space: 4000,
            time: 1000,
        };
        let grid = finite_difference::solve(&m, &o, Style::American, fine).unwrap();
        let late = |p: &&finite_difference::BoundaryPoint| p.time_left > 0.05;
        let points: Vec<_> = grid.exercise_boundary.iter().filter(late).collect();
        assert!(points.len() > 500);
        for p in points {
            let ours = option.boundary(p.time_left).unwrap();
            close(ours, p.spot, 1e-3 * p.spot, "boundary");
        }
    }
}

#[test]
fn greeks_match_differences() {
    let m = Market::new(95.0, 0.05, 0.03, 0.28);
    for kind in KINDS {
        let o = Vanilla {
            kind,
            strike: 100.0,
            expiry: 0.6,
        };
        let g = american::greeks(&m, &o).unwrap();
        let at = |spot: f64, vol: f64, rate: f64, dt: f64| {
            let expiry = o.expiry - dt;
            let m = Market::new(spot, rate, m.dividend, vol);
            american::price(&m, &Vanilla { expiry, ..o }).unwrap()
        };
        let slope = |f: &dyn Fn(f64) -> f64, h: f64| (f(h) - f(-h)) / (2.0 * h);
        let bend = |f: &dyn Fn(f64) -> f64, h: f64| (f(h) - 2.0 * f(0.0) + f(-h)) / (h * h);
        let (s, v, r) = (m.spot, m.vol, m.rate);
        let delta = |h: f64, dv: f64, dt: f64| at(s + h, v + dv, r, dt);
        let checks = [
            ("delta", g.delta, slope(&|h| at(s + h, v, r, 0.0), 0.05)),
            ("gamma", g.gamma, bend(&|h| at(s + h, v, r, 0.0), 0.05)),
            ("vega", g.vega, slope(&|h| at(s, v + h, r, 0.0), 1e-3)),
            ("theta", g.theta, slope(&|h| at(s, v, r, h), 1e-3)),
            ("rho", g.rho, slope(&|h| at(s, v, r + h, 0.0), 1e-4)),
            (
                "vanna",
                g.vanna,
                slope(&|dv| slope(&|h| delta(h, dv, 0.0), 0.05), 1e-3),
            ),
            ("volga", g.volga, bend(&|h| at(s, v + h, r, 0.0), 2e-3)),
            (
                "charm",
                g.charm,
                slope(&|dt| slope(&|h| delta(h, 0.0, dt), 0.05), 1e-3),
            ),
        ];
        for (name, got, want) in checks {
            close(got, want, 1e-4 * want.abs().max(0.1), name);
        }
    }
}

#[test]
fn without_early_exercise_it_is_the_european_option() {
    // A call without dividends, and a put without interest.
    for (m, o) in [
        (Market::new(100.0, 0.05, 0.0, 0.3), Vanilla::call(95.0, 1.0)),
        (Market::new(100.0, 0.0, 0.02, 0.3), Vanilla::put(95.0, 1.0)),
        (Market::new(100.0, -0.01, 0.0, 0.3), Vanilla::put(95.0, 1.0)),
    ] {
        assert!(American::new(&m, &o).unwrap().boundary(1.0).is_none());
        let european = black_scholes::price(&m, &o).unwrap();
        close(american::price(&m, &o).unwrap(), european, 1e-12, "price");
        let (a, e) = (
            american::greeks(&m, &o).unwrap(),
            black_scholes::greeks(&m, &o).unwrap(),
        );
        close(a.vega, e.vega, 1e-4 * e.vega, "vega");
        close(a.charm, e.charm, 1e-4, "charm");
    }
}

#[test]
fn an_option_past_its_boundary_is_worth_its_payoff() {
    let m = Market::new(60.0, 0.05, 0.0, 0.2);
    let o = Vanilla::put(100.0, 1.0);
    assert_eq!(american::price(&m, &o).unwrap(), 40.0);
    let g = american::greeks(&m, &o).unwrap();
    assert_eq!((g.delta, g.gamma, g.vega, g.theta), (-1.0, 0.0, 0.0, 0.0));
}

#[test]
fn extreme_inputs_give_possible_prices() {
    let mut rng = Rng::new(5);
    let mut between = |low: f64, high: f64| (low.ln() + rng.uniform() * (high / low).ln()).exp();
    for i in 0..3000 {
        let (vol, expiry) = (between(0.005, 3.0), between(1e-4, 40.0));
        let (rate, dividend) = match i % 4 {
            0 => (between(1e-4, 0.5), 0.0),
            1 => (0.0, between(1e-4, 0.5)),
            _ => (between(1e-3, 0.3), between(1e-3, 0.3)),
        };
        let width = 2.0 * (vol * expiry.sqrt()).min(1.5);
        let m = Market::new(100.0, rate, dividend, vol);
        let o = Vanilla {
            kind: KINDS[i / 4 % 2],
            strike: 100.0 * between((-width).exp(), width.exp()),
            expiry,
        };
        let price = american::price(&m, &o).unwrap();
        // Exercising on a date fixed in advance is one thing a holder can do.
        let fixed = (1..=20)
            .map(|k| {
                let expiry = expiry * (k as f64 / 20.0).powi(2);
                black_scholes::price(&m, &Vanilla { expiry, ..o }).unwrap()
            })
            .fold(o.payoff(100.0), f64::max);
        let ceiling = match o.kind {
            OptionKind::Call => 100.0,
            OptionKind::Put => o.strike,
        };
        assert!(
            price >= fixed - 1e-9 && price <= ceiling + 1e-9,
            "{price} is not between {fixed} and {ceiling} for {m:?} {o:?}"
        );
    }
}

#[test]
fn impossible_inputs_are_refused() {
    let m = Market::new(100.0, 0.05, 0.02, 0.2);
    let o = Vanilla::put(100.0, 1.0);
    assert!(American::new(&m.with_vol(0.0), &o).is_err());
    assert!(American::new(&m.with_vol(f64::NAN), &o).is_err());
    assert!(American::new(&m, &Vanilla::put(100.0, 0.0)).is_err());
    assert!(American::new(&m, &Vanilla::put(-1.0, 1.0)).is_err());
    assert!(American::new(&m, &o).unwrap().at(0.0).is_err());
    // It pays to exercise between two spots, not beyond one.
    let negative = Market::new(100.0, -0.01, -0.03, 0.2);
    let error = american::price(&negative, &o).unwrap_err().to_string();
    assert!(error.contains("a tree has no such limit"), "{error}");
}
