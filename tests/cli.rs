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
fn sample_chain_is_fitted() {
    let out = ok("smile --file data/sample_chain.csv --spot 100 --rate 4% --dividend 1%");
    assert!(out.contains("Heston fit"), "{out}");
    assert!(!out.contains("skipped"), "{out}");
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
