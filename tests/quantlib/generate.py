"""Prices random contracts with QuantLib, for tests/quantlib.rs to compare with.

    pip install QuantLib==1.44.1
    python tests/quantlib/generate.py

QuantLib is an independent, widely used pricing library. Run this only to
change the cases: the files it writes are kept beside it. For a wider check,
ask for more cases somewhere else and point the test at them:

    python tests/quantlib/generate.py --cases 20000 --out /tmp/cases
    QUANTLIB_CASES=/tmp/cases cargo test --release --test quantlib -- --nocapture
"""

import argparse
import csv
import math
import random
from multiprocessing import Pool
from pathlib import Path

import QuantLib as ql

TODAY = ql.Date(1, 1, 2026)
DAY_COUNT = ql.Actual365Fixed()
KINDS = {"call": ql.Option.Call, "put": ql.Option.Put}
BARRIERS = {
    "down-in": ql.Barrier.DownIn,
    "down-out": ql.Barrier.DownOut,
    "up-in": ql.Barrier.UpIn,
    "up-out": ql.Barrier.UpOut,
}
MARKET = ["spot", "rate", "dividend", "vol"]
CONTRACT = ["kind", "strike", "days"]


def curve(rate):
    return ql.YieldTermStructureHandle(ql.FlatForward(TODAY, rate, DAY_COUNT))


def quote(value):
    return ql.QuoteHandle(ql.SimpleQuote(value))


def process(c):
    vol = ql.BlackConstantVol(TODAY, ql.NullCalendar(), c["vol"], DAY_COUNT)
    return ql.BlackScholesMertonProcess(
        quote(c["spot"]),
        curve(c["dividend"]),
        curve(c["rate"]),
        ql.BlackVolTermStructureHandle(vol),
    )


def payoff(c):
    return ql.PlainVanillaPayoff(KINDS[c["kind"]], c["strike"])


def european_exercise(c):
    return ql.EuropeanExercise(TODAY + c["days"])


def american_exercise(c):
    return ql.AmericanExercise(TODAY, TODAY + c["days"])


def value(option, engine):
    option.setPricingEngine(engine)
    return option.NPV()


def random_contract(rng, low_rate=-0.02):
    spot = round(rng.uniform(20, 500), 2)
    return {
        "spot": spot,
        "rate": round(rng.uniform(low_rate, 0.12), 4),
        "dividend": round(rng.uniform(0, 0.08), 4),
        "vol": round(rng.uniform(0.05, 0.8), 3),
        "kind": rng.choice(list(KINDS)),
        "strike": round(spot * math.exp(rng.uniform(-0.5, 0.5)), 2),
        "days": rng.randint(7, 1095),
    }


# ---------------------------------------------------------------- Products
# Each has a function that makes a random case and one that prices it.


def european_case(rng):
    return random_contract(rng)


def european(c):
    option = ql.VanillaOption(payoff(c), european_exercise(c))
    return {
        "price": value(option, ql.AnalyticEuropeanEngine(process(c))),
        "delta": option.delta(),
        "gamma": option.gamma(),
        "vega": option.vega(),
        "theta": option.theta(),
        "rho": option.rho(),
    }


def american_case(rng):
    return random_contract(rng, low_rate=0.0)


def american(c):
    """The method of Andersen, Lake and Offengenden, good to about ten digits."""

    def price(spot):
        option = ql.VanillaOption(payoff(c), american_exercise(c))
        scheme = ql.QdFpAmericanEngine.highPrecisionScheme()
        return value(option, ql.QdFpAmericanEngine(process(c | {"spot": spot}), scheme))

    step = 1e-4 * c["spot"]
    down, middle, up = (price(c["spot"] + i * step) for i in (-1, 0, 1))
    return {"price": middle, "delta": (up - down) / (2 * step)}


def barrier_case(rng):
    c = random_contract(rng)
    c["barrier"] = rng.choice(list(BARRIERS))
    away = math.exp(rng.uniform(0.02, 0.4))
    c["level"] = round(c["spot"] * (away if "up" in c["barrier"] else 1 / away), 2)
    c["rebate"] = rng.choice([0, round(rng.uniform(0, 0.1) * c["spot"], 2)])
    # With a rate this far below zero, a rebate has no closed form.
    if c["rebate"] and "out" in c["barrier"]:
        c["rate"] = abs(c["rate"])
    return c


def barrier(c):
    option = ql.BarrierOption(
        BARRIERS[c["barrier"]], c["level"], c["rebate"], payoff(c), european_exercise(c)
    )
    return {"price": value(option, ql.AnalyticBarrierEngine(process(c)))}


def digital_case(rng):
    return random_contract(rng)


def digital(c):
    engine = ql.AnalyticEuropeanEngine(process(c))
    kind = KINDS[c["kind"]]
    cash = ql.CashOrNothingPayoff(kind, c["strike"], 1.0)
    asset = ql.AssetOrNothingPayoff(kind, c["strike"])
    exercise = european_exercise(c)
    return {
        "cash": value(ql.VanillaOption(cash, exercise), engine),
        "asset": value(ql.VanillaOption(asset, exercise), engine),
    }


def asian_case(rng):
    c = random_contract(rng)
    c["fixings"] = rng.choice([1, 2, 4, 12])  # more are slow in QuantLib
    c["days"] = c["fixings"] * rng.randint(1, max(1, 730 // c["fixings"]))
    c["days"] = max(c["days"], 7 * c["fixings"])
    return c


def asian(c):
    gap = c["days"] // c["fixings"]
    dates = [TODAY + gap * (i + 1) for i in range(c["fixings"])]

    def price(average, start, engine):
        option = ql.DiscreteAveragingAsianOption(
            average, start, 0, dates, payoff(c), european_exercise(c)
        )
        return value(option, engine)

    market = process(c)
    geometric = ql.AnalyticDiscreteGeometricAveragePriceAsianEngine(market)
    return {
        "geometric": price(ql.Average.Geometric, 1.0, geometric),
        "arithmetic": price(ql.Average.Arithmetic, 0.0, ql.ChoiAsianEngine(market)),
    }


HESTON = ["v0", "kappa", "theta", "xi", "rho"]
JUMPS = ["per_year", "mean", "spread"]


def heston_case(rng):
    c = random_contract(rng)
    del c["vol"]
    return c | {
        "v0": round(rng.uniform(0.01, 0.25), 4),
        "kappa": round(rng.uniform(0.2, 6), 3),
        "theta": round(rng.uniform(0.01, 0.25), 4),
        "xi": round(rng.uniform(0.05, 1.5), 3),
        "rho": round(rng.uniform(-0.95, 0.5), 3),
    }


def heston(c):
    model = ql.HestonModel(
        ql.HestonProcess(
            curve(c["rate"]),
            curve(c["dividend"]),
            quote(c["spot"]),
            *(c[name] for name in HESTON),
        )
    )
    engine = ql.AnalyticHestonEngine(model, 1e-13, 1_000_000)
    option = ql.VanillaOption(payoff(c), european_exercise(c))
    return {"price": value(option, engine)}


def bates_case(rng):
    return heston_case(rng) | {
        "days": rng.randint(2, 730),
        "per_year": round(math.exp(rng.uniform(-3, 3)), 3),
        "mean": round(rng.uniform(-0.4, 0.3), 3),
        "spread": round(rng.uniform(0.01, 0.4), 3),
    }


def bates(c):
    log_mean = math.log(1 + c["mean"]) - c["spread"] ** 2 / 2
    model = ql.BatesModel(
        ql.BatesProcess(
            curve(c["rate"]),
            curve(c["dividend"]),
            quote(c["spot"]),
            *(c[name] for name in HESTON),
            c["per_year"],
            log_mean,
            c["spread"],
        )
    )
    engine = ql.BatesEngine(model, 1e-13, 1_000_000)
    option = ql.VanillaOption(payoff(c), european_exercise(c))
    return {"price": value(option, engine)}


def dividends_case(rng):
    c = random_contract(rng, low_rate=0.0)
    c["dividend"] = 0
    c["vol"] = max(c["vol"], 0.1)
    c["days"] = max(c["days"], 60)
    c["style"] = rng.choice(["european", "american"])
    count = rng.randint(1, 4)
    dates = sorted(rng.sample(range(5, c["days"] - 5), count))
    amounts = [round(c["spot"] * rng.uniform(0.003, 0.03), 2) for _ in dates]
    c["cash"] = " ".join(f"{day}:{amount}" for day, amount in zip(dates, amounts))
    return c


def dividends(c):
    """No closed form exists, so this is QuantLib's own grid, made very fine."""
    paid = [pair.split(":") for pair in c["cash"].split()]
    schedule = ql.DividendSchedule(
        [ql.FixedDividend(float(amount), TODAY + int(day)) for day, amount in paid]
    )
    exercise = european_exercise if c["style"] == "european" else american_exercise
    option = ql.VanillaOption(payoff(c), exercise(c))
    engine = ql.FdBlackScholesVanillaEngine(process(c), schedule, 1000, 2000, 2)
    return {"price": value(option, engine)}


PRODUCTS = {  # name: random case, pricer, input columns
    "european": (european_case, european, MARKET + CONTRACT),
    "american": (american_case, american, MARKET + CONTRACT),
    "barrier": (
        barrier_case,
        barrier,
        MARKET + CONTRACT + ["barrier", "level", "rebate"],
    ),
    "digital": (digital_case, digital, MARKET + CONTRACT),
    "asian": (asian_case, asian, MARKET + CONTRACT + ["fixings"]),
    "heston": (heston_case, heston, MARKET[:3] + HESTON + CONTRACT),
    "bates": (bates_case, bates, MARKET[:3] + HESTON + JUMPS + CONTRACT),
    "dividends": (dividends_case, dividends, MARKET + CONTRACT + ["style", "cash"]),
}


def priced(job):
    name, case = job
    ql.Settings.instance().evaluationDate = TODAY
    return case | PRODUCTS[name][1](case)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--cases", type=int, default=150, help="per product")
    parser.add_argument("--out", type=Path, default=Path(__file__).parent)
    parser.add_argument("--only", choices=PRODUCTS, nargs="+", default=list(PRODUCTS))
    parser.add_argument("--seed", type=int, default=1)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)

    with Pool() as pool:
        for name in args.only:
            make_case, _, inputs = PRODUCTS[name]
            rng = random.Random(f"{args.seed} {name}")
            jobs = [(name, make_case(rng)) for _ in range(args.cases)]
            rows = pool.map(priced, jobs, chunksize=8)
            path = args.out / f"{name}.csv"
            with path.open("w", newline="") as f:
                outputs = [key for key in rows[0] if key not in jobs[0][1]]
                writer = csv.DictWriter(f, inputs + outputs, lineterminator="\n")
                writer.writeheader()
                writer.writerows(rows)
            print(f"{path}: {len(rows)} cases")


if __name__ == "__main__":
    main()
