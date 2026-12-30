//! Risk of a whole book, and where its profit came from.

use options_pricer::portfolio::{parse_csv, Book, Change, Entry, Holding, Position};
use options_pricer::rng::Rng;
use options_pricer::{american, black_scholes, Market, PricingError, Style, Vanilla};

fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: got {got}, want {want}");
}

const MARKET: Market = Market {
    spot: 100.0,
    rate: 0.04,
    dividend: 0.01,
    vol: 0.0,
};
const DAY: f64 = 1.0 / 365.0;

fn option(quantity: f64, contract: Vanilla, style: Style, vol: f64) -> Position {
    Position {
        quantity,
        holding: Holding::Option {
            contract,
            style,
            vol,
        },
    }
}

fn shares(quantity: f64) -> Position {
    Position {
        quantity,
        holding: Holding::Share,
    }
}

fn mixed_book() -> Book {
    Book {
        market: MARKET,
        positions: vec![
            shares(300.0),
            option(-500.0, Vanilla::call(105.0, 0.1), Style::American, 0.22),
            option(400.0, Vanilla::put(90.0, 0.25), Style::American, 0.26),
            option(-200.0, Vanilla::put(95.0, 0.5), Style::European, 0.24),
        ],
    }
}

#[test]
fn a_book_is_the_sum_of_its_lines() {
    let book = mixed_book();
    let call = american::price(&MARKET.with_vol(0.22), &Vanilla::call(105.0, 0.1)).unwrap();
    let put = american::price(&MARKET.with_vol(0.26), &Vanilla::put(90.0, 0.25)).unwrap();
    let sold = black_scholes::price(&MARKET.with_vol(0.24), &Vanilla::put(95.0, 0.5)).unwrap();
    let want = 30_000.0 - 500.0 * call + 400.0 * put - 200.0 * sold;
    close(book.value().unwrap(), want, 1e-9, "value");

    let delta = |spot: f64| book.values_at(&[spot]).unwrap()[0];
    let slope = (delta(100.01) - delta(99.99)) / 0.02;
    close(book.greeks().unwrap().delta, slope, 1e-3, "delta");
}

#[test]
fn a_change_reprices_everything() {
    let book = mixed_book();
    assert_eq!(book.after(&Change::default()), book);
    // The call expires on the way, out of the money.
    let later = book.after(&Change {
        spot: 0.9,
        vol: 1.5,
        rate: 0.01,
        years: 0.1,
    });
    let m = Market::new(90.0, 0.05, 0.01, 0.0);
    let put = american::price(&m.with_vol(0.39), &Vanilla::put(90.0, 0.15)).unwrap();
    let sold = black_scholes::price(&m.with_vol(0.36), &Vanilla::put(95.0, 0.4)).unwrap();
    let want = 27_000.0 + 400.0 * put - 200.0 * sold;
    close(later.value().unwrap(), want, 1e-8, "value");
    // Above the strike it would have been exercised.
    let high = later.values_at(&[110.0]).unwrap()[0];
    let lines = [
        &later.positions[0],
        &later.positions[2],
        &later.positions[3],
    ];
    let at = m.with_spot(110.0);
    let others: f64 = lines.iter().map(|p| p.value(&at).unwrap()).sum();
    close(high, others - 500.0 * 5.0, 1e-8, "at expiry");
}

#[test]
fn tail_risk_of_shares_has_a_closed_form() {
    let (vol, years, chance) = (0.3, 10.0 * DAY, 0.01);
    // The worst 1% of a normal distribution begins 2.326 deviations out.
    let (edge, sd) = (2.3263478740408408, vol * years.sqrt());
    let growth = ((MARKET.rate - MARKET.dividend) * years).exp();
    for side in [1.0, -1.0] {
        let book = Book {
            market: MARKET,
            positions: vec![shares(side * 50.0)],
        };
        let risk = book.tail_risk(vol, years, chance).unwrap();
        let spot = 100.0 * growth * (-side * edge * sd - 0.5 * sd * sd).exp();
        let loss = 50.0 * side * (100.0 - spot);
        close(risk.value_at_risk, loss, 2e-4 * loss, "value at risk");
        let beyond = options_pricer::math::norm_cdf(-edge - side * sd) / chance;
        let average = 50.0 * side * 100.0 * (1.0 - growth * beyond);
        close(
            risk.expected_shortfall,
            average,
            2e-4 * average,
            "expected shortfall",
        );
    }
}

#[test]
fn tail_risk_counts_losses_on_both_sides() {
    // A straddle seller loses when the spot goes far either way.
    let book = Book {
        market: MARKET,
        positions: vec![
            option(-1.0, Vanilla::call(100.0, 0.25), Style::European, 0.2),
            option(-1.0, Vanilla::put(100.0, 0.25), Style::European, 0.2),
        ],
    };
    let (vol, years, chance) = (0.25, 5.0 * DAY, 0.05);
    let risk = book.tail_risk(vol, years, chance).unwrap();

    let sd = vol * years.sqrt();
    let drift = 0.03 * years - 0.5 * sd * sd;
    let mut rng = Rng::new(3);
    let spots: Vec<f64> = (0..200_000)
        .map(|_| 100.0 * (drift + sd * rng.normal()).exp())
        .collect();
    let later = book.after(&Change {
        years,
        ..Change::default()
    });
    let now = book.value().unwrap();
    let losses: Vec<f64> = later
        .values_at(&spots)
        .unwrap()
        .iter()
        .map(|v| now - v)
        .collect();
    let worst: Vec<f64> = losses
        .into_iter()
        .filter(|&loss| loss > risk.value_at_risk)
        .collect();
    let share = worst.len() as f64 / 200_000.0;
    close(share, chance, 0.002, "share of cases beyond the limit");
    let average = worst.iter().sum::<f64>() / worst.len() as f64;
    close(
        risk.expected_shortfall,
        average,
        0.02 * average,
        "average beyond the limit",
    );
    assert!(book.tail_risk(vol, years, 0.0).is_err());
    assert!(book.tail_risk(0.0, years, chance).is_err());
}

#[test]
fn the_greeks_explain_small_changes() {
    let book = mixed_book();
    let explained = |size: f64| {
        let later = book.after(&Change {
            spot: 1.0 - 0.02 * size,
            vol: 1.0 + 0.1 * size,
            rate: 0.001 * size,
            years: 2.0 * DAY * size,
        });
        book.explain(&later).unwrap()
    };
    let e = explained(1.0);
    assert!(e.unexplained().abs() < 0.03 * e.change.abs(), "{e:?}");
    // What is left out is of third order, but for the changes of rate and time
    // that have no second-order terms of their own.
    let halved = explained(0.5);
    assert!(halved.unexplained().abs() < 0.3 * e.unexplained().abs());

    // Shares have nothing but delta.
    let only_shares = Book {
        market: MARKET,
        positions: vec![shares(-20.0)],
    };
    let later = only_shares.after(&Change {
        spot: 1.3,
        vol: 2.0,
        rate: 0.01,
        years: 0.5,
    });
    let e = only_shares.explain(&later).unwrap();
    close(e.change, -600.0, 1e-9, "change");
    close(e.parts.delta, -600.0, 1e-9, "delta");
    close(e.unexplained(), 0.0, 1e-9, "unexplained");

    // Not the same positions: another quantity, another style, one fewer.
    let mut other = book.clone();
    other.positions[1].quantity = 1.0;
    let error = book.explain(&other).unwrap_err().to_string();
    assert!(error.contains("position is 2"), "{error}");
    let mut other = book.clone();
    other.positions[3] = option(-200.0, Vanilla::put(95.0, 0.5), Style::American, 0.24);
    let error = book.explain(&other).unwrap_err().to_string();
    assert!(error.contains("position is 4"), "{error}");
    other.positions.pop();
    assert!(book.explain(&other).is_err());
}

#[test]
fn prices_become_volatilities() {
    let price = |o: &Vanilla| american::price(&MARKET.with_vol(0.23), o).unwrap();
    let puts = [Vanilla::put(90.0, 0.25), Vanilla::put(105.0, 0.25)];
    let entry = |o: Vanilla, price: f64| Entry {
        quantity: 10.0,
        option: Some((o, Style::American)),
        price,
    };
    // The last quote is below what exercising pays.
    let entries = [
        entry(puts[0], price(&puts[0])),
        entry(puts[1], price(&puts[1])),
        entry(Vanilla::put(110.0, 0.25), 9.0),
    ];
    let (book, borrowed) = Book::from_prices(MARKET, &entries).unwrap();
    assert_eq!(borrowed, [2]);
    for p in &book.positions {
        let Holding::Option { vol, .. } = p.holding else {
            panic!("{p:?}")
        };
        close(vol, 0.23, 1e-9, "volatility");
    }
    close(book.average_vol().unwrap().unwrap(), 0.23, 1e-9, "average");

    let alone = Book::from_prices(MARKET, &entries[2..]);
    assert!(matches!(alone, Err(PricingError::NoImpliedVol { .. })));
    let nothing = Book {
        market: MARKET,
        positions: vec![shares(1.0)],
    };
    assert_eq!(nothing.average_vol().unwrap(), None);
}

#[test]
fn positions_files_are_read_or_explained() {
    let text = "# note\nquantity,type,style,strike,expiry,price\n\
                -10,Call,American,105,90d,1.5\n250,share,,,,\n5,p,european,95,0.5,2\n";
    let entries = parse_csv(text).unwrap();
    assert_eq!(entries.len(), 3);
    let call = Vanilla::call(105.0, 90.0 / 365.0);
    assert_eq!(entries[0].option, Some((call, Style::American)));
    assert_eq!((entries[1].quantity, entries[1].option), (250.0, None));
    assert_eq!(entries[2].price, 2.0);

    let header = "type,style,strike,expiry,quantity,price\n";
    for (line, expected) in [
        ("call,american,105,90d,many,1", "quantity `many`"),
        ("call,bermudan,105,90d,1,1", "`bermudan`"),
        ("bond,american,105,90d,1,1", "`bond` is not call or put"),
        ("call,american,105,0d,1,1", "expiry `0d`"),
        ("call,american,105,90d,1,", "price ``"),
        ("call,american,105,90d,1", "expected 6 fields, found 5"),
    ] {
        let error = parse_csv(&format!("{header}{line}")).unwrap_err();
        assert_eq!(error.line, 2);
        assert!(error.message.contains(expected), "{error}");
    }
    let error = parse_csv("type,strike,quantity,price\n").unwrap_err();
    assert!(error.message.contains("the header must be"), "{error}");
}
