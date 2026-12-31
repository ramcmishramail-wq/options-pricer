//! Cash dividends, the volatility surface and the hedging simulator.

use options_pricer::finite_difference::{self, solve_with_dividends, CashDividend, Grid};
use options_pricer::hedging::{simulate, HedgePlan};
use options_pricer::heston::{self, VolQuote};
use options_pricer::rng::Rng;
use options_pricer::surface::{Arbitrage, Slice, Surface, Svi};
use options_pricer::{black_scholes, HestonParams, Market, McConfig, OptionKind, Style, Vanilla};

fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: got {got}, want {want}");
}

const KINDS: [OptionKind; 2] = [OptionKind::Call, OptionKind::Put];

fn with_dividends(m: &Market, o: &Vanilla, style: Style, d: &[CashDividend]) -> f64 {
    solve_with_dividends(m, o, style, Grid::default(), d)
        .unwrap()
        .result
        .price
}

#[test]
fn dividends_at_either_end_have_exact_prices() {
    let m = Market::new(100.0, 0.05, 0.01, 0.25);
    for kind in KINDS {
        let o = Vanilla {
            kind,
            strike: 98.0,
            expiry: 1.0,
        };
        let amount = 4.0;
        // Paid at once: the same option on a spot that is 4 lower.
        let now = [CashDividend { time: 1e-9, amount }];
        let want = black_scholes::price(&m.with_spot(96.0), &o).unwrap();
        close(
            with_dividends(&m, &o, Style::European, &now),
            want,
            3e-3,
            "at once",
        );
        // Paid just before expiry: the same as a strike that is 4 higher.
        let late = [CashDividend {
            time: 1.0 - 1e-9,
            amount,
        }];
        let higher = Vanilla { strike: 102.0, ..o };
        let want = black_scholes::price(&m, &higher).unwrap();
        close(
            with_dividends(&m, &o, Style::European, &late),
            want,
            3e-3,
            "at expiry",
        );
    }
}

#[test]
fn dividends_match_a_simulation() {
    let m = Market::new(50.0, 0.04, 0.01, 0.3);
    let dividends = [
        CashDividend {
            time: 0.7,
            amount: 1.5,
        },
        CashDividend {
            time: 0.2,
            amount: 1.0,
        },
    ];
    let expiry = 1.0;
    let mut rng = Rng::new(11);
    let n = 1_000_000;
    let (mut call, mut put) = (0.0, 0.0);
    for _ in 0..n / 2 {
        let z = [rng.normal(), rng.normal(), rng.normal()];
        for sign in [1.0, -1.0] {
            let mut s = m.spot;
            for ((dt, cash), z) in [(0.2, 1.0), (0.5, 1.5), (0.3, 0.0)].into_iter().zip(z) {
                let drift = (m.rate - m.dividend - 0.5 * m.vol * m.vol) * dt;
                s = (s * (drift + m.vol * f64::sqrt(dt) * sign * z).exp() - cash).max(0.0);
            }
            call += (s - 48.0_f64).max(0.0);
            put += (48.0 - s).max(0.0);
        }
    }
    let scale = m.discount(expiry) / n as f64;
    let european = |o| with_dividends(&m, &o, Style::European, &dividends);
    close(
        european(Vanilla::call(48.0, expiry)),
        call * scale,
        0.03,
        "call",
    );
    close(
        european(Vanilla::put(48.0, expiry)),
        put * scale,
        0.03,
        "put",
    );
}

#[test]
fn early_exercise_around_dividends() {
    let m = Market::new(100.0, 0.05, 0.0, 0.25);
    let dividends = [CashDividend {
        time: 0.5,
        amount: 6.0,
    }];
    let call = Vanilla::call(90.0, 0.6);
    let american = with_dividends(&m, &call, Style::American, &dividends);
    // At the least, the holder can plan to exercise just before the dividend,
    // or never to exercise early.
    let before = black_scholes::price(&m, &Vanilla::call(90.0, 0.5)).unwrap();
    let never = with_dividends(&m, &call, Style::European, &dividends);
    assert!(american > before.max(never), "{american} {before} {never}");
    // And the dividend can only hurt a call.
    assert!(american < black_scholes::price(&m, &call).unwrap());

    // A put gains from the dividend.
    let put = Vanilla::put(100.0, 0.6);
    let plain = finite_difference::price(&m, &put, Style::American, Grid::default()).unwrap();
    assert!(with_dividends(&m, &put, Style::American, &dividends) > plain.price + 1.0);

    // Dividends after expiry change nothing, and bad ones are refused.
    let after = [CashDividend {
        time: 0.7,
        amount: 6.0,
    }];
    assert_eq!(
        with_dividends(&m, &put, Style::American, &after),
        plain.price
    );
    let bad = [CashDividend {
        time: -0.1,
        amount: 1.0,
    }];
    assert!(solve_with_dividends(&m, &put, Style::American, Grid::default(), &bad).is_err());
}

fn heston_quotes(m: &Market) -> Vec<VolQuote> {
    let p = HestonParams {
        v0: 0.04,
        kappa: 1.5,
        theta: 0.05,
        xi: 0.5,
        rho: -0.6,
    };
    let mut quotes = Vec::new();
    for expiry in [0.25, 0.5, 1.0, 1.5] {
        for i in -5..=5 {
            let strike = m.forward(expiry) * (0.08 * i as f64 * f64::sqrt(expiry)).exp();
            let vol = heston::smile_vol(m, &p, &Vanilla::call(strike, expiry)).unwrap();
            quotes.push(VolQuote {
                strike,
                expiry,
                vol,
                error: 0.0,
            });
        }
    }
    quotes
}

#[test]
fn surface_fits_and_has_no_arbitrage() {
    let m = Market::new(100.0, 0.03, 0.01, 0.0);
    let quotes = heston_quotes(&m);
    let surface = Surface::fit(&m, &quotes).unwrap();
    for q in &quotes {
        let vol = surface.vol(q.strike, q.expiry).unwrap();
        close(vol, q.vol, 1e-3, &format!("{q:?}"));
    }
    assert_eq!(surface.arbitrage(3.0), vec![]);
}

#[test]
fn local_volatility_reprices_the_surface() {
    let m = Market::new(100.0, 0.03, 0.01, 0.0);
    let surface = Surface::fit(&m, &heston_quotes(&m)).unwrap();
    let config = McConfig {
        paths: 200_000,
        steps: 100,
        ..McConfig::default()
    };
    for o in [
        Vanilla::put(85.0, 1.0),
        Vanilla::call(100.0, 1.0),
        Vanilla::call(115.0, 1.0),
        Vanilla::put(95.0, 0.4),
    ] {
        let vol = surface.vol(o.strike, o.expiry).unwrap();
        let want = black_scholes::price(&m.with_vol(vol), &o).unwrap();
        let mc = surface.monte_carlo(&o, &config).unwrap();
        close(mc.price, want, 4.0 * mc.std_error + 0.02, &format!("{o:?}"));
    }
}

#[test]
fn flat_surface_has_flat_local_volatility() {
    let m = Market::new(100.0, 0.03, 0.0, 0.0);
    let flat = |expiry: f64| Slice {
        expiry,
        svi: Svi {
            a: 0.04 * expiry,
            b: 0.0,
            rho: 0.0,
            m: 0.0,
            s: 0.1,
        },
        rmse: 0.0,
    };
    let surface = Surface::from_slices(&m, vec![flat(1.0), flat(0.5)]).unwrap();
    for (spot, time) in [(80.0, 0.1), (100.0, 0.7), (130.0, 3.0)] {
        close(surface.local_vol(spot, time).unwrap(), 0.2, 1e-12, "local");
        close(surface.vol(spot, time).unwrap(), 0.2, 1e-12, "implied");
    }
}

#[test]
fn arbitrage_is_reported() {
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    // Axel Vogt's example, from Gatheral and Jacquier (2014): a smooth-looking
    // slice whose density goes negative.
    let vogt = Slice {
        expiry: 1.0,
        svi: Svi {
            a: -0.0410,
            b: 0.1331,
            rho: 0.3060,
            m: 0.3586,
            s: 0.4153,
        },
        rmse: 0.0,
    };
    let surface = Surface::from_slices(&m, vec![vogt]).unwrap();
    let found = surface.arbitrage(8.0);
    assert!(
        matches!(found[..], [Arbitrage::Butterfly { .. }]),
        "{found:?}"
    );
    // A curve fitted to quotes like these stays close, but offers no butterfly.
    let quotes: Vec<VolQuote> = (0..=50)
        .map(|i| {
            let strike = 100.0 * (-1.5 + 0.06 * f64::from(i)).exp();
            VolQuote {
                strike,
                expiry: 1.0,
                vol: surface.vol(strike, 1.0).unwrap(),
                error: 0.0,
            }
        })
        .collect();
    let fitted = Surface::fit(&m, &quotes).unwrap();
    assert_eq!(fitted.arbitrage(8.0), vec![]);
    assert!(fitted.slices()[0].rmse < 0.01, "{:?}", fitted.slices());

    // Falling total variance.
    let level = |expiry, a| Slice {
        expiry,
        svi: Svi {
            a,
            b: 0.01,
            rho: 0.0,
            m: 0.0,
            s: 0.2,
        },
        rmse: 0.0,
    };
    let surface = Surface::from_slices(&m, vec![level(0.5, 0.05), level(1.0, 0.04)]).unwrap();
    assert!(matches!(
        surface.arbitrage(2.0)[..],
        [Arbitrage::Calendar { .. }]
    ));
    assert!(surface.local_vol(100.0, 0.75).is_err());
}

#[test]
fn a_curve_needs_five_strikes() {
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    let quotes = |count: usize, expiry: f64, vol: f64| {
        (0..count).map(move |i| VolQuote {
            strike: 90.0 + 5.0 * i as f64,
            expiry,
            vol,
            error: 0.0,
        })
    };
    let four: Vec<_> = quotes(4, 1.0, 0.2).collect();
    assert!(Surface::fit(&m, &four).is_err());
    assert!(Surface::fit(&m, &[]).is_err());

    // An expiry with four does not stop the others.
    let all: Vec<_> = quotes(5, 0.5, 0.2)
        .chain(four)
        .chain(quotes(6, 1.5, 0.3))
        .collect();
    let surface = Surface::fit(&m, &all).unwrap();
    let expiries: Vec<f64> = surface.slices().iter().map(|s| s.expiry).collect();
    assert_eq!(expiries, [0.5, 1.5]);
    // Total variance halfway between 0.5 x 0.2^2 and 1.5 x 0.3^2.
    let vol = surface.vol(100.0, 1.0).unwrap();
    assert!((vol - 0.0775_f64.sqrt()).abs() < 1e-4, "{vol}");
}

#[test]
fn a_forward_price_out_of_range_is_refused() {
    let m = Market::new(100.0, -80.0, 0.0, 0.0);
    let quotes: Vec<VolQuote> = (-2..=2)
        .map(|i| VolQuote {
            strike: m.forward(0.1) * (0.02 * f64::from(i)).exp(),
            expiry: 0.1,
            vol: 0.2,
            error: 0.0,
        })
        .collect();
    let surface = Surface::fit(&m, &quotes).unwrap();
    close(surface.vol(0.03, 0.1).unwrap(), 0.2, 1e-3, "near");
    let error = surface.vol(100.0, 10.0).unwrap_err().to_string();
    assert!(error.starts_with("forward price is 0,"), "{error}");
    assert!(surface.local_vol(100.0, 10.0).is_err());
}

#[test]
fn curves_that_turn_negative_are_refused() {
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    let good = Svi {
        a: 0.04,
        b: 0.1,
        rho: -0.5,
        m: 0.0,
        s: 0.1,
    };
    let surface = |svi| {
        let slice = Slice {
            expiry: 1.0,
            svi,
            rmse: 0.0,
        };
        Surface::from_slices(&m, vec![slice])
    };
    assert!(surface(good).is_ok());
    for bad in [
        Svi { a: -0.02, ..good },
        Svi { b: -0.1, ..good },
        Svi { rho: -1.5, ..good },
        Svi {
            m: f64::INFINITY,
            ..good
        },
        Svi { s: 0.0, ..good },
    ] {
        assert!(surface(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn hedging_error_follows_the_square_root_rule() {
    let m = Market::new(100.0, 0.03, 0.0, 0.2);
    let o = Vanilla::call(100.0, 0.25);
    let config = McConfig {
        paths: 50_000,
        ..McConfig::default()
    };
    let vega = black_scholes::greeks(&m, &o).unwrap().vega;
    for rebalances in [25, 100] {
        let plan = HedgePlan {
            rebalances,
            realised_vol: 0.2,
            drift: 0.03,
            cost: 0.0,
        };
        let r = simulate(&m, &o, &plan, &config).unwrap();
        close(r.mean, 0.0, 4.0 * r.std_dev / f64::sqrt(5e4), "fair price");
        // Derman's estimate: √(π/4) vega σ / √n.
        let theory = (std::f64::consts::PI / 4.0).sqrt() * vega * 0.2 / (rebalances as f64).sqrt();
        close(r.std_dev / theory, 1.0, 0.1, "size of the error");
    }
}

#[test]
fn hedging_with_the_wrong_volatility_and_costs() {
    let m = Market::new(100.0, 0.03, 0.02, 0.25);
    let o = Vanilla::put(100.0, 0.5);
    let config = McConfig {
        paths: 40_000,
        ..McConfig::default()
    };
    let plan = HedgePlan {
        rebalances: 126,
        realised_vol: 0.2,
        drift: 0.03,
        cost: 0.0,
    };
    // Sold at 25%, realised 20%: under a risk-neutral drift the average gain is
    // the difference between the two prices.
    let r = simulate(&m, &o, &plan, &config).unwrap();
    let fair = black_scholes::price(&m.with_vol(0.2), &o).unwrap();
    let gain = (r.premium - fair) / m.discount(o.expiry);
    close(r.mean, gain, 4.0 * r.std_dev / 200.0, "volatility premium");

    // Costs come straight out of the profit, path by path.
    let costly = simulate(
        &m,
        &o,
        &HedgePlan {
            cost: 0.002,
            ..plan
        },
        &config,
    )
    .unwrap();
    assert!(costly.mean_cost > 0.1);
    close(r.mean - costly.mean, costly.mean_cost, 1e-9, "costs");
    assert!(costly.expected_shortfall(0.05) > -costly.quantile(0.05));
}
