//! Contracts, market data and the error type shared by every pricing method.

use std::fmt;

/// Whether the holder may buy (call) or sell (put) the underlying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionKind {
    Call,
    Put,
}

impl OptionKind {
    /// `+1` for a call and `-1` for a put.
    pub fn sign(self) -> f64 {
        match self {
            OptionKind::Call => 1.0,
            OptionKind::Put => -1.0,
        }
    }

    /// Value of exercising at the given spot.
    pub fn payoff(self, spot: f64, strike: f64) -> f64 {
        (self.sign() * (spot - strike)).max(0.0)
    }
}

/// When the option can be exercised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    European,
    American,
}

/// Market inputs for the constant-volatility (Black-Scholes) model.
///
/// Rates are continuously compounded and annual, so `0.05` means 5% a year.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Market {
    pub spot: f64,
    pub rate: f64,
    /// Continuous dividend yield. Use the foreign rate for an FX option, or
    /// `rate` itself for an option on a futures price (Black-76).
    pub dividend: f64,
    pub vol: f64,
}

impl Market {
    pub fn new(spot: f64, rate: f64, dividend: f64, vol: f64) -> Self {
        Market {
            spot,
            rate,
            dividend,
            vol,
        }
    }

    pub fn with_vol(self, vol: f64) -> Self {
        Market { vol, ..self }
    }

    pub fn with_spot(self, spot: f64) -> Self {
        Market { spot, ..self }
    }

    /// Forward price of the underlying for delivery at `expiry`.
    pub fn forward(&self, expiry: f64) -> f64 {
        self.spot * ((self.rate - self.dividend) * expiry).exp()
    }

    pub fn discount(&self, expiry: f64) -> f64 {
        (-self.rate * expiry).exp()
    }

    pub fn validate(&self) -> Result<()> {
        positive("spot", self.spot)?;
        finite("rate", self.rate)?;
        finite("dividend", self.dividend)?;
        non_negative("vol", self.vol)
    }
}

/// A plain call or put. `expiry` is in years.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vanilla {
    pub kind: OptionKind,
    pub strike: f64,
    pub expiry: f64,
}

impl Vanilla {
    pub fn call(strike: f64, expiry: f64) -> Self {
        Vanilla {
            kind: OptionKind::Call,
            strike,
            expiry,
        }
    }

    pub fn put(strike: f64, expiry: f64) -> Self {
        Vanilla {
            kind: OptionKind::Put,
            strike,
            expiry,
        }
    }

    pub fn payoff(&self, spot: f64) -> f64 {
        self.kind.payoff(spot, self.strike)
    }

    pub fn validate(&self) -> Result<()> {
        positive("strike", self.strike)?;
        non_negative("expiry", self.expiry)
    }
}

/// Everything that can go wrong when pricing.
#[derive(Debug, Clone, PartialEq)]
pub enum PricingError {
    /// An input is outside the range the method accepts.
    InvalidInput {
        name: &'static str,
        value: f64,
        requirement: &'static str,
    },
    /// The quoted price is at or outside the no-arbitrage bounds, so no
    /// volatility reproduces it.
    NoImpliedVol { price: f64, lower: f64, upper: f64 },
    /// An iterative method ran out of iterations.
    NoConvergence { method: &'static str },
}

pub type Result<T> = std::result::Result<T, PricingError>;

impl fmt::Display for PricingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PricingError::InvalidInput {
                name,
                value,
                requirement,
            } => write!(f, "{name} is {value}, but it must be {requirement}"),
            PricingError::NoImpliedVol {
                price,
                lower,
                upper,
            } => write!(
                f,
                "no volatility gives a price of {price}: it must lie strictly between {lower:.6} and {upper:.6}"
            ),
            PricingError::NoConvergence { method } => write!(f, "{method} did not converge"),
        }
    }
}

impl std::error::Error for PricingError {}

pub(crate) fn invalid(name: &'static str, value: f64, requirement: &'static str) -> PricingError {
    PricingError::InvalidInput {
        name,
        value,
        requirement,
    }
}

pub(crate) fn finite(name: &'static str, value: f64) -> Result<()> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(invalid(name, value, "a finite number"))
    }
}

pub(crate) fn positive(name: &'static str, value: f64) -> Result<()> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(invalid(name, value, "a finite number above zero"))
    }
}

pub(crate) fn non_negative(name: &'static str, value: f64) -> Result<()> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(invalid(name, value, "a finite number, zero or above"))
    }
}

pub(crate) fn at_least(
    name: &'static str,
    value: usize,
    min: usize,
    msg: &'static str,
) -> Result<()> {
    if value >= min {
        Ok(())
    } else {
        Err(invalid(name, value as f64, msg))
    }
}
