# options-pricer

Option pricing in Rust, with no dependencies. It prices the same contract several independent ways, computes the Greeks, backs out implied volatility and fits a stochastic-volatility model to a chain of quotes. Use it as a library or from the command line.

![Pricing error of two binomial trees against the number of steps](docs/convergence.svg)

## What it covers

| Contract | Methods |
|---|---|
| European calls and puts | Black-Scholes closed form, two binomial trees, finite differences, Monte Carlo, Heston |
| American calls and puts | two binomial trees, finite differences with the exercise boundary, least-squares Monte Carlo |
| Barrier options | Reiner-Rubinstein closed form, Monte Carlo with a Brownian-bridge correction |
| Asian options | closed form for a geometric average, Monte Carlo for an arithmetic one |
| Digital options | closed form |
| Multi-leg strategies | value, Greeks, break-evens, largest profit and loss |

It also has:

- **Greeks:** delta, gamma, vega, theta, rho, vanna, volga and charm.
- **Implied volatility:** for European and American options. Quotes that no volatility can explain are refused with the allowed range.
- **Heston model:** pricing by a single integral, simulation, and calibration to a volatility surface.

## Try it

You need [Rust](https://www.rust-lang.org/tools/install) 1.74 or newer.

```sh
git clone https://github.com/ramcmishramail-wq/options-pricer
cd options-pricer
cargo install --path .
```

Price an American put with every method at once:

```console
$ optpricer compare --type put --style american --spot 36 --strike 40 --rate 6% --vol 20% --expiry 1
Leisen-Reimer tree          4.486188
Cox-Ross-Rubinstein tree    4.486626
Finite differences          4.486634
Monte Carlo                 4.472879  (standard error 0.000424, 95% interval 4.472049 to 4.473709)

The simulation can exercise on 50 dates only, so it sits a little lower.
```

Some other commands:

```sh
optpricer greeks --spot 100 --strike 105 --vol 20% --rate 5% --expiry 90d
optpricer iv --price 4.76 --spot 42 --strike 40 --rate 10% --expiry 0.5
optpricer barrier --barrier down-out --level 90 --spot 100 --strike 100 --vol 25% --expiry 1
optpricer strategy --name iron-condor --strikes 80,90,110,120 --spot 100 --vol 25% --expiry 0.25
optpricer smile --file data/sample_chain.csv --spot 100 --rate 4% --dividend 1%
```

`optpricer help` lists everything.

## Use it as a library

```rust
use options_pricer::{black_scholes, implied_vol, Market, Vanilla};

fn main() -> options_pricer::Result<()> {
    // Spot, interest rate, dividend yield, volatility.
    let market = Market::new(100.0, 0.05, 0.02, 0.25);
    let put = Vanilla::put(105.0, 1.0);

    let price = black_scholes::price(&market, &put)?;
    let delta = black_scholes::greeks(&market, &put)?.delta;
    let vol = implied_vol::european(&market, &put, price)?;
    println!("{price:.4} {delta:.4} {vol:.4}");
    Ok(())
}
```

[`examples/quickstart.rs`](examples/quickstart.rs) goes further, with an American option:

```console
$ cargo run --release --example quickstart
European put   10.8004
  delta        -0.4706
  one day      -0.0080
American put   11.2959
  early exercise is worth 0.4955
  exercise now if the spot is below 75.29
  simulation   11.2778 to 11.2802 (only 50 exercise dates, so a little lower)
Volatility recovered from the price: 25.00%
```

`cargo doc --open` shows the full reference.

## Early exercise

An American put is worth exercising once the spot falls far enough. The finite-difference solver returns that boundary along with the price.

![Spot price below which an American put should be exercised, by months left](docs/exercise-boundary.svg)

## Volatility smile

Black-Scholes assumes one volatility for every strike. Real quotes disagree, and the Heston model explains the pattern by letting volatility itself move. `optpricer smile` turns quotes into volatilities and fits the model.

![Heston model fitted to sample quotes at three expiries](docs/smile.svg)

The quotes in [`data/sample_chain.csv`](data/sample_chain.csv) are made up. They were generated from a Heston model and rounded to the cent, so a good fit here shows that the calibration works, not that the model fits a real market.

## How it is tested

- **Against published numbers:** Hull's textbook example, the American puts in Longstaff and Schwartz (2001), Haug's barrier table, and the Heston test case of Fang and Oosterlee (2008).
- **Against each other:** trees, the grid and simulation must agree with the closed forms on random contracts, within their own error.
- **Against theory:** put-call parity, knock-in plus knock-out equals the plain option, and every Greek matches a numerical derivative.

```sh
cargo test
```

## Limits

- Volatility and interest rates are constant except in the Heston model, and dividends are a continuous yield rather than dated cash payments.
- Closed-form barriers assume the barrier is watched continuously. A barrier checked once a day is worth a little more for a knock-out and less for a knock-in.
- The simulated American price allows exercise only on the simulated dates (50 by default), so it sits slightly below the tree and the grid.
- The finite-difference solver refuses an American put with a negative rate and an American call with a negative dividend yield, where two exercise boundaries can appear. The trees handle both.

This is a learning and research project, not investment advice.

## Layout

| Path | Contents |
|---|---|
| `src/` | the library, one module per method |
| `src/bin/optpricer.rs` | the command-line tool |
| `examples/` | quickstart, timings, and the scripts behind the charts and sample data |
| `tests/` | published values, cross-checks and command-line tests |

## References

- Andersen (2008), *Simple and efficient simulation of the Heston stochastic volatility model*
- Brennan and Schwartz (1977), *The valuation of American put options*
- Cox, Ross and Rubinstein (1979), *Option pricing: a simplified approach*
- Fang and Oosterlee (2008), *A novel pricing method for European options based on Fourier-cosine series expansions*
- Heston (1993), *A closed-form solution for options with stochastic volatility*
- Leisen and Reimer (1996), *Binomial models for option valuation: examining and improving convergence*
- Lewis (2001), *A simple option formula for general jump-diffusion and other exponential Lévy processes*
- Longstaff and Schwartz (2001), *Valuing American options by simulation: a simple least-squares approach*
- Reiner and Rubinstein (1991), *Breaking down the barriers*

## License

[MIT](LICENSE)
