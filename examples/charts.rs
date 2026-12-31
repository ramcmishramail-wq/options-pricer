//! Draws the charts in the README as SVG files under `docs/`.
//!
//! ```text
//! cargo run --release --example charts
//! ```

use options_pricer::american::American;
use options_pricer::hedging::{self, HedgePlan};
use options_pricer::tree::{self, TreeKind};
use options_pricer::{
    black_scholes, chain, heston, table, Jumps, Market, McConfig, Style, Vanilla,
};
use std::error::Error;
use std::fmt::Write;
use std::fs;

const BLUE: &str = "#257de0";
const ORANGE: &str = "#f47230";
const AQUA: &str = "#00b894";
const INK: &str = "#191919";
const MUTED: &str = "#666666";
const GRID: &str = "#e6e6e6";

const WIDTH: f64 = 760.0;
const HEIGHT: f64 = 420.0;
const LEFT: f64 = 70.0;
const RIGHT: f64 = 130.0;
const TOP: f64 = 70.0;
const BOTTOM: f64 = 56.0;

/// One set of axes. Values on a log axis are passed in as base-10 logarithms.
struct Chart {
    x: (f64, f64),
    y: (f64, f64),
    body: String,
}

impl Chart {
    fn new(title: &str, subtitle: &str, x: (f64, f64), y: (f64, f64)) -> Self {
        let mut body = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDTH} {HEIGHT}\" role=\"img\" \
             aria-label=\"{title}\" font-family=\"system-ui, -apple-system, 'Segoe UI', sans-serif\" \
             font-size=\"13\">\n<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>\n"
        );
        let _ = writeln!(
            body,
            "<text x=\"20\" y=\"28\" font-size=\"17\" font-weight=\"600\" fill=\"{INK}\">{title}</text>\n\
             <text x=\"20\" y=\"48\" fill=\"{MUTED}\">{subtitle}</text>"
        );
        Chart { x, y, body }
    }

    fn px(&self, x: f64) -> f64 {
        LEFT + (x - self.x.0) / (self.x.1 - self.x.0) * (WIDTH - LEFT - RIGHT)
    }

    fn py(&self, y: f64) -> f64 {
        HEIGHT - BOTTOM - (y - self.y.0) / (self.y.1 - self.y.0) * (HEIGHT - TOP - BOTTOM)
    }

    fn text(&mut self, x: f64, y: f64, anchor: &str, color: &str, text: &str) {
        let _ = writeln!(
            self.body,
            "<text x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\" fill=\"{color}\">{text}</text>"
        );
    }

    fn axes(&mut self, xs: &[(f64, &str)], ys: &[(f64, &str)], x_title: &str) {
        for &(value, label) in ys {
            let y = self.py(value);
            let _ = writeln!(
                self.body,
                "<line x1=\"{LEFT}\" x2=\"{:.1}\" y1=\"{y:.1}\" y2=\"{y:.1}\" stroke=\"{GRID}\"/>",
                WIDTH - RIGHT
            );
            self.text(LEFT - 10.0, y + 4.0, "end", MUTED, label);
        }
        for &(value, label) in xs {
            let x = self.px(value);
            self.text(x, HEIGHT - BOTTOM + 20.0, "middle", MUTED, label);
        }
        let middle = 0.5 * (LEFT + WIDTH - RIGHT);
        self.text(middle, HEIGHT - 12.0, "middle", MUTED, x_title);
    }

    fn line(&mut self, points: &[(f64, f64)], color: &str) {
        let path: Vec<String> = points
            .iter()
            .map(|&(x, y)| format!("{:.1},{:.1}", self.px(x), self.py(y)))
            .collect();
        let _ = writeln!(
            self.body,
            "<polyline points=\"{}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" \
             stroke-linejoin=\"round\" stroke-linecap=\"round\"/>",
            path.join(" ")
        );
    }

    fn dot(&mut self, x: f64, y: f64, color: &str) {
        let (x, y) = (self.px(x), self.py(y));
        let _ = writeln!(
            self.body,
            "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"4.5\" fill=\"{color}\" stroke=\"#ffffff\" stroke-width=\"2\"/>"
        );
    }

    /// Names a line just past its right-hand end.
    fn end_label(&mut self, y: f64, color: &str, text: &str) {
        let (x, y) = (WIDTH - RIGHT + 8.0, self.py(y));
        let _ = writeln!(
            self.body,
            "<rect x=\"{x:.1}\" y=\"{:.1}\" width=\"10\" height=\"10\" rx=\"2\" fill=\"{color}\"/>",
            y - 5.0
        );
        self.text(x + 16.0, y + 4.5, "start", INK, text);
    }

    fn save(mut self, name: &str) -> std::io::Result<()> {
        self.body += "</svg>\n";
        fs::write(format!("docs/{name}.svg"), self.body)
    }
}

fn convergence() -> Result<(), Box<dyn Error>> {
    let m = Market::new(100.0, 0.05, 0.02, 0.25);
    let o = Vanilla::call(105.0, 1.0);
    let exact = black_scholes::price(&m, &o)?;
    let steps = [
        11, 15, 21, 31, 45, 65, 91, 131, 191, 271, 391, 561, 801, 1151,
    ];
    let mut c = Chart::new(
        "Leisen-Reimer trees converge much faster",
        "Absolute pricing error of a European call against the closed form, log scales",
        (1.0, 3.1),
        (-7.0, 0.0),
    );
    c.axes(
        &[(1.0, "10"), (2.0, "100"), (3.0, "1,000")],
        &[
            (-6.0, "0.000001"),
            (-4.0, "0.0001"),
            (-2.0, "0.01"),
            (0.0, "1"),
        ],
        "Tree steps",
    );
    for (kind, color, name) in [
        (TreeKind::CoxRossRubinstein, ORANGE, "Cox-Ross-R."),
        (TreeKind::LeisenReimer, BLUE, "Leisen-Reimer"),
    ] {
        let mut points = Vec::new();
        for n in steps {
            let p = tree::price(&m, &o, Style::European, kind, n)?.price;
            points.push(((n as f64).log10(), (p - exact).abs().log10()));
        }
        c.line(&points, color);
        c.end_label(points[points.len() - 1].1, color, name);
    }
    Ok(c.save("convergence")?)
}

fn exercise_boundary() -> Result<(), Box<dyn Error>> {
    let m = Market::new(40.0, 0.06, 0.0, 0.2);
    let o = Vanilla::put(40.0, 1.0);
    let put = American::new(&m, &o)?;
    // Closer together near expiry, where the line is steepest.
    let points: Vec<_> = (0..=200)
        .map(|i| (i as f64 / 200.0).powi(2))
        .filter_map(|left| Some((left, put.boundary(left)?)))
        .collect();
    let mut c = Chart::new(
        "When to exercise an American put early",
        "Strike 40, volatility 20%, interest rate 6%, no dividend",
        (0.0, 1.0),
        (32.0, 41.0),
    );
    c.axes(
        &[
            (0.0, "0"),
            (0.25, "3"),
            (0.5, "6"),
            (0.75, "9"),
            (1.0, "12"),
        ],
        &[
            (32.0, "32"),
            (34.0, "34"),
            (36.0, "36"),
            (38.0, "38"),
            (40.0, "40"),
        ],
        "Months left to expiry (vertical axis: spot price)",
    );
    c.line(&points, BLUE);
    let (hold, exercise) = ((c.px(0.6), c.py(37.6)), (c.px(0.4), c.py(33.2)));
    c.text(hold.0, hold.1, "middle", INK, "Hold");
    c.text(exercise.0, exercise.1, "middle", INK, "Exercise now");
    Ok(c.save("exercise-boundary")?)
}

fn smile() -> Result<(), Box<dyn Error>> {
    let m = Market::new(100.0, 0.04, 0.01, 0.0);
    let quotes = table::read(&fs::read_to_string("data/sample_chain.csv")?, None)?.quotes;
    let vols = chain::implied_vols(&m, &quotes)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let fit = heston::calibrate(&m, &vols)?;
    let mut c = Chart::new(
        "Heston model fitted to a volatility smile",
        "Dots: implied volatility of made-up sample quotes. Lines: fitted model",
        (74.0, 126.0),
        (14.0, 34.0),
    );
    c.axes(
        &[
            (80.0, "80"),
            (90.0, "90"),
            (100.0, "100"),
            (110.0, "110"),
            (120.0, "120"),
        ],
        &[(15.0, "15%"), (20.0, "20%"), (25.0, "25%"), (30.0, "30%")],
        "Strike (spot is 100)",
    );
    let mut legend = 30.0;
    for (expiry, color, name) in [
        (0.25, BLUE, "3 months"),
        (0.5, ORANGE, "6 months"),
        (1.0, AQUA, "1 year"),
    ] {
        let mut points = Vec::new();
        for strike in 75..=125 {
            let strike = strike as f64;
            let vol = heston::smile_vol(&m, &fit.params, &Vanilla::call(strike, expiry))?;
            points.push((strike, 100.0 * vol));
        }
        c.line(&points, color);
        for q in vols.iter().filter(|q| q.expiry == expiry) {
            c.dot(q.strike, 100.0 * q.vol, color);
        }
        // The lines end too close together to be named there.
        c.end_label(legend, color, name);
        legend -= 1.4;
    }
    Ok(c.save("smile")?)
}

fn hedging_error() -> Result<(), Box<dyn Error>> {
    let m = Market::new(100.0, 0.03, 0.0, 0.2);
    let o = Vanilla::call(100.0, 0.25);
    let config = McConfig {
        paths: 400_000,
        ..McConfig::default()
    };
    const BIN: f64 = 0.1;
    const EDGE: f64 = 3.0;
    let mut c = Chart::new(
        "Hedging more often narrows the outcome",
        "Simulated profit from selling a 3-month call for 4.36 and delta-hedging it, no trading costs",
        (-EDGE, EDGE),
        (0.0, 12.0),
    );
    c.axes(
        &[
            (-3.0, "-3"),
            (-2.0, "-2"),
            (-1.0, "-1"),
            (0.0, "0"),
            (1.0, "1"),
            (2.0, "2"),
            (3.0, "3"),
        ],
        &[(0.0, "0%"), (5.0, "5%"), (10.0, "10%")],
        "Profit at expiry (vertical axis: share of paths in each 0.10 step)",
    );
    let mut legend = 11.4;
    for (rebalances, color, name) in [
        (3, AQUA, "Monthly"),
        (13, ORANGE, "Weekly"),
        (63, BLUE, "Daily"),
    ] {
        let plan = HedgePlan {
            rebalances,
            realised_vol: m.vol,
            drift: m.rate,
            jumps: Jumps::NONE,
            cost: 0.0,
        };
        let r = hedging::simulate(&m, &o, &plan, &config)?;
        let bins = (2.0 * EDGE / BIN).round() as usize;
        let mut counts = vec![0usize; bins];
        for p in &r.profits {
            let bin = (p + EDGE) / BIN;
            if bin >= 0.0 && bin < bins as f64 {
                counts[bin as usize] += 1;
            }
        }
        let points: Vec<(f64, f64)> = counts
            .iter()
            .enumerate()
            .map(|(i, &n)| {
                let middle = -EDGE + (i as f64 + 0.5) * BIN;
                (middle, 100.0 * n as f64 / r.profits.len() as f64)
            })
            .collect();
        c.line(&points, color);
        c.end_label(legend, color, name);
        legend -= 0.85;
    }
    Ok(c.save("hedging")?)
}

fn main() -> Result<(), Box<dyn Error>> {
    convergence()?;
    exercise_boundary()?;
    smile()?;
    hedging_error()
}
