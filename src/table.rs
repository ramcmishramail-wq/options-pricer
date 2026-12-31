//! Reading option prices from text: a list with one option per line, or the
//! table that an exchange shows, with calls and puts on either side of the strike.

use crate::chain::Quote;
use crate::csv::{rows, Column, Result, Row, Sheet};
use crate::types::OptionKind::{Call, Put};
use crate::types::{OptionKind, Vanilla};

pub use crate::csv::ParseError;

/// Where the prices of a [`Table`] come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// One price for each option.
    Price,
    /// Halfway between the best buying and the best selling price. Half the gap
    /// between the two is the [`Quote::error`].
    BidAsk,
    /// The last trade, which may be hours old.
    LastTrade,
}

/// Option prices read by [`read`].
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub quotes: Vec<Quote>,
    pub source: Source,
    /// How many other options are listed without such a price.
    pub unpriced: usize,
}

/// Reads option prices from a CSV file, or from a table copied out of a web page
/// or a spreadsheet. There are two layouts:
///
/// - **One option per line**, with the columns `type`, `strike`, `expiry` and
///   `price`. The type is `call` or `put`. The expiry is in years, or in days when
///   written like `90d`.
/// - **One strike per line**, with the calls left of the strike and the puts right
///   of it, as the National Stock Exchange of India and many others show them.
///
/// Either can have the columns `bid` and `ask`, and then the price is halfway
/// between the two. If more than twice as many options have a last traded price
/// (`last` or `LTP`) as have both a buyer and a seller, which happens after trading
/// hours, the last trades count instead. A zero means that there is no price, and
/// so does a cell without a number, such as a dash.
///
/// Columns can be in any order and have names like `Bid Price` or `bid_price`.
/// Other columns are ignored, and so are lines above the header, lines starting
/// with `#`, and lines without a strike in an exchange's table, such as a total.
///
/// Exchanges show one expiry at a time and do not repeat it in the table. Then
/// `expiry`, in years, has to say it; see [`has_expiries`]. Or a line such as
/// `Expiry 30d` above the table does. That way a text can hold several tables, one
/// for each expiry. A list with a column for the expiry needs no such line.
///
/// ```
/// use options_pricer::table::{self, Source};
///
/// let text = "\
/// CALLS,,,,PUTS,,
/// LTP,BID,ASK,STRIKE,BID,ASK,LTP
/// 612.00,608.50,613.50,\"24,000.00\",431.20,434.80,433.00
/// 551.10,549.00,553.00,\"24,100.00\",-,472.10,468.35
/// ";
/// let table = table::read(text, Some(30.0 / 365.0))?;
/// assert_eq!(table.source, Source::BidAsk);
/// // The first call is worth 611, give or take 2.50.
/// assert_eq!((table.quotes[0].price, table.quotes[0].error), (611.0, 2.5));
/// // Nobody bids for the last put.
/// assert_eq!((table.quotes.len(), table.unpriced), (3, 1));
/// # Ok::<(), table::ParseError>(())
/// ```
pub fn read(text: &str, expiry: Option<f64>) -> Result<Table> {
    read_all(&[(text, expiry)]).map_err(|(_, error)| error)
}

/// Reads several texts as one, such as the tables of an exchange for several
/// expiries. Each comes with its `expiry`, as in [`read`]. An error names the text
/// by its place in the list.
///
/// ```
/// use options_pricer::{parity, table};
///
/// let near = "\
/// CALLS,STRIKE,PUTS
/// 20.58,80,0.03
/// 4.35,100,3.60
/// 0.18,120,19.23
/// ";
/// let far = "\
/// CALLS,STRIKE,PUTS
/// 21.32,80,0.24
/// 6.34,100,4.86
/// 0.89,120,19.01
/// ";
/// // One expiry cannot tell dividends from a lower share price. Two can. It is 100.
/// let one = table::read(near, Some(0.25)).unwrap();
/// let both = table::read_all(&[(near, Some(0.25)), (far, Some(0.5))]).unwrap();
/// let [one, both] = [one, both].map(|table| parity::spot(&table.quotes, None, None).unwrap());
/// assert!((one - 99.75).abs() < 0.02);
/// assert!((both - 100.0).abs() < 0.02);
/// ```
pub fn read_all(texts: &[(&str, Option<f64>)]) -> std::result::Result<Table, (usize, ParseError)> {
    let mut found: Vec<Found> = Vec::new();
    for (place, &(text, expiry)) in texts.iter().enumerate() {
        for (i, part) in parts(text).iter().enumerate() {
            // Only the table on top can lack a line that says its expiry.
            let table = part.read(expiry.filter(|_| i == 0));
            let table = table.map_err(|error| (place, error))?;
            if table.expiry.is_some() && found.iter().any(|other| other.expiry == table.expiry) {
                let message = "another table has the options for this expiry already".into();
                let line = part.line;
                return Err((place, ParseError { line, message }));
            }
            found.push(table);
        }
    }

    let trades = found.iter().any(|table| table.single == Source::LastTrade);
    let offers: Vec<Offer> = found.into_iter().flat_map(|table| table.offers).collect();
    let count = |has: fn(&Offer) -> bool| offers.iter().filter(|offer| has(offer)).count();
    let halfway = count(|offer| offer.halfway.is_some());
    let source = if halfway > 0 && 2 * halfway >= count(|offer| offer.single.is_some()) {
        Source::BidAsk
    } else if trades {
        Source::LastTrade
    } else {
        Source::Price
    };
    let quotes: Vec<Quote> = offers
        .iter()
        .filter_map(|offer| match source {
            Source::BidAsk => offer.halfway,
            _ => offer.single,
        })
        .collect();
    Ok(Table {
        source,
        unpriced: offers.len() - quotes.len(),
        quotes,
    })
}

/// Whether the text says when each option expires. If not, [`read`] has to be told.
pub fn has_expiries(text: &str) -> Result<bool> {
    let mut all = true;
    for part in parts(text) {
        let (_, layout) = part.open()?;
        all &= part.expiry.is_some() || layout.expiry.is_some();
    }
    Ok(all)
}

/// A table within a text.
struct Part<'a> {
    line: usize,
    /// The time in the line above the table, if there is one.
    expiry: Option<f64>,
    rows: Vec<Row<'a>>,
}

/// Cuts a text at lines such as `Expiry 30d`, and where a list with a column for
/// the expiry follows something else.
fn parts(text: &str) -> Vec<Part<'_>> {
    let part = |line, expiry| Part {
        line,
        expiry,
        rows: Vec::new(),
    };
    let (mut parts, mut last) = (Vec::new(), part(1, None));
    for row in rows(text) {
        let heading = row.heading();
        let list = is_header(&row) && has_role(&row, Role::Expiry);
        if heading.is_some() || (list && last.rows.iter().any(is_header)) {
            let above = std::mem::replace(&mut last, part(row.line, heading));
            if above.expiry.is_some() || !above.rows.is_empty() {
                parts.push(above);
            }
        }
        if heading.is_none() {
            last.rows.push(row);
        }
    }
    parts.push(last);
    parts
}

/// The options of one table.
struct Found {
    /// If the table does not say it for each option.
    expiry: Option<f64>,
    offers: Vec<Offer>,
    /// What the single prices are.
    single: Source,
}

impl<'a> Part<'a> {
    /// Finds the header and what its columns mean.
    fn open(&self) -> Result<(Sheet<'a>, Layout<'a>)> {
        let copied = || Sheet::below_names(&self.rows).filter(in_step);
        let Some(sheet) = Sheet::read(&self.rows, is_header).or_else(copied) else {
            let message = match (self.rows.is_empty(), self.expiry) {
                (true, None) => "the file is empty",
                (true, Some(_)) => "there is no table below this line",
                _ => {
                    "there is no header with type, strike, expiry and price, or with the prices \
                     of calls and puts on either side of the strike"
                }
            };
            return Err(ParseError {
                line: self.line,
                message: message.into(),
            });
        };
        let layout = Layout::of(&sheet.header)?;
        Ok((sheet, layout))
    }

    fn read(&self, given: Option<f64>) -> Result<Found> {
        let (sheet, layout) = self.open()?;
        let refuse = |message: String| sheet.header.fail(message);
        let expiry = self.expiry.or(given);
        match (layout.expiry, expiry) {
            (None, None) => return refuse("the table does not say when its options expire".into()),
            (Some(Column { name, .. }), Some(_)) => {
                return refuse(format!("`{name}` already says when each option expires"));
            }
            (None, Some(_)) if self.expiry.is_some() && given.is_some() => {
                return refuse("the line above already says when these options expire".into());
            }
            (None, Some(years)) if !(years > 0.0 && years.is_finite()) => {
                return refuse(format!("an expiry in {years} years is not in the future"));
            }
            _ => {}
        }

        let mut offers: Vec<Offer> = Vec::new();
        for row in &sheet.rows {
            if layout.kind.is_none() && !has_digit(row.text(layout.strike)) {
                continue;
            }
            row.fits(&sheet.header)?;
            let kinds = match layout.kind {
                Some(column) => vec![row.kind(column)?],
                None => vec![Call, Put],
            };
            let strike = row.positive(layout.strike)?;
            let expiry = match layout.expiry {
                Some(column) => row.expiry(column)?,
                None => expiry.expect("checked above"),
            };
            for kind in kinds {
                let option = Vanilla {
                    kind,
                    strike,
                    expiry,
                };
                if layout.expiry.is_none() && offers.iter().any(|offer| offer.option == option) {
                    return row.fail(format!(
                        "the strike {strike} comes up again, so there seem to be several \
                         expiries. Put a line such as `Expiry 30d` above the table of each"
                    ));
                }
                offers.push(layout.offer(row, option)?);
            }
        }
        Ok(Found {
            expiry,
            offers,
            single: layout.single,
        })
    }
}

/// Whether a column of this row, taken as the header, has this meaning.
fn has_role(row: &Row, wanted: Role) -> bool {
    row.columns()
        .filter_map(|column| meaning(column.name))
        .any(|(role, _)| role == wanted)
}

fn is_header(row: &Row) -> bool {
    let prices = [Role::Bid, Role::Ask, Role::Last, Role::Price];
    has_role(row, Role::Strike) && prices.iter().any(|&role| has_role(row, role))
}

/// Whether names that stood on separate lines belong to the columns below them.
/// If they are out of step, the numbers under `strike` are not in order.
fn in_step(sheet: &Sheet) -> bool {
    let is_strike = |c: &Column| meaning(c.name).is_some_and(|(role, _)| role == Role::Strike);
    let Some(strike) = sheet.header.columns().find(is_strike) else {
        return false;
    };
    let strikes = sheet.rows.iter().filter_map(|row| row.number(strike).ok());
    let strikes: Vec<f64> = strikes.collect();
    is_header(&sheet.header) && strikes.windows(2).all(|pair| pair[0] < pair[1])
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Strike,
    Expiry,
    Kind,
    Bid,
    Ask,
    Last,
    Price,
}

/// What a column holds, going by its name, and whether the name speaks of calls
/// or of puts.
fn meaning(name: &str) -> Option<(Role, Option<OptionKind>)> {
    let (mut calls, mut puts, mut price) = (false, false, false);
    let mut rest = Vec::new();
    for word in words(name) {
        match word.as_str() {
            "call" | "calls" | "ce" => calls = true,
            "put" | "puts" | "pe" => puts = true,
            "price" => price = true,
            "option" => {}
            _ => rest.push(word),
        }
    }
    let role = match rest.join(" ").as_str() {
        "strike" => Role::Strike,
        "expiry" | "expiration" | "expiry date" | "expiration date" => Role::Expiry,
        "type" => Role::Kind,
        "bid" | "buy" => Role::Bid,
        "ask" | "offer" | "sell" => Role::Ask,
        "last" | "ltp" | "last traded" | "last sale" => Role::Last,
        "" if calls && puts => Role::Kind,
        "" if calls || puts || price => Role::Price,
        _ => return None,
    };
    let side = match (calls, puts) {
        (true, false) => Some(Call),
        (false, true) => Some(Put),
        _ => None,
    };
    Some((role, side))
}

/// `Bid Price`, `BID_PRICE` and `bidPrice` are the same words.
fn words(name: &str) -> Vec<String> {
    let mut spaced = String::new();
    let mut before = ' ';
    for c in name.chars() {
        if before.is_lowercase() && c.is_uppercase() {
            spaced.push(' ');
        }
        spaced.push(if c.is_alphanumeric() { c } else { ' ' });
        before = c;
    }
    let words = spaced.split_whitespace();
    words.map(str::to_lowercase).collect()
}

/// Where the prices of the calls or of the puts are.
#[derive(Clone, Copy)]
struct Prices<'a> {
    bid_ask: Option<(Column<'a>, Column<'a>)>,
    single: Option<Column<'a>>,
}

/// Which column holds what.
struct Layout<'a> {
    strike: Column<'a>,
    expiry: Option<Column<'a>>,
    /// Says for each line whether it is a call or a put. Without this column,
    /// every line has one of each.
    kind: Option<Column<'a>>,
    calls: Prices<'a>,
    puts: Prices<'a>,
    /// What the single prices are.
    single: Source,
}

/// An option with the prices that the table has for it.
struct Offer {
    option: Vanilla,
    halfway: Option<Quote>,
    single: Option<Quote>,
}

impl<'a> Layout<'a> {
    fn of(header: &Row<'a>) -> Result<Self> {
        let known: Vec<_> = header
            .columns()
            .filter_map(|column| Some((column, meaning(column.name)?)))
            .collect();
        // The column with this role, on one side of the strike if that matters.
        let find = |wanted: Role, side: Option<(OptionKind, Column)>| {
            let mut found = known.iter().filter(|(column, (role, said))| {
                *role == wanted
                    && side.map_or(true, |(kind, strike)| {
                        let left = column.place < strike.place;
                        said.unwrap_or(if left { Call } else { Put }) == kind
                    })
            });
            let first = found.next().map(|(column, _)| *column);
            if let (Some(one), Some((two, _))) = (first, found.next()) {
                let (one, two) = (one.name, two.name);
                return header.fail(format!(
                    "`{one}` and `{two}` mean the same. Calls belong left of the strike and puts \
                     right of it"
                ));
            }
            Ok(first)
        };

        let strike = find(Role::Strike, None)?.expect("every header has a strike");
        let kind = find(Role::Kind, None)?;
        let mut single = Source::Price;
        let mut prices = |option: OptionKind| {
            let side = kind.is_none().then_some((option, strike));
            let last = find(Role::Last, side)?;
            if last.is_some() {
                single = Source::LastTrade;
            }
            let found = Prices {
                bid_ask: find(Role::Bid, side)?.zip(find(Role::Ask, side)?),
                single: last.or(find(Role::Price, side)?),
            };
            if found.bid_ask.is_none() && found.single.is_none() {
                let (name, place) = match option {
                    Call => ("calls", "left"),
                    Put => ("puts", "right"),
                };
                return header.fail(format!(
                    "there is no price for {name}. It belongs {place} of the strike, unless a \
                     column `type` says what each line is"
                ));
            }
            Ok(found)
        };
        let (calls, puts) = (prices(Call)?, prices(Put)?);
        Ok(Layout {
            strike,
            expiry: find(Role::Expiry, None)?,
            kind,
            calls,
            puts,
            single,
        })
    }

    fn offer(&self, row: &Row, option: Vanilla) -> Result<Offer> {
        let prices = match option.kind {
            Call => self.calls,
            Put => self.puts,
        };
        let quote = |price, error| Quote {
            option,
            price,
            error,
        };
        let halfway = match prices.bid_ask {
            None => None,
            Some((bid, ask)) => match (price(row, bid)?, price(row, ask)?) {
                (Some(bid), Some(ask)) if bid <= ask => {
                    Some(quote(0.5 * (bid + ask), 0.5 * (ask - bid)))
                }
                _ => None,
            },
        };
        // In a list of single prices, a line without one is a mistake.
        let listed = self.kind.is_some() && prices.bid_ask.is_none();
        let single = match prices.single {
            None => None,
            Some(column) if listed && self.single == Source::Price => Some(row.positive(column)?),
            Some(column) => price(row, column)?,
        };
        Ok(Offer {
            option,
            halfway,
            single: single.map(|price| quote(price, 0.0)),
        })
    }
}

/// The price in this column, or `None` if nobody offered or traded.
fn price(row: &Row, column: Column) -> Result<Option<f64>> {
    if !has_digit(row.text(column)) {
        return Ok(None);
    }
    let price = row.number(column)?;
    if price < 0.0 {
        let (name, text) = (column.name, row.text(column));
        return row.fail(format!("{name} `{text}` is below zero"));
    }
    Ok((price > 0.0).then_some(price))
}

fn has_digit(text: &str) -> bool {
    text.contains(|c: char| c.is_ascii_digit())
}
