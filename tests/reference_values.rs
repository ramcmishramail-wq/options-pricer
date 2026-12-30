//! Prices checked against published numbers.

use options_pricer::barrier::{self, Barrier, BarrierType};
use options_pricer::finite_difference::{self, Grid};
use options_pricer::heston;
use options_pricer::tree::{self, TreeKind};
use options_pricer::{black_scholes, HestonParams, Market, Style, Vanilla};

fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: got {got}, want {want}");
}

#[test]
fn hull_european_example() {
    // Hull, "Options, Futures, and Other Derivatives": S=42, K=40, r=10%,
    // vol=20%, six months. Call 4.76, put 0.81.
    let m = Market::new(42.0, 0.10, 0.0, 0.20);
    let call = black_scholes::price(&m, &Vanilla::call(40.0, 0.5)).unwrap();
    let put = black_scholes::price(&m, &Vanilla::put(40.0, 0.5)).unwrap();
    close(call, 4.76, 0.005, "call");
    close(put, 0.81, 0.005, "put");
}

#[test]
fn longstaff_schwartz_american_puts() {
    // Longstaff and Schwartz (2001), table 1, finite-difference column:
    // K=40, r=6%, no dividend. Columns: spot, vol, expiry, price.
    let table = [
        (36.0, 0.2, 1.0, 4.478),
        (36.0, 0.2, 2.0, 4.840),
        (36.0, 0.4, 1.0, 7.101),
        (36.0, 0.4, 2.0, 8.508),
        (40.0, 0.2, 1.0, 2.314),
        (40.0, 0.4, 2.0, 6.920),
        (44.0, 0.2, 1.0, 1.110),
        (44.0, 0.4, 2.0, 5.647),
    ];
    for (spot, vol, expiry, want) in table {
        let m = Market::new(spot, 0.06, 0.0, vol);
        let o = Vanilla::put(40.0, expiry);
        let fd = finite_difference::price(&m, &o, Style::American, Grid::default()).unwrap();
        let lr = tree::price(&m, &o, Style::American, TreeKind::LeisenReimer, 1001).unwrap();
        // The table allows 50 exercise dates a year, so it sits a little below
        // the continuously exercisable price computed here.
        for (got, method) in [(fd.price, "grid"), (lr.price, "tree")] {
            let gap = got - want;
            assert!(
                (-0.002..0.012).contains(&gap),
                "{method} at {spot}/{vol}/{expiry}: got {got}, table {want}"
            );
        }
    }
}

#[test]
fn haug_barrier_table() {
    // Haug, "The Complete Guide to Option Pricing Formulas", table of standard
    // barrier options: S=100, T=0.5, r=8%, cost of carry 4%, vol=25%, rebate 3.
    let m = Market::new(100.0, 0.08, 0.04, 0.25);
    use BarrierType::*;
    let table = [
        (DownOut, Vanilla::call(90.0, 0.5), 95.0, 9.0246),
        (DownOut, Vanilla::call(100.0, 0.5), 95.0, 6.7924),
        (DownOut, Vanilla::call(110.0, 0.5), 95.0, 4.8759),
        (UpOut, Vanilla::call(90.0, 0.5), 105.0, 2.6789),
        (UpOut, Vanilla::call(100.0, 0.5), 105.0, 2.3580),
        (DownIn, Vanilla::call(90.0, 0.5), 95.0, 7.7627),
        (DownIn, Vanilla::call(100.0, 0.5), 95.0, 4.0109),
        (UpIn, Vanilla::call(90.0, 0.5), 105.0, 14.1112),
        (DownOut, Vanilla::put(90.0, 0.5), 95.0, 2.2798),
        (UpOut, Vanilla::put(90.0, 0.5), 105.0, 3.7760),
        (DownIn, Vanilla::put(90.0, 0.5), 95.0, 2.9586),
        (UpIn, Vanilla::put(90.0, 0.5), 105.0, 1.4653),
    ];
    for (barrier, option, level, want) in table {
        let b = Barrier {
            option,
            barrier,
            level,
            rebate: 3.0,
        };
        close(
            barrier::price(&m, &b).unwrap(),
            want,
            5e-5,
            &format!("{barrier:?} {option:?}"),
        );
    }
}

#[test]
fn fang_oosterlee_heston_calls() {
    // The test case of Fang and Oosterlee (2008), section 5: at-the-money calls
    // with zero rates, printed there as 5.785155435 and 22.318945791474590. The
    // values below come from integrating to 25 digits with mpmath and agree with
    // the paper to nine decimals.
    let p = HestonParams {
        v0: 0.0175,
        kappa: 1.5768,
        theta: 0.0398,
        xi: 0.5751,
        rho: -0.5711,
    };
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    for (expiry, want) in [(1.0, 5.785155434376189), (10.0, 22.31894579115449)] {
        let got = heston::price(&m, &p, &Vanilla::call(100.0, expiry)).unwrap();
        close(got, want, 1e-10, "Heston call");
    }
}

#[test]
fn heston_with_a_slow_oscillating_tail() {
    // Low variance, wild volatility and strong correlation: the integrand is
    // still 1e-24 of its peak at u = 1,200,000. The value comes from integrating
    // along the real axis to 30 digits with mpmath.
    let p = HestonParams {
        v0: 1e-4,
        kappa: 0.1,
        theta: 1e-4,
        xi: 2.0,
        rho: -0.9,
    };
    let m = Market::new(100.0, 0.0, 0.0, 0.0);
    let got = heston::price(&m, &p, &Vanilla::call(101.0, 0.5)).unwrap();
    close(got, 0.0012243058513595716, 1e-11, "Heston call");
}
