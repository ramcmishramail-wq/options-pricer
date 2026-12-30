//! A book of shares and options on one underlying: its value and Greeks, what
//! a change in the market would do to it, and where a profit came from.

use crate::american::{self, American};
use crate::black_scholes::{self, Greeks};
use crate::csv::Sheet;
use crate::implied_vol;
use crate::math::norm_pdf;
use crate::types::{invalid, positive, Market, Result, Style, Vanilla};

pub use crate::csv::ParseError;

/// Shares and options on one underlying.
///
/// ```
/// use options_pricer::portfolio::{Book, Change, Holding, Position};
/// use options_pricer::{Market, Style, Vanilla};
/// // 100 shares, protected by puts.
/// let puts = Holding::Option {
///     contract: Vanilla::put(95.0, 0.25),
///     style: Style::American,
///     vol: 0.25,
/// };
/// let book = Book {
///     market: Market::new(100.0, 0.04, 0.0, 0.0),
///     positions: vec![
///         Position { quantity: 100.0, holding: Holding::Share },
///         Position { quantity: 100.0, holding: puts },
///     ],
/// };
/// // The share price falls by 20% overnight and volatility rises by half.
/// let crash = book.after(&Change { spot: 0.8, vol: 1.5, years: 1.0 / 365.0, ..Change::default() });
/// let loss = book.value()? - crash.value()?;
/// assert!(loss > 600.0 && loss < 900.0);
/// # Ok::<(), options_pricer::PricingError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Book {
    /// The volatility in here is not used: every option has its own.
    pub market: Market,
    pub positions: Vec<Position>,
}

/// One line of a book. A negative quantity is a short position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    pub quantity: f64,
    pub holding: Holding,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Holding {
    Share,
    /// The right to trade one share.
    Option {
        contract: Vanilla,
        style: Style,
        vol: f64,
    },
}

/// A change in the market.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    /// What the spot is multiplied by.
    pub spot: f64,
    /// What every volatility is multiplied by.
    pub vol: f64,
    /// What is added to the interest rate.
    pub rate: f64,
    /// Time that passes.
    pub years: f64,
}

impl Default for Change {
    /// No change at all.
    fn default() -> Self {
        Change {
            spot: 1.0,
            vol: 1.0,
            rate: 0.0,
            years: 0.0,
        }
    }
}

/// What a book can lose by chance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TailRisk {
    /// The loss that only the worst cases exceed. Negative if even they gain.
    pub value_at_risk: f64,
    /// Average loss in those worst cases.
    pub expected_shortfall: f64,
}

/// A change in value, and the part of it that each Greek accounts for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Explained {
    pub change: f64,
    /// Amounts of money, not sensitivities.
    pub parts: Greeks,
}

impl Explained {
    /// What the Greeks leave out. It is large when the market moved so far
    /// that they no longer describe the book.
    pub fn unexplained(&self) -> f64 {
        let p = &self.parts;
        self.change - (p.delta + p.gamma + p.vega + p.theta + p.rho + p.vanna + p.volga + p.charm)
    }
}

impl Holding {
    /// Value of one unit at each of several spots.
    fn values_at(&self, m: &Market, spots: &[f64]) -> Result<Vec<f64>> {
        match *self {
            Holding::Share => Ok(spots.to_vec()),
            Holding::Option {
                contract,
                style: Style::American,
                vol,
            } if contract.expiry > 0.0 => {
                let option = American::new(&m.with_vol(vol), &contract)?;
                spots.iter().map(|&s| Ok(option.at(s)?.price)).collect()
            }
            Holding::Option { contract, vol, .. } => {
                let m = m.with_vol(vol);
                let price = |&s: &f64| black_scholes::price(&m.with_spot(s), &contract);
                spots.iter().map(price).collect()
            }
        }
    }
}

impl Position {
    pub fn value(&self, m: &Market) -> Result<f64> {
        Ok(self.quantity * self.holding.values_at(m, &[m.spot])?[0])
    }

    pub fn greeks(&self, m: &Market) -> Result<Greeks> {
        let unit = match self.holding {
            Holding::Share => Greeks {
                delta: 1.0,
                ..Greeks::default()
            },
            Holding::Option {
                contract,
                style,
                vol,
            } => match style {
                Style::European => black_scholes::greeks(&m.with_vol(vol), &contract)?,
                Style::American => american::greeks(&m.with_vol(vol), &contract)?,
            },
        };
        Ok(Greeks::default().plus(self.quantity, unit))
    }
}

impl Book {
    /// Finds the volatility behind each market price, which are per share and in
    /// the order of the entries.
    ///
    /// Old or careless quotes can have a price that no volatility explains. Such
    /// an option borrows the volatility of its nearest neighbour, and its place
    /// in the list is returned beside the book.
    pub fn from_prices(market: Market, entries: &[Entry]) -> Result<(Book, Vec<usize>)> {
        market.validate()?;
        let vols: Vec<_> = entries
            .iter()
            .map(|e| match e.option {
                None => Ok(0.0),
                Some((o, Style::European)) => implied_vol::european(&market, &o, e.price),
                Some((o, Style::American)) => implied_vol::american(&market, &o, e.price),
            })
            .collect();
        let nearest = |o: &Vanilla| {
            let distance = |other: &Vanilla| {
                (other.strike / o.strike).ln().abs() + (other.expiry - o.expiry).abs()
            };
            let known = entries.iter().zip(&vols).filter_map(|(e, vol)| {
                let (other, _) = e.option?;
                Some((distance(&other), *vol.as_ref().ok()?))
            });
            known.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, vol)| vol)
        };

        let mut borrowed = Vec::new();
        let mut positions = Vec::new();
        for (i, (e, vol)) in entries.iter().zip(&vols).enumerate() {
            let holding = match e.option {
                None => Holding::Share,
                Some((contract, style)) => {
                    let vol = match vol {
                        Ok(vol) => *vol,
                        Err(problem) => {
                            borrowed.push(i);
                            nearest(&contract).ok_or_else(|| problem.clone())?
                        }
                    };
                    Holding::Option {
                        contract,
                        style,
                        vol,
                    }
                }
            };
            positions.push(Position {
                quantity: e.quantity,
                holding,
            });
        }
        Ok((Book { market, positions }, borrowed))
    }

    /// Value at each of several spots, with nothing else changed.
    pub fn values_at(&self, spots: &[f64]) -> Result<Vec<f64>> {
        self.market.validate()?;
        let mut totals = vec![0.0; spots.len()];
        for p in &self.positions {
            let values = p.holding.values_at(&self.market, spots)?;
            for (total, value) in totals.iter_mut().zip(values) {
                *total += p.quantity * value;
            }
        }
        Ok(totals)
    }

    pub fn value(&self) -> Result<f64> {
        Ok(self.values_at(&[self.market.spot])?[0])
    }

    pub fn greeks(&self) -> Result<Greeks> {
        self.positions
            .iter()
            .try_fold(Greeks::default(), |total, p| {
                Ok(total.plus(1.0, p.greeks(&self.market)?))
            })
    }

    /// The same book after a change in the market. An option that expires on the
    /// way is worth its payoff at the new spot.
    pub fn after(&self, change: &Change) -> Book {
        let market = Market {
            spot: self.market.spot * change.spot,
            rate: self.market.rate + change.rate,
            ..self.market
        };
        let later = |p: &Position| {
            let mut p = *p;
            if let Holding::Option { contract, vol, .. } = &mut p.holding {
                *vol *= change.vol;
                contract.expiry -= change.years;
                // Less than a second left is only a rounding error.
                if contract.expiry < 1e-8 {
                    contract.expiry = 0.0;
                }
            }
            p
        };
        Book {
            market,
            positions: self.positions.iter().map(later).collect(),
        }
    }

    /// Average volatility of the options, weighted by the size of their vega.
    /// `None` if nothing depends on volatility.
    pub fn average_vol(&self) -> Result<Option<f64>> {
        let (mut total, mut weights) = (0.0, 0.0);
        for p in &self.positions {
            if let Holding::Option { vol, .. } = p.holding {
                let weight = p.greeks(&self.market)?.vega.abs();
                total += weight * vol;
                weights += weight;
            }
        }
        Ok((weights > 0.0).then_some(total / weights))
    }

    /// The loss over some time that only the worst cases exceed, where `chance`
    /// says how many those are: 0.01 for the worst one in a hundred.
    ///
    /// The spot moves at random as in the Black-Scholes model, with volatility
    /// `vol`, and the volatility of each option stays the same. The options are
    /// priced in full for every move. Real markets have more large moves than
    /// this, and volatility tends to rise when they fall.
    pub fn tail_risk(&self, vol: f64, years: f64, chance: f64) -> Result<TailRisk> {
        positive("vol", vol)?;
        positive("years", years)?;
        if !(chance > 0.0 && chance < 1.0) {
            return Err(invalid("chance", chance, "between 0 and 1"));
        }
        let sd = vol * years.sqrt();
        let drift = (self.market.rate - self.market.dividend) * years - 0.5 * sd * sd;
        // Moves up to 8 standard deviations each way, weighted by probability.
        let moves: Vec<f64> = (-400..=400).map(|i| i as f64 / 50.0).collect();
        let spots: Vec<f64> = moves
            .iter()
            .map(|z| self.market.spot * (drift + sd * z).exp())
            .collect();
        let now = self.value()?;
        let later = self.after(&Change {
            years,
            ..Change::default()
        });
        let mut losses: Vec<(f64, f64)> = later
            .values_at(&spots)?
            .iter()
            .zip(&moves)
            .map(|(value, &z)| (now - value, norm_pdf(z) / 50.0))
            .collect();
        losses.sort_by(|a, b| b.0.total_cmp(&a.0));

        // The chance of losing more than each amount counts half of its own
        // weight. Interpolate between the two amounts on either side.
        let mut value_at_risk = losses[0].0;
        let (mut before, mut worse) = ((losses[0].0, 0.0), 0.0);
        for &(loss, weight) in &losses {
            let middle = worse + 0.5 * weight;
            if middle >= chance {
                let share = (chance - before.1) / (middle - before.1);
                value_at_risk = before.0 + share * (loss - before.0);
                break;
            }
            before = (loss, middle);
            worse += weight;
        }
        let beyond: f64 = losses
            .iter()
            .map(|(loss, weight)| weight * (loss - value_at_risk).max(0.0))
            .sum();
        Ok(TailRisk {
            value_at_risk,
            expected_shortfall: value_at_risk + beyond / chance,
        })
    }

    /// Splits the change in value between two moments by cause, using the Greeks
    /// at the first. Both books must hold the same positions.
    pub fn explain(&self, later: &Book) -> Result<Explained> {
        let (count, others) = (self.positions.len(), later.positions.len());
        if count != others {
            let others = others as f64;
            return Err(invalid("later number of positions", others, "the same"));
        }
        let spot = later.market.spot - self.market.spot;
        let rate = later.market.rate - self.market.rate;
        let mut parts = Greeks::default();
        for (i, (a, b)) in self.positions.iter().zip(&later.positions).enumerate() {
            let (vol, years) = match (a.holding, b.holding) {
                _ if a.quantity != b.quantity => return Err(different(i)),
                (Holding::Share, Holding::Share) => (0.0, 0.0),
                (
                    Holding::Option {
                        contract,
                        style,
                        vol,
                    },
                    Holding::Option {
                        contract: c,
                        style: s,
                        vol: v,
                    },
                ) if (c.kind, c.strike, s) == (contract.kind, contract.strike, style) => {
                    (v - vol, contract.expiry - c.expiry)
                }
                _ => return Err(different(i)),
            };
            let g = a.greeks(&self.market)?;
            parts = parts.plus(
                1.0,
                Greeks {
                    delta: g.delta * spot,
                    gamma: 0.5 * g.gamma * spot * spot,
                    vega: g.vega * vol,
                    theta: g.theta * years,
                    rho: g.rho * rate,
                    vanna: g.vanna * spot * vol,
                    volga: 0.5 * g.volga * vol * vol,
                    charm: g.charm * spot * years,
                },
            );
        }
        Ok(Explained {
            change: later.value()? - self.value()?,
            parts,
        })
    }
}

fn different(position: usize) -> crate::PricingError {
    let position = (position + 1) as f64;
    invalid("position", position, "the same holding in both books")
}

/// A line of a positions file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entry {
    pub quantity: f64,
    /// `None` for shares.
    pub option: Option<(Vanilla, Style)>,
    /// Market price of one option. Not used for shares, which cost the spot.
    pub price: f64,
}

/// Reads a file with the columns `type,style,strike,expiry,quantity,price`, in
/// any order. Tabs or semicolons can stand in place of the commas.
///
/// The type is `call`, `put` or `share`, and a line for shares leaves
/// everything but the quantity empty. The style is `american` or `european`.
/// The expiry is in years, or in days when written like `90d`. Blank lines and
/// lines starting with `#` are skipped.
pub fn parse_csv(text: &str) -> std::result::Result<Vec<Entry>, ParseError> {
    let columns = ["type", "style", "strike", "expiry", "quantity", "price"];
    let (sheet, [kind, style, strike, expiry, quantity, price]) = Sheet::exact(text, columns)?;
    sheet
        .rows
        .iter()
        .map(|row| {
            let quantity = row.number(quantity)?;
            if row.text(kind).eq_ignore_ascii_case("share") {
                return Ok(Entry {
                    quantity,
                    option: None,
                    price: 0.0,
                });
            }
            let style = match row.text(style).to_ascii_lowercase().as_str() {
                "american" => Style::American,
                "european" => Style::European,
                other => return row.fail(format!("`{other}` is not american or european")),
            };
            let contract = Vanilla {
                kind: row.kind(kind)?,
                strike: row.positive(strike)?,
                expiry: row.expiry(expiry)?,
            };
            Ok(Entry {
                quantity,
                option: Some((contract, style)),
                price: row.positive(price)?,
            })
        })
        .collect()
}
