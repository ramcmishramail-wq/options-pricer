//! Option pricing with no dependencies.
//!
//! The same contract can be priced several independent ways, which is also how
//! the library is tested: the methods have to agree with each other.
//!
//! | Module | What it does |
//! |---|---|
//! | [`black_scholes`] | closed-form European and digital prices, eight Greeks |
//! | [`american`] | American prices and Greeks from the exercise boundary, usually to ten digits |
//! | [`tree`] | Cox-Ross-Rubinstein and Leisen-Reimer binomial trees |
//! | [`finite_difference`] | Crank-Nicolson solver, exercise boundary, cash dividends |
//! | [`monte_carlo`] | European, Asian, barrier and American simulation |
//! | [`barrier`], [`asian`] | closed forms for path-dependent options |
//! | [`implied_vol`] | volatility from a price, European or American |
//! | [`heston`] | a volatility that moves: pricing, simulation, calibration |
//! | [`merton`] | a price that jumps: pricing, Greeks, simulation, calibration |
//! | [`bates`] | both of these together |
//! | [`strategy`] | multi-leg positions, with one volatility or at quoted prices |
//! | [`surface`] | SVI volatility surface, arbitrage checks, local volatility |
//! | [`vol_index`] | the volatility that all options expect together, as India VIX shows it |
//! | [`hedging`] | profit and loss of a delta hedge run in discrete steps |
//! | [`table`] | option prices from CSV files and from the tables of exchanges |
//! | [`chain`] | volatilities from quotes, without the old and wrong ones |
//! | [`parity`] | interest rate, dividends and forward prices behind the quotes |
//! | [`portfolio`] | risk of a whole book, and where its profit came from |

#![forbid(unsafe_code)]

pub mod american;
pub mod asian;
pub mod barrier;
pub mod bates;
pub mod black_scholes;
mod calibration;
pub mod chain;
mod csv;
pub mod finite_difference;
mod fourier;
pub mod hedging;
pub mod heston;
pub mod implied_vol;
pub mod math;
pub mod merton;
pub mod monte_carlo;
mod optimize;
pub mod parity;
pub mod portfolio;
pub mod rng;
pub mod strategy;
pub mod surface;
pub mod table;
pub mod tree;
mod types;
pub mod vol_index;

pub use bates::BatesParams;
pub use black_scholes::Greeks;
pub use calibration::{Calibration, VolQuote};
pub use heston::HestonParams;
pub use merton::{Jumps, MertonParams};
pub use monte_carlo::{McConfig, McResult};
pub use types::{ForwardCurve, Market, OptionKind, PricingError, Result, Style, Vanilla};
