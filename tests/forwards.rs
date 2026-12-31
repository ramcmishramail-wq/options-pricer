//! Several expiries at once, each with a forward price of its own.

use options_pricer::chain::{self, Quote, Verdict};
use options_pricer::parity::Parity;
use options_pricer::surface::Surface;
use options_pricer::{
    black_scholes, heston, ForwardCurve, HestonParams, Market, PricingError, Vanilla,
};

const SPOT: f64 = 24_000.0;
const RATE: f64 = 0.065;

/// Forward prices when most dividends fall between the first and the second date.
fn uneven() -> ForwardCurve {
    let paid = |expiry: f64, share: f64| (expiry, SPOT * (1.0 - share) * (RATE * expiry).exp());
    let days = |d: f64| d / 365.0;
    let forwards = [
        paid(days(25.0), 0.0002),
        paid(days(53.0), 0.0045),
        paid(days(81.0), 0.005),
    ];
    ForwardCurve::new(SPOT, RATE, &forwards).unwrap()
}

const DAYS: [f64; 3] = [25.0, 53.0, 81.0];

fn smile(strike: f64, forward: f64, expiry: f64) -> f64 {
    let x = (strike / forward).ln() / (0.14 * expiry.sqrt());
    0.135 - 0.012 * x + 0.004 * x * x
}

/// Calls and puts at many strikes for each expiry, rounded to 0.05.
fn quotes(curve: &ForwardCurve, price: impl Fn(&Market, &Vanilla, f64) -> f64) -> Vec<Quote> {
    let mut quotes = Vec::new();
    for expiry in DAYS.map(|d| d / 365.0) {
        let market = curve.at(expiry);
        let forward = market.forward(expiry);
        for i in -20..=20 {
            let strike = (forward * (0.007 * f64::from(i) * (12.0 * expiry).sqrt()).exp()).round();
            for option in [Vanilla::call(strike, expiry), Vanilla::put(strike, expiry)] {
                let price = (20.0 * price(&market, &option, forward)).round() / 20.0;
                if price > 0.0 {
                    quotes.push(Quote {
                        option,
                        price,
                        error: 0.0,
                    });
                }
            }
        }
    }
    quotes
}

#[test]
fn a_curve_gives_back_its_forward_prices() {
    // The order makes no difference.
    let curve = ForwardCurve::new(100.0, 0.06, &[(1.0, 104.0), (0.25, 101.0)]).unwrap();
    let forward = |expiry: f64| curve.at(expiry).forward(expiry);
    assert!((forward(0.25) - 101.0).abs() < 1e-12);
    assert!((forward(1.0) - 104.0).abs() < 1e-12);
    assert_eq!((curve.spot(), curve.rate()), (100.0, 0.06));
    assert_eq!(curve.at(0.25).rate, 0.06);
    // It grows at a steady pace from the spot to the first price, and from there to
    // the second. After that it goes on as on average before.
    assert!((forward(0.125) - f64::sqrt(100.0 * 101.0)).abs() < 1e-12);
    assert!((forward(0.625) - f64::sqrt(101.0 * 104.0)).abs() < 1e-12);
    assert!((forward(2.0) - 104.0 * 104.0 / 100.0).abs() < 1e-12);
    assert!((forward(1e-9) - 100.0).abs() < 1e-6);

    // A market has the same two rates for every expiry.
    let market = Market::new(100.0, 0.04, 0.01, 0.3);
    let same = ForwardCurve::from(&market);
    for expiry in [0.01, 0.5, 1.0, 30.0] {
        assert_eq!(same.at(expiry), market.with_vol(0.0));
    }
}

#[test]
fn nonsense_is_refused() {
    let refusal = |spot: f64, rate: f64, forwards: &[(f64, f64)]| match ForwardCurve::new(
        spot, rate, forwards,
    ) {
        Err(PricingError::InvalidInput { name, .. }) => name,
        other => panic!("{other:?}"),
    };
    let good = [(0.5, 101.0), (1.0, 103.0)];
    assert_eq!(refusal(0.0, 0.05, &good), "spot");
    assert_eq!(refusal(100.0, f64::NAN, &good), "rate");
    assert_eq!(refusal(100.0, 0.05, &[]), "number of forward prices");
    assert_eq!(refusal(100.0, 0.05, &[(0.0, 101.0)]), "expiry");
    assert_eq!(refusal(100.0, 0.05, &[(0.5, -1.0)]), "forward price");
    let twice = [(0.5, 101.0), (1.0, 103.0), (0.5, 101.0)];
    assert_eq!(refusal(100.0, 0.05, &twice), "expiry");

    let broken = Market::new(100.0, f64::INFINITY, 0.0, 0.0);
    assert!(Surface::fit(&broken, &[]).is_err());
}

#[test]
fn what_is_known_fixes_the_rest() {
    let truth = uneven();
    let price =
        |m: &Market, o: &Vanilla, _: f64| black_scholes::price(&m.with_vol(0.14), o).unwrap();
    let found = Parity::fit(SPOT, &quotes(&truth, price)).unwrap();
    let forwards = |curve: &ForwardCurve| DAYS.map(|d| curve.at(d / 365.0).forward(d / 365.0));
    let expected = forwards(&truth);
    let difference = found.rate - found.dividend;

    // The forward prices stay, whichever of the two rates is known.
    for (rate, dividend, used) in [
        (None, None, found.rate),
        (Some(0.07), None, 0.07),
        (None, Some(0.02), 0.02 + difference),
    ] {
        let curve = found.curve(rate, dividend).unwrap();
        assert!((curve.rate() - used).abs() < 1e-12, "{curve:?}");
        for (got, want) in forwards(&curve).iter().zip(expected) {
            assert!((got - want).abs() < 0.05, "{got} is not {want}");
        }
    }
    // With both known, the quotes do not count.
    let curve = found.curve(Some(0.05), Some(0.01)).unwrap();
    let market = Market::new(SPOT, 0.05, 0.01, 0.0);
    assert_eq!(curve, ForwardCurve::from(&market));
    assert!(found.curve(Some(f64::NAN), None).is_err());
}

/// One interest rate and one dividend yield would put the forward price of some
/// expiry in the wrong place. Then calls and puts contradict each other, and good
/// prices look wrong.
#[test]
fn uneven_dividends_do_no_harm() {
    let truth = uneven();
    let price = |m: &Market, o: &Vanilla, forward: f64| {
        let vol = smile(o.strike, forward, o.expiry);
        black_scholes::price(&m.with_vol(vol), o).unwrap()
    };
    let quotes = quotes(&truth, price);
    let found = Parity::fit(SPOT, &quotes).unwrap();

    // How many prices are blamed, and the largest error in volatility.
    let result = |curve: &ForwardCurve| {
        let verdicts = chain::screen(curve, &quotes);
        let wrong = |v: &&Verdict| matches!(v, Verdict::Odd(_) | Verdict::Impossible(_));
        let blamed = verdicts.iter().filter(wrong).count();
        let used: Vec<_> = verdicts.iter().filter_map(|v| v.used()).collect();
        let surface = Surface::fit(curve, &used).unwrap();
        let mut worst = 0.0_f64;
        for expiry in DAYS.map(|d| d / 365.0) {
            let forward = truth.at(expiry).forward(expiry);
            for x in [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5] {
                let strike = forward * (x * 0.14 * expiry.sqrt()).exp();
                let vol = surface.vol(strike, expiry).unwrap();
                worst = worst.max((vol - smile(strike, forward, expiry)).abs());
            }
        }
        (blamed, worst, surface)
    };
    let (blamed, worst, surface) = result(&found.curve(None, None).unwrap());
    assert_eq!(blamed, 0);
    assert!(worst < 5e-4, "{worst}");
    // Between two expiries, too, the surface knows the forward price.
    let middle = 67.0 / 365.0;
    let expected = truth.at(middle).forward(middle);
    assert!((surface.forward(middle).unwrap() - expected).abs() < 0.5);
    // It gives back the prices, even of options in the money, which it did not see.
    for quote in quotes.iter().step_by(7) {
        let price = surface.price(&quote.option).unwrap();
        assert!((price - quote.price).abs() < 2.5, "{price} for {quote:?}");
    }
    // Half of the chances lie below the median, wherever the forward price is.
    for expiry in DAYS.map(|d| d / 365.0) {
        let median = surface.quantile(0.5, expiry).unwrap();
        assert!((surface.chance_below(median, expiry).unwrap() - 0.5).abs() < 1e-9);
    }

    let one_yield = Market::new(SPOT, found.rate, found.dividend, 0.0);
    let (blamed, worst, _) = result(&ForwardCurve::from(&one_yield));
    assert!(
        blamed > 5 && worst > 3e-3,
        "the test is too easy: {blamed}, {worst}"
    );
}

#[test]
fn a_model_is_fitted_with_the_same_forward_prices() {
    let params = HestonParams {
        v0: 0.0175,
        kappa: 3.0,
        theta: 0.0225,
        xi: 0.45,
        rho: -0.6,
    };
    let truth = uneven();
    let price = |m: &Market, o: &Vanilla, _: f64| heston::price(m, &params, o).unwrap();
    let quotes = quotes(&truth, price);
    let curve = Parity::fit(SPOT, &quotes)
        .unwrap()
        .curve(None, None)
        .unwrap();
    let verdicts = chain::screen(&curve, &quotes);
    let used: Vec<_> = verdicts.iter().filter_map(|v| v.used()).collect();
    let fit = heston::calibrate(&curve, &used).unwrap();
    assert!(fit.rmse < 3e-4, "{fit:?}");
    assert!((fit.params.v0 - params.v0).abs() < 3e-4, "{fit:?}");
    assert!((fit.params.rho - params.rho).abs() < 0.03, "{fit:?}");
}
