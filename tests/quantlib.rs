//! Compares the library with QuantLib on random contracts. The cases come from
//! `tests/quantlib/generate.py`, which also explains how to try more of them.

use options_pricer::american::American;
use options_pricer::asian::{self, Asian, Averaging};
use options_pricer::barrier::{self, Barrier, BarrierType};
use options_pricer::black_scholes::{self, DigitalPayout};
use options_pricer::finite_difference::{self, solve_with_dividends, CashDividend, Grid};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    bates, heston, monte_carlo, BatesParams, HestonParams, Jumps, Market, McConfig, OptionKind,
    Style, Vanilla,
};
use std::collections::HashMap;

struct Case(HashMap<String, String>);

impl Case {
    fn text(&self, name: &str) -> &str {
        &self.0[name]
    }

    fn number(&self, name: &str) -> f64 {
        self.text(name).parse().unwrap()
    }

    fn market(&self) -> Market {
        let vol = if self.0.contains_key("vol") {
            self.number("vol")
        } else {
            0.0
        };
        Market::new(
            self.number("spot"),
            self.number("rate"),
            self.number("dividend"),
            vol,
        )
    }

    fn option(&self) -> Vanilla {
        Vanilla {
            kind: match self.text("kind") {
                "call" => OptionKind::Call,
                _ => OptionKind::Put,
            },
            strike: self.number("strike"),
            expiry: self.number("days") / 365.0,
        }
    }

    fn heston(&self) -> HestonParams {
        HestonParams {
            v0: self.number("v0"),
            kappa: self.number("kappa"),
            theta: self.number("theta"),
            xi: self.number("xi"),
            rho: self.number("rho"),
        }
    }

    /// Differences are measured against the larger of spot and strike.
    fn scale(&self) -> f64 {
        self.number("spot").max(self.number("strike"))
    }
}

fn cases(product: &str) -> Vec<Case> {
    let folder = std::env::var("QUANTLIB_CASES")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/quantlib").into());
    let text = std::fs::read_to_string(format!("{folder}/{product}.csv")).unwrap();
    let mut lines = text.lines();
    let names: Vec<&str> = lines.next().unwrap().split(',').collect();
    let cases: Vec<Case> = lines
        .map(|line| {
            let fields = line.split(',').map(String::from);
            Case(names.iter().map(|n| n.to_string()).zip(fields).collect())
        })
        .collect();
    assert!(cases.len() >= 100, "{product}: {} cases", cases.len());
    cases
}

/// The differences found for one quantity, and the case with the worst of them.
#[derive(Default)]
struct Gaps(Vec<(f64, String)>);

impl Gaps {
    fn add(&mut self, gap: f64, case: &Case) {
        let mut inputs: Vec<_> = case.0.iter().map(|(k, v)| format!("{k}={v}")).collect();
        inputs.sort();
        self.0.push((gap.abs(), inputs.join(" ")));
    }

    fn check(mut self, what: &str, limit: f64) {
        self.0.sort_by(|a, b| a.0.total_cmp(&b.0));
        let at = |p: f64| self.0[(p * (self.0.len() - 1) as f64) as usize].0;
        let (worst, inputs) = self.0.last().unwrap();
        println!(
            "{what:<34} median {:>8.1e}  99% {:>8.1e}  worst {worst:>8.1e}  ({} cases)",
            at(0.5),
            at(0.99),
            self.0.len()
        );
        assert!(
            *worst <= limit,
            "{what}: {worst:e} is above {limit:e} for {inputs}"
        );
    }
}

#[test]
fn european() {
    let mut gaps: [Gaps; 6] = Default::default();
    for c in cases("european") {
        let (m, o) = (c.market(), c.option());
        let g = black_scholes::greeks(&m, &o).unwrap();
        let price = black_scholes::price(&m, &o).unwrap();
        let scale = c.scale();
        let pairs = [
            ("price", price, scale),
            ("delta", g.delta, 1.0),
            ("gamma", g.gamma, 1.0 / m.spot),
            ("vega", g.vega, scale),
            ("theta", g.theta, scale),
            ("rho", g.rho, scale),
        ];
        for (gaps, (name, ours, unit)) in gaps.iter_mut().zip(pairs) {
            gaps.add((ours - c.number(name)) / unit, &c);
        }
    }
    for (gaps, name) in gaps
        .into_iter()
        .zip(["price", "delta", "gamma", "vega", "theta", "rho"])
    {
        gaps.check(&format!("European {name}"), 1e-10);
    }
}

#[test]
fn american() {
    let mut gaps: [Gaps; 8] = Default::default();
    for c in cases("american") {
        let (m, o) = (c.market(), c.option());
        let results = [
            American::new(&m, &o).unwrap().at(m.spot).unwrap(),
            tree::price(&m, &o, Style::American, TreeKind::LeisenReimer, 1001).unwrap(),
            tree::price(&m, &o, Style::American, TreeKind::CoxRossRubinstein, 1000).unwrap(),
            finite_difference::price(&m, &o, Style::American, Grid::default()).unwrap(),
        ];
        for (i, r) in results.iter().enumerate() {
            gaps[2 * i].add((r.price - c.number("price")) / c.scale(), &c);
            gaps[2 * i + 1].add(r.delta - c.number("delta"), &c);
        }
    }
    // Delta has a kink where exercise begins, and errors are largest there.
    let methods = [
        ("boundary", [1e-7, 1e-5]),
        ("Leisen-Reimer", [2e-4, 1e-2]),
        ("Cox-Ross-Rubinstein", [2e-4, 1e-2]),
        ("grid", [2e-4, 1e-2]),
    ];
    for (i, gaps) in gaps.into_iter().enumerate() {
        let (name, limits) = methods[i / 2];
        let what = ["price", "delta"][i % 2];
        gaps.check(&format!("American {what}, {name}"), limits[i % 2]);
    }
}

#[test]
fn barriers() {
    let mut gaps = Gaps::default();
    for c in cases("barrier") {
        let b = Barrier {
            option: c.option(),
            barrier: match c.text("barrier") {
                "down-in" => BarrierType::DownIn,
                "down-out" => BarrierType::DownOut,
                "up-in" => BarrierType::UpIn,
                _ => BarrierType::UpOut,
            },
            level: c.number("level"),
            rebate: c.number("rebate"),
        };
        let price = barrier::price(&c.market(), &b).unwrap();
        gaps.add((price - c.number("price")) / c.scale(), &c);
    }
    gaps.check("Barrier", 1e-8);
}

#[test]
fn digitals() {
    let (mut cash, mut asset) = (Gaps::default(), Gaps::default());
    for c in cases("digital") {
        let price = |payout| black_scholes::digital(&c.market(), &c.option(), payout).unwrap();
        cash.add(price(DigitalPayout::Cash(1.0)) - c.number("cash"), &c);
        let gap = price(DigitalPayout::Asset) - c.number("asset");
        asset.add(gap / c.scale(), &c);
    }
    cash.check("Digital, cash", 1e-10);
    asset.check("Digital, asset", 1e-10);
}

#[test]
fn asians() {
    let (mut geometric, mut arithmetic) = (Gaps::default(), Gaps::default());
    let config = McConfig {
        paths: 20_000,
        ..McConfig::default()
    };
    for c in cases("asian") {
        let mut a = Asian {
            option: c.option(),
            averaging: Averaging::Geometric,
            fixings: c.number("fixings") as usize,
        };
        let exact = asian::geometric_price(&c.market(), &a).unwrap();
        geometric.add((exact - c.number("geometric")) / c.scale(), &c);
        a.averaging = Averaging::Arithmetic;
        let r = monte_carlo::asian(&c.market(), &a, &config).unwrap();
        // QuantLib's own error is about 1e-5 of the price.
        let error = r.std_error + 1e-5 * c.scale();
        arithmetic.add((r.price - c.number("arithmetic")) / error, &c);
    }
    geometric.check("Asian, geometric", 1e-10);
    arithmetic.check("Asian, arithmetic, in std. errors", 5.0);
}

#[test]
fn heston() {
    let mut gaps = Gaps::default();
    for c in cases("heston") {
        let price = heston::price(&c.market(), &c.heston(), &c.option()).unwrap();
        gaps.add((price - c.number("price")) / c.scale(), &c);
    }
    gaps.check("Heston", 1e-9);
}

#[test]
fn bates() {
    let mut gaps = Gaps::default();
    for c in cases("bates") {
        let params = BatesParams {
            heston: c.heston(),
            jumps: Jumps {
                per_year: c.number("per_year"),
                mean: c.number("mean"),
                spread: c.number("spread"),
            },
        };
        let price = bates::price(&c.market(), &params, &c.option()).unwrap();
        gaps.add((price - c.number("price")) / c.scale(), &c);
    }
    gaps.check("Bates", 1e-9);
}

#[test]
fn cash_dividends() {
    let mut gaps = Gaps::default();
    for c in cases("dividends") {
        let dividends: Vec<CashDividend> = c
            .text("cash")
            .split(' ')
            .map(|pair| {
                let (day, amount) = pair.split_once(':').unwrap();
                CashDividend {
                    time: day.parse::<f64>().unwrap() / 365.0,
                    amount: amount.parse().unwrap(),
                }
            })
            .collect();
        let style = match c.text("style") {
            "american" => Style::American,
            _ => Style::European,
        };
        let grid = Grid::default();
        let r = solve_with_dividends(&c.market(), &c.option(), style, grid, &dividends).unwrap();
        gaps.add((r.result.price - c.number("price")) / c.scale(), &c);
    }
    gaps.check("Cash dividends", 1e-3);
}
