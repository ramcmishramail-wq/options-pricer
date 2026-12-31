//! The volatility that all options expect together, against theory.

use options_pricer::chain::{self, Quote};
use options_pricer::surface::{Slice, Surface, Svi};
use options_pricer::vol_index::{self, Strip};
use options_pricer::{
    black_scholes, heston, HestonParams, Market, OptionKind, PricingError, Vanilla,
};

fn quote(kind: OptionKind, strike: f64, expiry: f64, price: f64) -> Quote {
    Quote {
        option: Vanilla {
            kind,
            strike,
            expiry,
        },
        price,
        error: 0.0,
    }
}

/// Calls and puts at 41 strikes that end `reach` standard deviations away.
fn quotes(m: &Market, p: &HestonParams, expiry: f64, reach: f64) -> Vec<Quote> {
    let sd = expected(p, expiry) * expiry.sqrt();
    let mut quotes = Vec::new();
    for i in -20..=20 {
        let strike = m.forward(expiry) * (0.05 * f64::from(i) * reach * sd).exp();
        for kind in [OptionKind::Call, OptionKind::Put] {
            let mut quote = quote(kind, strike, expiry, 0.0);
            quote.price = heston::price(m, p, &quote.option).unwrap();
            quotes.push(quote);
        }
    }
    quotes
}

/// What volatility will be until the expiry on average, known exactly in this model:
/// its square starts at `v0` and moves towards `theta`.
fn expected(p: &HestonParams, expiry: f64) -> f64 {
    let fading = (1.0 - (-p.kappa * expiry).exp()) / (p.kappa * expiry);
    (p.theta + (p.v0 - p.theta) * fading).sqrt()
}

fn fitted(m: &Market, quotes: &[Quote]) -> Surface {
    let verdicts = chain::screen(m, quotes);
    let used: Vec<_> = verdicts.iter().filter_map(|v| v.used()).collect();
    Surface::fit(m, &used).unwrap()
}

/// A small made-up table, added up by hand with the formula in NSE's white paper on
/// India VIX.
#[test]
fn the_formula_of_the_exchanges() {
    let (expiry, forward) = (0.1, 101.0);
    let rate = 0.05;
    let m = Market::new(100.0, rate, rate - f64::ln(1.01) / expiry, 0.0);
    assert!((m.forward(expiry) - forward).abs() < 1e-12);
    let mut quotes = Vec::new();
    for (strike, call, put) in [
        (105.0, 1.55, 5.45),
        (90.0, 11.30, 0.40),
        (94.0, 8.10, 0.95),
        (98.0, 5.05, 2.00),
        (100.0, 3.80, 2.75),
        (110.0, 0.50, 9.40),
    ] {
        quotes.push(quote(OptionKind::Call, strike, expiry, call));
        quotes.push(quote(OptionKind::Put, strike, expiry, put));
    }
    // An option that is listed twice counts once.
    quotes.push(quote(OptionKind::Call, 105.0, expiry, 9.0));

    let strips = vol_index::strips(&m, &quotes).unwrap();
    let strip = strips[0];
    assert_eq!((strips.len(), strip.strikes), (1, 6));
    assert_eq!((strip.lowest, strip.highest), (90.0, 110.0));
    let sum = f64::exp(rate * expiry)
        * (4.0 * 0.40 / 8100.0
            + 4.0 * 0.95 / 8836.0
            + 3.0 * 2.00 / 9604.0
            + 3.5 * 3.275 / 10_000.0
            + 5.0 * 1.55 / 11_025.0
            + 5.0 * 0.50 / 12_100.0);
    let variance = 2.0 / expiry * sum - 0.01 * 0.01 / expiry;
    assert!((strip.vol - variance.sqrt()).abs() < 1e-12, "{strip:?}");
}

#[test]
fn curves_know_what_the_formula_misses() {
    let m = Market::new(24_000.0, 0.065, 0.012, 0.0);
    for (v0, theta, xi, rho) in [
        (0.0175, 0.0225, 0.45, -0.6),
        (0.04, 0.02, 0.3, -0.3),
        (0.012, 0.05, 0.6, 0.2),
    ] {
        let p = HestonParams {
            v0,
            kappa: 3.0,
            theta,
            xi,
            rho,
        };
        for days in [7.0, 30.0, 91.0] {
            let expiry = days / 365.0;
            let truth = expected(&p, expiry);
            for (reach, most, least) in [(1.5, 6e-4, 2e-3), (2.0, 3e-4, 5e-4), (3.0, 3e-4, 0.0)] {
                let quotes = quotes(&m, &p, expiry, reach);
                let curves = fitted(&m, &quotes).expected_vol(expiry).unwrap();
                let formula = vol_index::strips(&m, &quotes).unwrap()[0].vol;
                let case = format!("{p:?} {days} days, {reach} sd: {truth} {curves} {formula}");
                assert!((curves - truth).abs() < most, "{case}");
                // Without the strikes that are far out, the sum is too low.
                if least > 0.0 {
                    assert!(truth - formula > least, "{case}");
                }
            }
        }
    }
}

#[test]
fn one_volatility_for_all_strikes_is_the_answer() {
    let m = Market::new(100.0, 0.03, 0.01, 0.0);
    let flat = |expiry: f64, vol: f64| {
        let svi = Svi {
            a: vol * vol * expiry,
            b: 0.0,
            rho: 0.0,
            m: 0.0,
            s: 0.1,
        };
        Slice::known(expiry, svi)
    };
    let near = flat(23.0 / 365.0, 0.13);
    let far = flat(51.0 / 365.0, 0.15);
    let surface = Surface::from_slices(&m, vec![far, near]).unwrap();
    for (days, vol) in [(1.0, 0.13), (23.0, 0.13), (51.0, 0.15), (400.0, 0.15)] {
        let got = surface.expected_vol(days / 365.0).unwrap();
        assert!((got - vol).abs() < 1e-7, "{days} days: {got}");
    }

    // Between two expiries, both ways add up the variance at a steady pace.
    let strips = [(near.expiry, 0.13), (far.expiry, 0.15)].map(|(expiry, vol)| Strip {
        expiry,
        strikes: 9,
        lowest: 80.0,
        highest: 120.0,
        vol,
    });
    for days in [1.0, 23.0, 30.0, 50.0, 51.0, 90.0] {
        let time = days / 365.0;
        let (one, other) = (
            surface.expected_vol(time).unwrap(),
            vol_index::over(&strips, time).unwrap(),
        );
        assert!((one - other).abs() < 1e-7, "{days} days: {one} {other}");
    }
}

/// All those options together pay `-2 ln(S/F)` in the end, so the same number is the
/// average of that over the final prices, by the chance of each.
#[test]
fn chances_give_the_same_answer() {
    let m = Market::new(24_000.0, 0.065, 0.012, 0.0);
    let days = |days: f64| days / 365.0;
    let slices = [
        (days(30.0), 0.0009, 0.018, -0.35, 0.004, 0.035),
        (days(91.0), 0.0030, 0.040, -0.50, 0.010, 0.080),
        (days(365.0), 0.0100, 0.110, -0.20, -0.02, 0.200),
    ]
    .map(|(expiry, a, b, rho, m, s)| Slice::known(expiry, Svi { a, b, rho, m, s }));
    let surface = Surface::from_slices(&m, slices.to_vec()).unwrap();
    assert!(surface.arbitrage(0.5).is_empty());
    let mut totals = Vec::new();
    for slice in slices {
        let expiry = slice.expiry;
        let forward = m.forward(expiry);
        let sd = surface.vol(forward, expiry).unwrap() * expiry.sqrt();
        // Simpson's rule in the logarithm. These curves have long tails, so it goes 60
        // standard deviations out on either side.
        let half: i32 = 3_000;
        let step = 0.02 * sd;
        let (mut all, mut total) = (0.0, 0.0);
        for i in -half..=half {
            let log = f64::from(i) * step;
            let level = forward * log.exp();
            let weight = match i {
                _ if i.abs() == half => 1.0,
                _ if (i + half) % 2 == 1 => 4.0,
                _ => 2.0,
            };
            let chance = weight * step / 3.0 * level * surface.density(level, expiry).unwrap();
            all += chance;
            total += chance * -2.0 * log;
        }
        let got = surface.expected_vol(expiry).unwrap();
        let want = (total / expiry).sqrt();
        assert!((all - 1.0).abs() < 1e-6, "{expiry}: {all}");
        assert!((got - want).abs() < 2e-6, "{expiry}: {got} {want}");
        totals.push(got * got * expiry);
    }

    // Halfway between two expiries, and outside them.
    let middle = days(228.0);
    let want = (0.5 * (totals[1] + totals[2]) / middle).sqrt();
    let got = surface.expected_vol(middle).unwrap();
    assert!((got - want).abs() < 1e-12, "{got} {want}");
    for (time, i) in [(days(3.0), 0), (days(700.0), 2)] {
        let want = (totals[i] / slices[i].expiry).sqrt();
        let got = surface.expected_vol(time).unwrap();
        assert!((got - want).abs() < 1e-12, "{got} {want}");
    }
}

/// A curve can follow the quotes closely and still turn up steeply where there are
/// none. This one does so beyond 3.3% above the forward price.
#[test]
fn a_wild_end_of_a_curve_does_not_count() {
    let m = Market::new(24_000.0, 0.065, 0.012, 0.0);
    let expiry = 7.0 / 365.0;
    let svi = Svi {
        a: 0.0002843,
        b: 0.12443,
        rho: 0.98834,
        m: 0.10039,
        s: 0.009124,
    };
    let whole = Slice::known(expiry, svi);
    let limited = Slice {
        reach: (-0.033, 0.033),
        ..whole
    };
    let result = |slice: Slice| {
        let surface = Surface::from_slices(&m, vec![slice]).unwrap();
        let vol = surface.vol(m.forward(expiry), expiry).unwrap();
        (surface.expected_vol(expiry).unwrap(), vol)
    };
    let (vol, at_the_money) = result(limited);
    assert!((vol - at_the_money).abs() < 2e-3, "{vol} {at_the_money}");
    let (wild, _) = result(whole);
    assert!(wild > vol + 0.03, "the test is too easy: {wild} {vol}");
}

#[test]
fn nonsense_is_refused() {
    let m = Market::new(100.0, 0.05, 0.0, 0.0);
    let price = |strike: f64, kind| {
        let mut quote = quote(kind, strike, 0.5, 0.0);
        quote.price = black_scholes::price(&m.with_vol(0.2), &quote.option).unwrap();
        quote
    };
    let refused = |quotes: &[Quote]| match vol_index::strips(&m, quotes) {
        Err(PricingError::InvalidInput { name, .. }) => name,
        other => panic!("{other:?}"),
    };
    let sides = "number of expiries with options out of the money on both sides";
    let both = |strikes: &[f64]| -> Vec<Quote> {
        let pair = |&strike: &f64| [OptionKind::Call, OptionKind::Put].map(|k| price(strike, k));
        strikes.iter().flat_map(pair).collect()
    };
    assert_eq!(refused(&[]), sides);
    // All strikes on one side of the forward price.
    assert_eq!(refused(&both(&[110.0, 120.0, 130.0])), sides);
    assert_eq!(refused(&both(&[80.0, 90.0, 100.0])), sides);
    // No strike with both a call and a put.
    let calls: Vec<Quote> = [80.0, 90.0, 100.0, 110.0]
        .map(|strike| price(strike, OptionKind::Call))
        .into();
    assert_eq!(refused(&calls), sides);
    // The strike next to the forward price has lost its put, so the one before it
    // stands in.
    let strikes: Vec<f64> = (30..90).map(|i| 2.0 * f64::from(i)).collect();
    let mut quotes = both(&strikes);
    let whole = vol_index::strips(&m, &quotes).unwrap();
    quotes.retain(|q| q.option != Vanilla::put(102.0, 0.5));
    let mended = vol_index::strips(&m, &quotes).unwrap();
    assert_eq!((whole[0].strikes, mended[0].strikes), (60, 60));
    assert!((whole[0].vol - 0.2).abs() < 5e-4, "{whole:?}");
    assert!((mended[0].vol - 0.2).abs() < 5e-4, "{mended:?}");

    let mut wrong = both(&[90.0, 100.0, 110.0]);
    wrong[0].price = f64::NAN;
    assert_eq!(refused(&wrong), "price");
    assert!(vol_index::over(&[], 0.1).is_err());
    assert!(vol_index::over(&whole, 0.0).is_err());
    assert!(vol_index::over(&whole, f64::NAN).is_err());

    // Total variance that rises by 2 for each unit of moneyness, the most there can
    // be, puts no limit on what the far strikes cost together.
    let steepest = Svi {
        a: 0.01,
        b: 1.0,
        rho: -1.0,
        m: 0.0,
        s: 0.1,
    };
    let surface = Surface::from_slices(&m, vec![Slice::known(0.5, steepest)]).unwrap();
    assert!(matches!(
        surface.expected_vol(0.5),
        Err(PricingError::NoConvergence { .. })
    ));
    assert!(surface.expected_vol(0.0).is_err());
    let mut backwards = Slice::known(0.5, steepest);
    backwards.reach = (0.1, -0.1);
    assert!(Surface::from_slices(&m, vec![backwards]).is_err());
}
