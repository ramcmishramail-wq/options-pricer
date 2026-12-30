//! Which quotes a volatility curve should follow, and which it should not.

use options_pricer::chain::{self, Quote, Verdict};
use options_pricer::heston::{self, VolQuote};
use options_pricer::parity::Parity;
use options_pricer::rng::Rng;
use options_pricer::surface::Surface;
use options_pricer::{black_scholes, HestonParams, Market, OptionKind, Vanilla};

/// Calls and puts from a Heston model, rounded to `tick`.
fn quotes(m: &Market, strikes: &[f64], expiry: f64, tick: f64) -> Vec<Quote> {
    let params = HestonParams {
        v0: 0.045,
        kappa: 2.0,
        theta: 0.055,
        xi: 0.55,
        rho: -0.65,
    };
    let mut quotes = Vec::new();
    for &strike in strikes {
        for option in [Vanilla::call(strike, expiry), Vanilla::put(strike, expiry)] {
            let price = heston::price(m, &params, &option).unwrap();
            quotes.push(Quote {
                option,
                price: (price / tick).round() * tick,
                error: 0.0,
            });
        }
    }
    quotes
}

fn used(verdicts: &[Verdict]) -> Vec<VolQuote> {
    verdicts.iter().filter_map(Verdict::used).collect()
}

const MARKET: Market = Market {
    spot: 100.0,
    rate: 0.04,
    dividend: 0.01,
    vol: 0.0,
};

#[test]
fn good_quotes_are_never_blamed() {
    for count in 5..=15 {
        for expiry in [0.1, 0.5, 1.5] {
            let width = 60.0 * f64::sqrt(expiry);
            let strikes: Vec<f64> = (0..count)
                .map(|i| (100.0 + width * (i as f64 / (count - 1) as f64 - 0.5)).round())
                .collect();
            let quotes = quotes(&MARKET, &strikes, expiry, 0.01);
            let verdicts = chain::screen(&MARKET, &quotes);
            let forward = MARKET.forward(expiry);
            for (q, verdict) in quotes.iter().zip(&verdicts) {
                let Vanilla { kind, strike, .. } = q.option;
                let outside = kind.sign() * (strike - forward) > 0.0;
                let expected = match verdict {
                    Verdict::Used(_) => outside,
                    Verdict::Spare(_) => !outside,
                    _ => false,
                };
                assert!(expected, "{count} strikes, {q:?}: {verdict:?}");
            }
            assert!(Surface::fit(&MARKET, &used(&verdicts)).is_ok());
        }
    }
}

/// Far from the money, half a price step is a large part of the price.
#[test]
fn rounding_is_no_reason_for_blame() {
    for vol in [0.1, 0.14, 0.25, 0.4] {
        for (days, tick) in [(2.0, 0.01), (30.0, 0.01), (90.0, 0.05), (365.0, 0.01)] {
            let (m, expiry) = (MARKET.with_vol(vol), days / 365.0);
            let mut quotes = Vec::new();
            for i in -60..=60 {
                let distance = f64::from(i) / 12.0 * vol * f64::sqrt(expiry);
                let strike = (1e4 * distance.exp()).round() / 100.0;
                for option in [Vanilla::call(strike, expiry), Vanilla::put(strike, expiry)] {
                    let exact = black_scholes::price(&m, &option).unwrap();
                    let price = (exact / tick).round() * tick;
                    if price > 0.0 {
                        quotes.push(Quote {
                            option,
                            price,
                            error: 0.0,
                        });
                    }
                }
            }
            for (q, verdict) in quotes.iter().zip(chain::screen(&MARKET, &quotes)) {
                let blamed = matches!(verdict, Verdict::Odd(_) | Verdict::Impossible(_));
                assert!(!blamed, "{vol}: {q:?}: {verdict:?}");
                // The true volatility lies within the error of the one found.
                if let Some(found) = verdict.vol() {
                    let miss = (found.vol - vol).abs();
                    assert!(miss <= found.error + 1e-9, "{vol}: {q:?}: {found:?}");
                }
            }
        }
    }
}

#[test]
fn a_wrong_price_is_found_and_replaced_by_its_twin() {
    let strikes: Vec<f64> = (0..11).map(|i| 75.0 + 5.0 * i as f64).collect();
    let good = quotes(&MARKET, &strikes, 0.5, 0.01);
    let truth = Surface::fit(&MARKET, &used(&chain::screen(&MARKET, &good))).unwrap();
    for i in 0..good.len() {
        for factor in [0.7, 1.4] {
            let mut quotes = good.clone();
            quotes[i].price *= factor;
            let verdicts = chain::screen(&MARKET, &quotes);
            let twin = if i % 2 == 0 { i + 1 } else { i - 1 };
            for (j, verdict) in verdicts.iter().enumerate() {
                let blamed = matches!(verdict, Verdict::Odd(_) | Verdict::Impossible(_));
                assert_eq!(blamed, j == i, "{:?}: {verdict:?}", quotes[j]);
            }
            // The twin counts either way, unless both are gone.
            let outside = matches!(chain::screen(&MARKET, &good)[i], Verdict::Used(_));
            if outside || matches!(verdicts[i], Verdict::Odd(_)) {
                assert!(matches!(verdicts[twin], Verdict::Used(_)), "{i}");
            }
            let surface = Surface::fit(&MARKET, &used(&verdicts)).unwrap();
            for &strike in &strikes {
                let miss = surface.vol(strike, 0.5).unwrap() - truth.vol(strike, 0.5).unwrap();
                assert!(miss.abs() < 2e-3, "{factor} at {i}: {miss} at {strike}");
            }
        }
    }
}

#[test]
fn calls_alone_are_enough() {
    let strikes: Vec<f64> = (0..11).map(|i| 75.0 + 5.0 * i as f64).collect();
    let mut calls = quotes(&MARKET, &strikes, 0.5, 0.01);
    calls.retain(|q| q.option.kind == OptionKind::Call);
    let verdicts = chain::screen(&MARKET, &calls);
    assert_eq!(used(&verdicts).len(), 11, "{verdicts:?}");

    calls[7].price += 0.5;
    let verdicts = chain::screen(&MARKET, &calls);
    assert!(matches!(verdicts[7], Verdict::Odd(_)), "{verdicts:?}");
    assert_eq!(used(&verdicts).len(), 10);
}

/// The middle of two prices that are far apart can be less than the option would
/// pay at once. That is no mistake, unless the gap is too small to explain it.
#[test]
fn a_price_can_be_too_vague_to_say_anything() {
    let strikes: Vec<f64> = (0..9).map(|i| 80.0 + 5.0 * f64::from(i)).collect();
    let mut quotes = quotes(&MARKET, &strikes, 0.1, 0.01);
    let expected = chain::screen(&MARKET, &quotes);
    // The call 80 pays 20.2 at once, counting interest and dividends.
    assert_eq!(quotes[0].option, Vanilla::call(80.0, 0.1));
    quotes[0].price = 19.7;
    for (error, fine) in [(0.0, false), (0.3, false), (0.6, true)] {
        quotes[0].error = error;
        let verdicts = chain::screen(&MARKET, &quotes);
        match verdicts[0] {
            Verdict::Vague => assert!(fine, "{error}"),
            Verdict::Impossible(_) => assert!(!fine, "{error}"),
            ref other => panic!("{other:?}"),
        }
        assert_eq!(verdicts[1..], expected[1..]);
    }
}

#[test]
fn vague_prices_hardly_count() {
    let strikes: Vec<f64> = (0..11).map(|i| 75.0 + 5.0 * i as f64).collect();
    let mut quotes = quotes(&MARKET, &strikes, 0.5, 0.01);
    // The 85 put was between 0.4 and 2.4, and the 120 call can be anything.
    (quotes[5].price, quotes[5].error) = (1.4 + 0.3, 1.0);
    (quotes[18].price, quotes[18].error) = (0.9, 1e6);
    let verdicts = chain::screen(&MARKET, &quotes);
    // Neither price is wrong, given how little it claims.
    assert_eq!(used(&verdicts).len(), 11, "{verdicts:?}");
    let [exact, vague] = [verdicts[1].vol().unwrap(), verdicts[5].vol().unwrap()];
    assert!(vague.error > 0.05 && exact.error < 1e-3);

    let surface = Surface::fit(&MARKET, &used(&verdicts)).unwrap();
    assert!((surface.vol(85.0, 0.5).unwrap() - 0.2538).abs() < 1e-3);
    assert!((surface.vol(120.0, 0.5).unwrap() - 0.168).abs() < 1e-3);
    assert!(surface.slices()[0].rmse < 1e-3);
    let fit = heston::calibrate(&MARKET, &used(&verdicts)).unwrap();
    assert!((fit.params.rho + 0.65).abs() < 0.05, "{fit:?}");
    assert!(fit.rmse < 2e-3, "{fit:?}");
}

/// A table like those of an exchange: many strikes, a buying and a selling
/// price for each option that are wider in the money, and one quote in twenty
/// left over from when the share price was up to a few percent different.
fn exchange_table(rng: &mut Rng, m: &Market, params: &HestonParams, expiry: f64) -> Vec<Quote> {
    let forward = m.forward(expiry);
    let width = 4.0 * (params.v0 * expiry).sqrt();
    let mut quotes = Vec::new();
    let mut strike = (forward * (-width).exp() / 100.0).ceil() * 100.0;
    while strike < forward * width.exp() {
        for option in [Vanilla::call(strike, expiry), Vanilla::put(strike, expiry)] {
            let old = rng.uniform() < 0.05;
            let move_since = if old { 0.02 * rng.normal() } else { 0.0 };
            let then = m.with_spot(m.spot * f64::exp(move_since));
            let price = heston::price(&then, params, &option).unwrap();
            let inside = option.payoff(forward);
            let gap = 0.05 + 0.001 * price + 0.004 * inside * f64::exp(0.7 * rng.normal());
            let bid = ((price - gap * rng.uniform()) / 0.05).floor() * 0.05;
            let ask = ((price + gap * rng.uniform()) / 0.05).ceil() * 0.05;
            if bid > 0.0 {
                quotes.push(Quote {
                    option,
                    price: 0.5 * (bid + ask),
                    error: 0.5 * (ask - bid),
                });
            }
        }
        strike += 100.0;
    }
    quotes
}

#[test]
fn old_prices_do_not_bend_the_curve() {
    let m = Market::new(25_000.0, 0.065, 0.012, 0.0);
    let expiry = 30.0 / 365.0;
    let mut rng = Rng::new(3);
    let (mut plain, mut careful) = (Vec::new(), Vec::new());
    for _ in 0..25 {
        let between = |rng: &mut Rng, low: f64, high: f64| low + (high - low) * rng.uniform();
        let level = between(&mut rng, 0.12, 0.25).powi(2);
        let params = HestonParams {
            v0: level,
            kappa: between(&mut rng, 1.0, 5.0),
            theta: level * between(&mut rng, 0.8, 1.4),
            xi: between(&mut rng, 0.3, 1.0),
            rho: between(&mut rng, -0.8, -0.2),
        };
        let quotes = exchange_table(&mut rng, &m, &params, expiry);
        let error = |m: &Market, vols: &[VolQuote]| {
            let surface = Surface::fit(m, vols).unwrap();
            let miss = |i: i32| {
                let strike = m.spot * (0.01 * f64::from(i)).exp();
                let truth = heston::smile_vol(m, &params, &Vanilla::call(strike, expiry));
                surface.vol(strike, expiry).unwrap() - truth.unwrap()
            };
            ((-8..=6).map(|i| miss(i).powi(2)).sum::<f64>() / 15.0).sqrt()
        };
        // The forward price comes from the quotes too.
        let forward = Parity::fit(m.spot, &quotes).unwrap().expiries[0].price;
        assert!((forward / m.forward(expiry) - 1.0).abs() < 2e-4);
        careful.push(error(&m, &used(&chain::screen(&m, &quotes))));
        let every: Vec<VolQuote> = chain::implied_vols(&m, &quotes)
            .into_iter()
            .flatten()
            .map(|v| VolQuote { error: 0.0, ..v })
            .collect();
        plain.push(error(&m, &every));
    }
    let middle = |mut errors: Vec<f64>| {
        errors.sort_by(f64::total_cmp);
        errors[errors.len() / 2]
    };
    let worst = careful.iter().copied().fold(0.0, f64::max);
    let (plain, careful) = (middle(plain), middle(careful));
    assert!(
        careful < 5e-4 && worst < 3e-3,
        "{careful}, at worst {worst}"
    );
    assert!(plain > 8.0 * careful, "the test has become too easy");
}
