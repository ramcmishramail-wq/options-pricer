//! The chances that option prices give to each final share price.

use options_pricer::heston::{self, VolQuote};
use options_pricer::surface::{Slice, Surface, Svi};
use options_pricer::{black_scholes, HestonParams, Market, Vanilla};

const MARKET: Market = Market {
    spot: 100.0,
    rate: 0.05,
    dividend: 0.02,
    vol: 0.0,
};

fn close(got: f64, want: f64, tolerance: f64, what: &str) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: got {got}, want {want}"
    );
}

fn slice(expiry: f64, svi: Svi) -> Slice {
    Slice {
        expiry,
        svi,
        rmse: 0.0,
    }
}

/// Two expiries with the slope that shares usually have.
fn sloped() -> Surface {
    let near = Svi {
        a: 0.004,
        b: 0.06,
        rho: -0.6,
        m: 0.02,
        s: 0.1,
    };
    let far = Svi {
        a: 0.02,
        b: 0.09,
        rho: -0.5,
        m: 0.05,
        s: 0.2,
    };
    Surface::from_slices(&MARKET, vec![slice(0.25, near), slice(1.0, far)]).unwrap()
}

#[test]
fn one_volatility_gives_the_lognormal_law() {
    let (vol, expiry) = (0.25, 0.5);
    let flat = Svi {
        a: vol * vol * expiry,
        b: 0.0,
        rho: 0.0,
        m: 0.0,
        s: 0.1,
    };
    let surface = Surface::from_slices(&MARKET, vec![slice(expiry, flat)]).unwrap();
    let forward = MARKET.forward(expiry);
    // The textbook says so: one standard deviation holds 34.134% on each side.
    let median = forward * (-0.5 * vol * vol * expiry).exp();
    let step = (vol * expiry.sqrt()).exp();
    for (level, chance) in [
        (median / step, 0.158_655_253_931_457),
        (median, 0.5),
        (median * step, 0.841_344_746_068_543),
        (median * step * step, 0.977_249_868_051_821),
    ] {
        let below = surface.chance_below(level, expiry).unwrap();
        close(below, chance, 1e-12, "chance");
        let found = surface.quantile(chance, expiry).unwrap();
        close(found, level, 1e-9, "level");
    }
}

/// A put spread one tick wide pays 1 below its strikes and 0 above, so its price
/// is the discounted chance.
#[test]
fn chances_agree_with_the_prices_of_puts() {
    let surface = sloped();
    // The second date lies between the two expiries, and the last is beyond them.
    for expiry in [0.25, 0.6, 1.0, 2.0] {
        let put = |strike: f64| {
            let vol = surface.vol(strike, expiry).unwrap();
            let m = MARKET.with_vol(vol);
            black_scholes::price(&m, &Vanilla::put(strike, expiry)).unwrap()
        };
        let growth = (MARKET.rate * expiry).exp();
        for level in [60.0, 85.0, 100.0, 110.0, 150.0] {
            let h = 1e-3;
            let spread = growth * (put(level + h) - put(level - h)) / (2.0 * h);
            let below = surface.chance_below(level, expiry).unwrap();
            close(below, spread, 1e-7, &format!("{level} at {expiry}"));

            let h = 0.02;
            let butterfly = growth * (put(level + h) - 2.0 * put(level) + put(level - h)) / (h * h);
            let density = surface.density(level, expiry).unwrap();
            close(density, butterfly, 1e-6, &format!("{level} at {expiry}"));
        }
    }
}

#[test]
fn chances_add_up_and_average_to_the_forward_price() {
    let surface = sloped();
    for expiry in [0.25, 0.6, 1.0] {
        // Simpson's rule in the logarithm of the price, far into the tails.
        const STEPS: i32 = 10_000;
        let h = 20.0 / f64::from(STEPS);
        let (mut total, mut mean) = (0.0, 0.0);
        for i in 0..=STEPS {
            let level = 100.0 * (-14.0 + h * f64::from(i)).exp();
            let weight = match i {
                0 | STEPS => 1.0,
                _ if i % 2 == 1 => 4.0,
                _ => 2.0,
            };
            let mass = weight * h / 3.0 * level * surface.density(level, expiry).unwrap();
            total += mass;
            mean += mass * level;
        }
        close(total, 1.0, 1e-9, "sum of all chances");
        close(mean, MARKET.forward(expiry), 1e-6, "average price");
        for chance in [1e-6, 0.01, 0.3, 0.5, 0.9, 0.999] {
            let level = surface.quantile(chance, expiry).unwrap();
            let below = surface.chance_below(level, expiry).unwrap();
            close(below, chance, 1e-12, "there and back");
        }
    }
}

/// The quotes come from a model whose chances are known.
#[test]
fn chances_of_a_known_model_are_found_again() {
    let params = HestonParams {
        v0: 0.0175,
        kappa: 3.0,
        theta: 0.0225,
        xi: 0.45,
        rho: -0.6,
    };
    let expiry = 30.0 / 365.0;
    let growth = (MARKET.rate * expiry).exp();
    let put = |strike: f64| heston::price(&MARKET, &params, &Vanilla::put(strike, expiry)).unwrap();
    let quotes: Vec<VolQuote> = (0..41)
        .map(|i| {
            let option = Vanilla::call(88.0 + 0.5 * f64::from(i), expiry);
            VolQuote {
                strike: option.strike,
                expiry,
                vol: heston::smile_vol(&MARKET, &params, &option).unwrap(),
                error: 0.0,
            }
        })
        .collect();
    let surface = Surface::fit(&MARKET, &quotes).unwrap();
    for level in [90.0, 95.0, 98.0, 100.0, 102.0, 105.0] {
        let h = 0.01;
        let truth = growth * (put(level + h) - put(level - h)) / (2.0 * h);
        let below = surface.chance_below(level, expiry).unwrap();
        close(below, truth, 3e-3, &format!("chance to end below {level}"));
        // The volatility of the strike alone gets the middle wrong.
        if level == 100.0 {
            let sd = surface.vol(level, expiry).unwrap() * expiry.sqrt();
            let d = (level / MARKET.forward(expiry)).ln() / sd + 0.5 * sd;
            let shortcut = options_pricer::math::norm_cdf(d);
            assert!(shortcut - truth > 0.04, "{shortcut} and {truth}");
        }
    }
}

/// No quote holds the curve beyond the last strike. A price there that is only a
/// little too high must not turn it into nonsense.
#[test]
fn chances_beyond_the_last_strike_stay_sensible() {
    let params = HestonParams {
        v0: 0.0175,
        kappa: 3.0,
        theta: 0.0225,
        xi: 0.45,
        rho: -0.6,
    };
    let exact: Vec<VolQuote> = (0..26)
        .map(|i| {
            let option = Vanilla::call(75.0 + 2.0 * f64::from(i), 1.0);
            VolQuote {
                strike: option.strike,
                expiry: 1.0,
                vol: heston::smile_vol(&MARKET, &params, &option).unwrap(),
                error: 0.0,
            }
        })
        .collect();
    let put = |strike: f64| heston::price(&MARKET, &params, &Vanilla::put(strike, 1.0)).unwrap();
    for points in [0.0, 0.003, 0.005, 0.02] {
        let mut quotes = exact.clone();
        quotes[25].vol += points;
        let surface = Surface::fit(&MARKET, &quotes).unwrap();
        assert_eq!(surface.arbitrage(5.0), vec![], "{points}");
        for level in [80.0, 100.0, 120.0, 130.0, 140.0, 150.0, 200.0] {
            let h = 0.01;
            let truth = MARKET.rate.exp() * (put(level + h) - put(level - h)) / (2.0 * h);
            let below = surface.chance_below(level, 1.0).unwrap();
            let what = format!("chance to end below {level} with {points} added");
            close(below, truth, 1e-4 + 2.0 * points, &what);
            assert!(below <= 1.0, "{what}: {below}");
        }
    }
}

#[test]
fn impossible_questions_are_refused() {
    let surface = sloped();
    for chance in [-0.1, 0.0, 1.0, 1.5, f64::NAN] {
        assert!(surface.quantile(chance, 0.5).is_err(), "{chance}");
    }
    for (level, expiry) in [(0.0, 0.5), (-5.0, 0.5), (100.0, 0.0), (f64::NAN, 1.0)] {
        assert!(surface.chance_below(level, expiry).is_err());
        assert!(surface.density(level, expiry).is_err());
    }
    assert!(surface.quantile(0.5, -1.0).is_err());
}
