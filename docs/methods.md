# How each method works

This guide explains the maths in the library and the choices behind it. The code follows the same order and uses the same names.

Throughout, $S$ is the spot, $K$ the strike, $T$ the time to expiry in years, $r$ the interest rate, $q$ the dividend yield and $\sigma$ the volatility. $N$ is the standard normal distribution function, and $F = S e^{(r-q)T}$ is the forward price.

## Black-Scholes

If the spot follows geometric Brownian motion, a continuously adjusted hedge removes all risk, and the option must satisfy

```math
\frac{\partial V}{\partial t} + \tfrac12 \sigma^2 S^2 \frac{\partial^2 V}{\partial S^2} + (r-q) S \frac{\partial V}{\partial S} - rV = 0 .
```

For a European call the solution is

```math
C = S e^{-qT} N(d_1) - K e^{-rT} N(d_2), \qquad
d_1 = \frac{\ln(F/K)}{\sigma\sqrt T} + \tfrac12 \sigma\sqrt T, \qquad
d_2 = d_1 - \sigma\sqrt T .
```

Everything else in the library is checked against this formula wherever the two overlap.

The Greeks are its exact derivatives. The accuracy of $N$ matters more than it looks: a far out-of-the-money option is worth a tiny tail probability, so the library switches to a continued fraction beyond three standard deviations to keep the *relative* error small.

## Binomial trees

A tree replaces the continuous path by $n$ up-or-down moves and works backwards from expiry. At each node an American option is worth the larger of holding and exercising.

- **Cox-Ross-Rubinstein** uses $u = e^{\sigma\sqrt{\Delta t}}$ and $d = 1/u$. The error shrinks like $1/n$ and jumps about, because the strike falls at a different place between the final nodes as $n$ changes.
- **Leisen-Reimer** chooses the moves so that the tree is centred on the strike. For European options the error falls smoothly like $1/n^2$. For American options the early-exercise error dominates and the gain is smaller.

## American options from their exercise boundary

An American put should be exercised once the spot falls to some level $B(\tau)$, which depends only on the time $\tau$ left. Below it the holder earns interest on the strike and gives up dividends on the share. The right to exercise is worth exactly that income, discounted, over the time spent below the boundary (Kim):

```math
V(S, T) = P_{\text{European}}(S, T) + \int_0^T \Big( rK e^{-rs} N(-d_2) - qS e^{-qs} N(-d_1) \Big)\, ds ,
```

where $d_1$ and $d_2$ are taken with time $s$ and strike $B(T-s)$. The only unknown is the boundary. At $S = B(T)$ the option is worth exactly $K - B(T)$, which turns the formula into an equation for the whole curve.

Andersen, Lake and Offengenden showed that very few unknowns are enough if they are chosen well:

- **The curve.** Near expiry $B$ leaves its starting level, $\min(K, rK/q)$, too steeply for a polynomial. The squared distance $`\ln^2(B(0)/B(\tau))`$ as a function of $\sqrt\tau$ does not, and 16 values at Chebyshev points describe it.
- **The integral.** With $s = T\sin^2\theta$, both $\sqrt s$ and $\sqrt{T-s}$ are smooth, so 24 Gauss-Legendre points do.
- **The solution.** Newton's method solves the 16 equations together, with exact derivatives. A step that makes matters worse is halved, and a level that has to fall is divided rather than reduced, so it cannot cross zero.

A call is a put with the spot and strike swapped, and the interest rate and dividend yield swapped (McDonald and Schroder), so only puts are solved.

Delta and gamma come from the same integral, and theta from the Black-Scholes equation. The prices are smooth enough that small differences give the other Greeks.

On 1,500 random contracts the prices differ from QuantLib's high-precision engine by $`4 \times 10^{-11}`$ of the spot or strike in the typical case and $`2 \times 10^{-8}`$ in the worst. A tree with 1,001 steps takes four times as long and is typically off by $10^{-6}$.

If the interest rate is negative and the dividend yield lower still, a put is exercised between two levels rather than below one. The method refuses that case, and implied volatility falls back on a tree.

## Finite differences

In $x = \ln S$ the equation has constant coefficients, so it is solved on an even grid in $x$, stepping back from expiry with the Crank-Nicolson scheme. Five details matter:

1. **The kink in the payoff.** Crank-Nicolson barely damps the fastest oscillations, which show up in gamma. The first two steps are replaced by four implicit half steps (Rannacher).
2. **The strike between nodes.** The payoff in the cell holding the strike is replaced by its average over that cell.
3. **Early exercise.** The tridiagonal solve sweeps from the exercise side and applies $V \ge \text{payoff}$ at each node (Brennan and Schwartz). This is exact for the discrete problem when there is one exercise boundary, so the solver refuses the cases where there can be two.
4. **Time steps.** They are smallest near expiry, where the exercise boundary moves fastest.
5. **Calls have no upper limit.** At a high volatility the grid has to reach spots many thousands of times today's, and the values up there would swamp the ones that matter. The solver works with $W = V/S$ for a call, which stays below one. Substituting $V = SW$ gives an equation of the same form with drift $r - q + \frac12\sigma^2$ and discount rate $q$, so nothing else changes.

### Cash dividends

On the date of a dividend $D$ the spot falls by $D$ but the option does not jump, so

```math
V(S, t^-) = V(S - D, t^+) .
```

The solver stops on each date, reads the value at $S - D$ by cubic interpolation, checks for exercise, and restarts with implicit half steps. This is why a call can be worth exercising just before a dividend, while a call on a stock without dividends never is, unless the interest rate is negative.

### The boundary on the grid

Just beyond the boundary $`S^*`$ the time value grows like $`(S - S^*)^2`$. Its square root is therefore nearly a straight line, and extending that line to zero locates $`S^*`$ between two nodes.

## Monte Carlo

The price is an average of discounted payoffs, with an error of $s/\sqrt{n}$ for $n$ independent samples with standard deviation $s$. The work goes into making $s$ small:

- **Antithetic paths:** each set of random numbers is used twice, once with the signs flipped.
- **Control variates:** alongside the payoff $Y$ we average something similar, $X$, whose mean is known, and report $\bar Y - \beta(\bar X - E[X])$ with the best $\beta$. An arithmetic Asian option uses the geometric one, whose average is lognormal and has a closed form.

Paths are split into 64 batches with separate random streams, so the result is the same however many threads run.

### Barriers

Checking a barrier only at the simulated dates misses paths that crossed and came back. Between two points $a$ and $b$ above a barrier, measured as log-distances from it, a Brownian path touches the barrier with probability

```math
\exp\!\left(-\frac{2ab}{\sigma^2 \Delta t}\right).
```

Each path is weighted by its chance of survival, which removes the bias entirely.

### American options

Longstaff and Schwartz estimate the value of holding by regressing future cash flows on the current spot. Two changes make this more accurate here.

**Fit and value on different paths.** If the same paths are used for both, the rule partly fits the noise and the price can come out too high. With fresh paths the result is the value of a rule somebody could really follow, so any bias is downwards.

**Learn only what early exercise adds.** The value of holding is the European price, which is known, plus a premium for being able to exercise later:

```math
\text{hold}(S, t) = V_{\text{European}}(S, t) + P(S, t), \qquad P \ge 0 .
```

Only $P$ is fitted. It is small and smooth, so a cubic describes it well, and the noise of the whole payoff never enters the regression. For a call it is measured in units of the spot, which keeps a few paths that rise very far from dominating the fit.

## Implied volatility

Black-Scholes prices rise with volatility, so each price inside the no-arbitrage bounds has exactly one implied volatility. The search has two tricks:

- Put-call parity turns every quote into the out-of-the-money option with the same strike, which removes the intrinsic value.
- Newton's method is applied to the *logarithm* of the price. Prices in the wings vary over many orders of magnitude, but their logarithms are well behaved. If a step leaves the known bracket, bisection takes over.

## Interest and dividends from option prices

Holding a call and owing a put with the same strike and expiry ends with a share bought for $K$, whatever happens in between. So for European options the difference between the two prices depends on the forward price and the interest rate, but not on volatility (put-call parity):

```math
C - P = e^{-rT}(F - K) .
```

Over the strikes of one expiry this is a straight line. Its slope gives $r$, it crosses zero at $F$, and $F$ gives $q$. Options on the shares of Indian companies [are European](https://www.nseindia.com/static/products-services/equity-derivatives-individual-securities), and so are most options on indices. Those on US shares are American, and for them the rule gives only a range.

**Wrong prices.** Real lists contain prices that are hours old, and one of them can tilt a least-squares line. So the library starts with the middle one of the slopes between every two strikes (Theil and Sen), which up to a quarter or so of wrong prices cannot move far. It takes seven in ten distances from that line as ordinary. A pair four times as far off as the largest of these is reported and left out, unless rounding to the price step could explain it. The final line is a least-squares fit to the rest.

**Vague prices.** Deep in the money, buyers and sellers can be hundreds of points apart, and the price halfway between them may be far from the truth. If the two prices of a pair can be off by $e_C$ and $e_P$, half of each gap, the pair counts with the weight

```math
\frac{1}{1 + (e_C^2 + e_P^2)/b^2},
```

where $b$ is a ten-thousandth of the spot, or the price step if that is larger. Weights apply both to the middle slope and to the final line. In 1,000 simulated tables of an index near 25,000 with 30 days left, this cut the typical error of the forward price from 0.75 to 0.22 points, and that of the interest rate from 0.7 to 0.3 percentage points.

**How sure the answer is.** The forward price is as certain as a single price, or more so. The interest rate is not, because it is the slope of the line divided by the time to expiry. Take a share at 100, nine strikes from 80 to 120, and prices that are off by 0.03. The rate is then uncertain by 0.1 points at one year, but by 1.3 points at one month. The rate for all expiries together is an average that takes this into account.

The dividend yield also absorbs any mistake in the spot, such as a closing price from a different minute. Implied volatilities do not suffer from this, because they depend on the forward price.

**A forward price for each expiry.** Companies pay dividends on a few days of the year, and interest rates depend on the time. So one pair of rates never suits every expiry. That matters, because a wrong forward price pushes the volatilities of calls and puts apart, and then good prices look wrong. The library keeps the forward price that the calls and puts of each expiry agree on. Only the interest rate is the same for all, and it does little more than discount the price. Between two expiries the forward price grows at a steady pace.

Each line sums up 200 sets of simulated tables for options with 6, 25, 53 and 81 days left. The first column says how much interest less dividends differs between expiries, in percentage points a year. The errors are typical ones of the curve for 6 days, in volatility points:

| Differs by | One pair of rates for all | A forward price for each |
|---|---|---|
| 0 | error 0.050, and 0.2% of good prices called wrong | error 0.015, none called wrong |
| 0.5 | error 0.094, and 0.6% called wrong | error 0.015, none called wrong |
| 1.5 | error 0.229, and 3.0% called wrong | error 0.015, none called wrong |

[`tests/forwards.rs`](../tests/forwards.rs) checks this on one set of tables.

**When the spot is missing.** A table copied from an exchange often lacks it. The forward price discounted to today is the spot less the dividends paid until the expiry:

```math
F e^{-rT} = S e^{-qT} .
```

The logarithms of this value for several expiries lie on a straight line in $T$, which gives both $S$ and $q$. An expiry counts by how well its prices pin the value down. Two rules of thumb help where the prices say little: interest rates seldom differ by more than 1% between options that expire a year apart, and the dividend yield is seldom beyond 3%. One expiry cannot separate $S$ from $q$, so its dividends count as zero.

In simulated tables of an index near 24,000 for 25, 53 and 81 days, the spot found this way was typically off by 1 point when dividends came at a steady pace, and by 9 when they came in lumps. The first of the three tables alone was off by 20. The volatilities stay the same, because the forward prices hardly depend on the spot.

## Heston

The variance $v$ is random and pulled back to a long-run level:

```math
dS = (r-q) S\,dt + \sqrt v\, S\,dW_1, \qquad
dv = \kappa(\theta - v)\,dt + \xi\sqrt v\,dW_2, \qquad
dW_1\,dW_2 = \rho\,dt .
```

A negative $\rho$ makes volatility rise when the spot falls, which tilts the smile. A larger $\xi$ bends it.

There is no density in closed form, but the characteristic function $\varphi$ of $`\ln(S_T/F)`$ is known, and the call price is one integral (Lewis):

```math
C = S e^{-qT} - \frac{\sqrt{SK}\,e^{-(r+q)T/2}}{\pi}
\int_0^\infty \mathrm{Re}\!\left[e^{iu\ln(F/K)}\,\varphi(u - \tfrac i2)\right] \frac{du}{u^2 + \frac14} .
```

The textbook form of $\varphi$ can jump between branches of the complex logarithm at long expiries. The library uses the form of Albrecher et al., which does not.

The hard part is the tail. Far out the integrand behaves like $e^{-au} e^{ibu}$ with

```math
a = \frac{v_0 + \kappa\theta T}{\xi} \sqrt{1-\rho^2}, \qquad
b = \ln\frac FK - \rho\,\frac{v_0 + \kappa\theta T}{\xi} .
```

When $a$ is small it dies slowly and turns thousands of times on the way. Andersen and Lake's remedy is to integrate along the tilted line $(1 + i\tau)u$ instead of the real axis, which Cauchy's theorem allows because no pole lies between the two. The decay rate becomes $a + \tau b$, so choosing $\tau$ with the sign of $b$ turns oscillation into decay. The library uses $`\tau = b/a`$, limited to 0.27 in size, and only when $b$ and $\ln(F/K)$ have the same sign, so that the start of the integral does not grow.

What remains is smooth. Gauss-Legendre panels start narrow, because of the denominator, double in width while covering at most a few turns each, and stop once the tail is negligible. A price takes well under a millisecond even for extreme parameters.

**Simulation** uses Andersen's quadratic-exponential scheme, which matches the mean and variance of $v$ at each step and behaves well even when $v$ often touches zero.

**Calibration** is a Levenberg-Marquardt search on transformed parameters that cannot leave their valid range. Price errors are divided by vega, which makes them volatility errors to first order.

## Volatility surface

For one expiry, write total variance $w = \sigma^2 T$ as a function of $k = \ln(K/F)$. The raw SVI curve is

```math
w(k) = a + b\left(\rho (k - m) + \sqrt{(k-m)^2 + s^2}\right).
```

It has straight wings, as theory requires, and five parameters that each do something visible. Between expiries $w$ is interpolated linearly at fixed $k$. An expiry with fewer than five strikes is too thin for a curve of its own, so it is treated like a day between the others.

**Which quotes to follow.** A curve is only as good as the prices behind it, and least squares lets one bad price bend the whole curve. So the library chooses the quotes first:

1. At each strike the option out of the money counts. The other one costs mostly what it would pay at once, and the part that depends on volatility is small beside the gap between its buying and selling price.
2. If a curve passes within a fifth of a volatility point of all these quotes, nothing is wrong and it stops here.
3. If not, a first curve is drawn through the middle one of every three neighbours, or up to eleven in a long list, which a few wrong prices cannot move far. The ends follow Tukey's rule. Strikes whose call and put contradict each other stay out for now.
4. Every quote is compared with the curve. Seven in ten distances are taken as ordinary, and a quote more than four times as far off as the largest of these is left out, unless it is within two fifths of a point. If the other option at that strike fits, it steps in. The curve is fitted again, and this repeats until the same quotes stay out.

The distance is in volatility, times a weight that falls once a price is vague. If a price can be off by $e$, solve for the volatility at $e$ more and at $e$ less too. With $u$ the larger of the two differences, the weight is $h/\sqrt{h^2 + u^2}$, where $h$ is a fifth of a point. For $e$ the library takes half the gap between the buying and selling price, or half the step that prices are rounded to if that is all it knows. A price of 0.05 far from the money may stand for anything from 0.025 to 0.075, so it says little. The same weights apply when the curve or the Heston model is fitted.

An option in the money may even seem to cost less than it would pay at once, because the price halfway between bid and ask is so vague. Such a price is not called wrong. It is only left out.

This is what the choice changes. Each line sums up 400 simulated option tables with bid and ask prices, one in twenty of them old. The numbers are typical errors of the curve in volatility points:

| Time left | Least squares on all quotes | With the steps above |
|---|---|---|
| 7 days | 1.35 | 0.01 |
| 30 days | 0.65 | 0.04 |
| 91 days | 0.39 | 0.03 |
| 1 year | 0.13 | 0.01 |

[`tests/chain.rs`](../tests/chain.rs) has a small version of this experiment.

**Butterfly arbitrage** means a negative probability somewhere: a butterfly spread, which can only pay out, would cost less than nothing. It is absent when

```math
g(k) = \left(1 - \frac{k w'}{2w}\right)^2 - \frac{w'^2}{4}\left(\frac1w + \frac14\right) + \frac{w''}{2} \;\ge\; 0 .
```

The fitted curves obey this. The search checks $g$ across all strikes, and at least five standard deviations to both sides. A violation counts like a distance from the quotes, and counts for more until none is left. Two smaller rules complete it: the wings may not rise faster than $2|k|$ in the end (Lee), and the corner at the bottom may not be sharper than a tenth of a standard deviation.

This matters most beyond the last strike, where no quote holds the curve. Take 26 quotes for one year with strikes from 75 to 125, and raise only the last volatility, by 0.3 points. Without the rule the best fit shoots up right behind that strike, and the chance to end below 150 comes out as 179%. With it the answer is 99.9%, which is right. Among 9,000 simulated tables with prices rounded to the usual steps, 350 curves had a hole of this kind before the rule and none has one now.

**Calendar arbitrage** is absent when $w$ never falls as $T$ grows at fixed $k$. The library reports it but does not prevent it, because each expiry gets a curve of its own.

**Local volatility** is the function of spot and time that reprices the whole surface (Dupire, in Gatheral's form):

```math
\sigma_{\text{loc}}^2 = \frac{\partial w / \partial T}{g(k)} .
```

Both parts must be positive, so a surface with an arbitrage has no local volatility there, and the library returns an error instead of a number. The tests simulate the local-volatility model and recover the prices that the surface started from.

## Chances of the final price

Buy a put with strike $K + h$, sell one with strike $K$, and divide by $h$. For a small $h$ this is a bet that pays 1 if the spot ends below $K$. So the prices of puts contain the price of every such bet, and with them the chance of every final price (Breeden and Litzenberger):

```math
P(S_T < K) = e^{rT} \frac{\partial P}{\partial K} = N(-d_2) + \frac{w'(k)}{2\sqrt{w(k)}}\, n(d_2), \qquad
d_2 = -\frac{k}{\sqrt{w(k)}} - \frac{\sqrt{w(k)}}{2} ,
```

where $w$ is the fitted curve, $k = \ln(K/F)$ and $n$ is the normal density. The chance per unit of price is

```math
p(K) = \frac{g(k)\, n(d_2)}{K \sqrt{w(k)}} ,
```

with the $g$ from above. That is why a curve with butterfly arbitrage cannot be right.

**The second term.** It is tempting to stop at $N(-d_2)$ with the volatility of the strike itself. The second term is what the slope of the curve adds, and it is not small. Each line below sums up 400 simulated tables with bid and ask prices, made from a Heston model with the usual slope of an index, in which one price in 33 is old. The numbers are typical errors of the chance to end below a level, in percentage points, for the level where they are largest:

| Time left | Both terms | $N(-d_2)$ only | One volatility for all strikes |
|---|---|---|---|
| 7 days | 0.04 | 2.8 | 2.8 |
| 30 days | 0.18 | 5.5 | 5.4 |
| 91 days | 0.25 | 7.8 | 7.7 |
| 1 year | 0.16 | 7.7 | 7.5 |

**What such a chance means.** It answers how likely a final price would be if nobody asked for a reward for taking risk. It is not a forecast, for three reasons:

- Investors do ask for a reward. Many pay extra for protection against a fall, which makes falls look more likely than they turn out to be. A study by the Bank of England compared these chances for the FTSE 100 with what happened in the three months after each date, from 1992 to 2007. They [overstated the chance of ending below the median](https://www.bankofengland.co.uk/-/media/boe/files/working-paper/2012/estimating-probability-distributions-of-future-asset-prices-emperical-transformations.pdf).
- By these chances every option costs exactly what it pays on average, less interest. So they cannot tell whether an option is cheap.
- Beyond the last strike they follow from the shape of the curve and not from a price.

They also speak about the day of expiry only. The chance that the spot touches a distant level at some time before is roughly twice as high.

## A volatility index

India VIX and the American VIX sum up the options of all strikes in one number: the volatility that they expect together for the next 30 days. This takes no model (Demeterfi, Derman, Kamal and Zou). At every strike $K$ buy $2/K^2$ of the option out of the money, a put below the forward price or a call above it. At expiry the whole lot pays

```math
2\int_0^F \frac{(K - S_T)^+}{K^2}\,dK + 2\int_F^\infty \frac{(S_T - K)^+}{K^2}\,dK = 2\,\frac{S_T - F}{F} - 2\ln\frac{S_T}{F} .
```

On average the first term on the right is zero. The second is, on average, the variance that the spot goes through on its way, by whatever path, as long as it does not jump. So what the lot costs, with interest until the expiry added, is the variance that the market expects. The exchanges add up the strikes that there are:

```math
\sigma^2 = \frac2T \sum_i \frac{\Delta K_i}{K_i^2}\, e^{rT} Q(K_i) - \frac1T\left(\frac{F}{K_0} - 1\right)^2 .
```

$Q$ is the price of the option out of the money, and $\Delta K_i$ is half the distance between the strikes on either side. $K_0$ is the strike next below the forward price, where the call and the put count half each, and the last term makes up for its distance from $F$. For 30 days, $\sigma^2 T$ is read off a straight line between the two expiries around that date. The function `vol_index::strips` does this. It reproduces the worked example in NSE's white paper up to the rounding of the printed steps.

**What the sum misses.** It knows nothing of the strikes beyond the last ones (Jiang and Tian). `Surface::expected_vol` takes the integral over the fitted curve instead. Each line below sums up 800 simulated option tables with bid and ask prices, for 7, 30 and 58 days. Half of them come from Heston models and half from a market that may jump. The numbers are typical errors in volatility points, where the right answer is about 17:

| Strikes reach out to | Formula, Heston | Curves, Heston | Formula, jumps | Curves, jumps |
|---|---|---|---|---|
| 1.5 standard deviations | 0.57 | 0.02 | 0.69 | 0.14 |
| 2 standard deviations | 0.22 | 0.01 | 0.32 | 0.11 |
| 3 standard deviations | 0.04 | 0.00 | 0.07 | 0.05 |

The formula is nearly always too low. If volatility keeps bending up beyond the last strike, the curves are too low as well, though less so, because no quote tells them.

The curves are not used as they are beyond the last strikes. Now and then one turns up steeply there. That does not matter for the options near its strikes, but a sum over all strikes can then come out many times too high, or have no end. So from the last strike on, total variance goes on in a straight line, or stays level if it was falling.

**The published index** differs in the details. India VIX takes the price of the NIFTY future as the forward price, replaces prices with a gap of more than 30% between bid and ask by a smooth curve through the others, and counts the time in minutes. The library reads the forward price from the calls and the puts, and leaves out prices that look old.

**What it means.** The number is for a whole year. Divide it by $\sqrt{252}$ for the move on a typical trading day, or multiply it by $\sqrt T$ for the typical move until the expiry. Like the chances above, it is not a forecast. For five American stock indexes from 1996 to 2003, options [expected more variance on average than there was](https://engineering.nyu.edu/sites/default/files/2019-01/CarrReviewofFinStudiesMarch2009-a.pdf) (Carr and Wu). Those who sell protection want to be paid for the risk.

## Positions at quoted prices

Whoever opens a position trades with the other side of the table: options are bought at the ask and sold at the bid. `Strategy::cost` adds that up. The break-evens and the largest profit and loss follow from the cost and the payoff alone, and interest on the cost is ignored, as usual.

The fitted curves add two things:

- **What the position is worth.** Each option is valued with the volatility of its own strike. The cost is higher than this value, and the difference is about what the gaps between bid and ask take. The Greeks also use the volatility of each strike, and assume that it stays the same when the spot moves.
- **The chance of profit.** It is the chance, as in the [section above](#chances-of-the-final-price), that the spot ends where the position makes money.

It is common to use the volatility at the forward price for this chance, and to ignore those of the other strikes. The table shows what that does. Each line sums up 400 simulated tables with bid and ask prices for 30 days, from Heston models with the slope of an index. The strikes lie near the forward price and about one standard deviation to either side. The numbers are typical errors of the chance in percentage points:

| Position | With the curves | One volatility for all strikes |
|---|---|---|
| Straddle | 0.1 | 1.2 |
| Strangle | 0.1 | 1.1 |
| Bull call spread | 0.1 | 3.3 |
| Butterfly | 0.2 | 1.0 |
| Iron condor | 0.1 | 1.2 |
| Covered call | 0.1 | 4.1 |

Where a position wins on both sides or loses on both, the two errors partly cancel. For a bull call spread or a covered call they do not, and one volatility makes the chance too low.

**A high chance of profit does not make a position good.** An iron condor may win 3 times in 4 and lose several times as much in the fourth. By the chances that the prices imply, every position is worth its value by the curves, so on average it earns no more than interest, and loses what the gap between bid and ask takes.

## Discrete hedging

Sell one option for its Black-Scholes price, hold $\Delta$ shares, and adjust only $n$ times. The final profit is then random. If volatility was forecast correctly its mean is about zero, and its standard deviation is roughly (Derman and Kamal)

```math
\sqrt{\frac{\pi}{4}}\;\frac{\sigma\,\text{vega}}{\sqrt n} .
```

To halve the risk you must trade four times as often, and every trade costs money. If the realised volatility differs from the one the option was sold at, the average profit moves by about vega times the difference. That is the sense in which selling an option and hedging it is a bet on volatility.

## Risk of a whole book

A book holds shares and options on one underlying. Each option is valued at its market price by finding the volatility behind that price, and keeps this volatility of its own from then on.

**The stress test** prices the book again in full for every spot and volatility in the grid. An American exercise boundary does not depend on the spot, so each option needs only one per row.

**Value at risk** is the loss $L$ that is exceeded with a chance of only $\alpha$, and **expected shortfall** is the average loss beyond it (Rockafellar and Uryasev):

```math
\text{ES} = \text{VaR} + \frac1\alpha\, E\big[(L - \text{VaR})^+\big] .
```

The spot is moved from 8 standard deviations down to 8 up in 800 steps. The book is priced at each, and the losses are sorted along with their probabilities. No random numbers are needed, and no Greeks either, which matters for a book that loses money on both sides.

What remains are the assumptions. The return is normally distributed, with the volatility you give or else the average of the options, weighted by vega, and each option keeps its volatility. Real returns have fatter tails, and volatility tends to jump when prices fall. A day counts as 1/365 of a year, weekends included, as in the option prices. Over a week that hardly matters, but it makes the typical move of a single trading day a sixth too small.

**Explaining a change.** Between two moments the value of a book changes by about

```math
\Delta\,\delta S + \tfrac12\Gamma\,\delta S^2 + \text{vega}\,\delta\sigma + \Theta\,\delta t + \rho\,\delta r
+ \text{vanna}\,\delta S\,\delta\sigma + \tfrac12\text{volga}\,\delta\sigma^2 + \text{charm}\,\delta S\,\delta t ,
```

with the Greeks at the first moment, added up over the positions. The rest is reported as unexplained. It is small for an ordinary day. A large one means that the market moved too far for the Greeks to describe, or that a price is wrong.
