//! Rough timings of every method on this machine.
//!
//! ```text
//! cargo run --release --example timing
//! ```

use options_pricer::finite_difference::{self, Grid};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    american, black_scholes, heston, implied_vol, monte_carlo, HestonParams, Market, McConfig,
    Style, Vanilla,
};
use std::hint::black_box;
use std::time::Instant;

fn time(name: &str, repeats: u32, mut f: impl FnMut() -> f64) {
    black_box(f());
    let start = Instant::now();
    for _ in 0..repeats {
        black_box(f());
    }
    let each = start.elapsed() / repeats;
    println!("{name:<44}{each:>12.2?}");
}

fn main() {
    let m = black_box(Market::new(100.0, 0.05, 0.02, 0.25));
    let o = black_box(Vanilla::put(105.0, 1.0));
    let p = black_box(HestonParams {
        v0: 0.04,
        kappa: 2.0,
        theta: 0.05,
        xi: 0.5,
        rho: -0.7,
    });
    let quote = black_scholes::price(&m, &o).unwrap();
    let config = McConfig::default();

    time("Black-Scholes price", 1_000_000, || {
        black_scholes::price(&m, &o).unwrap()
    });
    time("All eight Greeks", 1_000_000, || {
        black_scholes::greeks(&m, &o).unwrap().delta
    });
    time("Implied volatility", 100_000, || {
        implied_vol::european(&m, &o, quote).unwrap()
    });
    time("Heston price", 2_000, || heston::price(&m, &p, &o).unwrap());
    time("American put, exercise boundary", 2_000, || {
        american::price(&m, &o).unwrap()
    });
    time("American put, Leisen-Reimer, 1001 steps", 200, || {
        tree::price(&m, &o, Style::American, TreeKind::LeisenReimer, 1001)
            .unwrap()
            .price
    });
    time("American put, finite differences, 800 x 400", 100, || {
        finite_difference::price(&m, &o, Style::American, Grid::default())
            .unwrap()
            .price
    });
    time("American put, simulation, 200,000 paths", 5, || {
        monte_carlo::american(&m, &o, &config).unwrap().price
    });
}
