//! Positions opened at quoted prices and judged by a fitted smile.

use options_pricer::chain::{self, Quote};
use options_pricer::heston::VolQuote;
use options_pricer::rng::Rng;
use options_pricer::strategy::{Instrument, Leg, Strategy};
use options_pricer::surface::{Slice, Surface, Svi};
use options_pricer::{
    black_scholes, heston, HestonParams, Market, OptionKind, PricingError, Vanilla,
};

fn close(got: f64, want: f64, tolerance: f64, what: &str) {
    assert!((got - want).abs() <= tolerance, "{what}: {got}, not {want}");
}

fn flat(m: &Market, vol: f64, expiry: f64) -> Surface {
    let svi = Svi {
        a: vol * vol * expiry,
        b: 0.0,
        rho: 0.0,
        m: 0.0,
        s: 0.1,
    };
    Surface::from_slices(m, vec![Slice::known(expiry, svi)]).unwrap()
}

/// An index with a steep smile, and its strikes 100 apart.
fn index() -> (Market, Surface, Vec<Vanilla>) {
    let m = Market::new(24_000.0, 0.065, 0.012, 0.0);
    let p = HestonParams {
        v0: 0.0175,
        kappa: 3.0,
        theta: 0.0225,
        xi: 0.45,
        rho: -0.6,
    };
    let expiry = 30.0 / 365.0;
    let strikes = (216..=264).map(|i| 100.0 * f64::from(i));
    let options: Vec<Vanilla> = strikes
        .flat_map(|k| [Vanilla::call(k, expiry), Vanilla::put(k, expiry)])
        .collect();
    let vols: Vec<VolQuote> = options
        .iter()
        .step_by(2)
        .map(|o| VolQuote {
            strike: o.strike,
            expiry,
            vol: heston::smile_vol(&m, &p, o).unwrap(),
            error: 0.0,
        })
        .collect();
    (m, Surface::fit(&m, &vols).unwrap(), options)
}

/// Positions of every kind, with some that nobody has a name for.
fn positions(expiry: f64) -> Vec<Strategy> {
    let option = |quantity, kind, strike| Leg {
        quantity,
        instrument: Instrument::Option(Vanilla {
            kind,
            strike,
            expiry,
        }),
    };
    let shares = |quantity| Leg {
        quantity,
        instrument: Instrument::Underlying,
    };
    use OptionKind::{Call, Put};
    vec![
        Strategy::straddle(24_000.0, expiry).unwrap(),
        Strategy::strangle(23_000.0, 25_000.0, expiry).unwrap(),
        Strategy::bull_call_spread(24_000.0, 24_500.0, expiry).unwrap(),
        Strategy::butterfly(23_500.0, 24_100.0, 24_700.0, expiry).unwrap(),
        Strategy::iron_condor([22_800.0, 23_300.0, 24_900.0, 25_400.0], expiry).unwrap(),
        Strategy::covered_call(24_800.0, expiry).unwrap(),
        Strategy::new(vec![shares(1.0), option(1.0, Put, 23_400.0)]).unwrap(),
        Strategy::new(vec![
            option(1.0, Put, 23_600.0),
            option(-2.0, Put, 23_000.0),
        ])
        .unwrap(),
        Strategy::new(vec![
            shares(-0.5),
            option(1.5, Call, 24_300.0),
            option(-0.7, Put, 23_900.0),
        ])
        .unwrap(),
    ]
}

#[test]
fn buyers_pay_the_ask_and_sellers_get_the_bid() {
    let quote = |option, bid: f64, ask: f64| Quote {
        option,
        price: 0.5 * (bid + ask),
        error: 0.5 * (ask - bid),
    };
    let quotes = [
        quote(Vanilla::put(80.0, 0.25), 0.40, 0.50),
        quote(Vanilla::put(90.0, 0.25), 1.60, 1.75),
        quote(Vanilla::call(110.0, 0.25), 2.10, 2.30),
        quote(Vanilla::call(110.0, 0.50), 4.90, 5.20),
        quote(Vanilla::call(120.0, 0.25), 0.70, 0.85),
        // A second quote of the same option does not count.
        quote(Vanilla::put(90.0, 0.25), 9.0, 9.9),
    ];
    let condor = Strategy::iron_condor([80.0, 90.0, 110.0, 120.0], 0.25).unwrap();
    let cost = condor.cost(&quotes, 100.0).unwrap();
    close(cost, 0.50 - 1.60 - 2.10 + 0.85, 1e-12, "condor");
    let covered = Strategy::covered_call(110.0, 0.5).unwrap();
    let cost = covered.cost(&quotes, 100.0).unwrap();
    close(cost, 100.0 - 4.90, 1e-12, "covered call");
    let legs = condor.legs().iter().map(|leg| Leg {
        quantity: -2.5 * leg.quantity,
        ..*leg
    });
    let other_side = Strategy::new(legs.collect()).unwrap();
    let cost = other_side.cost(&quotes, 100.0).unwrap();
    close(cost, 2.5 * (1.75 + 2.30 - 0.40 - 0.70), 1e-12, "reversed");

    for (missing, what) in [
        (Strategy::straddle(110.0, 0.25), "strike of a put"),
        (Strategy::straddle(90.0, 0.25), "strike of a call"),
        (Strategy::covered_call(120.0, 0.5), "strike of a call"),
    ] {
        match missing.unwrap().cost(&quotes, 100.0) {
            Err(PricingError::InvalidInput { name, .. }) => assert_eq!(name, what),
            other => panic!("{other:?}"),
        }
    }
}

/// The chance of profit and the value must both follow from the same chances of the
/// final price.
#[test]
fn chances_and_value_belong_together() {
    let (m, surface, options) = index();
    let expiry = options[0].expiry;
    // Simpson's rule over the final price, one step for every point of the index.
    let levels: Vec<f64> = (14_000..=34_000).map(f64::from).collect();
    let densities: Vec<f64> = levels
        .iter()
        .map(|&level| surface.density(level, expiry).unwrap())
        .collect();
    let average = |f: &dyn Fn(f64) -> f64| -> f64 {
        let points = levels.iter().zip(&densities).enumerate();
        points
            .map(|(i, (&level, density))| {
                let weight = match i {
                    0 => 1.0,
                    _ if i + 1 == levels.len() => 1.0,
                    _ => 2.0 + 2.0 * (i % 2) as f64,
                };
                weight / 3.0 * f(level) * density
            })
            .sum()
    };
    for position in positions(expiry) {
        let value = position.value(&surface).unwrap();
        let paid = average(&|level| position.payoff(level));
        // Whoever holds the shares gets their dividends as well.
        let shares = position
            .legs()
            .iter()
            .filter(|leg| leg.instrument == Instrument::Underlying);
        let shares: f64 = shares.map(|leg| leg.quantity).sum();
        let dividends = shares * m.spot * (1.0 - (-m.dividend * expiry).exp());
        let want = m.discount(expiry) * paid + dividends;
        close(value, want, 0.02, "value");
        for extra in [-60.0, 0.0, 12.0] {
            let cost = value + extra;
            let profile = position.profile_at(cost, &surface).unwrap();
            assert_eq!(profile.cost, cost);
            let sure = average(&|level| {
                let profit = position.payoff(level) - cost;
                f64::from(u8::from(profit > 0.0)) + 0.5 * f64::from(u8::from(profit == 0.0))
            });
            close(profile.chance_of_profit, sure, 1.5e-3, "chance of profit");
            for spot in profile.break_evens {
                close(position.payoff(spot), cost, 1e-8, "break-even");
            }
        }
        assert_eq!(
            position.profile(&surface).unwrap(),
            position.profile_at(value, &surface).unwrap()
        );
    }
}

#[test]
fn every_option_has_its_own_volatility() {
    let (_, surface, options) = index();
    let expiry = options[0].expiry;
    for position in positions(expiry) {
        // Each option on its own, at the volatility of its strike.
        let value_at = |spot: f64, more_vol: f64| -> f64 {
            let legs = position.legs().iter().map(|leg| {
                let unit = match leg.instrument {
                    Instrument::Underlying => spot,
                    Instrument::Option(o) => {
                        let vol = surface.vol(o.strike, o.expiry).unwrap();
                        let m = surface.market(o.strike, o.expiry).unwrap();
                        assert_eq!(m.vol, vol);
                        black_scholes::price(&m.with_vol(vol + more_vol).with_spot(spot), &o)
                            .unwrap()
                    }
                };
                leg.quantity * unit
            });
            legs.sum()
        };
        let spot = surface.spot();
        close(
            position.value(&surface).unwrap(),
            value_at(spot, 0.0),
            1e-9,
            "value",
        );
        let greeks = position.greeks(&surface).unwrap();
        let slope = (value_at(spot + 1.0, 0.0) - value_at(spot - 1.0, 0.0)) / 2.0;
        close(greeks.delta, slope, 1e-6, "delta");
        let slope = (value_at(spot, 1e-5) - value_at(spot, -1e-5)) / 2e-5;
        close(greeks.vega, slope, 1e-2, "vega");
    }
}

#[test]
fn one_volatility_is_a_flat_smile() {
    let mut rng = Rng::new(5);
    for _ in 0..300 {
        let mut between = |low: f64, high: f64| low + (high - low) * rng.uniform();
        let (vol, expiry) = (between(0.05, 0.6), between(0.02, 2.0));
        let m = Market::new(100.0, between(-0.02, 0.1), between(0.0, 0.05), vol);
        let surface = flat(&m, vol, expiry);
        let mut legs = Vec::new();
        for i in 0..4 {
            let strike = between(60.0, 150.0).round();
            let quantity = between(-3.0, 3.0);
            let instrument = match i {
                0 | 1 => Instrument::Option(Vanilla::call(strike, expiry)),
                2 => Instrument::Option(Vanilla::put(strike, expiry)),
                _ => Instrument::Underlying,
            };
            legs.push(Leg {
                quantity,
                instrument,
            });
        }
        let position = Strategy::new(legs).unwrap();
        let (one, other) = (
            position.profile(&m).unwrap(),
            position.profile(&surface).unwrap(),
        );
        close(other.cost, one.cost, 1e-9, "cost");
        close(
            other.chance_of_profit,
            one.chance_of_profit,
            1e-9,
            "chance of profit",
        );
        assert_eq!(other.break_evens.len(), one.break_evens.len());
        let (one, other) = (
            position.greeks(&m).unwrap(),
            position.greeks(&surface).unwrap(),
        );
        close(other.gamma, one.gamma, 1e-9, "gamma");
        close(other.theta, one.theta, 1e-7, "theta");
    }
}

/// What a position costs above its value is what the gap between bid and ask costs.
#[test]
fn trading_costs_the_gap() {
    let (m, truth, options) = index();
    let expiry = options[0].expiry;
    let mut rng = Rng::new(11);
    let quotes: Vec<Quote> = options
        .iter()
        .filter_map(|o| {
            let price = truth.price(o).unwrap();
            let half = 0.1 + 0.008 * price;
            let middle = price + 0.4 * half * (rng.uniform() - 0.5);
            let bid = (20.0 * (middle - half)).floor() / 20.0;
            let ask = (20.0 * (middle + half)).ceil() / 20.0;
            (bid > 0.0).then_some(Quote {
                option: *o,
                price: 0.5 * (bid + ask),
                error: 0.5 * (ask - bid),
            })
        })
        .collect();
    let used: Vec<_> = chain::screen(&m, &quotes)
        .iter()
        .filter_map(|v| v.used())
        .collect();
    let surface = Surface::fit(&m, &used).unwrap();
    for position in positions(expiry) {
        let mut gap = 0.0;
        for leg in position.legs() {
            if let Instrument::Option(o) = leg.instrument {
                let quote = quotes.iter().find(|q| q.option == o).unwrap();
                gap += leg.quantity.abs() * quote.error;
            }
        }
        let cost = position.cost(&quotes, m.spot).unwrap();
        let extra = cost - position.value(&surface).unwrap();
        // Prices are up to a fifth of the gap off the middle.
        close(extra, gap, 0.25 * gap + 0.1, "extra cost");
        // Whoever pays the gap wins less often.
        let fair = position.profile(&surface).unwrap();
        let real = position.profile_at(cost, &surface).unwrap();
        assert!(real.chance_of_profit < fair.chance_of_profit);
        assert!(position.profile_at(f64::NAN, &surface).is_err());
    }
}
