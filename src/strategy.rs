//! Multi-leg positions: cost, value, Greeks, payoff, break-evens and extremes.
//!
//! A position can be valued with one volatility for all options, in a [`Market`], or
//! with the curves of a [`Surface`] fitted to quotes. The same quotes say what it
//! costs to open.
//!
//! ```
//! use options_pricer::chain::{self, Quote};
//! use options_pricer::strategy::Strategy;
//! use options_pricer::surface::Surface;
//! use options_pricer::{black_scholes, Market, Vanilla};
//! let market = Market::new(100.0, 0.04, 0.0, 0.0);
//! let mut quotes = Vec::new();
//! for i in 0..9 {
//!     let strike = 80.0 + 5.0 * i as f64;
//!     let vol = 0.2 + 0.001 * (100.0 - strike);
//!     for option in [Vanilla::call(strike, 0.5), Vanilla::put(strike, 0.5)] {
//!         let price = black_scholes::price(&market.with_vol(vol), &option)?;
//!         // Buyers bid 0.05 less than this, and sellers ask 0.05 more.
//!         quotes.push(Quote { option, price, error: 0.05 });
//!     }
//! }
//! let verdicts = chain::screen(&market, &quotes);
//! let used: Vec<_> = verdicts.iter().filter_map(|v| v.used()).collect();
//! let surface = Surface::fit(&market, &used)?;
//!
//! let spread = Strategy::bull_call_spread(100.0, 110.0, 0.5)?;
//! let cost = spread.cost(&quotes, market.spot)?;
//! // Both options together cost 0.10 more than they are worth.
//! assert!((cost - spread.value(&surface)? - 0.1).abs() < 0.01);
//! let profile = spread.profile_at(cost, &surface)?;
//! assert!((profile.break_evens[0] - (100.0 + cost)).abs() < 1e-9);
//! # Ok::<(), options_pricer::PricingError>(())
//! ```

use crate::black_scholes::{self, DigitalPayout, Greeks};
use crate::chain::Quote;
use crate::surface::Surface;
use crate::types::{finite, invalid, Market, OptionKind, Result, Vanilla};

/// A volatility for every option. In a [`Market`] all have the same, and a
/// [`Surface`] has a curve for each expiry.
pub trait Smile {
    fn spot(&self) -> f64;

    /// The market with the volatility of one option.
    fn market_for(&self, option: &Vanilla) -> Result<Market>;

    /// The chance that the spot ends below a level, as these volatilities imply it.
    fn chance_below(&self, level: f64, expiry: f64) -> Result<f64>;
}

impl Smile for Market {
    fn spot(&self) -> f64 {
        self.spot
    }

    fn market_for(&self, _: &Vanilla) -> Result<Market> {
        Ok(*self)
    }

    fn chance_below(&self, level: f64, expiry: f64) -> Result<f64> {
        let digital = Vanilla::put(level, expiry);
        let price = black_scholes::digital(self, &digital, DigitalPayout::Cash(1.0))?;
        Ok(price / self.discount(expiry))
    }
}

impl Smile for Surface {
    fn spot(&self) -> f64 {
        self.spot()
    }

    fn market_for(&self, option: &Vanilla) -> Result<Market> {
        self.market(option.strike, option.expiry)
    }

    fn chance_below(&self, level: f64, expiry: f64) -> Result<f64> {
        self.chance_below(level, expiry)
    }
}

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

impl Leg {
    /// What one of these costs at the quotes, or brings in if it is sold.
    ///
    /// An option is bought at its price plus the [`Quote::error`], and sold at the
    /// price less the error. When prices are halfway between bid and ask, these are
    /// the ask and the bid. Shares change hands at the spot.
    pub fn price(&self, quotes: &[Quote], spot: f64) -> Result<f64> {
        let Instrument::Option(o) = self.instrument else {
            return Ok(spot);
        };
        match quotes.iter().find(|q| q.option == o) {
            Some(quote) => Ok(quote.price + self.quantity.signum() * quote.error),
            None => {
                let name = match o.kind {
                    OptionKind::Call => "strike of a call",
                    OptionKind::Put => "strike of a put",
                };
                Err(invalid(name, o.strike, "among the quotes"))
            }
        }
    }

    /// What one of these is worth when the spot is at some level, if the option keeps
    /// its volatility.
    pub fn value_at(&self, spot: f64, m: &impl Smile) -> Result<f64> {
        match self.instrument {
            Instrument::Option(o) => black_scholes::price(&m.market_for(&o)?.with_spot(spot), &o),
            Instrument::Underlying => Ok(spot),
        }
    }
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
    /// rate and moves as much as the options expect. That is the assumption behind
    /// the prices, not a forecast.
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

    /// What it costs to open the position at these quotes, by the [`Leg::price`] of
    /// each part. Negative if it brings money in.
    pub fn cost(&self, quotes: &[Quote], spot: f64) -> Result<f64> {
        self.sum(|leg| leg.price(quotes, spot))
    }

    /// Black-Scholes value of the whole position, each option with its own
    /// volatility.
    pub fn value(&self, m: &impl Smile) -> Result<f64> {
        self.value_at(m.spot(), m)
    }

    /// The value if the spot moved to some level at once, while every option keeps its
    /// volatility.
    pub fn value_at(&self, spot: f64, m: &impl Smile) -> Result<f64> {
        self.sum(|leg| leg.value_at(spot, m))
    }

    /// Adds up something that each leg has one of per unit.
    fn sum(&self, unit: impl Fn(&Leg) -> Result<f64>) -> Result<f64> {
        let legs = self.legs.iter();
        legs.map(|leg| Ok(leg.quantity * unit(leg)?)).sum()
    }

    /// Greeks of the whole position. When the spot moves, every option keeps its
    /// volatility.
    pub fn greeks(&self, m: &impl Smile) -> Result<Greeks> {
        self.legs.iter().try_fold(Greeks::default(), |total, leg| {
            let unit = match leg.instrument {
                Instrument::Option(o) => black_scholes::greeks(&m.market_for(&o)?, &o)?,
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

    /// Break-evens and extremes of a position that costs what it is worth.
    pub fn profile(&self, m: &impl Smile) -> Result<Profile> {
        self.profile_at(self.value(m)?, m)
    }

    /// Break-evens and extremes of a position that was opened at any other cost, such
    /// as [`Strategy::cost`].
    ///
    /// They are found exactly from the corners of the piecewise-linear payoff.
    /// Interest on the cost is ignored, as is usual for payoff diagrams.
    pub fn profile_at(&self, cost: f64, m: &impl Smile) -> Result<Profile> {
        finite("cost", cost)?;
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
        let (mut chance_of_profit, mut low, mut chance_below_low) = (0.0, 0.0, 0.0);
        for i in 0..=break_evens.len() {
            let (high, inside, chance_below_high) = match break_evens.get(i) {
                Some(&high) => {
                    let chance = m.chance_below(high, self.expiry)?;
                    (high, 0.5 * (low + high), chance)
                }
                None => (f64::INFINITY, 2.0 * low.max(top), 1.0),
            };
            if profit(inside) > 0.0 {
                chance_of_profit += chance_below_high - chance_below_low;
            }
            (low, chance_below_low) = (high, chance_below_high);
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
}

fn ascending(strikes: &[f64]) -> Result<()> {
    for pair in strikes.windows(2) {
        if pair[1].is_nan() || pair[1] <= pair[0] {
            return Err(invalid("strike", pair[1], "above the strike before it"));
        }
    }
    Ok(())
}
