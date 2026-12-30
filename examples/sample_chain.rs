//! Writes the made-up option chain in `data/sample_chain.csv`.
//!
//! The prices come from a Heston model with known parameters and are rounded
//! to the nearest 0.01, like a real quote. They are not market data.
//!
//! ```text
//! cargo run --release --example sample_chain > data/sample_chain.csv
//! ```

use options_pricer::{heston, HestonParams, Market, Vanilla};

fn main() -> options_pricer::Result<()> {
    let market = Market::new(100.0, 0.04, 0.01, 0.0);
    let params = HestonParams {
        v0: 0.045,
        kappa: 2.0,
        theta: 0.055,
        xi: 0.55,
        rho: -0.65,
    };
    println!("# Made-up quotes from examples/sample_chain.rs: spot 100, rate 4%, dividend 1%");
    println!("type,strike,expiry,price");
    for expiry in [0.25, 0.5, 1.0] {
        for strike in (75..=125).step_by(5) {
            let strike = strike as f64;
            let (name, option) = if strike < 100.0 {
                ("put", Vanilla::put(strike, expiry))
            } else {
                ("call", Vanilla::call(strike, expiry))
            };
            let price = (heston::price(&market, &params, &option)? * 100.0).round() / 100.0;
            println!("{name},{strike},{expiry},{price:.2}");
        }
    }
    Ok(())
}
