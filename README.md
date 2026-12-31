# options-pricer

Option pricing in Rust, with no dependencies. It prices the same contract several independent ways, computes the Greeks, backs out implied volatility and fits a stochastic-volatility model to a chain of quotes. Use it as a library, from the command line or [in your browser](https://ramcmishramail-wq.github.io/options-pricer/).

![Pricing error of two binomial trees against the number of steps](docs/convergence.svg)

## What it covers

| Contract | Methods |
|---|---|
| European calls and puts | Black-Scholes closed form, two binomial trees, finite differences, Monte Carlo, Heston |
| American calls and puts | exercise-boundary equation (usually right to ten digits), two binomial trees, finite differences with cash dividends, least-squares Monte Carlo |
| Barrier options | Reiner-Rubinstein closed form, Monte Carlo with a Brownian-bridge correction |
| Asian options | closed form for a geometric average, Monte Carlo for an arithmetic one |
| Digital options | closed form |
| Multi-leg strategies | cost, value, Greeks, break-evens, largest profit and loss, chance of profit, for one volatility or at the prices in an option table |

It also has:

- **Greeks:** delta, gamma, vega, theta, rho, vanna, volga and charm, for European and American options.
- **Implied volatility:** for European and American options. Quotes that no volatility can explain are refused with the allowed range.
- **Heston model:** pricing by a single integral, simulation, and calibration to a volatility surface.
- **Volatility surface:** SVI curves fitted to quotes without allowing butterfly arbitrage, a check for calendar arbitrage, and Dupire local volatility. Quotes that are old or wrong are found and left out.
- **Chances of the final price:** how likely the quotes make each share price at expiry.
- **Volatility index:** the one number that options of all strikes expect together, by the formula of India VIX and from the fitted curves.
- **Option tables:** reads the tables that an exchange shows, with calls left and puts right of the strike, or a plain list of prices. Several expiries can be read together.
- **Interest and dividends from quotes:** the rates, the forward price of each expiry and even the share price that calls and puts agree on. Prices that are out of line with the rest are pointed out.
- **Portfolio risk:** the value and Greeks of a whole book, a stress test over spot and volatility, value at risk, and a day's profit split by cause.
- **Hedging simulator:** the profit and loss of a delta hedge that is adjusted only now and then, with trading costs and a volatility you did not expect.

The maths behind each method, and why it was chosen, is in [docs/methods.md](docs/methods.md).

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
Exercise boundary           4.486674
Leisen-Reimer tree          4.486188
Cox-Ross-Rubinstein tree    4.486626
Finite differences          4.486634
Monte Carlo                 4.476976  (standard error 0.000409, 95% interval 4.476175 to 4.477778)

The simulation can exercise on 50 dates only, so it sits a little lower.
```

Some other commands:

```sh
optpricer greeks --type put --style american --spot 100 --strike 105 --vol 20% --rate 5% --expiry 90d
optpricer iv --price 4.76 --spot 42 --strike 40 --rate 10% --expiry 0.5
optpricer barrier --barrier down-out --level 90 --spot 100 --strike 100 --vol 25% --expiry 1
optpricer strategy --name iron-condor --strikes 80,90,110,120 --spot 100 --vol 25% --expiry 0.25
optpricer price --style american --cash-dividends 0.45:2,0.95:2 --spot 100 --strike 95 --vol 25% --expiry 1
optpricer hedge --rebalances 63 --cost 0.1% --spot 100 --strike 100 --vol 20% --expiry 0.25
optpricer smile --file data/sample_chain.csv
optpricer chances --file data/sample_chain.csv --levels 90,110
optpricer index --file data/sample_chain.csv --days 91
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
American put   11.2962
  early exercise is worth 0.4958
  exercise now if the spot is below 75.28
  simulation   11.2833 to 11.2857 (only 50 exercise dates, so a little lower)
Volatility recovered from the price: 25.00%
```

`cargo doc --open` shows the full reference.

## In the browser

**[Open the page](https://ramcmishramail-wq.github.io/options-pricer/)**, which runs the same library in your browser, compiled to WebAssembly. Move a slider and everything is priced again at once. Nothing you type leaves your device.

![The page showing the profit and loss of an iron condor](docs/page.png)

The page has seven views: one option with its Greeks and exercise boundary, multi-leg strategies, the risk of a whole portfolio, a hedging simulator, the volatility smile, what the prices in an option table say about the future share price and about a position opened at them, and a race between the pricing methods.

Its source is in `web/`. To run it yourself, build it and open <http://localhost:8000>. The build needs `rustup`, which it uses to fetch the WebAssembly target.

```sh
./web/build.sh
python3 -m http.server --directory web
```

## Early exercise

An American put is worth exercising once the spot falls far enough. The library first solves for that boundary. The price then follows from it in 0.2 ms, usually right to ten digits, while a tree with 1,001 steps takes four times as long and gets six.

![Spot price below which an American put should be exercised, by months left](docs/exercise-boundary.svg)

## Risk of a whole book

`optpricer book` reads a file of positions with their market prices. It finds the volatility behind each price, adds up the Greeks, and prices everything again for a range of market moves.

```console
$ optpricer book --file data/sample_book.csv --spot 100 --rate 4% --dividend 1%
holding                  quantity    price     vol      value    delta    gamma  vega/pt  theta/day
share                         250   100.00           25000.00   250.00     0.00     0.00       0.00
american call 105 30d        -800     0.62   19.1%    -496.00  -165.06   -41.66   -65.39      22.12
american call 110 91d        -600     0.78   17.7%    -468.00  -102.71   -17.21   -76.08       8.20
european call 100 182d        400     6.55   20.8%    2620.00   226.70    10.65   110.41      -7.88
american put 95 30d          -700     0.76   23.1%    -532.00   139.91   -29.73   -56.12      20.48
american put 90 91d          -500     1.11   24.4%    -555.00    81.66   -10.18   -61.46       7.58
american put 80 91d           900     0.25   27.8%     225.00   -37.85     5.83    40.31      -5.85
european put 95 182d          300     3.38   22.3%    1014.00   -92.15     6.68    74.23      -3.68
total                                                26808.00   300.49   -75.63   -34.10      40.98
Selling 300 shares would protect the book from small moves.

Profit after 7 days if the spot (across) and every volatility (down) change
           -20%      -10%       -5%       +0%       +5%      +10%      +20%
x0.50    -16508     -7041     -2761      -213      1231      -187     -6879
x0.75    -15447     -6604     -2500       176      1038      -467     -6921
x1.00    -14382     -5959     -2168       292       842      -655     -6918
x1.25    -13272     -5232     -1806       320       655      -801     -6848
x1.50    -12127     -4508     -1451       342       507      -905     -6723
x2.00     -9941     -3197      -801       441       354      -991     -6364

Value at risk           3350.13  99% of 7-day periods lose less than this
Expected shortfall      4070.97  the average loss in the others
The spot is assumed to move at random with 21.6% volatility. Real markets fall hard more often.
```

`optpricer explain` compares two such files and says where the difference came from. Here a day has passed, the spot has fallen from 100 to 97 and volatility has risen:

```console
$ optpricer explain --file data/sample_book.csv --later-file data/sample_book_later.csv --spot 100 --later-spot 97 --rate 4% --dividend 1%
Value before              26808.00
Value after               25507.00
Change                    -1301.00
  delta                    -901.48  spot 100 to 97
  gamma                    -340.32  delta changing on the way
  vega                     -187.20  average volatility 21.6% to 23.5%
  theta                      40.98  1 day passing
  rho                         0.00  rate 4% to 4%
  vanna, volga, charm        61.85  several of these at once
  unexplained                25.18  what the Greeks leave out
```

The positions are made up. Their prices come from [`examples/sample_book.rs`](examples/sample_book.rs).

## Volatility smile

Black-Scholes assumes one volatility for every strike. Real quotes disagree, and the Heston model explains the pattern by letting volatility itself move. `optpricer smile` turns quotes into volatilities and fits the model.

![Heston model fitted to sample quotes at three expiries](docs/smile.svg)

The quotes in [`data/sample_chain.csv`](data/sample_chain.csv) are made up. They were generated from a Heston model and rounded to the cent, so a good fit here shows that the calibration works, not that the model fits a real market.

The interest rate and the dividend yield need not be known. A call and a put with the same strike differ in price by an amount that depends on both, but not on volatility, so the quotes themselves give them away:

```console
$ optpricer parity --file data/sample_chain.csv --spot 100
expiry  pairs     forward     rate  dividend    error
 0.250     11    100.7529    3.99%     0.99%    0.04%
 0.500     11    101.5101    4.03%     1.03%    0.02%
 1.000     11    103.0467    4.00%     1.00%    0.01%
all                          4.00%     1.00%    0.01%
```

This works for European options. `smile`, `surface`, `chances` and `index` do it on their own for whichever of the two you leave out. Even the spot can be read this way.

## Option tables from an exchange

The same commands read the table on [NSE's option chain page](https://www.nseindia.com/option-chain) and others with that layout. Each table has the options of one expiry. Download one or more, or copy them into files, and say how long the options of each have left:

```console
$ optpricer surface --file data/sample_table.csv,data/sample_table_later.csv --expiry 30d,58d
Prices are halfway between bid and ask. Left out: 11 options with no bid or no ask.
Read from the calls and puts: spot 24011.17, rate 6.35% (give or take 0.83%), dividend yield 0.99%

 expiry  quotes    forward         a        b      rho        m        s   vol error
  0.082      41   24117.41   0.00093   0.0059  -0.9024   0.0365   0.0251      0.020%
  0.159      27   24216.14   0.00165   0.0117  -0.7293   0.0431   0.0327      0.020%

The curves follow 68 of the 125 quotes. Another 54 are in the money and say less about volatility.
The put 23300 for expiry 0.082 looks old or wrong: 146.45 means 16.25% volatility, and the curve says 14.63%.
The call 24900 for expiry 0.082 looks old or wrong: 115.125 means 13.83% volatility, and the curve says 11.61%.
The call 25000 for expiry 0.159 looks old or wrong: 104.925 means 9.57% volatility, and the curve says 11.62%.

Implied / local volatility
 expiry         21610.05         22810.61         24011.17         25211.73         26412.29
  0.082  17.77% / 23.52%  15.57% / 18.60%  13.22% / 13.45%  11.28% / 10.06%  11.01% / 10.98%
  0.159  17.50% / 22.62%  15.45% / 18.17%  13.28% / 13.54%   11.37% / 9.74%  10.97% / 10.92%

No static arbitrage within 3 standard deviations.
```

Real tables are messier than a textbook. Options that nobody bids for have no usable price, buyers and sellers of others are hundreds of points apart, and some prices are hours old. So the price halfway between bid and ask counts for less the further the two are apart. At each strike the curve follows the option that is out of the money, and prices far off the curve through the others are left out. [How this is done](docs/methods.md#volatility-surface), and how much it helps, is in the guide.

Dividends are paid on a few days of the year, so no single dividend yield suits every expiry. Each one therefore keeps the forward price that its own calls and puts agree on. Otherwise good prices would [start to look wrong](docs/methods.md#interest-and-dividends-from-option-prices). Two expiries also show how much of a forward price is dividends, which brings the share price closer to the truth: 24,011.17 here, against 24,017.39 from the first table alone. The tables were made with 24,012.35.

The curves also tell how likely the prices make each final level of the index:

```console
$ optpricer chances --file data/sample_table.csv,data/sample_table_later.csv --expiry 30d,58d
Prices are halfway between bid and ask. Left out: 11 options with no bid or no ask.
Read from the calls and puts: spot 24011.17, rate 6.35% (give or take 0.83%), dividend yield 0.99%

Levels that the price ends below with this chance
 expiry    forward        10%        25%        50%        75%        90%
  0.082   24117.41   22906.08   23583.23   24221.64   24752.06   25174.76
  0.159   24216.14   22520.96   23508.30   24392.66   25085.99   25646.19

Chance to end below
 expiry   21600.00   22800.00   24000.00   25200.00   26400.00
  0.082       1.2%       8.5%      40.2%      90.6%      99.8%
  0.159       3.9%      13.1%      37.4%      78.8%      97.8%

This is what the prices of options imply. It is not a forecast.
```

So these prices give the index a chance of 8 in 10 to end between about 22,900 and 25,200 in 30 days, and between 22,500 and 25,650 in 58. That takes into account that low strikes have a higher volatility. Without it, the chances would be off by up to 5 points for 30 days and 7 for 58. It is not a forecast, though: people pay extra for protection, so a fall looks more likely than it tends to be. The guide explains [how it works and what such a chance means](docs/methods.md#chances-of-the-final-price).

One more number sums up all strikes: the volatility that they expect together for the next 30 days. India VIX is worked out this way.

```console
$ optpricer index --file data/sample_table.csv,data/sample_table_later.csv --expiry 30d,58d
Prices are halfway between bid and ask. Left out: 11 options with no bid or no ask.
Read from the calls and puts: spot 24011.17, rate 6.35% (give or take 0.83%), dividend yield 0.99%

 expiry  strikes     lowest    highest   formula    curves
  0.082       39   22000.00   26000.00    13.33%    13.44%
  0.159       26   21600.00   26800.00    13.38%    13.62%

Volatility for the next 30 days           13.33%    13.44%
Move on a typical day                      0.84%     0.85%

The formula is the one behind India VIX. It adds up the strikes in the table alone.
The curves fill in those between and beyond them.
```

The formula of the exchanges adds up the strikes in the table and knows nothing of those beyond, so it tends to come out too low. The curves fill them in. These tables were made with 13.44% and 13.61%, and the curves come within 0.02 points of both. The guide has [the formula, the errors of both ways and what the number means](docs/methods.md#a-volatility-index).

`optpricer strategy` opens a position at the prices in the table. Options are bought at the ask and sold at the bid, and the chance of profit follows from the chances above:

```console
$ optpricer strategy --name iron-condor --strikes 22500,23000,25000,25500 --file data/sample_table.csv --expiry 30d
Prices are halfway between bid and ask. Left out: 5 options with no bid or no ask.
Read from the calls and puts: spot 24017.39, rate 5.06% (give or take 1.08%), dividend yield 0.00%

 expiry 0.082                price     curve
  +1  put 22500              31.75     31.53
  -1  put 23000              71.10     71.78
  -1  call 25000             56.05     56.11
  +1  call 25500             12.85     12.78

Credit        82.5500
By the curves 83.5701
Bid-ask gap   1.6250  for buying at the ask and selling at the bid
Max profit    82.5500
Max loss      417.4500
Break-even    22917.4500, 25082.5500
Profit chance 77.3%

delta      -0.029974  per 1.00 of spot
gamma      -0.000260  change in delta per 1.00 of spot
vega      -15.492172  per volatility point
theta       3.338725  per calendar day
rho        -0.523001  per percentage point of rate
vanna      -0.003820  change in delta per volatility point
volga       0.128309  change in vega per volatility point
charm       0.001634  change in delta per calendar day

The chance is what the prices of options imply. It is not a forecast.
```

This condor brings in 82.55 and ends with a profit in about 3 cases out of 4. That does not make it a bargain, because it can lose five times as much as it can win. The curves value it at 83.57, so you get about one point less than it is worth. [The guide](docs/methods.md#positions-at-quoted-prices) says more, and shows how far off the chance would be with one volatility for all strikes. When there are several expiries, `--at 58d` picks a later one.

One file can hold several tables too. Put a line such as `Expiry 30d` above each, and leave out `--expiry`.

[The page](https://ramcmishramail-wq.github.io/options-pricer/#quotes) does all this without a command line. Under "Your quotes", paste a table or open its file, and enter the date when the options expire. A file name such as `option-chain-ED-NIFTY-28-Jan-2027.csv` answers even that, so several such files can be opened at once. "Add another expiry" puts one more table beside those you have. The page takes everything else from the prices, and the tables stay on your device.

![The page with the chances that the sample tables give to each final share price](docs/quotes.png)

Further down the page, choose one of six positions and its strikes. The page suggests strikes whose prices are close to what the curves say, and shows how much extra each option costs. For options in the money that can be a lot, because few people trade them.

![An iron condor at the prices of the sample tables, with its break-evens and the chance of a profit](docs/position.png)

The tables in [`data/sample_table.csv`](data/sample_table.csv) and [`data/sample_table_later.csv`](data/sample_table_later.csv) are made up by [`examples/sample_table.rs`](examples/sample_table.rs), with an interest rate of 6.5%. Three of the prices are old on purpose, and the command found all three. The options expire too soon to pin down the rate, but the curves do not depend on it: the forward prices are what counts.

## Hedging in practice

Black-Scholes assumes the seller of an option adjusts the hedge at every instant and for free. `optpricer hedge` shows what happens otherwise. Hedging four times as often halves the spread of outcomes, but trading costs grow with every adjustment.

![Distribution of profit for monthly, weekly and daily hedging](docs/hedging.svg)

## How it is tested

- **Against published numbers:** Hull's textbook example, the American puts in Longstaff and Schwartz (2001), Haug's barrier table, and the Heston test case of Fang and Oosterlee (2008).
- **Against each other:** trees, the grid and simulation must agree with the closed forms on random contracts, within their own error. The value of a position must be the average of what it pays, by the chances that give its chance of profit.
- **Against theory:** the chances and the expected volatility read from the quotes of a known model are the model's own, simulating the local volatility gives back the prices it was built from, hedging error shrinks with the square root of the number of trades, put-call parity, knock-in plus knock-out equals the plain option, and every Greek matches a numerical derivative.
- **Against QuantLib:** 1,050 random contracts priced by [QuantLib](https://www.quantlib.org), an independent and widely used library. [`generate.py`](tests/quantlib/generate.py) makes them, and can make more.
- **In the browser:** the WebAssembly build is checked against published prices. Chrome then opens every view of the page, types good and bad inputs, opens files, pastes tables, chooses strikes, and reloads it. Without Chrome, that part is skipped.

```sh
cargo test
./web/build.sh && node --test web/test.js
```

## Limits

- Interest rates are constant. Volatility is too, except in the Heston and local-volatility models.
- The chances of the final price are what the prices of European options imply on the day of expiry. They are not a forecast, and beyond the last strike they are a guess.
- Dated cash dividends work only with the finite-difference solver. The other methods take a continuous yield.
- The reader for exchange tables follows the one on NSE's website in December 2026, but no downloaded file has been tried yet.
- A book holds options on one underlying. Its value at risk assumes normally distributed returns, which have fewer large moves than real ones.
- Closed-form barriers assume the barrier is watched continuously. A barrier checked once a day is worth a little more for a knock-out and less for a knock-in.
- The simulated American price allows exercise only on the simulated dates (50 by default), so it sits slightly below the tree and the grid.
- With a negative interest rate or dividend yield, an American option can have two exercise boundaries. Only the trees price those.

This is a learning and research project, not investment advice.

## Layout

| Path | Contents |
|---|---|
| `src/` | the library, one module per method |
| `src/bin/optpricer/` | the command-line tool |
| `docs/methods.md` | the maths behind each method |
| `examples/` | quickstart, timings, and the scripts behind the charts and sample data |
| `tests/` | published values, cross-checks and command-line tests |
| `web/js/` | the page, with one file for each view |
| `web/src/` | the bindings that connect the page to the library |

[CHANGELOG.md](CHANGELOG.md) lists what each version added.

## References

- Andersen (2008), *Simple and efficient simulation of the Heston stochastic volatility model*
- Andersen, Lake and Offengenden (2016), *High-performance American option pricing*
- Andersen and Lake (2019), *Robust high-precision option pricing by Fourier transforms: contour deformations and double-exponential quadrature*
- Breeden and Litzenberger (1978), *Prices of state-contingent claims implicit in option prices*
- Brennan and Schwartz (1977), *The valuation of American put options*
- Carr and Wu (2009), *Variance risk premiums*
- Cboe, [*Volatility index methodology*](https://cdn.cboe.com/resources/indices/Cboe_Volatility_Index_Mathematics_Methodology.pdf)
- Cox, Ross and Rubinstein (1979), *Option pricing: a simplified approach*
- Demeterfi, Derman, Kamal and Zou (1999), *More than you ever wanted to know about volatility swaps*
- Derman and Kamal (1999), *When you cannot hedge continuously: the corrections to Black-Scholes*
- De Vincent-Humphreys and Noss (2012), *Estimating probability distributions of future asset prices: empirical transformations from option-implied risk-neutral to real-world density functions*
- Dupire (1994), *Pricing with a smile*
- Fang and Oosterlee (2008), *A novel pricing method for European options based on Fourier-cosine series expansions*
- Gatheral and Jacquier (2014), *Arbitrage-free SVI volatility surfaces*
- Heston (1993), *A closed-form solution for options with stochastic volatility*
- Jiang and Tian (2007), *Extracting model-free volatility from option prices: an examination of the VIX index*
- Kim (1990), *The analytic valuation of American options*
- Lee (2004), *The moment formula for implied volatility at extreme strikes*
- Leisen and Reimer (1996), *Binomial models for option valuation: examining and improving convergence*
- Lewis (2001), *A simple option formula for general jump-diffusion and other exponential Lévy processes*
- Longstaff and Schwartz (2001), *Valuing American options by simulation: a simple least-squares approach*
- McDonald and Schroder (1998), *A parity result for American options*
- National Stock Exchange of India, [*India VIX*](https://www.nseindia.com/static/products-services/indices-indiavix-index)
- Reiner and Rubinstein (1991), *Breaking down the barriers*
- Rockafellar and Uryasev (2000), *Optimization of conditional value-at-risk*
- Sen (1968), *Estimates of the regression coefficient based on Kendall's tau*
- Stoll (1969), *The relationship between put and call option prices*

## License

[MIT](LICENSE)
