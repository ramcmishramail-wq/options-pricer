//! Multi-leg positions: value, Greeks, payoff, break-evens and extremes.

use crate::black_scholes::{self, DigitalPayout, Greeks};
use crate::types::{finite, invalid, Market, OptionKind, Result, Vanilla};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Instrument {
    Option(Vanilla),
    Underlying,
}

/// A holding in one instrument. Negative quantities are short.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leg {
    pub quantity: f64,
    pub instrument: Instrument,
}

/// A position whose options all expire on the same day.
#[derive(Debug, Clone, PartialEq)]
pub struct Strategy {
    legs: Vec<Leg>,
    expiry: f64,
}

/// Risk profile at expiry, net of what the position cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Amount paid to open the position; negative when money was received.
    pub cost: f64,
    /// Spot prices at which the position neither gains nor loses.
    pub break_evens: Vec<f64>,
    /// `None` when the profit has no limit.
    pub max_profit: Option<f64>,
    /// Largest loss as a positive number, or a negative one if even the worst
    /// case gains. `None` when it has no limit.
    pub max_loss: Option<f64>,
    /// Probability of ending with a profit if the spot grows at the interest
    /// rate and has the market's volatility. That is the assumption behind the
    /// prices, not a forecast.
    pub chance_of_profit: f64,
}

impl Strategy {
    pub fn new(legs: Vec<Leg>) -> Result<Self> {
        let mut expiry = None;
        for leg in &legs {
            finite("quantity", leg.quantity)?;
            if let Instrument::Option(o) = leg.instrument {
                o.validate()?;
                match expiry {
                    None => expiry = Some(o.expiry),
                    Some(e) if e != o.expiry => {
                        return Err(invalid("expiry", o.expiry, "the same for every leg"))
                    }
                    Some(_) => {}
                }
            }
        }
        match expiry {
            Some(expiry) => Ok(Strategy { legs, expiry }),
            None => Err(invalid("number of option legs", 0.0, "at least 1")),
        }
    }

    fn from_options(legs: &[(f64, OptionKind, f64)], expiry: f64) -> Result<Self> {
        Strategy::new(
            legs.iter()
                .map(|&(quantity, kind, strike)| Leg {
                    quantity,
                    instrument: Instrument::Option(Vanilla {
                        kind,
                        strike,
                        expiry,
                    }),
                })
                .collect(),
        )
    }

    pub fn straddle(strike: f64, expiry: f64) -> Result<Self> {
        Self::from_options(
            &[
                (1.0, OptionKind::Call, strike),
                (1.0, OptionKind::Put, strike),
            ],
            expiry,
        )
    }

    pub fn strangle(put: f64, call: f64, expiry: f64) -> Result<Self> {
        ascending(&[put, call])?;
        Self::from_options(
            &[(1.0, OptionKind::Put, put), (1.0, OptionKind::Call, call)],
            expiry,
        )
    }

    pub fn bull_call_spread(low: f64, high: f64, expiry: f64) -> Result<Self> {
        ascending(&[low, high])?;
        Self::from_options(
            &[(1.0, OptionKind::Call, low), (-1.0, OptionKind::Call, high)],
            expiry,
        )
    }

    pub fn butterfly(low: f64, middle: f64, high: f64, expiry: f64) -> Result<Self> {
        ascending(&[low, middle, high])?;
        Self::from_options(
            &[
                (1.0, OptionKind::Call, low),
                (-2.0, OptionKind::Call, middle),
                (1.0, OptionKind::Call, high),
            ],
            expiry,
        )
    }

    /// Short a put spread and a call spread around the current price.
    pub fn iron_condor(strikes: [f64; 4], expiry: f64) -> Result<Self> {
        ascending(&strikes)?;
        Self::from_options(
            &[
                (1.0, OptionKind::Put, strikes[0]),
                (-1.0, OptionKind::Put, strikes[1]),
                (-1.0, OptionKind::Call, strikes[2]),
                (1.0, OptionKind::Call, strikes[3]),
            ],
            expiry,
        )
    }

    pub fn covered_call(strike: f64, expiry: f64) -> Result<Self> {
        Strategy::new(vec![
            Leg {
                quantity: 1.0,
                instrument: Instrument::Underlying,
            },
            Leg {
                quantity: -1.0,
                instrument: Instrument::Option(Vanilla::call(strike, expiry)),
            },
        ])
    }

    pub fn legs(&self) -> &[Leg] {
        &self.legs
    }

    /// Black-Scholes value of the whole position.
    pub fn value(&self, m: &Market) -> Result<f64> {
        self.legs.iter().try_fold(0.0, |total, leg| {
            let unit = match leg.instrument {
                Instrument::Option(o) => black_scholes::price(m, &o)?,
                Instrument::Underlying => m.spot,
            };
            Ok(total + leg.quantity * unit)
        })
    }

    pub fn greeks(&self, m: &Market) -> Result<Greeks> {
        self.legs.iter().try_fold(Greeks::default(), |total, leg| {
            let unit = match leg.instrument {
                Instrument::Option(o) => black_scholes::greeks(m, &o)?,
                Instrument::Underlying => Greeks {
                    delta: 1.0,
                    ..Greeks::default()
                },
            };
            Ok(total.plus(leg.quantity, unit))
        })
    }

    /// Value at expiry for a given final spot, before the opening cost.
    pub fn payoff(&self, spot: f64) -> f64 {
        self.legs
            .iter()
            .map(|leg| {
                leg.quantity
                    * match leg.instrument {
                        Instrument::Option(o) => o.payoff(spot),
                        Instrument::Underlying => spot,
                    }
            })
            .sum()
    }

    pub fn expiry(&self) -> f64 {
        self.expiry
    }

    /// Break-evens and extremes, found exactly from the corners of the
    /// piecewise-linear payoff. Interest on the premium is ignored, as is usual
    /// for payoff diagrams.
    pub fn profile(&self, m: &Market) -> Result<Profile> {
        let cost = self.value(m)?;
        let mut corners = vec![0.0];
        for leg in &self.legs {
            if let Instrument::Option(o) = leg.instrument {
                corners.push(o.strike);
            }
        }
        corners.sort_by(f64::total_cmp);
        corners.dedup();
        let profit = |s: f64| self.payoff(s) - cost;

        // Slope of the payoff above the highest strike. Quantities such as 0.1,
        // 0.2 and -0.3 cancel only up to a rounding error.
        let (mut final_slope, mut size) = (0.0, 0.0);
        for leg in &self.legs {
            if !matches!(leg.instrument, Instrument::Option(o) if o.kind == OptionKind::Put) {
                final_slope += leg.quantity;
                size += leg.quantity.abs();
            }
        }
        if final_slope.abs() < 1e-12 * size {
            final_slope = 0.0;
        }

        let mut break_evens = Vec::new();
        for pair in corners.windows(2) {
            let (a, b) = (profit(pair[0]), profit(pair[1]));
            if (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0) {
                break_evens.push(pair[0] + (pair[1] - pair[0]) * a / (a - b));
            }
        }
        // The first corner is a spot of zero, which is no price to break even at.
        for &corner in &corners[1..] {
            if profit(corner) == 0.0 {
                break_evens.push(corner);
            }
        }
        let top = corners[corners.len() - 1];
        let at_top = profit(top);
        if at_top * final_slope < 0.0 {
            break_evens.push(top - at_top / final_slope);
        }
        break_evens.sort_by(f64::total_cmp);

        let best = corners.iter().map(|&s| profit(s)).fold(f64::MIN, f64::max);
        let worst = corners.iter().map(|&s| profit(s)).fold(f64::MAX, f64::min);

        // The profit keeps its sign between break-evens, so one spot from each
        // stretch settles it.
        let mut chance_of_profit = 0.0;
        for i in 0..=break_evens.len() {
            let low = if i == 0 { 0.0 } else { break_evens[i - 1] };
            let (inside, chance_above_high) = match break_evens.get(i) {
                Some(&high) => (0.5 * (low + high), self.chance_above(m, high)?),
                None => (2.0 * low.max(top), 0.0),
            };
            if profit(inside) > 0.0 {
                chance_of_profit += self.chance_above(m, low)? - chance_above_high;
            }
        }

        Ok(Profile {
            cost,
            break_evens,
            max_profit: (final_slope <= 0.0).then_some(best),
            // Not `-worst`, which would turn 0 into -0.
            max_loss: (final_slope >= 0.0).then_some(0.0 - worst),
            chance_of_profit,
        })
    }

    /// Probability that the spot ends above a level.
    fn chance_above(&self, m: &Market, level: f64) -> Result<f64> {
        if level <= 0.0 {
            return Ok(1.0);
        }
        let digital = Vanilla::call(level, self.expiry);
        Ok(
            black_scholes::digital(m, &digital, DigitalPayout::Cash(1.0))?
                / m.discount(self.expiry),
        )
    }
}

fn ascending(strikes: &[f64]) -> Result<()> {
    for pair in strikes.windows(2) {
        if pair[1].is_nan() || pair[1] <= pair[0] {
            return Err(invalid("strike", pair[1], "above the strike before it"));
        }
    }
    Ok(())
}
