//! Writes the made-up option tables in `data/sample_table.csv` and
//! `data/sample_table_later.csv`, one for each expiry, and the table of another index
//! whose options expire within a week, in `data/sample_weekly.csv`. They have the
//! layout of the National Stock Exchange of India: calls on the left, puts on the
//! right.
//!
//! The prices come from models with known parameters: Heston's for the first index,
//! and Bates' for the second, which now and then falls by a few percent at once.
//! Buyers bid a little less and sellers ask a little more, and the gap between them
//! widens for options in the money, some of which have no buyer at all. The prices of
//! three options are old. Nothing in the tables is market data.
//!
//! ```text
//! cargo run --release --example sample_table 30 > data/sample_table.csv
//! cargo run --release --example sample_table 58 > data/sample_table_later.csv
//! cargo run --release --example sample_table 7 > data/sample_weekly.csv
//! ```

use options_pricer::rng::Rng;
use options_pricer::{bates, BatesParams, HestonParams, Jumps, Market, OptionKind, Vanilla};

/// An index and the model behind its options.
struct Index {
    spot: f64,
    params: BatesParams,
}

const MOVING: HestonParams = HestonParams {
    v0: 0.0175,
    kappa: 3.0,
    theta: 0.0225,
    xi: 0.45,
    rho: -0.6,
};

const FIRST: Index = Index {
    spot: 24_012.35,
    params: BatesParams {
        heston: MOVING,
        jumps: Jumps::NONE,
    },
};

const SECOND: Index = Index {
    spot: 52_180.40,
    params: BatesParams {
        heston: MOVING,
        jumps: Jumps {
            per_year: 4.0,
            mean: -0.03,
            spread: 0.02,
        },
    },
};

/// Days left, strike and type of the options whose prices are from a time when the
/// index stood elsewhere, and where that was.
const OLD: [(f64, f64, OptionKind, f64); 3] = [
    (30.0, 23_300.0, OptionKind::Put, 23_840.0),
    (30.0, 24_900.0, OptionKind::Call, 24_190.0),
    (58.0, 25_000.0, OptionKind::Call, 23_770.0),
];

/// A number with this many decimals and commas after the thousands, the lakhs
/// and the crores, as in 1,23,45,678.
fn grouped(value: f64, decimals: usize) -> String {
    let text = format!("{:.decimals$}", value.abs());
    let (whole, fraction) = text.split_at(text.find('.').unwrap_or(text.len()));
    let mut out = String::new();
    for (i, digit) in whole.chars().enumerate() {
        let left = whole.len() - i;
        if i > 0 && left % 2 == 1 && left > 1 {
            out.push(',');
        }
        out.push(digit);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let text = format!("{sign}{out}{fraction}");
    if out.contains(',') {
        format!("\"{text}\"")
    } else {
        text
    }
}

/// The cells for one option: open interest, its change, volume, volatility, last
/// price, its change, bid quantity, bid, ask and ask quantity.
fn cells(index: &Index, option: &Vanilla, rng: &mut Rng) -> options_pricer::Result<Vec<String>> {
    let days = (365.0 * option.expiry).round();
    let old = OLD
        .iter()
        .find(|old| (old.0, old.1, old.2) == (days, option.strike, option.kind));
    let spot = old.map_or(index.spot, |old| old.3);
    let params = index.params;
    let market = |spot| Market::new(spot, 0.065, 0.012, 0.0);
    let price = bates::price(&market(spot), &params, option)?;

    // How far the option is in the money, in points. Later expiries trade less, so
    // buyers and sellers are further apart.
    let inside = option.kind.sign() * (index.spot - option.strike);
    let wider = if days > 30.0 { 2.0 } else { 1.0 };
    let gap = wider
        * if inside > 0.0 {
            0.5 + rng.uniform() + inside * 0.05_f64.powf(0.5 + rng.uniform())
        } else {
            (0.012 * price * (0.3 + rng.uniform())).max(0.05)
        };
    let middle = price + 0.6 * gap * (rng.uniform() - 0.5);
    let bid = (20.0 * (middle - gap)).floor() / 20.0;
    let ask = (20.0 * (middle + gap)).ceil() / 20.0;

    // Most trades are in options near the money.
    let distance = (inside / index.spot / 0.03).abs();
    let interest = 60_000.0 * (-distance).exp() * (0.4 + rng.uniform()) / wider.powi(3);
    let round = if option.strike % 500.0 == 0.0 {
        3.0
    } else {
        1.0
    };
    let traded = 8.0 * interest * (-0.8 * inside.max(0.0) / 300.0).exp();
    let missed = |chance: f64, rng: &mut Rng| rng.uniform() < chance;
    let lots = |rng: &mut Rng| grouped(75.0 * (1.0 + (20.0 * rng.uniform()).floor()), 0);
    let dash = || "-".to_string();

    let mut out = vec![
        grouped((round * interest).round(), 0),
        grouped((0.2 * interest * (rng.uniform() - 0.4)).round(), 0),
    ];
    if traded < 1.0 {
        out.extend([dash(), dash(), dash(), dash()]);
    } else {
        let moved = 15.0 * rng.normal() * (0.1 + 0.1 * inside.max(0.0) / 300.0);
        let last = bates::price(&market(spot + moved), &params, option)?;
        let vol = bates::smile_vol(&market(spot), &params, option)?;
        let change = option.kind.sign() * -0.3 * last * rng.uniform();
        out.extend([
            grouped(traded.round(), 0),
            grouped(100.0 * vol, 2),
            grouped((20.0 * last).round() / 20.0, 2),
            grouped((20.0 * change).round() / 20.0, 2),
        ]);
    }
    if bid <= 0.0 || (inside > 1_000.0 && missed(0.3, rng)) {
        out.extend([dash(), dash()]);
    } else {
        out.extend([lots(rng), grouped(bid, 2)]);
    }
    out.extend([grouped(ask, 2), lots(rng)]);
    Ok(out)
}

fn main() -> options_pricer::Result<()> {
    let days = std::env::args().nth(1).unwrap_or("30".into());
    let expiry = days.parse::<f64>().expect("a number of days") / 365.0;
    let (index, strikes) = match days.as_str() {
        "7" => (SECOND, (48_000..=55_200).step_by(200)),
        "30" => (FIRST, (22_000..=26_000).step_by(100)),
        _ => (FIRST, (21_600..=26_800).step_by(200)),
    };
    let names = "OI,CHNG IN OI,VOLUME,IV,LTP,CHNG,BID QTY,BID,ASK,ASK QTY,STRIKE,\
                 BID QTY,BID,ASK,ASK QTY,CHNG,LTP,IV,VOLUME,CHNG IN OI,OI";
    println!(
        "# Made-up quotes from examples/sample_table.rs: index at {}, {days} days left",
        index.spot
    );
    println!("CALLS,,PUTS");
    println!(",{names},");
    let mut rng = Rng::new(2027);
    for strike in strikes {
        let strike = f64::from(strike);
        let calls = cells(&index, &Vanilla::call(strike, expiry), &mut rng)?;
        // The bid stays left of the ask, but everything else is mirrored.
        let puts = cells(&index, &Vanilla::put(strike, expiry), &mut rng)?;
        let mirrored = [6, 7, 8, 9, 5, 4, 3, 2, 1, 0].map(|i| puts[i].as_str());
        let strike = grouped(strike, 2);
        println!(",{},{strike},{},", calls.join(","), mirrored.join(","));
    }
    Ok(())
}
