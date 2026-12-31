//! The `--name value` pairs behind a command.

use crate::CliResult;
use options_pricer::finite_difference::CashDividend;
use options_pricer::{HestonParams, Jumps, Market, McConfig, OptionKind, Style, Vanilla};
use std::collections::BTreeMap;

/// The `--name value` pairs, ticked off as commands read them so that a
/// misspelt option is reported instead of ignored.
pub struct Args {
    values: BTreeMap<String, String>,
}

impl Args {
    pub fn parse(raw: &[String]) -> CliResult<Self> {
        let mut values = BTreeMap::new();
        let mut raw = raw.iter();
        while let Some(token) = raw.next() {
            let name = token
                .strip_prefix("--")
                .ok_or_else(|| format!("expected an option such as --spot, found `{token}`"))?;
            let (name, value) = match name.split_once('=') {
                Some((name, value)) => (name, value.to_string()),
                None => {
                    let value = raw
                        .next()
                        .ok_or_else(|| format!("--{name} needs a value"))?;
                    (name, value.clone())
                }
            };
            if values.insert(name.to_string(), value).is_some() {
                return Err(format!("--{name} was given twice"));
            }
        }
        Ok(Args { values })
    }

    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    pub fn text(&mut self, name: &str) -> Option<String> {
        self.values.remove(name)
    }

    pub fn required(&mut self, name: &str) -> CliResult<String> {
        self.text(name)
            .ok_or_else(|| format!("--{name} is required"))
    }

    pub fn number(&mut self, name: &str) -> CliResult<f64> {
        let text = self.required(name)?;
        parse_number(&text).ok_or_else(|| format!("--{name}: `{text}` is not a number"))
    }

    pub fn number_if_given(&mut self, name: &str) -> CliResult<Option<f64>> {
        self.has(name).then(|| self.number(name)).transpose()
    }

    pub fn number_or(&mut self, name: &str, default: f64) -> CliResult<f64> {
        Ok(self.number_if_given(name)?.unwrap_or(default))
    }

    /// Numbers with commas between them.
    pub fn numbers(&mut self, name: &str) -> CliResult<Vec<f64>> {
        self.required(name)?
            .split(',')
            .map(|s| parse_number(s).ok_or_else(|| format!("--{name}: `{s}` is not a number")))
            .collect()
    }

    pub fn count_or(&mut self, name: &str, default: usize) -> CliResult<usize> {
        match self.text(name) {
            None => Ok(default),
            Some(text) => text
                .replace('_', "")
                .parse()
                .map_err(|_| format!("--{name}: `{text}` is not a whole number")),
        }
    }

    pub fn expiry(&mut self) -> CliResult<f64> {
        parse_time("expiry", &self.required("expiry")?)
    }

    /// Market without a volatility, for commands that do not take one.
    pub fn market(&mut self) -> CliResult<Market> {
        Ok(Market::new(
            self.number("spot")?,
            self.number_or("rate", 0.0)?,
            self.number_or("dividend", 0.0)?,
            0.0,
        ))
    }

    pub fn market_with_vol(&mut self) -> CliResult<Market> {
        let market = self.market()?;
        Ok(market.with_vol(self.number("vol")?))
    }

    pub fn option(&mut self) -> CliResult<Vanilla> {
        let kind = match self.text("type").as_deref() {
            None | Some("call") => OptionKind::Call,
            Some("put") => OptionKind::Put,
            Some(other) => return Err(format!("--type: `{other}` is not call or put")),
        };
        Ok(Vanilla {
            kind,
            strike: self.number("strike")?,
            expiry: self.expiry()?,
        })
    }

    /// Sudden moves of the price.
    pub fn jumps(&mut self) -> CliResult<Jumps> {
        Ok(Jumps {
            per_year: self.number("jumps")?,
            mean: self.number("jump-mean")?,
            spread: self.number_or("jump-spread", 0.0)?,
        })
    }

    pub fn jumps_if_given(&mut self) -> CliResult<Jumps> {
        let given = ["jumps", "jump-mean", "jump-spread"].map(|name| self.has(name));
        match given.contains(&true) {
            true => self.jumps(),
            false => Ok(Jumps::NONE),
        }
    }

    pub fn heston(&mut self) -> CliResult<HestonParams> {
        Ok(HestonParams {
            v0: self.number("v0")?,
            kappa: self.number("kappa")?,
            theta: self.number("theta")?,
            xi: self.number("xi")?,
            rho: self.number("rho")?,
        })
    }

    /// Dated dividends written as `years:amount,years:amount`.
    pub fn cash_dividends(&mut self) -> CliResult<Vec<CashDividend>> {
        let Some(text) = self.text("cash-dividends") else {
            return Ok(Vec::new());
        };
        text.split(',')
            .map(|item| {
                let (time, amount) = item.split_once(':')?;
                Some(CashDividend {
                    time: parse_number(time)?,
                    amount: parse_number(amount)?,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(|| format!("--cash-dividends: `{text}` is not like 0.25:1.50,0.75:1.50"))
    }

    pub fn style(&mut self) -> CliResult<Style> {
        match self.text("style").as_deref() {
            None | Some("european") => Ok(Style::European),
            Some("american") => Ok(Style::American),
            Some(other) => Err(format!("--style: `{other}` is not european or american")),
        }
    }

    pub fn simulation(&mut self) -> CliResult<McConfig> {
        let default = McConfig::default();
        Ok(McConfig {
            paths: self.count_or("paths", default.paths)?,
            steps: self.count_or("steps", default.steps)?,
            seed: self.count_or("seed", default.seed as usize)? as u64,
            threads: 0,
        })
    }

    pub fn finish(self) -> CliResult<()> {
        match self.values.keys().next() {
            None => Ok(()),
            Some(name) => Err(format!("--{name} is not an option of this command")),
        }
    }
}

fn parse_number(text: &str) -> Option<f64> {
    let (digits, scale) = match text.strip_suffix('%') {
        Some(digits) => (digits, 0.01),
        None => (text, 1.0),
    };
    let value = digits.trim().parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}

/// The time that `option` gives, in years. It can be in days, such as `90d`.
pub fn parse_time(option: &str, text: &str) -> CliResult<f64> {
    let years = match text.strip_suffix('d') {
        Some(days) => parse_number(days).map(|d| d / 365.0),
        None => parse_number(text),
    };
    match years {
        Some(years) if years > 100.0 => Err(format!(
            "--{option}: `{text}` means over 100 years. Write the time left in years or days (90d)"
        )),
        Some(years) => Ok(years),
        None => Err(format!(
            "--{option}: `{text}` is not a number of years or days (90d)"
        )),
    }
}
