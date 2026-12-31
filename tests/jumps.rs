//! The models whose price can jump, against published prices, against theory and
//! against each other.

use options_pricer::black_scholes;
use options_pricer::rng::Rng;
use options_pricer::{
    bates, heston, merton, BatesParams, HestonParams, Jumps, Market, McConfig, MertonParams,
    OptionKind, Vanilla, VolQuote,
};

fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: got {got}, want {want}");
}

const MARKET: Market = Market {
    spot: 100.0,
    rate: 0.05,
    dividend: 0.02,
    vol: 0.0,
};

const HESTON: HestonParams = HestonParams {
    v0: 0.0175,
    kappa: 3.0,
    theta: 0.0325,
    xi: 0.45,
    rho: -0.6,
};

/// Mostly falls, some of them large.
const JUMPS: Jumps = Jumps {
    per_year: 1.5,
    mean: -0.06,
    spread: 0.08,
};

const KINDS: [OptionKind; 2] = [OptionKind::Call, OptionKind::Put];

fn option(kind: OptionKind, strike: f64, expiry: f64) -> Vanilla {
    Vanilla {
        kind,
        strike,
        expiry,
    }
}

#[test]
fn published_merton_prices() {
    // d'Halluin, Forsyth and Vetzal (2005), who have them from Merton's formula.
    let params = MertonParams {
        vol: 0.15,
        jumps: Jumps::with_log_mean(0.10, -0.90, 0.45),
    };
    let price = |spot, o| merton::price(&Market::new(spot, 0.05, 0.0, 0.0), &params, &o).unwrap();
    for (spot, want) in [(90.0, 0.527638), (100.0, 4.391246), (110.0, 12.643406)] {
        close(price(spot, Vanilla::call(100.0, 0.25)), want, 1e-6, "call");
    }
    close(
        price(100.0, Vanilla::put(100.0, 0.25)),
        3.149026,
        1e-6,
        "put",
    );

    // Haug, "Option Pricing Formulas" (1998), page 9: calls with S=100, r=8%, a
    // volatility of 25% in all, and jumps that are no fall and no rise on average
    // but explain a share of the variance. Columns: share, jumps a year, strike,
    // expiry, price. The table has 135 prices, and these are its corners.
    let table = [
        (0.25, 1.0, 80.0, 0.1, 20.67),
        (0.25, 1.0, 100.0, 0.1, 3.42),
        (0.25, 1.0, 120.0, 0.5, 2.23),
        (0.25, 10.0, 80.0, 0.1, 20.64),
        (0.25, 10.0, 120.0, 0.1, 0.05),
        (0.75, 1.0, 80.0, 0.5, 23.86),
        (0.75, 1.0, 100.0, 0.5, 8.24),
        (0.75, 1.0, 120.0, 0.5, 2.09),
        (0.75, 5.0, 90.0, 0.1, 11.09),
        (0.75, 10.0, 80.0, 0.1, 20.66),
    ];
    let market = Market::new(100.0, 0.08, 0.0, 0.0);
    for (share, per_year, strike, expiry, want) in table {
        let params = MertonParams {
            vol: 0.25 * f64::sqrt(1.0 - share),
            jumps: Jumps {
                per_year,
                mean: 0.0,
                spread: 0.25 * f64::sqrt(share / per_year),
            },
        };
        let call = merton::price(&market, &params, &Vanilla::call(strike, expiry)).unwrap();
        close(call, want, 0.01, "Haug");
    }
}

#[test]
fn published_bates_price() {
    // Broadie and Kaya (2006), their model with stochastic volatility and jumps.
    let params = BatesParams {
        heston: HestonParams {
            v0: 0.008836,
            kappa: 3.99,
            theta: 0.014,
            xi: 0.27,
            rho: -0.79,
        },
        jumps: Jumps {
            per_year: 0.11,
            mean: -0.12,
            spread: 0.15,
        },
    };
    let market = Market::new(100.0, 0.0319, 0.0, 0.0);
    let call = bates::price(&market, &params, &Vanilla::call(100.0, 5.0)).unwrap();
    close(call, 20.1642, 5e-5, "call");
}

#[test]
fn each_model_contains_the_simpler_ones() {
    let calm = HestonParams {
        v0: 0.04,
        theta: 0.04,
        xi: 1e-7,
        ..HESTON
    };
    for (strike, expiry) in [(80.0, 0.02), (95.0, 0.1), (100.0, 1.0), (150.0, 4.0)] {
        for kind in KINDS {
            let o = option(kind, strike, expiry);
            let with =
                |heston, jumps| bates::price(&MARKET, &BatesParams { heston, jumps }, &o).unwrap();
            let still = |jumps| merton::price(&MARKET, &MertonParams { vol: 0.2, jumps }, &o);
            let plain = black_scholes::price(&MARKET.with_vol(0.2), &o).unwrap();
            close(still(Jumps::NONE).unwrap(), plain, 1e-12, "no jumps");
            close(
                with(HESTON, Jumps::NONE),
                heston::price(&MARKET, &HESTON, &o).unwrap(),
                1e-12,
                "no jumps",
            );
            close(with(calm, JUMPS), still(JUMPS).unwrap(), 1e-5, "steady");
        }
    }
}

#[test]
fn jumps_of_one_size_are_a_sum_over_their_number() {
    // Given the number of jumps they only shift the price, and Heston's formula
    // holds. The probabilities are Poisson's.
    let jumps = Jumps {
        per_year: 2.0,
        mean: -0.1,
        spread: 0.0,
    };
    for (strike, expiry) in [(70.0, 0.05), (90.0, 0.25), (100.0, 1.0), (130.0, 3.0)] {
        let o = Vanilla::put(strike, expiry);
        let expected = jumps.per_year * expiry;
        let (mut probability, mut total) = ((-expected).exp(), 0.0);
        for n in 0..60 {
            let spot = MARKET.spot * f64::powi(0.9, n) * (-expected * jumps.mean).exp();
            let shifted = heston::price(&MARKET.with_spot(spot), &HESTON, &o).unwrap();
            total += probability * shifted;
            probability *= expected / f64::from(n + 1);
        }
        let heston = HESTON;
        let price = bates::price(&MARKET, &BatesParams { heston, jumps }, &o).unwrap();
        close(price, total, 1e-11, "one size");
    }
}

/// Random but repeatable models and contracts.
fn cases(n: usize) -> Vec<(MertonParams, Vanilla)> {
    let mut rng = Rng::new(76);
    let mut between = move |lo: f64, hi: f64| lo + (hi - lo) * rng.uniform();
    let mut case = |i| {
        let params = MertonParams {
            vol: between(0.08, 0.5),
            jumps: Jumps {
                per_year: between(0.0, 10.0),
                mean: between(-0.3, 0.2),
                spread: between(0.0, 0.2),
            },
        };
        let expiry = between(0.05, 2.0);
        (params, option(KINDS[i % 2], between(70.0, 130.0), expiry))
    };
    (0..n).map(&mut case).collect()
}

#[test]
fn greeks_match_finite_differences() {
    let m = MARKET;
    for (p, o) in cases(200) {
        let g = merton::greeks(&m, &p, &o).unwrap();
        let v = |m: Market, p: MertonParams, o: Vanilla| merton::price(&m, &p, &o).unwrap();
        let all = |m: Market, p: MertonParams, o: Vanilla| merton::greeks(&m, &p, &o).unwrap();
        let vol = |vol: f64| MertonParams { vol, ..p };
        let rate = |rate: f64| Market { rate, ..m };
        let expiry = |expiry: f64| Vanilla { expiry, ..o };
        let slope = |f: &dyn Fn(f64) -> f64, x: f64, h: f64| (f(x + h) - f(x - h)) / (2.0 * h);
        let spot = |f: &dyn Fn(Market) -> f64| slope(&|s| f(m.with_spot(s)), m.spot, 1e-3);
        let later = |f: &dyn Fn(Vanilla) -> f64| -slope(&|t| f(expiry(t)), o.expiry, 1e-5);
        let shaken = |f: &dyn Fn(MertonParams) -> f64| slope(&|x| f(vol(x)), p.vol, 1e-5);
        let checks = [
            ("delta", g.delta, spot(&|m| v(m, p, o))),
            ("gamma", g.gamma, spot(&|m| all(m, p, o).delta)),
            ("vega", g.vega, shaken(&|p| v(m, p, o))),
            ("theta", g.theta, later(&|o| v(m, p, o))),
            ("rho", g.rho, slope(&|r| v(rate(r), p, o), m.rate, 1e-5)),
            ("vanna", g.vanna, shaken(&|p| all(m, p, o).delta)),
            ("volga", g.volga, shaken(&|p| all(m, p, o).vega)),
            ("charm", g.charm, later(&|o| all(m, p, o).delta)),
        ];
        for (name, exact, numeric) in checks {
            close(exact, numeric, 1e-5 * exact.abs().max(1.0), name);
        }
    }
}

#[test]
fn calls_and_puts_differ_by_the_forward() {
    for (merton_params, o) in cases(300) {
        let models = BatesParams {
            heston: HESTON,
            jumps: merton_params.jumps,
        };
        let forward = MARKET.discount(o.expiry) * (MARKET.forward(o.expiry) - o.strike);
        let gap = |price: &dyn Fn(&Vanilla) -> f64| {
            price(&option(OptionKind::Call, o.strike, o.expiry))
                - price(&option(OptionKind::Put, o.strike, o.expiry))
        };
        let steady = gap(&|o| merton::price(&MARKET, &merton_params, o).unwrap());
        let moving = gap(&|o| bates::price(&MARKET, &models, o).unwrap());
        close(steady, forward, 1e-10, "Merton");
        close(moving, forward, 1e-10, "Bates");
    }
}

#[test]
fn simulations_match_the_formulas() {
    let config = McConfig {
        paths: 200_000,
        steps: 50,
        ..McConfig::default()
    };
    let rare = Jumps {
        per_year: 0.3,
        mean: 0.25,
        spread: 0.0,
    };
    for jumps in [JUMPS, rare] {
        for o in [
            Vanilla::put(90.0, 0.1),
            Vanilla::call(100.0, 0.5),
            Vanilla::call(125.0, 1.0),
        ] {
            let params = MertonParams { vol: 0.15, jumps };
            let exact = merton::price(&MARKET, &params, &o).unwrap();
            let mc = merton::monte_carlo(&MARKET, &params, &o, &config).unwrap();
            close(mc.price, exact, 4.0 * mc.std_error, "Merton");
            let heston = HESTON;
            let params = BatesParams { heston, jumps };
            let exact = bates::price(&MARKET, &params, &o).unwrap();
            let mc = bates::monte_carlo(&MARKET, &params, &o, &config).unwrap();
            // Sampling error plus a small allowance for time stepping.
            close(mc.price, exact, 4.0 * mc.std_error + 0.01, "Bates");
        }
    }
}

#[test]
fn chances_are_the_slope_of_the_put() {
    for (p, o) in cases(100) {
        let put = |k: f64| merton::price(&MARKET, &p, &Vanilla::put(k, o.expiry)).unwrap();
        let h = 1e-3;
        let slope = (put(o.strike + h) - put(o.strike - h)) / (2.0 * h);
        let chance = merton::chance_below(&MARKET, &p, o.strike, o.expiry).unwrap();
        let grown = slope / MARKET.discount(o.expiry);
        close(chance, grown, 1e-6, "chance below");
    }
    // Without any other volatility, the price stays where it is until it jumps.
    let params = MertonParams {
        vol: 0.0,
        jumps: Jumps {
            per_year: 1.0,
            mean: -0.2,
            spread: 0.0,
        },
    };
    let still = Market::new(100.0, 0.0, 0.0, 0.0);
    let chance = merton::chance_below(&still, &params, 99.0, 0.5).unwrap();
    close(chance, 1.0 - (-0.5_f64).exp(), 1e-12, "one jump or more");
}

#[test]
fn many_small_jumps_are_ordinary_volatility() {
    let params = MertonParams {
        vol: 0.12,
        jumps: Jumps {
            per_year: 1000.0,
            mean: 0.0,
            spread: 0.16 / f64::sqrt(1000.0),
        },
    };
    close(params.total_vol(), 0.2, 1e-5, "volatility in all");
    for strike in [80.0, 100.0, 120.0] {
        let vol = merton::smile_vol(&MARKET, &params, &Vanilla::call(strike, 0.5)).unwrap();
        close(vol, 0.2, 2e-4, "smile");
    }
}

#[test]
fn jumps_make_the_smile_of_short_expiries_steep() {
    // How much more volatility a put has that is one standard deviation out of
    // the money. Moving volatility alone needs time to build that up. Jumps are at
    // their strongest when little time is left.
    let steepness = |jumps, days: f64| {
        let expiry = days / 365.0;
        let params = BatesParams {
            heston: HESTON,
            jumps,
        };
        let vol = |strike| {
            let o = Vanilla::put(strike, expiry);
            bates::smile_vol(&MARKET, &params, &o).unwrap()
        };
        let forward = MARKET.forward(expiry);
        let level = vol(forward);
        vol(forward * (-level * expiry.sqrt()).exp()) / level
    };
    let (none, week, year) = (Jumps::NONE, 7.0, 365.0);
    assert!(steepness(none, week) < 1.08);
    assert!(steepness(none, week) < steepness(none, year) - 0.05);
    assert!(steepness(JUMPS, week) > 1.18);
    assert!(steepness(JUMPS, week) > steepness(JUMPS, year) + 0.05);
}

#[test]
fn prices_are_sane_at_the_extremes() {
    // A call must lie between its payoff and the spot, and a butterfly cannot have
    // a negative price. Jumps of one size and a volatility that hardly moves the
    // price are the hardest to integrate.
    let still = Market::new(100.0, 0.0, 0.0, 0.0);
    let mut priced = 0;
    for v0 in [1e-4, 0.5] {
        for (xi, rho) in [(0.01, 0.0), (2.0, -0.95), (2.0, 0.95)] {
            for per_year in [0.01, 5.0, 300.0] {
                for mean in [-0.9, -0.05, 1.5] {
                    for spread in [0.0, 1e-3, 1.0] {
                        for expiry in [1.0 / 365.0, 1.0] {
                            let heston = HestonParams {
                                v0,
                                theta: v0,
                                kappa: 1.0,
                                xi,
                                rho,
                            };
                            let jumps = Jumps {
                                per_year,
                                mean,
                                spread,
                            };
                            let params = BatesParams { heston, jumps };
                            let calls = [80.0, 100.0, 120.0].map(|strike| {
                                let o = Vanilla::call(strike, expiry);
                                let c = bates::price(&still, &params, &o).unwrap();
                                let payoff = f64::max(100.0 - strike, 0.0);
                                assert!(c >= payoff - 1e-9, "{params:?} {expiry}: {c}");
                                assert!(c <= 100.0 + 1e-9, "{params:?} {expiry}: {c}");
                                priced += 1;
                                c
                            });
                            let butterfly = calls[0] - 2.0 * calls[1] + calls[2];
                            assert!(butterfly > -1e-9, "{params:?} {expiry}: {butterfly}");
                        }
                    }
                }
            }
        }
    }
    assert_eq!(priced, 972);
}

/// Volatilities of a model for 15 strikes, spread by what is usual until each expiry.
fn quotes(expiries: &[f64], vol: impl Fn(&Vanilla) -> f64) -> Vec<VolQuote> {
    let mut quotes = Vec::new();
    for &expiry in expiries {
        for i in -8..=6 {
            let strike = 100.0 * (0.08 * f64::from(i) * expiry.sqrt()).exp();
            let o = Vanilla::call(strike, expiry);
            quotes.push(VolQuote {
                strike,
                expiry,
                vol: vol(&o),
                error: 0.0,
            });
        }
    }
    quotes
}

#[test]
fn fits_find_the_jumps_again() {
    let check = |got: Jumps| {
        close(got.per_year, JUMPS.per_year, 0.02, "jumps a year");
        close(got.mean, JUMPS.mean, 1e-3, "average jump");
        close(got.spread, JUMPS.spread, 1e-3, "spread");
    };
    let week = 7.0 / 365.0;
    let truth = MertonParams {
        vol: 0.13,
        jumps: JUMPS,
    };
    // One expiry is enough for Merton's model.
    let smile = |o: &Vanilla| merton::smile_vol(&MARKET, &truth, o).unwrap();
    let fit = merton::calibrate(&MARKET, &quotes(&[week], smile)).unwrap();
    assert!(fit.rmse < 1e-4, "{fit:?}");
    close(fit.params.vol, truth.vol, 1e-3, "vol");
    check(fit.params.jumps);

    let truth = BatesParams {
        heston: HESTON,
        jumps: JUMPS,
    };
    let smile = |o: &Vanilla| bates::smile_vol(&MARKET, &truth, o).unwrap();
    let quotes = quotes(&[week, 0.1, 0.3, 1.0], smile);
    let fit = bates::calibrate(&MARKET, &quotes).unwrap();
    assert!(fit.rmse < 1e-4, "{fit:?}");
    check(fit.params.jumps);
    let got = fit.params.heston;
    close(got.v0, HESTON.v0, 1e-4, "v0");
    close(got.kappa, HESTON.kappa, 0.05, "kappa");
    close(got.theta, HESTON.theta, 1e-3, "theta");
    close(got.xi, HESTON.xi, 0.01, "xi");
    close(got.rho, HESTON.rho, 0.01, "rho");

    // Neither half of the model explains all the expiries alone.
    let heston = heston::calibrate(&MARKET, &quotes).unwrap();
    let merton = merton::calibrate(&MARKET, &quotes).unwrap();
    assert!(heston.rmse > 0.002, "{heston:?}");
    assert!(merton.rmse > 0.002, "{merton:?}");
}

#[test]
fn what_makes_no_sense_is_refused() {
    let o = Vanilla::call(100.0, 0.5);
    let refusal = |jumps| {
        let params = MertonParams { vol: 0.2, jumps };
        let error = merton::price(&MARKET, &params, &o).unwrap_err();
        let heston = HESTON;
        let params = BatesParams { heston, jumps };
        let same = bates::price(&MARKET, &params, &o).unwrap_err();
        assert_eq!(same.to_string(), error.to_string());
        error.to_string()
    };
    let gone = Jumps {
        mean: -1.0,
        ..JUMPS
    };
    let often = Jumps {
        per_year: 1e6,
        ..JUMPS
    };
    let backwards = Jumps {
        spread: -0.1,
        ..JUMPS
    };
    let unknown = Jumps {
        per_year: f64::NAN,
        ..JUMPS
    };
    assert!(refusal(gone).contains("average jump is -1"));
    assert!(refusal(often).contains("at most 1000"));
    assert!(refusal(backwards).contains("spread of the jumps is -0.1"));
    assert!(refusal(unknown).contains("jumps a year is NaN"));

    let few = quotes(&[0.1], |_| 0.2);
    assert!(merton::calibrate(&MARKET, &few[..3]).is_err());
    assert!(bates::calibrate(&MARKET, &few[..7]).is_err());
}
