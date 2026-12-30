//! Runs the command-line tool itself.

use std::process::{Command, Output};

fn run(line: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_optpricer"))
        .args(line.split_whitespace())
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap()
}

fn ok(line: &str) -> String {
    let out = run(line);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "`{line}` failed: {error}");
    String::from_utf8(out.stdout).unwrap()
}

fn fails(line: &str, expected: &str) {
    let out = run(line);
    assert!(!out.status.success(), "`{line}` should fail");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains(expected), "`{line}` said: {error}");
}

#[test]
fn prices_and_implied_volatility() {
    let price = ok("price --spot 42 --strike 40 --rate 10% --vol 20% --expiry 0.5");
    assert_eq!(price, "4.759422\n");
    let vol = ok("iv --price 4.759422 --spot 42 --strike 40 --rate 0.1 --expiry 0.5");
    assert!(vol.starts_with("0.2000"), "{vol}");
    let american = ok(
        "price --type put --style american --spot 36 --strike 40 --rate 6% --vol 0.2 --expiry 365d",
    );
    assert!(american.starts_with("4.486"), "{american}");
}

#[test]
fn every_command_runs() {
    let base = "--spot 100 --strike 100 --rate 3% --expiry 0.5";
    let p = "--paths 2000";
    assert!(ok("help").contains("COMMANDS"));
    assert!(ok(&format!("greeks {base} --vol 0.2")).contains("charm"));
    assert_eq!(
        ok(&format!("compare {base} --vol 0.2 {p}")).lines().count(),
        5
    );
    assert!(ok(&format!(
        "barrier {base} --vol 0.2 {p} --barrier up-out --level 120"
    ))
    .contains("Closed form"));
    assert!(ok(&format!("asian {base} --vol 0.2 {p}")).contains("95%"));
    assert!(ok(&format!(
        "heston {base} --v0 0.04 --kappa 1 --theta 0.04 --xi 0.6 --rho -0.7"
    ))
    .contains("touch zero"));
    let straddle = ok("strategy --name straddle --strikes 100 --spot 100 --vol 0.2 --expiry 1");
    assert!(straddle.contains("unlimited"));
}

#[test]
fn hedge_and_dividends() {
    let base = "--spot 100 --strike 100 --rate 3% --vol 20% --expiry 0.25";
    let out = ok(&format!("hedge {base} --cost 0.1% --paths 2000"));
    assert!(out.contains("Average of worst 5%"), "{out}");
    let price = |extra: &str| -> f64 {
        ok(&format!("price {base} --style american {extra}"))
            .trim()
            .parse()
            .unwrap()
    };
    assert!(price("--cash-dividends 0.1:2,0.2:2") < price("") - 1.0);
    fails(&format!("price {base} --cash-dividends 2"), "is not like");
    fails(
        &format!("price {base} --method bs --cash-dividends 0.1:2"),
        "needs --method fd",
    );
}

#[test]
fn sample_surface_has_no_arbitrage() {
    let out = ok("surface --file data/sample_chain.csv --spot 100 --rate 4% --dividend 1%");
    assert!(out.contains("No static arbitrage"), "{out}");
}

#[test]
fn sample_chain_is_fitted() {
    let out = ok("smile --file data/sample_chain.csv --spot 100 --rate 4% --dividend 1%");
    assert!(out.contains("Heston fit"), "{out}");
    assert!(!out.contains("skipped"), "{out}");
}

#[test]
fn a_book_is_valued_and_its_change_explained() {
    let market = "--file data/sample_book.csv --spot 100 --rate 4% --dividend 1%";
    let out = ok(&format!("book {market} --days 5 --confidence 97.5%"));
    for expected in [
        "american put 95 30d",
        "Selling",
        "after 5 days",
        "97.5% of 5-day periods",
    ] {
        assert!(out.contains(expected), "no `{expected}` in {out}");
    }
    let out = ok(&format!(
        "explain {market} --later-file data/sample_book_later.csv --later-spot 97"
    ));
    let amount = |name: &str| -> f64 {
        let line = out.lines().find(|l| l.trim().starts_with(name)).unwrap();
        let rest = line.trim().strip_prefix(name).unwrap();
        rest.split_whitespace().next().unwrap().parse().unwrap()
    };
    assert!(amount("delta") < 0.0 && amount("gamma") < 0.0 && amount("theta") > 0.0);
    assert!(amount("unexplained").abs() < 0.05 * amount("Change").abs());
    fails(
        "book --file data/sample_chain.csv --spot 100",
        "the header must be type,style,strike,expiry,quantity,price",
    );
}

#[test]
fn mistakes_are_explained() {
    fails("frobnicate", "unknown command");
    fails("price --spot 100", "--vol is required");
    fails(
        "price --spot ten --strike 1 --vol 1 --expiry 1",
        "`ten` is not a number",
    );
    fails(
        "price --spot 100 --strike 100 --vol 0.2 --expiry 1 --colour red",
        "--colour",
    );
    fails(
        "price --spot 100 --strike 100 --vol -0.2 --expiry 1",
        "vol is -0.2",
    );
    fails(
        "price --style american --method bs --spot 1 --strike 1 --vol 1 --expiry 1",
        "no closed form",
    );
    fails("smile --spot 100 --file nowhere.csv", "nowhere.csv");
}
