# Changelog

## Unreleased

- Models whose price can jump: Merton's, in the `merton` module, and Bates', which adds jumps to Heston's, in `bates`. Prices, volatilities, simulation and fits to quotes for both, and Greeks and the chances of final prices for Merton's.
- On the command line, `merton` and `bates` price an option, `fit` says how well each model explains a file of quotes and with which parameters, and `smile` shows all of them beside each quote.
- `optpricer hedge` and `HedgePlan` can let the price jump, which no trading in between can make up for.
- The interest rate and the spot that come from options with a few days left are far better, as the rates now lean on what they usually are where the prices leave them open. With two days left and an index at 24,000, the spot is typically right to 3 points instead of 45. A rate that is known helps too: `parity::spot` takes it.
- `data/sample_weekly.csv` is a made-up table of an index whose options expire within a week.
- Fits to quotes are twice as fast. Where the quotes leave a parameter open, such as the long-run variance when there is one expiry, it now stays near a usual value.
- `VolQuote` and `Calibration` have moved from the `heston` module to the root of the library, as all three models share them.
- The page's script and the command-line tool are split into smaller files. Both do the same as before.

## 0.7.0 (2026-12-31)

- A position can be opened at the prices of an option table, buying at the ask and selling at the bid: `optpricer strategy --file`, and under "Your quotes" on the page. The fitted curves say what it is worth and how likely it is to end with a profit.
- One volatility for the options of all strikes together, by the formula behind India VIX and by the fitted curves: `optpricer index`, the `vol_index` module and `Surface::expected_vol`.
- `Strategy::value`, `greeks` and `profile` take a fitted `Surface` as well as a `Market`.

## 0.6.0 (2026-12-31)

- How likely the quotes make each final share price: `optpricer chances`, `Surface::chance_below` and `Surface::quantile`. On the page, this is now the main result for your own quotes.
- The tables of several expiries can be read together. Each expiry keeps its own forward price (`ForwardCurve`), because dividends are paid on a few days of the year.
- Fitted curves can no longer price a butterfly below zero.

## 0.5.0 (2026-12-30)

- Option tables of exchanges are read directly, with calls left of the strike and puts right of it: the `table` module, the command line and the page.
- Old and wrong prices are found and left out of the volatility curves (`chain::screen`).
- The spot, the interest rate and the dividend yield come from the prices of calls and puts where they are not given.

## 0.4.0 (2026-12-30)

- American options are priced from their exercise boundary, usually right to ten digits in a quarter of the time that a tree needs for six.
- The risk of a whole book: `optpricer book` and `explain`, the `portfolio` module and a view on the page.
- Interest rates, dividends and forward prices from put-call parity: `optpricer parity`.
- Every method is compared with QuantLib.

## 0.3.0 (2026-12-30)

- A page that runs the library in the browser.
- Heston prices along a tilted path, which stays accurate for extreme parameters.
- The chance of profit of a strategy.

## 0.2.0 (2026-12-30)

- Cash dividends on known dates, volatility surfaces with arbitrage checks and local volatility, and a simulator for delta hedging.
- Barrier options at very low volatility no longer come out as zero, and simulated American calls are more than twice as accurate.

## 0.1.0 (2026-12-30)

- European, American, barrier, Asian and digital options by closed forms, trees, finite differences and Monte Carlo, the Heston model, implied volatility and strategies of several options.
