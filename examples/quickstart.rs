//! A tour of the library: one option, several ways.
//!
//! ```text
//! cargo run --release --example quickstart
//! ```

use options_pricer::finite_difference::{self, Grid};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{black_scholes, implied_vol, monte_carlo, Market, McConfig, Style, Vanilla};

fn main() -> options_pricer::Result<()> {
    let market = Market::new(100.0, 0.05, 0.02, 0.25);
    let put = Vanilla::put(105.0, 1.0);

    let european = black_scholes::price(&market, &put)?;
    let greeks = black_scholes::greeks(&market, &put)?;
    println!("European put   {european:.4}");
    println!("  delta        {:.4}", greeks.delta);
    println!("  one day      {:.4}", greeks.theta / 365.0);

    let american = tree::price(&market, &put, Style::American, TreeKind::LeisenReimer, 1001)?;
    println!("American put   {:.4}", american.price);
    println!("  early exercise is worth {:.4}", american.price - european);

    let grid = finite_difference::solve(&market, &put, Style::American, Grid::default())?;
    if let Some(today) = grid.exercise_boundary.last() {
        println!("  exercise now if the spot is below {:.2}", today.spot);
    }

    let simulated = monte_carlo::american(&market, &put, &McConfig::default())?;
    let (low, high) = simulated.confidence_interval();
    println!("  simulation   {low:.4} to {high:.4} (only 50 exercise dates, so a little lower)");

    let vol = implied_vol::european(&market, &put, european)?;
    println!("Volatility recovered from the price: {:.2}%", 100.0 * vol);
    Ok(())
}
