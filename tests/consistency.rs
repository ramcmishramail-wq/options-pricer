//! Independent methods must agree, and prices must obey the relations that
//! hold whatever the inputs.

use options_pricer::american;
use options_pricer::asian::{self, Asian, Averaging};
use options_pricer::barrier::{self, Barrier, BarrierType};
use options_pricer::black_scholes::{self, digital, DigitalPayout};
use options_pricer::finite_difference::{self, Grid};
use options_pricer::heston::{self, VolQuote};
use options_pricer::implied_vol;
use options_pricer::math::norm_pdf;
use options_pricer::monte_carlo;
use options_pricer::rng::Rng;
use options_pricer::strategy::{Instrument, Leg, Strategy};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    HestonParams, Market, McConfig, McResult, OptionKind, PricingError, Style, Vanilla,
};

fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: got {got}, want {want}");
}

fn within_error(mc: McResult, want: f64, what: &str) {
    let z = (mc.price - want) / mc.std_error;
    assert!(z.abs() < 4.0, "{what}: {mc:?} is {z:.1} errors from {want}");
}

const KINDS: [OptionKind; 2] = [OptionKind::Call, OptionKind::Put];

/// Random but repeatable markets and contracts.
fn cases(n: usize) -> Vec<(Market, Vanilla)> {
    let mut rng = Rng::new(2024);
    let mut between = move |lo: f64, hi: f64| lo + (hi - lo) * rng.uniform();
    (0..n)
        .map(|i| {
            let m = Market::new(
                between(50.0, 150.0),
                between(-0.02, 0.10),
                between(-0.01, 0.08),
                between(0.08, 0.80),
            );
            let o = Vanilla {
                kind: KINDS[i % 2],
                strike: between(60.0, 140.0),
                expiry: between(0.05, 3.0),
            };
            (m, o)
        })
        .collect()
}

#[test]
fn put_call_parity() {
    for (m, o) in cases(500) {
        let call = black_scholes::price(&m, &Vanilla::call(o.strike, o.expiry)).unwrap();
        let put = black_scholes::price(&m, &Vanilla::put(o.strike, o.expiry)).unwrap();
        let forward = m.discount(o.expiry) * (m.forward(o.expiry) - o.strike);
        close(call - put, forward, 1e-11, "parity");
    }
}

#[test]
fn greeks_match_finite_differences() {
    for (m, o) in cases(200) {
        let g = black_scholes::greeks(&m, &o).unwrap();
        let v = |m: Market, o: Vanilla| black_scholes::price(&m, &o).unwrap();
        let d = |m: Market, o: Vanilla| black_scholes::greeks(&m, &o).unwrap().delta;
        let rate = |r: f64| Market { rate: r, ..m };
        let expiry = |t: f64| Vanilla { expiry: t, ..o };
        let slope = |f: &dyn Fn(f64) -> f64, x: f64, h: f64| (f(x + h) - f(x - h)) / (2.0 * h);

        let checks = [
            (
                "delta",
                g.delta,
                slope(&|s| v(m.with_spot(s), o), m.spot, 1e-3),
            ),
            (
                "gamma",
                g.gamma,
                slope(&|s| d(m.with_spot(s), o), m.spot, 1e-3),
            ),
            ("vega", g.vega, slope(&|x| v(m.with_vol(x), o), m.vol, 1e-5)),
            (
                "theta",
                g.theta,
                -slope(&|t| v(m, expiry(t)), o.expiry, 1e-5),
            ),
            ("rho", g.rho, slope(&|r| v(rate(r), o), m.rate, 1e-5)),
            (
                "vanna",
                g.vanna,
                slope(&|x| d(m.with_vol(x), o), m.vol, 1e-5),
            ),
            (
                "volga",
                g.volga,
                slope(
                    &|x| black_scholes::greeks(&m.with_vol(x), &o).unwrap().vega,
                    m.vol,
                    1e-5,
                ),
            ),
            (
                "charm",
                g.charm,
                -slope(&|t| d(m, expiry(t)), o.expiry, 1e-5),
            ),
        ];
        for (name, exact, numeric) in checks {
            close(exact, numeric, 1e-5 * exact.abs().max(1.0), name);
        }
    }
}

#[test]
fn trees_and_grid_match_the_closed_form() {
    for (m, o) in cases(60) {
        let exact = black_scholes::price(&m, &o).unwrap();
        let g = black_scholes::greeks(&m, &o).unwrap();
        let european = Style::European;
        let lr = tree::price(&m, &o, european, TreeKind::LeisenReimer, 501).unwrap();
        let crr = tree::price(&m, &o, european, TreeKind::CoxRossRubinstein, 1000).unwrap();
        let fd = finite_difference::price(&m, &o, european, Grid::default()).unwrap();
        close(lr.price, exact, 5e-4, "Leisen-Reimer");
        close(crr.price, exact, 3e-2, "Cox-Ross-Rubinstein");
        close(fd.price, exact, 3e-3, "finite differences");
        for (r, name) in [(lr, "tree"), (fd, "grid")] {
            close(r.delta, g.delta, 5e-3, name);
            close(r.gamma, g.gamma, 2e-2 * g.gamma + 1e-5, name);
        }
        close(fd.theta, g.theta, 2e-2 * g.theta.abs() + 1e-2, "theta");
    }
}

#[test]
fn leisen_reimer_converges_quadratically() {
    let m = Market::new(100.0, 0.05, 0.02, 0.25);
    let o = Vanilla::call(105.0, 1.0);
    let exact = black_scholes::price(&m, &o).unwrap();
    let error = |n| {
        let r = tree::price(&m, &o, Style::European, TreeKind::LeisenReimer, n).unwrap();
        (r.price - exact).abs()
    };
    let ratio = error(51) / error(201);
    assert!(ratio > 12.0, "error fell only {ratio:.1}x for 4x the steps");
}

#[test]
fn american_prices() {
    for (m, o) in cases(40) {
        // The grid needs a single exercise boundary.
        let m = Market {
            rate: m.rate.max(0.0),
            dividend: m.dividend.max(0.0),
            ..m
        };
        let european = black_scholes::price(&m, &o).unwrap();
        let lr = tree::price(&m, &o, Style::American, TreeKind::LeisenReimer, 1001).unwrap();
        let fd = finite_difference::price(&m, &o, Style::American, Grid::default()).unwrap();
        close(lr.price, fd.price, 5e-3, "tree against grid");
        assert!(lr.price >= european - 1e-3 && lr.price >= o.payoff(m.spot) - 1e-12);
    }
    // Without dividends an American call is never exercised early.
    let m = Market::new(100.0, 0.05, 0.0, 0.3);
    let o = Vanilla::call(95.0, 1.0);
    let s = finite_difference::solve(&m, &o, Style::American, Grid::default()).unwrap();
    close(
        s.result.price,
        black_scholes::price(&m, &o).unwrap(),
        1e-3,
        "call without dividends",
    );
    assert!(s.exercise_boundary.is_empty());
}

#[test]
fn exercise_boundary_of_a_put() {
    let m = Market::new(40.0, 0.06, 0.0, 0.2);
    let o = Vanilla::put(40.0, 1.0);
    let s = finite_difference::solve(&m, &o, Style::American, Grid::default()).unwrap();
    let b = &s.exercise_boundary;
    assert!(b.len() > 300);
    // It starts near the strike and falls as more time is left, towards the
    // perpetual put's level K β / (1 + β) with β = 2r / σ².
    let beta = 2.0 * m.rate / (m.vol * m.vol);
    let perpetual = o.strike * beta / (1.0 + beta);
    assert!(b[0].spot > 39.0);
    assert!(b.windows(2).all(|w| w[1].spot <= w[0].spot + 0.02));
    assert!(b[b.len() - 1].spot > perpetual);
    // Exercising at the boundary must be worth exactly as much as holding.
    let last = b[b.len() - 1];
    let there = tree::price(
        &m.with_spot(last.spot + 0.05),
        &o,
        Style::American,
        TreeKind::LeisenReimer,
        2001,
    )
    .unwrap();
    close(there.price, o.payoff(last.spot + 0.05), 2e-3, "smooth fit");
}

#[test]
fn monte_carlo_european_and_american() {
    let m = Market::new(36.0, 0.06, 0.0, 0.2);
    let o = Vanilla::put(40.0, 1.0);
    let config = McConfig::default();
    let exact = black_scholes::price(&m, &o).unwrap();
    within_error(
        monte_carlo::european(&m, &o, &config).unwrap(),
        exact,
        "European",
    );

    // 50 exercise dates a year: 4.478 in Longstaff and Schwartz (2001). The
    // fitted rule is slightly worse than the best one, so allow a small gap.
    let mc = monte_carlo::american(&m, &o, &config).unwrap();
    assert!(mc.price < 4.478 + 4.0 * mc.std_error + 5e-4, "{mc:?}");
    assert!(mc.price > 4.478 - 0.02, "{mc:?}");
}

#[test]
fn monte_carlo_does_not_depend_on_threads() {
    let m = Market::new(100.0, 0.03, 0.0, 0.2);
    let o = Vanilla::put(100.0, 1.0);
    let run = |threads| {
        let config = McConfig {
            paths: 20_000,
            threads,
            ..McConfig::default()
        };
        monte_carlo::american(&m, &o, &config).unwrap()
    };
    assert_eq!(run(1), run(3));
}

#[test]
fn asian_options() {
    let m = Market::new(100.0, 0.05, 0.01, 0.3);
    let config = McConfig::default();
    for kind in KINDS {
        let mut a = Asian {
            option: Vanilla {
                kind,
                strike: 100.0,
                expiry: 1.0,
            },
            averaging: Averaging::Geometric,
            fixings: 12,
        };
        let exact = asian::geometric_price(&m, &a).unwrap();
        within_error(
            monte_carlo::asian(&m, &a, &config).unwrap(),
            exact,
            "geometric",
        );

        a.averaging = Averaging::Arithmetic;
        let arithmetic = monte_carlo::asian(&m, &a, &config).unwrap();
        // The arithmetic mean is never below the geometric one.
        match kind {
            OptionKind::Call => assert!(arithmetic.price > exact),
            OptionKind::Put => assert!(arithmetic.price < exact),
        }
        assert!(arithmetic.std_error < 2e-3, "weak control: {arithmetic:?}");

        // One fixing at expiry is an ordinary European option.
        a.fixings = 1;
        close(
            asian::geometric_price(&m, &a).unwrap(),
            black_scholes::price(&m, &a.option).unwrap(),
            1e-10,
            "single fixing",
        );
    }
}

#[test]
fn barrier_options() {
    use BarrierType::*;
    let m = Market::new(100.0, 0.05, 0.02, 0.25);
    for kind in KINDS {
        for strike in [85.0, 100.0, 120.0] {
            let option = Vanilla {
                kind,
                strike,
                expiry: 0.75,
            };
            for (inn, out, level) in [(DownIn, DownOut, 90.0), (UpIn, UpOut, 115.0)] {
                let make = |barrier, rebate| Barrier {
                    option,
                    barrier,
                    level,
                    rebate,
                };
                let p = |b: &Barrier| barrier::price(&m, b).unwrap();
                close(
                    p(&make(inn, 0.0)) + p(&make(out, 0.0)),
                    black_scholes::price(&m, &option).unwrap(),
                    1e-10,
                    "in plus out",
                );
                for barrier in [inn, out] {
                    let b = make(barrier, 2.0);
                    let config = McConfig {
                        paths: 40_000,
                        steps: 100,
                        ..McConfig::default()
                    };
                    let mc = monte_carlo::barrier(&m, &b, &config).unwrap();
                    within_error(mc, p(&b), &format!("{b:?}"));
                }
            }
        }
    }
}

#[test]
fn digitals_rebuild_the_vanilla() {
    for (m, o) in cases(100) {
        let asset = digital(&m, &o, DigitalPayout::Asset).unwrap();
        let cash = digital(&m, &o, DigitalPayout::Cash(o.strike)).unwrap();
        let vanilla = black_scholes::price(&m, &o).unwrap();
        close(o.kind.sign() * (asset - cash), vanilla, 1e-10, "digital");
    }
}

#[test]
fn implied_vol_round_trips() {
    for (m, o) in cases(2000) {
        let quote = black_scholes::price(&m, &o).unwrap();
        let intrinsic = black_scholes::price(&m.with_vol(0.0), &o).unwrap();
        // Time value lost in rounding cannot be recovered from the price.
        if quote - intrinsic < 1e-7 {
            continue;
        }
        let vol = implied_vol::european(&m, &o, quote).unwrap();
        close(vol, m.vol, 1e-7, "implied volatility");
    }
    // Far out of the money, where vega itself is tiny.
    let m = Market::new(100.0, 0.0, 0.0, 0.15);
    let o = Vanilla::put(40.0, 0.5);
    let quote = black_scholes::price(&m, &o).unwrap();
    assert!(quote < 1e-15);
    close(
        implied_vol::european(&m, &o, quote).unwrap(),
        0.15,
        1e-10,
        "far wing",
    );
}

#[test]
fn impossible_quotes_are_refused() {
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    let o = Vanilla::call(90.0, 1.0);
    for quote in [9.99, 10.0, 100.0, -1.0, f64::NAN] {
        let european = implied_vol::european(&m, &o, quote);
        assert!(
            matches!(european, Err(PricingError::NoImpliedVol { .. })),
            "{quote}"
        );
        let american = implied_vol::american(&m, &o, quote);
        assert!(
            matches!(american, Err(PricingError::NoImpliedVol { .. })),
            "{quote}"
        );
    }
}

#[test]
fn american_implied_vol_round_trips() {
    for vol in [0.05, 0.22, 0.9] {
        let m = Market::new(100.0, 0.06, 0.01, vol);
        let o = Vanilla::put(102.0, 0.7);
        let quote = american::price(&m, &o).unwrap();
        let found = implied_vol::american(&m, &o, quote).unwrap();
        close(found, vol, 1e-8, "American");
    }
    // With rates like these a put has two exercise boundaries, which only the
    // trees can price.
    let m = Market::new(100.0, -0.01, -0.03, 0.2);
    let o = Vanilla::put(100.0, 1.0);
    assert!(american::price(&m, &o).is_err());
    let quote = tree::price(&m, &o, Style::American, TreeKind::LeisenReimer, 1001).unwrap();
    let found = implied_vol::american(&m, &o, quote.price).unwrap();
    close(found, 0.2, 1e-8, "two boundaries");
}

const PARAMS: HestonParams = HestonParams {
    v0: 0.05,
    kappa: 1.8,
    theta: 0.06,
    xi: 0.7,
    rho: -0.65,
};

#[test]
fn heston_reduces_to_black_scholes() {
    // With a tiny vol of vol and v0 = theta the variance is constant.
    let p = HestonParams {
        v0: 0.04,
        theta: 0.04,
        xi: 1e-7,
        ..PARAMS
    };
    let m = Market::new(100.0, 0.03, 0.01, 0.2);
    for (strike, expiry) in [(70.0, 0.1), (100.0, 1.0), (150.0, 5.0)] {
        for kind in KINDS {
            let o = Vanilla {
                kind,
                strike,
                expiry,
            };
            let want = black_scholes::price(&m, &o).unwrap();
            close(heston::price(&m, &p, &o).unwrap(), want, 1e-6, "limit");
        }
    }
}

#[test]
fn heston_prices_are_sane_at_the_extremes() {
    // A call must lie between its payoff and the spot, and a butterfly cannot
    // have a negative price. The corners include tails that barely decay.
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    let mut priced = 0;
    for v0 in [1e-4, 1.0] {
        for theta in [1e-4, 1.0] {
            for kappa in [0.1, 20.0] {
                for xi in [0.01, 2.0] {
                    for rho in [-0.99, 0.0, 0.99] {
                        for expiry in [1.0 / 365.0, 0.5, 10.0] {
                            let p = HestonParams {
                                v0,
                                kappa,
                                theta,
                                xi,
                                rho,
                            };
                            let calls = [60.0, 80.0, 100.0, 120.0, 140.0].map(|strike| {
                                let c =
                                    heston::price(&m, &p, &Vanilla::call(strike, expiry)).unwrap();
                                let payoff = f64::max(100.0 - strike, 0.0);
                                assert!(c >= payoff - 1e-10 && c <= 100.0, "{p:?} {expiry}: {c}");
                                priced += 1;
                                c
                            });
                            for w in calls.windows(3) {
                                let butterfly = w[0] - 2.0 * w[1] + w[2];
                                assert!(butterfly > -1e-9, "{p:?} {expiry}: {butterfly}");
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(priced, 720);
}

#[test]
fn heston_simulation_matches_the_integral() {
    let m = Market::new(100.0, 0.03, 0.01, 0.0);
    // The second set breaks the Feller condition badly, so variance hits zero.
    let rough = HestonParams {
        v0: 0.04,
        kappa: 0.5,
        theta: 0.04,
        xi: 1.0,
        rho: -0.9,
    };
    let config = McConfig {
        paths: 200_000,
        steps: 100,
        ..McConfig::default()
    };
    for p in [PARAMS, rough] {
        for strike in [80.0, 100.0, 120.0] {
            let o = Vanilla::call(strike, 1.0);
            let exact = heston::price(&m, &p, &o).unwrap();
            let mc = heston::monte_carlo(&m, &p, &o, &config).unwrap();
            // Sampling error plus a small allowance for time stepping.
            close(
                mc.price,
                exact,
                4.0 * mc.std_error + 0.02,
                "Heston simulation",
            );
        }
    }
}

#[test]
fn heston_calibration_recovers_known_parameters() {
    let m = Market::new(100.0, 0.03, 0.01, 0.0);
    let mut quotes = Vec::new();
    for expiry in [0.25, 0.5, 1.0, 2.0] {
        for strike in [80.0, 90.0, 100.0, 110.0, 120.0] {
            let vol = heston::smile_vol(&m, &PARAMS, &Vanilla::call(strike, expiry)).unwrap();
            quotes.push(VolQuote {
                strike,
                expiry,
                vol,
                error: 0.0,
            });
        }
    }
    let fit = heston::calibrate(&m, &quotes).unwrap();
    assert!(fit.rmse < 1e-6, "{fit:?}");
    close(fit.params.v0, PARAMS.v0, 1e-4, "v0");
    close(fit.params.kappa, PARAMS.kappa, 1e-2, "kappa");
    close(fit.params.theta, PARAMS.theta, 1e-4, "theta");
    close(fit.params.xi, PARAMS.xi, 1e-3, "xi");
    close(fit.params.rho, PARAMS.rho, 1e-3, "rho");
}

#[test]
fn strategy_profiles() {
    let m = Market::new(100.0, 0.02, 0.0, 0.25);
    let condor = Strategy::iron_condor([80.0, 90.0, 110.0, 120.0], 0.25).unwrap();
    let p = condor.profile(&m).unwrap();
    let credit = -p.cost;
    assert!(credit > 0.0);
    close(p.max_profit.unwrap(), credit, 1e-12, "condor profit");
    close(p.max_loss.unwrap(), 10.0 - credit, 1e-12, "condor loss");
    close(p.break_evens[0], 90.0 - credit, 1e-9, "lower break-even");
    close(p.break_evens[1], 110.0 + credit, 1e-9, "upper break-even");

    let straddle = Strategy::straddle(100.0, 0.25)
        .unwrap()
        .profile(&m)
        .unwrap();
    assert_eq!(straddle.max_profit, None);
    close(
        straddle.max_loss.unwrap(),
        straddle.cost,
        1e-12,
        "straddle loss",
    );
    assert_eq!(straddle.break_evens.len(), 2);

    let short_call = Strategy::new(vec![Leg {
        quantity: -1.0,
        instrument: Instrument::Option(Vanilla::call(100.0, 0.25)),
    }])
    .unwrap()
    .profile(&m)
    .unwrap();
    assert_eq!(short_call.max_loss, None);

    let covered = Strategy::covered_call(105.0, 0.25).unwrap();
    let p = covered.profile(&m).unwrap();
    close(
        p.max_profit.unwrap(),
        105.0 - p.cost,
        1e-12,
        "covered call profit",
    );
    close(p.max_loss.unwrap(), p.cost, 1e-12, "covered call loss");
    let call = black_scholes::greeks(&m, &Vanilla::call(105.0, 0.25)).unwrap();
    close(
        covered.greeks(&m).unwrap().delta,
        1.0 - call.delta,
        1e-12,
        "delta",
    );

    // 0.1 + 0.2 - 0.3 is not zero in binary arithmetic, but there is a limit.
    let call = |quantity, strike| Leg {
        quantity,
        instrument: Instrument::Option(Vanilla::call(strike, 0.25)),
    };
    let legs = vec![call(0.1, 90.0), call(0.2, 95.0), call(-0.3, 100.0)];
    let p = Strategy::new(legs).unwrap().profile(&m).unwrap();
    close(
        p.max_profit.unwrap() + p.max_loss.unwrap(),
        2.0,
        1e-12,
        "range",
    );

    // Worth nothing, as the spot will not come near 30.
    let far = Strategy::butterfly(10.0, 20.0, 30.0, 0.01).unwrap();
    let p = far.profile(&Market::new(100.0, 0.0, 0.0, 0.25)).unwrap();
    assert!(p.cost == 0.0 && p.max_loss.unwrap().is_sign_positive());
    assert_eq!(p.break_evens, [10.0, 30.0]);

    assert!(Strategy::strangle(110.0, 90.0, 0.25).is_err());
}

#[test]
fn chance_of_profit_matches_the_final_distribution() {
    let m = Market::new(100.0, 0.05, 0.02, 0.25);
    let t: f64 = 0.4;
    let positions = [
        Strategy::straddle(100.0, t),
        Strategy::strangle(90.0, 115.0, t),
        Strategy::bull_call_spread(95.0, 110.0, t),
        Strategy::butterfly(85.0, 100.0, 115.0, t),
        Strategy::iron_condor([80.0, 92.0, 107.0, 125.0], t),
        Strategy::covered_call(105.0, t),
    ];
    for position in positions {
        let position = position.unwrap();
        let p = position.profile(&m).unwrap();
        // Add up the normal density wherever the position ends with a profit.
        let h = 1e-4;
        let drift = (m.rate - m.dividend - 0.5 * m.vol * m.vol) * t;
        let want: f64 = (-80_000..80_000)
            .map(|i| h * (f64::from(i) + 0.5))
            .filter(|z| {
                let spot = m.spot * (drift + m.vol * t.sqrt() * z).exp();
                position.payoff(spot) > p.cost
            })
            .map(|z| h * norm_pdf(z))
            .sum();
        close(p.chance_of_profit, want, 1e-4, "chance of profit");
    }

    // Nothing to gain: a sold and a bought put that cancel.
    let hopeless = Strategy::new(vec![
        Leg {
            quantity: -1.0,
            instrument: Instrument::Option(Vanilla::put(100.0, t)),
        },
        Leg {
            quantity: 1.0,
            instrument: Instrument::Option(Vanilla::put(100.0, t)),
        },
    ])
    .unwrap();
    assert_eq!(hopeless.profile(&m).unwrap().chance_of_profit, 0.0);
}

#[test]
fn degenerate_and_invalid_inputs() {
    let m = Market::new(100.0, 0.05, 0.0, 0.0);
    // No volatility: the discounted payoff on the forward.
    let v = black_scholes::price(&m, &Vanilla::call(90.0, 1.0)).unwrap();
    close(
        v,
        100.0 - 90.0 * (-0.05_f64).exp(),
        1e-12,
        "zero volatility",
    );
    // No time: the payoff, including exactly at the strike.
    let now = m.with_vol(0.2);
    assert_eq!(
        black_scholes::price(&now, &Vanilla::put(105.0, 0.0)),
        Ok(5.0)
    );
    assert_eq!(
        black_scholes::price(&now, &Vanilla::put(100.0, 0.0)),
        Ok(0.0)
    );

    // A worthless put costs 0 and not -0.
    for (strike, expiry) in [(50.0, 0.001), (100.0, 0.0)] {
        let price = black_scholes::price(&now, &Vanilla::put(strike, expiry)).unwrap();
        assert!(price == 0.0 && price.is_sign_positive());
    }

    let o = Vanilla::call(100.0, 1.0);
    for bad in [
        Market::new(0.0, 0.05, 0.0, 0.2),
        Market::new(100.0, f64::NAN, 0.0, 0.2),
        Market::new(100.0, 0.05, 0.0, -0.2),
    ] {
        assert!(black_scholes::price(&bad, &o).is_err(), "{bad:?}");
    }
    assert!(black_scholes::greeks(&m, &o).is_err());
    assert!(black_scholes::price(&now, &Vanilla::call(100.0, -1.0)).is_err());
    // A spot already past the barrier has no "not touched yet" price.
    let b = Barrier {
        option: o,
        barrier: BarrierType::DownOut,
        level: 100.0,
        rebate: 0.0,
    };
    assert!(barrier::price(&now, &b).is_err());
}

#[test]
fn chain_files_are_checked() {
    use options_pricer::chain::{implied_vols, parse_csv};
    let good = "# note\nType, Strike, Expiry, Price\n\ncall,100,1,8\nP,100,1,150\n";
    let quotes = parse_csv(good).unwrap();
    assert_eq!(quotes.len(), 2);
    let vols = implied_vols(&Market::new(100.0, 0.0, 0.0, 0.0), &quotes);
    // The second quote costs more than its strike, so only it fails.
    assert!(vols[0].is_ok() && vols[1].is_err());

    for (text, line) in [
        ("", 1),
        ("strike,price\n", 1),
        ("type,strike,expiry,price\ncall,100,1\n", 2),
        ("type,strike,expiry,price\ncall,100,1,8\nswap,100,1,8\n", 3),
        ("type,strike,expiry,price\ncall,100,1,zero\n", 2),
    ] {
        assert_eq!(parse_csv(text).unwrap_err().line, line, "{text:?}");
    }
}

#[test]
fn barriers_at_very_low_volatility() {
    // The reflection term overflows on its own here; it used to give a price of
    // zero without a warning.
    use BarrierType::*;
    for vol in [0.002, 0.01, 0.03] {
        for (rate, level, inn, out) in [
            (0.08, 104.0, UpIn, UpOut),
            (-0.05, 97.0, DownIn, DownOut),
            (0.08, 97.0, DownIn, DownOut),
        ] {
            let m = Market::new(100.0, rate, 0.0, vol);
            let make = |barrier| Barrier {
                option: Vanilla::call(90.0, 1.0),
                barrier,
                level,
                rebate: 0.0,
            };
            let (i, o) = (make(inn), make(out));
            let (i, o) = (
                barrier::price(&m, &i).unwrap(),
                barrier::price(&m, &o).unwrap(),
            );
            let vanilla = black_scholes::price(&m, &make(inn).option).unwrap();
            close(i + o, vanilla, 1e-9, &format!("vol {vol} level {level}"));
        }
    }
    // Growing at 8% with almost no noise, the spot is certain to pass 104.
    let m = Market::new(100.0, 0.08, 0.0, 0.002);
    let b = Barrier {
        option: Vanilla::call(90.0, 1.0),
        barrier: UpOut,
        level: 104.0,
        rebate: 0.0,
    };
    close(
        barrier::price(&m, &b).unwrap(),
        0.0,
        1e-9,
        "certain knock-out",
    );
}

#[test]
fn grid_copes_with_extreme_volatility() {
    for (vol, expiry) in [(1.5, 4.0), (3.0, 9.0)] {
        let m = Market::new(100.0, 0.08, 0.02, vol);
        for kind in KINDS {
            let o = Vanilla {
                kind,
                strike: 110.0,
                expiry,
            };
            let fd = finite_difference::price(&m, &o, Style::European, Grid::default()).unwrap();
            let g = black_scholes::greeks(&m, &o).unwrap();
            close(
                fd.price,
                black_scholes::price(&m, &o).unwrap(),
                5e-3,
                "price",
            );
            close(fd.delta, g.delta, 1e-4, "delta");
            close(fd.gamma, g.gamma, 1e-6, "gamma");
        }
    }
}

#[test]
fn trees_deep_in_and_out_of_the_money() {
    // The chance of a down move is far below 1e-16 here.
    let m = Market::new(100.0, 0.05, 0.01, 0.1);
    for (strike, kind) in [(50.0, OptionKind::Call), (200.0, OptionKind::Put)] {
        let o = Vanilla {
            kind,
            strike,
            expiry: 0.1,
        };
        let r = tree::price(&m, &o, Style::European, TreeKind::LeisenReimer, 501).unwrap();
        let g = black_scholes::greeks(&m, &o).unwrap();
        close(
            r.price,
            black_scholes::price(&m, &o).unwrap(),
            1e-9,
            "price",
        );
        close(r.delta, g.delta, 1e-3, "delta");
        assert!(r.gamma.is_finite() && r.theta.is_finite(), "{r:?}");
    }
}

#[test]
fn simulated_american_prices_for_calls_and_puts() {
    let config = McConfig {
        paths: 100_000,
        ..McConfig::default()
    };
    for (rate, dividend, vol, strike, expiry, kind) in [
        (0.09, 0.076, 0.83, 136.0, 1.1, OptionKind::Call),
        (0.03, 0.08, 0.3, 90.0, 1.0, OptionKind::Call),
        (0.09, 0.003, 0.86, 86.0, 2.5, OptionKind::Call),
        (0.08, 0.02, 0.4, 120.0, 1.0, OptionKind::Put),
        (0.05, 0.0, 0.2, 95.0, 0.5, OptionKind::Put),
    ] {
        let m = Market::new(100.0, rate, dividend, vol);
        let o = Vanilla {
            kind,
            strike,
            expiry,
        };
        let grid = finite_difference::price(&m, &o, Style::American, Grid::default()).unwrap();
        let mc = monte_carlo::american(&m, &o, &config).unwrap();
        let gap = mc.price - grid.price;
        // Fifty exercise dates are worth a little less than unlimited ones.
        assert!(
            gap < 4.0 * mc.std_error + 1e-3 && gap > -0.005 * grid.price,
            "{m:?} {o:?}: {mc:?} against {}",
            grid.price
        );
    }
}

#[test]
fn smile_is_refused_where_the_option_is_worthless() {
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    assert!(heston::smile_vol(&m, &PARAMS, &Vanilla::call(130.0, 0.25)).is_ok());
    assert!(heston::smile_vol(&m, &PARAMS, &Vanilla::call(2000.0, 0.02)).is_err());
}
