//! Rates and forward prices read from calls and puts.

use options_pricer::chain::Quote;
use options_pricer::parity::{self, Parity};
use options_pricer::rng::Rng;
use options_pricer::{black_scholes, Market, PricingError, Vanilla};

/// A call and a put at each strike, with a volatility smile.
fn chain(spot: f64, rate: f64, dividend: f64, expiry: f64, strikes: &[f64]) -> Vec<Quote> {
    let mut quotes = Vec::new();
    for &strike in strikes {
        let vol = 0.2 + 0.3 * (strike / spot).ln().powi(2) - 0.1 * (strike / spot).ln();
        let m = Market::new(spot, rate, dividend, vol);
        for option in [Vanilla::call(strike, expiry), Vanilla::put(strike, expiry)] {
            let price = black_scholes::price(&m, &option).unwrap();
            quotes.push(Quote {
                option,
                price,
                error: 0.0,
            });
        }
    }
    quotes
}

const STRIKES: [f64; 9] = [80.0, 85.0, 90.0, 95.0, 100.0, 105.0, 110.0, 115.0, 120.0];

#[test]
fn every_expiry_has_its_own_rates() {
    let truth = [(0.1, 0.05, 0.0), (0.5, 0.04, 0.03), (2.0, 0.035, 0.01)];
    let mut quotes = Vec::new();
    for (expiry, rate, dividend) in truth {
        quotes.extend(chain(100.0, rate, dividend, expiry, &STRIKES));
    }
    // The order makes no difference.
    quotes.reverse();
    let found = Parity::fit(100.0, &quotes).unwrap();
    assert_eq!(found.expiries.len(), 3);
    for (f, (expiry, rate, dividend)) in found.expiries.iter().zip(truth) {
        assert_eq!((f.expiry, f.pairs.len()), (expiry, 9));
        assert!((f.rate - rate).abs() < 1e-11, "{f:?}");
        assert!((f.dividend - dividend).abs() < 1e-11, "{f:?}");
        let forward = Market::new(100.0, rate, dividend, 0.0).forward(expiry);
        assert!((f.price - forward).abs() < 1e-10, "{f:?}");
        assert!(f.error.unwrap() < 1e-11);
        assert!(f.pairs.iter().all(|p| !p.suspect && p.gap.abs() < 1e-11));
    }
    // A long expiry says much more about a yearly rate than a short one.
    assert!((found.rate - 0.035).abs() < 5e-4, "{}", found.rate);
    assert!((found.dividend - 0.01).abs() < 2e-3, "{}", found.dividend);
}

#[test]
fn a_wrong_price_is_found_and_left_out() {
    let good = chain(100.0, 0.04, 0.01, 0.25, &STRIKES);
    for i in 0..good.len() {
        for change in [-0.5, 0.5, 4.0] {
            let mut quotes = good.clone();
            quotes[i].price += change;
            if quotes[i].price < 0.0 {
                continue;
            }
            let found = Parity::fit(100.0, &quotes).unwrap();
            for p in &found.expiries[0].pairs {
                let wrong = p.strike == quotes[i].option.strike;
                assert_eq!(p.suspect, wrong, "{change} at {}", p.strike);
                // Every second quote is a put, which counts the other way.
                let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                let gap = if wrong { sign * change } else { 0.0 };
                assert!((p.gap - gap).abs() < 1e-10, "{p:?}");
            }
            assert!((found.rate - 0.04).abs() < 1e-10);
            assert!((found.dividend - 0.01).abs() < 1e-10);
        }
    }
}

#[test]
fn the_error_says_how_far_to_trust_the_rate() {
    let good = chain(100.0, 0.04, 0.01, 0.25, &STRIKES);
    let mut rng = Rng::new(7);
    let trials = 2_000;
    let (mut within, mut flagged, mut forward) = (0, 0, 0.0_f64);
    for _ in 0..trials {
        let mut quotes = good.clone();
        for q in &mut quotes {
            // Noise of a few ticks, then rounded to the tick.
            q.price = (20.0 * (q.price + 0.03 * rng.normal())).round() / 20.0;
        }
        let found = &Parity::fit(100.0, &quotes).unwrap().expiries[0];
        within += u32::from((found.rate - 0.04).abs() < 2.0 * found.error.unwrap());
        flagged += found.pairs.iter().filter(|p| p.suspect).count();
        forward += (found.price - 100.0 * (0.03_f64 * 0.25).exp()).powi(2);
    }
    // With nine pairs, 91% of the answers should lie within two standard errors.
    let within = f64::from(within) / f64::from(trials);
    assert!((0.88..0.94).contains(&within), "{within}");
    // Ordinary noise is seldom taken for a wrong price.
    let flagged = flagged as f64 / f64::from(9 * trials);
    assert!(flagged < 0.01, "{flagged}");
    // The forward price is known to within a tick although the rate is not.
    let forward = (forward / f64::from(trials)).sqrt();
    assert!(forward < 0.02, "{forward}");
}

/// Buyers and sellers are far apart for options in the money, and the middle of
/// their prices can be far from the truth.
#[test]
fn vague_prices_count_little() {
    let mut quotes = chain(100.0, 0.04, 0.01, 0.25, &STRIKES);
    let mut rng = Rng::new(3);
    for q in &mut quotes {
        let inside = q.option.kind.sign() * (100.0 - q.option.strike);
        q.error = 0.005 + 0.1 * inside.max(0.0);
        q.price += q.error * (2.0 * rng.uniform() - 1.0);
    }
    let error = |quotes: &[Quote]| {
        let found = &Parity::fit(100.0, quotes).unwrap().expiries[0];
        assert!(found.pairs.iter().all(|p| !p.suspect), "{found:?}");
        (found.price - 100.0 * (0.03_f64 * 0.25).exp()).abs()
    };
    let careful = error(&quotes);
    for q in &mut quotes {
        q.error = 0.0;
    }
    let careless = error(&quotes);
    assert!(careful < 0.02, "{careful}");
    assert!(careless > 5.0 * careful, "{careless} and {careful}");
}

#[test]
fn the_spot_can_be_read_from_the_quotes_too() {
    // One expiry cannot tell the dividends, so the spot is less by them.
    let one = chain(250.0, 0.04, 0.03, 0.5, &[230.0, 250.0, 270.0]);
    let expected = 250.0 * (-0.03_f64 * 0.5).exp();
    let found = parity::spot(&one, None, None).unwrap();
    assert!((found - expected).abs() < 1e-9, "{found}");
    assert!(Parity::fit(found, &one).unwrap().dividend.abs() < 1e-9);
    // Someone who knows them can.
    let known = parity::spot(&one, None, Some(0.03)).unwrap();
    assert!((known - 250.0).abs() < 1e-9, "{known}");

    // Several can, with prices rounded to 0.05 and rates that change with time.
    let mut quotes = Vec::new();
    for (expiry, rate) in [(0.1, 0.05), (0.3, 0.045), (0.6, 0.04), (1.0, 0.04)] {
        let strikes = STRIKES.map(|k| 2.5 * k);
        quotes.extend(chain(250.0, rate, 0.03, expiry, &strikes));
    }
    for q in &mut quotes {
        q.price = (20.0 * q.price).round() / 20.0;
    }
    let found = parity::spot(&quotes, None, None).unwrap();
    assert!((found - 250.0).abs() < 0.05, "{found}");
    // The forward prices do not depend on the spot.
    let known = Parity::fit(250.0, &quotes).unwrap();
    let guessed = Parity::fit(found, &quotes).unwrap();
    for (a, b) in known.expiries.iter().zip(&guessed.expiries) {
        assert!((a.price - b.price).abs() < 1e-4, "{a:?} {b:?}");
    }
    assert!(parity::spot(&[], None, None).is_err());
    assert!(parity::spot(&one[..2], None, None).is_err());
}

/// With a week left, a point more or less of interest moves a call against a put by
/// a fiftieth of a percent of the strike. Prices rounded to 0.05 hide that.
#[test]
fn a_few_days_say_little_about_the_interest_rate() {
    let mut rng = Rng::new(5);
    let strikes = STRIKES.map(|k| 240.0 * k);
    let (mut rate, mut spot, mut known) = (0.0, 0.0, 0.0);
    let trials = 200;
    for _ in 0..trials {
        let mut quotes = chain(24_000.0, 0.065, 0.0, 7.0 / 365.0, &strikes);
        for q in &mut quotes {
            // The middle of bid and ask, for buyers and sellers 30 points apart.
            q.price = (20.0 * (q.price + 4.0 * rng.normal()).max(0.0)).round() / 20.0;
            q.error = 15.0;
        }
        let read = parity::spot(&quotes, None, None).unwrap();
        let found = Parity::fit(read, &quotes).unwrap();
        let alone = &found.expiries[0];
        // The error includes what is known about interest rates in general.
        assert!(found.error.unwrap() < alone.error.unwrap().min(0.03));
        assert!(found.trust > 0.2 && found.trust < 0.95, "{found:?}");
        assert!(found.dividend.abs() < 1e-9, "{found:?}");
        rate += (found.rate - 0.065).powi(2);
        spot += (read - 24_000.0).powi(2);
        known += (parity::spot(&quotes, Some(0.065), None).unwrap() - 24_000.0).powi(2);
    }
    let [rate, spot, known] = [rate, spot, known].map(|sum: f64| (sum / f64::from(trials)).sqrt());
    assert!(rate < 0.02, "{rate}");
    assert!(spot < 10.0, "{spot}");
    assert!(known < 2.5, "{known}");
}

/// Dividends come in lumps, so no straight line leads back from the forward prices
/// to the spot. Half a percent paid just before the last date must not carry it away.
#[test]
fn lumps_of_dividends_move_the_spot_little() {
    let mut quotes = Vec::new();
    for (days, paid) in [(6.0, 0.0), (25.0, 0.001), (53.0, 0.001), (81.0, 0.006)] {
        let expiry = days / 365.0;
        let strikes = STRIKES.map(|k| 240.0 * k);
        let dividend = -f64::ln(1.0 - paid) / expiry;
        quotes.extend(chain(24_000.0, 0.065, dividend, expiry, &strikes));
    }
    for q in &mut quotes {
        q.price = (20.0 * q.price).round() / 20.0;
    }
    let found = parity::spot(&quotes, None, None).unwrap();
    assert!((found - 24_000.0).abs() < 15.0, "{found}");
    // On its own, the last date would say 144 points less.
    let last = parity::spot(&quotes[54..], None, None).unwrap();
    assert!((found - last - 144.0).abs() < 15.0, "{last}");
}

#[test]
fn two_pairs_are_enough_but_say_nothing_about_the_error() {
    let mut quotes = chain(50.0, 0.07, 0.0, 1.0, &[45.0, 55.0]);
    // Quotes without a twin do not count, and neither do repeated ones.
    quotes.extend(chain(50.0, 0.2, 0.1, 1.0, &[55.0]));
    quotes.push(Quote {
        option: Vanilla::call(60.0, 1.0),
        price: 3.0,
        error: 0.0,
    });
    quotes.push(Quote {
        option: Vanilla::put(50.0, 2.0),
        price: 4.0,
        error: 0.0,
    });
    let found = Parity::fit(50.0, &quotes).unwrap();
    assert_eq!(found.expiries.len(), 1);
    assert_eq!(found.expiries[0].pairs.len(), 2);
    assert_eq!(found.expiries[0].error, None);
    assert!((found.rate - 0.07).abs() < 1e-12);
    assert!(found.dividend.abs() < 1e-12);
}

#[test]
fn useless_quotes_are_refused() {
    let good = chain(100.0, 0.04, 0.01, 0.25, &STRIKES);
    let refusal = |spot: f64, quotes: &[Quote]| match Parity::fit(spot, quotes) {
        Err(PricingError::InvalidInput { name, .. }) => name,
        other => panic!("{other:?}"),
    };
    let calls: Vec<Quote> = good.iter().step_by(2).copied().collect();
    let pairs = "number of strikes with both a call and a put";
    assert_eq!(refusal(100.0, &[]), pairs);
    assert_eq!(refusal(100.0, &calls), pairs);
    assert_eq!(refusal(100.0, &good[..2]), pairs);
    assert_eq!(refusal(0.0, &good), "spot");

    let mut broken = good.clone();
    broken[3].price = f64::NAN;
    assert_eq!(refusal(100.0, &broken), "price");
    let mut broken = good.clone();
    broken[3].error = -1.0;
    assert_eq!(refusal(100.0, &broken), "error of a price");
    // Puts and calls mixed up: the call now costs more at higher strikes.
    let mut swapped = good;
    for pair in swapped.chunks_mut(2) {
        let (call, put) = (pair[0].price, pair[1].price);
        (pair[0].price, pair[1].price) = (put, call);
    }
    let discount = "discount factor behind the calls and puts";
    assert_eq!(refusal(100.0, &swapped), discount);
}
