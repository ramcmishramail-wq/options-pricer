//! A tour of the library: one option, several ways.
//!
//! ```text
//! cargo run --release --example quickstart
//! ```

use options_pricer::american::American;
use options_pricer::{black_scholes, implied_vol, monte_carlo, Market, McConfig, Vanilla};

fn main() -> options_pricer::Result<()> {
    let market = Market::new(100.0, 0.05, 0.02, 0.25);
    let put = Vanilla::put(105.0, 1.0);

    let european = black_scholes::price(&market, &put)?;
    let greeks = black_scholes::greeks(&market, &put)?;
    println!("European put   {european:.4}");
    println!("  delta        {:.4}", greeks.delta);
    println!("  one day      {:.4}", greeks.theta / 365.0);

    let american = American::new(&market, &put)?;
    let price = american.at(market.spot)?.price;
    println!("American put   {price:.4}");
    println!("  early exercise is worth {:.4}", price - european);
    if let Some(level) = american.boundary(put.expiry) {
        println!("  exercise now if the spot is below {level:.2}");
    }

    let simulated = monte_carlo::american(&market, &put, &McConfig::default())?;
    let (low, high) = simulated.confidence_interval();
    println!("  simulation   {low:.4} to {high:.4} (only 50 exercise dates, so a little lower)");

    let vol = implied_vol::european(&market, &put, european)?;
    println!("Volatility recovered from the price: {:.2}%", 100.0 * vol);
    Ok(())
}
