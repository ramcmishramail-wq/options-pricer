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

/// Writes a file for one test and returns its path.
fn temporary(name: &str, text: &str) -> String {
    let path = std::env::temp_dir().join(format!("optpricer-{}-{name}", std::process::id()));
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_string()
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

/// The typical error of each model, by the last lines of `fit` and `smile`.
fn errors(out: &str) -> [f64; 3] {
    ["heston", "merton", "bates"].map(|model| {
        let line = out.lines().rfind(|line| line.starts_with(model)).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    })
}

#[test]
fn models_are_fitted_to_the_samples() {
    let file = "--file data/sample_chain.csv --spot 100";
    let out = ok(&format!("smile {file}"));
    assert!(!out.contains("wrong"), "{out}");
    // These quotes come from a Heston model, so jumps alone do not explain them.
    let [heston, merton, bates] = errors(&out);
    assert!(heston < 0.05 && bates < 0.05 && merton > 0.5, "{out}");
    assert_eq!(errors(&ok(&format!("fit {file}"))), [heston, merton, bates]);

    // Here the price can jump, and moving volatility cannot make up for that.
    let out = ok("fit --file data/sample_weekly.csv --expiry 7d");
    let [heston, merton, bates] = errors(&out);
    assert!(bates < 0.02 && heston > 0.08 && merton > 0.08, "{out}");
    assert!(out.contains("One expiry alone says little"), "{out}");

    // The parameters are options of the commands about one option.
    let line = out.lines().find(|line| line.starts_with("merton")).unwrap();
    let options = &line[line.find("--").unwrap()..];
    let price = ok(&format!(
        "merton --type put --spot 52180 --strike 50000 --expiry 7d {options}"
    ));
    assert!(price.contains("Black-Scholes volatility    18."), "{price}");

    // A model with more parameters than quotes is left out.
    let few = "type,strike,expiry,price\ncall,100,30d,2.5\nput,95,30d,0.7\nput,97,30d,1.2\n\
               put,90,30d,0.2\ncall,105,30d,0.8\ncall,110,30d,0.2\n";
    let few = temporary("few.csv", few);
    let out = ok(&format!("smile --file {few} --spot 100 --rate 0"));
    assert!(
        out.contains("bates          -  number of quotes is 6"),
        "{out}"
    );
}

#[test]
fn prices_that_can_jump() {
    let option = "--type put --spot 100 --strike 95 --expiry 7d";
    let jumps = "--jumps 1.5 --jump-mean -6% --jump-spread 8%";
    let merton = ok(&format!("merton {option} --vol 13% {jumps}"));
    assert!(merton.contains("Price                       0.102811"));
    assert!(merton.contains("Price without jumps         0.001131"));
    assert!(merton.contains("Chance of a jump by then    2.84%"));
    assert!(merton.contains("charm"), "{merton}");
    let heston = "--v0 0.0169 --kappa 1 --theta 0.0169 --xi 0.001 --rho 0";
    let bates = ok(&format!("bates {option} {heston} {jumps}"));
    assert!(
        bates.contains("Price                       0.1028"),
        "{bates}"
    );

    fails(&format!("merton {option} --vol 13%"), "--jumps is required");
    fails(
        &format!("merton {option} --vol 13% --jumps 1"),
        "--jump-mean is required",
    );
    fails(
        &format!("merton {option} --vol 13% --jumps 1 --jump-mean -100%"),
        "average jump is -1, but it must be above -1",
    );

    // A hedge follows small moves, but not jumps, however often it is adjusted.
    let hedge = |more: &str| {
        let out = ok(&format!(
            "hedge --vol 20% --spot 100 --strike 100 --expiry 0.25 --paths 4000 {more}"
        ));
        let line = out.lines().find(|l| l.starts_with("Standard")).unwrap();
        let sd = line.split_whitespace().last().unwrap().parse::<f64>();
        (sd.unwrap(), out)
    };
    let jumpy = "--realised-vol 15.7% --jumps 1.5 --jump-mean -6% --jump-spread 8%";
    let (often, (sd, out)) = (
        "--rebalances 252",
        hedge(&format!("{jumpy} --rebalances 252")),
    );
    assert!(hedge(often).0 < 0.25 && sd > 1.5, "{out}");
    assert!(out.contains("the price moves 20.1% a year"), "{out}");
    fails(
        "hedge --vol 20% --spot 100 --strike 100 --expiry 0.25 --jump-spread 5%",
        "--jumps is required",
    );
}

#[test]
fn rates_are_read_from_the_quotes() {
    let file = "--file data/sample_chain.csv --spot 100";
    let out = ok(&format!("parity {file}"));
    assert!(out.contains("all                          4.00%     1.00%"));
    assert!(!out.contains("out of line"), "{out}");
    // The surface is as good as the same whether the rates are given or found.
    let read = "Read from the calls and puts: ";
    for (given, note) in [
        (
            "",
            "rate 4.00% (give or take 0.01%), dividend yield 1.00%\n\n",
        ),
        ("--rate 4%", "dividend yield 1.00%\n\n"),
        ("--dividend 1%", "rate 4.00% (give or take 0.01%)\n\n"),
        ("--rate 4% --dividend 1%", ""),
    ] {
        let out = ok(&format!("surface {file} {given}"));
        assert!(out.contains("20.85% / 21.21%"), "{out}");
        match note {
            "" => assert!(!out.contains(read), "{out}"),
            _ => assert!(out.starts_with(&format!("{read}{note}")), "{out}"),
        }
    }
    let out = ok("surface --file data/sample_chain.csv");
    assert!(out.starts_with(&format!("{read}spot 100.00, rate 4.00%")));

    // An expiry with three strikes does not stop the others.
    let sample = std::fs::read_to_string("data/sample_chain.csv").unwrap();
    let kept = |line: &&str| !line.contains(",0.5,") || line.contains(",100,");
    let thin: Vec<&str> = sample.lines().filter(kept).collect();
    let thin = temporary("thin.csv", &thin.join("\n"));
    let out = ok(&format!("surface --file {thin} --spot 100"));
    let expected =
        "The curves follow 22 of the 46 quotes. Another 23 are in the money and say less \
         about volatility.\nExpiry 0.500 has too few usable strikes for a curve of its own.\n";
    assert!(out.contains(expected), "{out}");

    // The last days say little about interest, unlike a month.
    let out = ok("parity --file data/sample_weekly.csv --expiry 7d");
    assert!(out.contains("leans towards a usual rate of 4%"), "{out}");
    let out = ok("parity --file data/sample_table.csv --expiry 30d");
    assert!(!out.contains("usual"), "{out}");

    // An old price, an impossible one, and a list without pairs.
    let old = temporary(
        "old.csv",
        &sample
            .replace("put,95,0.5,3.38", "put,95,0.5,3.98")
            .replace("call,110,0.25,0.78", "call,110,0.25,200"),
    );
    let calls: Vec<&str> = sample.lines().filter(|l| !l.starts_with("put")).collect();
    let calls = temporary("calls.csv", &calls.join("\n"));
    let out = ok(&format!("parity --file {old} --spot 100"));
    let warning = "The call and put at 95 for expiry 0.500 are 0.59 out of line";
    assert!(out.contains(warning), "{out}");
    let out = ok(&format!("surface --file {old} --spot 100"));
    for expected in [
        "The curves follow 32 of the 66 quotes. Another 32 are in the money",
        "The put 95 for expiry 0.500 looks old or wrong: 3.98 means 24.67% volatility",
        "The call 110 for expiry 0.250 cannot be worth 200 at any volatility.",
    ] {
        assert!(out.contains(expected), "no `{expected}` in {out}");
    }
    let out = ok(&format!("smile --file {old} --spot 100"));
    for expected in [
        "looks old or wrong",
        "no volatility explains",
        "in the money",
    ] {
        assert!(out.contains(&format!("  not used: {expected}")), "{out}");
    }
    fails(
        &format!("parity --file {calls} --spot 100"),
        "at least 2 for one expiry",
    );
    fails(&format!("smile --file {calls}"), "--spot is required here");
    for (given, note) in [
        ("", "Rate and dividend yield taken as 0: "),
        ("--rate 4%", "Dividend yield taken as 0: "),
        ("--dividend 1%", "Rate taken as 0: "),
    ] {
        let out = ok(&format!("surface --file {calls} --spot 100 {given}"));
        assert!(out.starts_with(note), "{out}");
    }
    for path in [thin, old, calls] {
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn an_exchange_table_needs_only_its_expiry() {
    let file = "--file data/sample_table.csv";
    let out = ok(&format!("surface {file} --expiry 30d"));
    for expected in [
        "Prices are halfway between bid and ask. Left out: 5 options with no bid or no ask.",
        "Read from the calls and puts: spot 240",
        "The put 23300 for expiry 0.082 looks old or wrong: 146.45 means",
        "The call 24900 for expiry 0.082 looks old or wrong: 115.125 means",
        "No static arbitrage",
    ] {
        assert!(out.contains(expected), "no `{expected}` in {out}");
    }
    assert_eq!(out.matches("looks old or wrong").count(), 2, "{out}");

    // The index is at 24012.35, the rate 6.5% and the dividend yield 1.2%.
    let out = ok(&format!("parity {file} --expiry 30d"));
    let line = out.lines().find(|l| l.contains("0.082     36")).unwrap();
    let forward: f64 = line.split_whitespace().nth(2).unwrap().parse().unwrap();
    let truth = 24012.35 * (0.053_f64 * 30.0 / 365.0).exp();
    assert!((forward - truth).abs() < 0.5, "{forward} is not {truth}");

    let out = ok(&format!("smile {file} --expiry 30d"));
    assert!(out.contains("One expiry alone says little"), "{out}");
    fails(&format!("surface {file}"), "--expiry must say when");
    fails(&format!("surface {file} --expiry -30d"), "above zero");
    fails(
        "surface --file data/sample_chain.csv --spot 100 --expiry 30d",
        "data/sample_chain.csv already says when its options expire",
    );
    // After trading hours only the last trades are left.
    let table = std::fs::read_to_string("data/sample_table.csv").unwrap();
    let closed: Vec<String> = table
        .lines()
        .map(|l| l.replace(",BID,", ",OLD BID,"))
        .collect();
    let closed = temporary("closed.csv", &closed.join("\n"));
    let out = ok(&format!("surface --file {closed} --expiry 30d"));
    let note = "Prices are the last trades, so some may be old.\n";
    assert!(out.starts_with(note), "{out}");
    std::fs::remove_file(closed).unwrap();
}

#[test]
fn several_tables_are_read_together() {
    let tables = ["data/sample_table.csv", "data/sample_table_later.csv"];
    let files = format!("--file {}", tables.join(","));
    let both = ok(&format!("surface {files} --expiry 30d,58d"));
    for expected in [
        "Prices are halfway between bid and ask. Left out: 11 options with no bid or no ask.",
        "\n  0.082      41   24117.41 ",
        "\n  0.159      27   24216.14 ",
        "The call 25000 for expiry 0.159 looks old or wrong: 104.925 means",
        "No static arbitrage",
    ] {
        assert!(both.contains(expected), "no `{expected}` in {both}");
    }
    assert_eq!(both.matches("looks old or wrong").count(), 3, "{both}");

    // The index is at 24012.35. One expiry cannot tell it from its dividends.
    let spot = |out: &str| -> f64 {
        let (_, after) = out.split_once("spot ").unwrap();
        after.split_once(',').unwrap().0.parse().unwrap()
    };
    let one = ok(&format!("surface --file {} --expiry 30d", tables[0]));
    let [one, two] = [&one, &both].map(|out| (spot(out) - 24012.35).abs());
    assert!(one > 4.0 && two < 2.0, "{one} {two}");

    // They can also be in one file, below a line for each expiry.
    let [near, later] = tables.map(|path| std::fs::read_to_string(path).unwrap());
    let one = temporary("both,in-one.csv", &format!("{near}\nExpiry 58d\n{later}"));
    assert_eq!(ok(&format!("surface --file {one} --expiry 30d")), both);
    std::fs::remove_file(one).unwrap();

    let missing = "--expiry must say when the options in data/sample_table.csv and \
                   data/sample_table_later.csv expire, in this order";
    for (expiries, message) in [
        ("", missing),
        ("--expiry 30d", missing),
        ("--expiry 30d,58d,90d", missing),
        ("--expiry 30d,soon", "`soon` is not a number"),
        ("--expiry 30d,-58d", "above zero"),
        (
            "--expiry 30d,30d",
            "data/sample_table_later.csv: line 1: another table",
        ),
    ] {
        fails(&format!("surface {files} {expiries}"), message);
    }
    fails(&format!("surface {files},none.csv"), "none.csv: ");
}

#[test]
fn quotes_tell_how_likely_each_final_price_is() {
    let list = ok("chances --file data/sample_chain.csv --levels 90,110");
    let levels = "\n  0.250     100.75      86.68      94.58     102.02     108.10     112.80\n";
    assert!(list.contains(levels), "{list}");
    assert!(list.contains("\n  1.000      24.7%      60.0%\n"), "{list}");
    assert!(list.contains("It is not a forecast."), "{list}");
    // Without levels, the strikes around the share price.
    let table = ok("chances --file data/sample_table.csv --expiry 30d");
    let strikes = "\n expiry   22800.00   23400.00   24000.00   24600.00   25200.00\n";
    assert!(table.contains(strikes), "{table}");
    let file = "chances --file data/sample_chain.csv";
    fails(
        &format!("{file} --levels 90,high"),
        "--levels: `high` is not a number",
    );
    fails(
        &format!("{file} --levels -5"),
        "level is -5, but it must be",
    );
}

#[test]
fn all_options_expect_one_volatility() {
    let one = "--file data/sample_table.csv --expiry 30d";
    let two = "--file data/sample_table.csv,data/sample_table_later.csv --expiry 30d,58d";
    let numbers = |out: &str, start: &str| -> Vec<f64> {
        let line = out.lines().find(|l| l.starts_with(start));
        let line = line.unwrap_or_else(|| panic!("no `{start}` in {out}"));
        let words = line[start.len()..].split_whitespace();
        words
            .map(|w| w.trim_end_matches('%').parse().unwrap())
            .collect()
    };
    // The prices are made up with volatilities of 13.44% and 13.61% behind them.
    let out = ok(&format!("index {two}"));
    for (expiry, truth) in [("  0.082", 13.44), ("  0.159", 13.61)] {
        let found = numbers(&out, expiry);
        assert!((found[4] - truth).abs() < 0.03, "{found:?}");
        assert!((found[3] - truth).abs() < 0.3, "{found:?}");
    }
    let month = numbers(&out, "Volatility for the next 30 days");
    assert_eq!(month, numbers(&out, "  0.082")[3..]);
    let day = numbers(&out, "Move on a typical day");
    assert!((day[1] - month[1] / 252_f64.sqrt()).abs() < 0.01, "{out}");
    assert!(!out.contains("guess"), "{out}");

    // Half a month later, in between.
    let out = ok(&format!("index {two} --days 44"));
    let between = numbers(&out, "Volatility for the next 44 days");
    assert!(month[1] < between[1] && between[1] < 13.63, "{out}");
    // Outside the expiries.
    let soon = ok(&format!("index {one} --days 7"));
    let late = ok(&format!("index {one} --days 90"));
    assert!(soon.contains("No option here expires that soon, so this is a guess."));
    assert!(late.contains("No option here expires that late, so this is a guess."));

    // The formula needs a strike with both a call and a put.
    let list = "type,strike,expiry,price\ncall,90,0.5,13.50\ncall,95,0.5,9.87\n\
                call,100,0.5,6.89\ncall,105,0.5,4.58\ncall,110,0.5,2.91";
    let list = temporary("calls.csv", list);
    let out = ok(&format!(
        "index --file {list} --spot 100 --rate 5% --dividend 0"
    ));
    std::fs::remove_file(list).unwrap();
    let row = out.lines().find(|l| l.starts_with("  0.500")).unwrap();
    assert!(row.contains(" - "), "{out}");
    let month = "Volatility for the next 30 days";
    let row = out.lines().find(|l| l.starts_with(month)).unwrap();
    assert!(row.contains(" - ") && row.ends_with('%'), "{out}");

    fails(&format!("index {one} --days 0"), "--days is 0");
    fails(&format!("index {one} --days soon"), "is not a number");
}

#[test]
fn a_position_is_opened_at_the_prices_of_a_table() {
    let tables = "--file data/sample_table.csv,data/sample_table_later.csv --expiry 30d,58d";
    let condor =
        |strikes: &str| format!("strategy --name iron-condor --strikes {strikes} {tables}");
    let out = ok(&condor("22500,23000,25000,25500"));
    let row = |out: &str, start: &str| -> Vec<f64> {
        let line = out.lines().find(|l| l.trim_start().starts_with(start));
        let line = line.unwrap_or_else(|| panic!("no `{start}` in {out}"));
        let words = line.trim_start()[start.len()..].split([' ', ',', '%']);
        words.filter_map(|word| word.parse().ok()).collect()
    };
    let legs = [
        "+1  put 22500",
        "-1  put 23000",
        "-1  call 25000",
        "+1  call 25500",
    ];
    let [low, put, call, high] = legs.map(|leg| row(&out, leg)[0]);
    let credit = put + call - low - high;
    assert!((row(&out, "Credit")[0] - credit).abs() < 1e-9, "{out}");
    assert_eq!(row(&out, "Max profit"), row(&out, "Credit"));
    assert!((row(&out, "Max loss")[0] - (500.0 - credit)).abs() < 1e-9);
    let break_even = row(&out, "Break-even");
    assert!((break_even[0] - (23_000.0 - credit)).abs() < 1e-9, "{out}");
    assert!((break_even[1] - (25_000.0 + credit)).abs() < 1e-9, "{out}");
    // Buyers and sellers are apart, so the position brings in less than it is worth.
    let (fair, gap) = (row(&out, "By the curves")[0], row(&out, "Bid-ask gap")[0]);
    assert!(credit < fair && fair < credit + 1.5 * gap, "{out}");
    let chance = |level: f64| {
        let out = ok(&format!("chances {tables} --levels {level}"));
        let line = out.lines().rfind(|l| l.starts_with("  0.082"));
        let chance = line.unwrap().split_whitespace().last().unwrap();
        chance.trim_end_matches('%').parse::<f64>().unwrap()
    };
    let between = chance(break_even[1]) - chance(break_even[0]);
    assert!(
        (row(&out, "Profit chance")[0] - between).abs() < 0.11,
        "{out}"
    );
    assert!(!out.contains("looks old"), "{out}");

    // One of the prices that are old on purpose.
    let out = ok(&condor("22800,23300,25000,25500"));
    let line = out.lines().find(|l| l.contains("put 23300")).unwrap();
    assert!(line.contains("looks old or wrong"), "{out}");
    assert_eq!(out.matches("looks old").count(), 1, "{out}");

    // The other expiry, and shares at the price that the options point to.
    let covered = ok(&format!(
        "strategy --name covered-call --strikes 24600 {tables} --at 58d"
    ));
    assert!(covered.contains("expiry 0.159"), "{covered}");
    assert_eq!(row(&covered, "+1  underlying"), [24011.34, 24011.34]);

    // A plain list has no bids and asks.
    let out = ok("strategy --name straddle --strikes 100 --file data/sample_chain.csv --at 0.5");
    assert!(out.contains("no bids and asks"), "{out}");
    assert!(!out.contains("Bid-ask gap"), "{out}");
    assert!((row(&out, "Cost")[0] - 11.64).abs() < 1e-9, "{out}");

    for (line, message) in [
        (
            condor("22500,22999,25000,25500"),
            "--strikes: the put 22999 has no bid and ask. The nearest that do are 22900 and 23000",
        ),
        (
            condor("22500,23000,25000,31000"),
            "--strikes: the call 31000 has no bid and ask. The nearest that does is 26000",
        ),
        (
            condor("22500,23000,25000,25500 --at 31d"),
            "--at is 31 days, but the options expire in 30 days or 58 days",
        ),
        (condor("22500,23000,25000,25500 --at soon"), "--at: `soon`"),
        (
            condor("22500,23000,25000,25500 --vol 20%"),
            "--vol is not an option of this command",
        ),
        (condor("22500,23000"), "iron-condor takes 4 strikes"),
    ] {
        fails(&line, message);
    }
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
fn numbers_are_easy_to_read() {
    // 0.07 * 100 is 7.000000000000001 in binary arithmetic.
    let file = "data/sample_book.csv";
    let out = ok(&format!(
        "explain --file {file} --later-file {file} --spot 100 --later-spot 100 \
         --rate 7% --later-rate 7.25%"
    ));
    assert!(out.contains("rate 7% to 7.25%"), "{out}");

    // A book of two options needs cents, and one of thousands does not.
    let header = "type,style,strike,expiry,quantity,price";
    let small = format!("{header}\ncall,european,100,91d,1,4.5\ncall,european,105,91d,-1,2.6");
    let small = temporary("small.csv", &small);
    let out = ok(&format!("book --file {small} --spot 100"));
    assert!(out.contains("x1.00     -1.85     -1.39"), "{out}");
    let out = ok(&format!("book --file {file} --spot 100"));
    assert!(out.contains("x1.00    -"), "{out}");
    std::fs::remove_file(small).unwrap();

    // Nothing to win or lose, and then a certain gain.
    let out = ok("strategy --name butterfly --strikes 10,20,30 --spot 1000 --vol 5% --expiry 0.1");
    assert!(out.contains("Max loss      0.0000\n"), "{out}");
    assert!(!out.contains("-0.0"), "{out}");
    let out = ok(
        "strategy --name iron-condor --strikes 80,90,110,120 --spot 200 --vol 5% --rate -20% --expiry 1",
    );
    assert!(out.contains("Break-even    none\n"), "{out}");

    // The simulation has too few dates to exercise on, if it exercises at all.
    let call = "compare --style american --spot 100 --strike 100 --vol 20% --expiry 1";
    assert!(!ok(call).contains("a little lower"));
    assert!(ok(&format!("{call} --dividend 8%")).contains("a little lower"));
}

#[test]
fn mistakes_are_explained() {
    fails("frobnicate", "unknown command");
    fails("price --spot 100", "--vol is required");
    fails(
        "price --spot ten --strike 1 --vol 1 --expiry 1",
        "`ten` is not a number",
    );
    let option = "price --spot 100 --strike 100 --vol 0.2";
    fails(&format!("{option} --expiry 1 --colour red"), "--colour");
    fails(
        &format!("{option} --expiry 365"),
        "365` means over 100 years",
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
    let book = "book --spot 100 --file data/sample_book.csv";
    fails(&format!("{book} --days 0"), "--days is 0");
    fails(&format!("{book} --confidence 95"), "such as 95%");
}
