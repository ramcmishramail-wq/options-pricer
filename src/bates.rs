//! The Bates (1996) model: a volatility that moves, as in Heston's model, and a
//! price that jumps, as in Merton's.

use crate::calibration::{fit, Calibration, VolQuote};
use crate::fourier;
use crate::heston::{self, HestonParams};
use crate::implied_vol;
use crate::merton::{self, decode_jumps, Jumps};
use crate::monte_carlo::{McConfig, McResult};
use crate::types::{ForwardCurve, Market, Result, Vanilla};

/// Model parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatesParams {
    /// How the volatility moves between the jumps.
    pub heston: HestonParams,
    pub jumps: Jumps,
}

impl BatesParams {
    pub fn validate(&self) -> Result<()> {
        self.heston.validate()?;
        self.jumps.validate()
    }
}

/// Price of a European option. The `vol` field of `m` is ignored.
pub fn price(m: &Market, params: &BatesParams, o: &Vanilla) -> Result<f64> {
    fourier::price(m, params, o)
}

/// Black-Scholes volatility implied by the price: the model's smile.
pub fn smile_vol(m: &Market, params: &BatesParams, o: &Vanilla) -> Result<f64> {
    implied_vol::of_model(m, o, |otm| price(m, params, otm))
}

/// Prices a European option by simulating the spot and its variance, and adding the
/// jumps at the end. Like [`heston::monte_carlo`], it has a small bias from its time
/// steps, which shrinks as `config.steps` grows.
pub fn monte_carlo(
    m: &Market,
    params: &BatesParams,
    o: &Vanilla,
    config: &McConfig,
) -> Result<McResult> {
    heston::simulate(m, params, o, config)
}

/// Fits the eight parameters to market volatilities by Levenberg-Marquardt.
pub fn calibrate(
    m: impl Into<ForwardCurve>,
    quotes: &[VolQuote],
) -> Result<Calibration<BatesParams>> {
    let decode = |x: &[f64; 8]| BatesParams {
        heston: heston::decode([x[0], x[1], x[2], x[3], x[4]]),
        jumps: decode_jumps([x[5], x[6], x[7]]),
    };
    fit(
        &m.into(),
        quotes,
        |vol| {
            let (between, jumps) = merton::starts(vol);
            let [v0, kappa, theta, xi, rho] = heston::start(between);
            let with = |[a, b, c]: [f64; 3]| [v0, kappa, theta, xi, rho, a, b, c];
            jumps.into_iter().map(with).collect()
        },
        decode,
        fourier::calls,
    )
}
