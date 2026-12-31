// Option quotes: what the market expects, or what is missing to tell.

import {
  among,
  complete,
  endYears,
  fitChain,
  foundSpot,
  likelyRange,
  openChain,
  spotGap,
} from "../chain.js";
import { draw, roundStep } from "../chart.js";
import { read } from "../fields.js";
import { $, addChoices, figures, headline } from "../page.js";
import { attempt, pricer, PricingError } from "../pricer.js";
import { typed } from "../state.js";
import {
  chance,
  decimals,
  duration,
  level,
  percent,
  percentAxis,
  plural,
  sentence,
} from "../words.js";
import { showChecks, showCurves, showGap, showRates } from "./quotes-curves.js";
import { showPosition } from "./quotes-position.js";

/** What was found in the box. */
function describeChain() {
  const { quotes, source, unpriced, expiries } = openChain();
  if (!quotes.length) return "";
  const invented = /^# Made-up/m.test(typed("chain"));
  const dates = expiries.length > 1 ? ` for ${expiries.length} expiries` : "";
  const kind = [
    "",
    ", each halfway between bid and ask",
    ", each from the last trade, so some may be old",
  ][source];
  const missing = ["price", "bid or no ask", "trade"][source];
  return (
    `${plural(quotes.length, invented ? "made-up price" : "price")} read${dates}${kind}.` +
    (unpriced
      ? ` ${plural(unpriced, "more option")} ${unpriced === 1 ? "has" : "have"} no ${missing}.`
      : "")
  );
}

/** Something that only the person can tell, asked in the headline. */
class Question extends PricingError {
  constructor(title, message) {
    super(message);
    this.title = title;
  }
}

/** Says what is missing or wrong before any curve can be drawn. */
function askAboutChain() {
  const { refused, quotes, unpriced, waiting, spot } = openChain();
  if (refused) throw new PricingError(refused);
  if (!quotes.length) {
    throw new PricingError(
      unpriced
        ? `none of the ${plural(unpriced, "option")} has a price`
        : "there are no quotes under the header",
    );
  }
  if (waiting) {
    throw new Question(
      "When do these options expire?",
      `the table ${among()}does not say. Enter the date or the days left, just below ${among() ? "the box" : "it"}`,
    );
  }
  if (spot == null) {
    throw new Question(
      "What is the share price?",
      "calls and puts with the same strike would tell, but these quotes have too few. Enter it below them",
    );
  }
  if (spotGap() > 0.5) {
    throw new Question(
      "Is the share price right?",
      `the calls and puts point to about ${foundSpot()}, not ${level(spot)}`,
    );
  }
  fitChain();
  if (!quotes.some((q) => Number.isFinite(q.vol))) {
    throw new Question(
      "No volatility can be read from these prices",
      "check the share price and the time left",
    );
  }
}

export function showQuotes() {
  $("days-fields").hidden = !openChain().undated;
  $("more-expiries").hidden = !complete();
  $("chain-read").textContent = describeChain();
  $("chain-read").classList.remove("error");
  askAboutChain();
  const { quotes, rate, dividend, parity } = openChain();
  const { problem } = fitChain();

  // Volatility points between a call and its put, for the pair in the middle.
  const good = quotes.filter((q) => Number.isFinite(q.vol));
  const twin = (q) =>
    good.find((p) => p.put && p.strike === q.strike && p.years === q.years);
  const apart = good
    .filter((q) => !q.put && twin(q))
    .map((q) => 100 * Math.abs(q.vol - twin(q).vol))
    .sort((a, b) => a - b);
  const typical = apart[Math.floor(apart.length / 2)] ?? 0;
  const best = parity && [parity.rate, parity.dividend].map((v) => percent(v, 2));
  const entered = [rate, dividend].map((v) => percent(v / 100, 2));

  if (problem) {
    const count = plural(quotes.length, "quote");
    headline(`${count} read, but no curve fits yet`, sentence(problem));
  } else {
    const years = endYears();
    const count = quotes.filter((q) => q.used && q.years === years).length;
    const [low, high] = likelyRange().map(level);
    let summary = `Going by the prices of ${plural(count, "option")}, the chance to end in that range is 8 in 10. It is not a forecast.`;
    if (typical > 0.5 && String(best) !== String(entered)) {
      summary = `Calls and puts disagree by about ${decimals(typical, 1)} points of volatility.`;
      if (best) {
        summary += ` They agree best with an interest rate of ${best[0]} and a dividend yield of ${best[1]}.`;
      }
    }
    headline(`The market expects ${low} to ${high} in ${duration(years)}`, summary);
  }
  showEnds();
  showExpected();
  showPosition();
  showCurves(good, apart.length > 0);
  showChecks();
  showGap();
  showRates(entered);
}

/** How likely each final share price is, as the curve for one expiry implies it. */
function showEnds() {
  const { spot, strikes } = openChain();
  const { problem, curved } = fitChain();
  const chips = $("end-expiry");
  chips.hidden = curved.length < 2;
  for (const id of ["chart-ends", "ends-fields", "ends-text", "ends-note"]) {
    $(id).hidden = Boolean(problem);
  }
  if (problem) return;

  const years = endYears();
  const names = curved.map(duration);
  if (chips.dataset.names !== String(names)) {
    chips.dataset.names = names;
    chips.replaceChildren();
    addChoices("end-expiry", "endExpiry", Object.entries(names));
  }
  $(`endExpiry-${curved.indexOf(years)}`).checked = true;

  const [low, high] = [read("endLow"), read("endHigh")].sort((a, b) => a - b);
  const [least, most] = [0.005, 0.995].map((c) => pricer.surface_quantile(c, years)[0]);
  const [first, last] = [Math.min(least, spot), Math.max(most, spot)];
  const step = roundStep((last - first) / 45);
  const from = Math.floor(first / step);
  const edges = Array.from({ length: Math.ceil(last / step) - from + 1 }, (_, i) =>
    Number(((from + i) * step).toPrecision(12)),
  );
  const below = (at) => (at > 0 ? pricer.surface_curve(years, at, at, 1)[2] : 0);
  const chances = edges.map(below);
  const steps = edges.slice(1).map((to, i) => {
    return { from: edges[i], to, value: Math.max(0, chances[i + 1] - chances[i]) };
  });
  const name = ({ from, to }) => `${level(from)} to ${level(to)}`;
  // A step that holds one of the two prices has two colours.
  const bars = steps.flatMap(({ from, to, value }) => {
    const cuts = [from, ...[low, high].filter((v) => v > from && v < to), to];
    return cuts.slice(1).map((end, i) => ({
      ...{ from: cuts[i], to: end, value },
      color: cuts[i] >= low && end <= high ? "var(--gain)" : "var(--faint)",
    }));
  });
  $("chart-ends").querySelector("figcaption").textContent =
    `Chance of each final share price, in steps of ${level(step)}`;
  draw($("chart-ends"), {
    x: {
      min: edges[0],
      max: edges.at(-1),
      label: `Share price in ${duration(years)}`,
      format: decimals,
    },
    y: {
      min: 0,
      max: 1.12 * Math.max(...steps.map((s) => s.value)),
      format: percentAxis,
    },
    legend: [
      { name: "Between your two prices", color: "var(--gain)", area: true },
      { name: "Outside", color: "var(--faint)", area: true },
    ],
    bars,
    rules: [{ x: spot, label: "share price now" }],
    rows: steps.map(({ from, to, value }, i) => [(from + to) / 2, value, chances[i]]),
    columns: [
      { name: "From", format: (v) => name(steps.find(({ to }) => to > v)) },
      { name: "to end here", format: (v) => percent(v), mark: false },
      { name: "to end lower", format: (v) => percent(Math.max(0, v)), mark: false },
    ],
    everyRow: true,
  });

  const [lower, upper] = [low, high].map(below);
  const guess = low < strikes[0] || high > strikes.at(-1);
  $("ends-text").textContent =
    `The chance to end between ${level(low)} and ${level(high)} is ${chance(upper - lower)}. Below it is ${chance(lower)}, and above ${chance(1 - upper)}.` +
    (guess ? " This reaches beyond the strikes quoted, so treat it as a guess." : "");
}

/** The volatility that options of all strikes expect together, as in India VIX. */
function showExpected() {
  const { spot } = openChain();
  const { problem, curved } = fitChain();
  const [found] = problem ? [] : attempt(() => pricer.surface_expected_vol(endYears()));
  $("expected").hidden = !found;
  if (!found) return;

  const years = endYears();
  const [vol, formula] = found;
  const move = (share, text) => [
    level(Number((share * spot).toPrecision(3))),
    `${percent(share)} ${text}`,
  ];
  figures("figures-quotes", [
    [
      "Expected volatility",
      percent(vol, 2),
      `For the next ${duration(years)}, by the options of all strikes together`,
    ],
    [
      "As India VIX does it",
      Number.isNaN(formula) ? "None" : percent(formula, 2),
      Number.isNaN(formula)
        ? "The table has too few pairs of a call and a put"
        : "From the strikes in the table alone, without those between and beyond",
    ],
    ["On a typical day", ...move(vol / Math.sqrt(252), "up or down")],
    ["By the last day", ...move(vol * Math.sqrt(years), "up or down in all")],
  ]);
  const month = 30 / 365;
  const inside = month > curved[0] - 1e-9 && month < curved.at(-1) + 1e-9;
  $("month-text").textContent =
    inside && Math.abs(years - month) > 1e-9
      ? `For the next 30 days, which is what India VIX looks at, the expected volatility is ${percent(pricer.surface_expected_vol(month)[0], 2)}.`
      : "On average, stock indexes have moved less than their options expected.";
}
