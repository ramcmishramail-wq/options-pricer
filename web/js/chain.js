// The quotes in the box, the market they point to, and the curves through them.

import { $ } from "./page.js";
import { attempt, pricer, PricingError, rows } from "./pricer.js";
import { exchangeTables, samples, state, typed } from "./state.js";
import { decimals, level } from "./words.js";

export const CHAIN = ["chain", "chainDays", "chainSpot", "chainRate", "chainDividend"];

let chain; // what the library's current quotes say

/**
 * The quotes in the box, and the market they point to where nobody typed it. They
 * are read again only when one of these inputs has changed.
 */
export function openChain() {
  const inputs = CHAIN.map((key) => state[key]);
  if (chain && inputs.every((value, i) => value === chain.inputs[i])) return chain;
  chain = { inputs, quotes: [] };
  const [, days, spot, rate, dividend] = inputs;
  const [contents, refused] = attempt(() => {
    pricer.write_text(typed("chain"));
    return pricer.open_chain((days ?? 0) / 365);
  });
  if (refused) return Object.assign(chain, { refused });
  const [undated, source, unpriced, ...list] = contents;
  const quotes = rows(list, 4).map(([put, strike, years, price]) => ({
    ...{ put, strike, years, price },
  }));
  const inOrder = (values) => [...new Set(values)].sort((a, b) => a - b);
  const strikes = inOrder(quotes.map((q) => q.strike));
  const expiries = inOrder(quotes.map((q) => q.years));
  const waiting = undated && !days; // for someone to say when they expire
  Object.assign(chain, { undated, waiting, source, unpriced });
  Object.assign(chain, { quotes, strikes, expiries });
  if (!quotes.length || waiting) return chain;

  const spotWith = (...rates) => pricer.chain_spot(...rates)[0];
  const [found, unknown] = attempt(() => {
    return spotWith(known("chainRate"), known("chainDividend"));
  });
  Object.assign(chain, { found, spot: spot ?? found });
  Object.assign(chain, { rate: rate ?? 0, dividend: dividend ?? 0 });
  const [parity, reason] = attempt(() => {
    if (chain.spot == null) throw new PricingError(unknown);
    const ratesAt = (spot) => rows(pricer.chain_parity(spot), 6);
    // What the quotes say on their own, whatever somebody typed.
    return { used: ratesAt(chain.spot), alone: ratesAt(spot ?? spotWith(NaN, NaN)) };
  });
  if (parity) {
    // The forward prices fix the difference between the two rates, so with one of
    // them the other follows.
    const [, , , readRate, readDividend] = parity.used[0];
    const difference = 100 * (readRate - readDividend);
    chain.rate = rate ?? (dividend == null ? 100 * readRate : dividend + difference);
    chain.dividend = dividend ?? chain.rate - difference;
    const [[, , trust, ...all], ...expiries] = parity.alone;
    const odd = rows(pricer.chain_suspects(chain.spot), 3);
    chain.parity = {
      rate: all[0],
      dividend: all[1],
      error: all[2],
      trust,
      expiries,
      odd,
    };
  } else {
    chain.reason = reason;
  }

  // The gap to fill lies next to the share price, and between two expiries.
  const gapDays = 365 * between(expiries, expiries[0]);
  return Object.assign(chain, {
    gapStrike: between(strikes, chain.spot),
    gapDays: expiries.length > 1 && gapDays > 2 ? Math.round(gapDays) : gapDays,
  });
}

/** A typed rate as a fraction, or NaN, so that the library reads it from the quotes. */
const known = (key) => (state[key] == null ? NaN : state[key] / 100);

/** Halfway between the two values around a level. The lowest value comes first. */
function between(values, level) {
  const above = values.findIndex((value) => value > level);
  const next = Math.max(1, above < 0 ? values.length - 1 : above);
  return (values[next - 1] + (values[next] ?? values[0])) / 2;
}

/**
 * The volatility behind each quote and the curves through them. There are none as
 * long as the market is unknown.
 */
export function fitChain() {
  const { quotes, spot, expiries } = openChain();
  if (chain.fit || spot == null || spotGap() > 0.5) return chain.fit;
  // Every expiry keeps its own forward price if nobody typed both rates.
  const screened = pricer.screen_chain(spot, known("chainRate"), known("chainDividend"));
  rows(screened, 2).forEach(([vol, role], i) => {
    const [used, spare, wrong] = [0, 1, 2].map((v) => v === role);
    Object.assign(quotes[i], { vol, used, spare, wrong });
  });
  const [fitted, problem] = attempt(() => rows(pricer.fit_chain(), 2));
  const judged = problem ? [] : rows(pricer.chain_by_curves(), 3);
  quotes.forEach((quote, i) => {
    const [curve, worth, error] = judged[i] ?? [NaN, NaN, NaN];
    Object.assign(quote, { fitted: curve, worth, error });
  });
  const curved = (fitted ?? []).map(([years]) => years);
  chain.fit = {
    problem,
    curved,
    thin: expiries.filter((years) => !curved.includes(years)),
    gaps: problem ? [] : rows(pricer.surface_arbitrage(), 3),
  };
  return chain.fit;
}

/** The expiry that the main picture shows. */
export function endYears() {
  const { curved } = fitChain();
  return curved[Math.min(state.endExpiry, curved.length - 1)];
}

/** The final share prices with a tenth of the chances below and above, rounded. */
export function likelyRange() {
  const [fit] = attempt(fitChain);
  if (!fit || fit.problem) return [null, null];
  const years = endYears();
  const [low, high] = [0.1, 0.9].map((c) => pricer.surface_quantile(c, years)[0]);
  const step = 10 ** Math.floor(Math.log10((high - low) / 20));
  return [low, high].map((v) => Number((Math.round(v / step) * step).toPrecision(12)));
}

/** Whether nothing in the quotes tells how much of the forward price is dividends. */
export const guessesDividend = () =>
  openChain().expiries.length === 1 && state.chainSpot == null && state.chainRate == null;

/** How far the typed share price is from the one behind the quotes, as a fraction. */
export function spotGap() {
  const { spot, found } = openChain();
  return spot && found ? Math.max(spot / found, found / spot) - 1 : 0;
}

export const foundSpot = () => level(Number(openChain().found.toPrecision(4)));

/** Where the share price or a rate comes from, unless someone typed it. */
export function origin(key) {
  const { quotes, waiting, spot, parity } = openChain();
  if (key === "chainSpot" && spotGap() > 0.01) {
    return `The quotes point to about ${foundSpot()}.`;
  }
  if (state[key] != null || !quotes.length || waiting) return "";
  if (spot == null)
    return key === "chainSpot" ? "The quotes do not tell, so enter it." : "";
  if (key !== "chainSpot" && !parity) return "Taken as 0";
  if (key === "chainDividend" && guessesDividend()) return "Taken as 0";
  const vague = key !== "chainSpot" && parity.error > 0.005;
  return `Read from the quotes${vague ? `, give or take ${decimals(100 * parity.error, 1)}` : ""}`;
}

/** Tells the table without an expiry from the others, if there are any. */
export const among = () => (openChain().expiries?.length > 1 ? "on top " : "");

/**
 * Whether a text does not say when the options of its first table expire. Fails if
 * it cannot be read.
 */
export function lacksExpiry(text, days = 0) {
  chain = null; // The library keeps the quotes of one text only.
  pricer.write_text(text);
  return pricer.open_chain(days / 365)[0] === 1;
}

/** The table or tables in the box, if they are complete and not a sample. */
export function complete() {
  const { quotes, undated, waiting } = openChain();
  const sample = [samples.chain, exchangeTables].includes(state.chain ?? samples.chain);
  if (!quotes.length || waiting || sample) return null;
  const date = $("chain-expiry").value;
  return { text: typed("chain"), undated, date, days: state.chainDays };
}
